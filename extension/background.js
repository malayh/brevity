const NATIVE_HOST = "dev.brevity.browser";
const CHUNK_THRESHOLD = 768 * 1024;
const CHUNK_B64_SIZE = 512 * 1024;
const WATCHDOG_ALARM = "brevity-reconnect";

let port = null;
let reconnectTimer = null;
let reconnectDelayMs = 1000;
let chunkSeq = 0;
const pendingChunks = new Map();

const state = {
  instanceId: "",
  label: "",
  assignedLabel: "",
  browserName: "Chromium",
  chromiumProduct: "Chrome/136.0.0.0",
  userAgent: "",
  isDefault: false,
  paused: false,
  daemonConnected: false,
  machineSlug: "",
  attachedTabs: [],
};

function randomHex(bytesLen) {
  const arr = new Uint8Array(bytesLen);
  crypto.getRandomValues(arr);
  return Array.from(arr, (b) => b.toString(16).padStart(2, "0")).join("");
}

function bytesToBase64(bytes) {
  let out = "";
  const step = 0x8000;
  for (let i = 0; i < bytes.length; i += step) {
    out += String.fromCharCode(...bytes.subarray(i, i + step));
  }
  return btoa(out);
}

function base64ToBytes(b64) {
  const bin = atob(b64);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) {
    out[i] = bin.charCodeAt(i);
  }
  return out;
}

async function detectBrowserIdentity() {
  const ua = navigator.userAgent || "";
  const chromeMatch = ua.match(/Chrome\/(\d+\.\d+\.\d+\.\d+)/);
  const chromeVer = chromeMatch ? chromeMatch[1] : "136.0.0.0";
  const major = chromeVer.split(".")[0];
  let brand = "Chromium";
  let slug = "chromium";

  try {
    if (navigator.brave && typeof navigator.brave.isBrave === "function" && (await navigator.brave.isBrave())) {
      brand = "Brave";
      slug = "brave";
    }
  } catch (_) {}

  if (slug === "chromium" && navigator.userAgentData && Array.isArray(navigator.userAgentData.brands)) {
    const names = navigator.userAgentData.brands.map((b) => String(b.brand || ""));
    if (names.some((n) => n.includes("Brave"))) {
      brand = "Brave";
      slug = "brave";
    } else if (names.some((n) => n.includes("Edge"))) {
      brand = "Edge";
      slug = "edge";
    } else if (names.some((n) => n.includes("Vivaldi"))) {
      brand = "Vivaldi";
      slug = "vivaldi";
    } else if (names.some((n) => n.includes("Google Chrome"))) {
      brand = "Chrome";
      slug = "chrome";
    }
  } else if (slug === "chromium") {
    if (ua.includes("Edg/")) {
      brand = "Edge";
      slug = "edge";
    } else if (ua.includes("Vivaldi/")) {
      brand = "Vivaldi";
      slug = "vivaldi";
    } else if (ua.includes("Chrome/")) {
      brand = "Chrome";
      slug = "chrome";
    }
  }

  return {
    browserName: `${brand} ${major}`,
    chromiumProduct: `Chrome/${chromeVer}`,
    userAgent: ua,
    defaultLabel: slug,
  };
}

async function initState() {
  const info = await detectBrowserIdentity();
  state.browserName = info.browserName;
  state.chromiumProduct = info.chromiumProduct;
  state.userAgent = info.userAgent;

  const saved = await chrome.storage.local.get(["instanceId", "label", "isDefault", "paused"]);
  state.instanceId = typeof saved.instanceId === "string" && saved.instanceId.length >= 8 ? saved.instanceId : randomHex(4);
  state.label = typeof saved.label === "string" && saved.label.trim() ? saved.label.trim() : info.defaultLabel;
  state.assignedLabel = state.label;
  state.isDefault = Boolean(saved.isDefault);
  state.paused = Boolean(saved.paused);

  await chrome.storage.local.set({
    instanceId: state.instanceId,
    label: state.label,
    isDefault: state.isDefault,
    paused: state.paused,
  });
}

function updateBadge() {
  if (state.paused) {
    chrome.action.setBadgeText({ text: "II" });
    chrome.action.setBadgeBackgroundColor({ color: "#d97706" });
    return;
  }
  if (state.daemonConnected) {
    const n = state.attachedTabs.length;
    chrome.action.setBadgeText({ text: n > 0 ? String(n) : "ON" });
    chrome.action.setBadgeBackgroundColor({ color: "#16a34a" });
    return;
  }
  chrome.action.setBadgeText({ text: "OFF" });
  chrome.action.setBadgeBackgroundColor({ color: "#64748b" });
}

function sendRaw(msg) {
  if (!port) {
    return;
  }
  const encoded = new TextEncoder().encode(JSON.stringify(msg));
  if (encoded.length <= CHUNK_THRESHOLD) {
    port.postMessage(msg);
    return;
  }
  const b64 = bytesToBase64(encoded);
  const total = Math.ceil(b64.length / CHUNK_B64_SIZE);
  const cid = `${state.instanceId}-${++chunkSeq}`;
  for (let seq = 0; seq < total; seq++) {
    const data = b64.slice(seq * CHUNK_B64_SIZE, (seq + 1) * CHUNK_B64_SIZE);
    port.postMessage({ t: "chunk", cid, seq, total, data });
  }
}

function sendHello() {
  sendRaw({
    t: "hello",
    instance_id: state.instanceId,
    label: state.label,
    browser_name: state.browserName,
    chromium_product: state.chromiumProduct,
    user_agent: state.userAgent,
    is_default: state.isDefault,
    paused: state.paused,
    extension_version: chrome.runtime.getManifest().version,
  });
}

function sendStateUpdate() {
  sendRaw({
    t: "state_update",
    label: state.label,
    is_default: state.isDefault,
    paused: state.paused,
    attached_tabs: state.attachedTabs.length,
  });
}

function handleMessage(msg) {
  if (!msg || typeof msg !== "object") {
    return;
  }
  if (msg.t === "chunk") {
    const entry = pendingChunks.get(msg.cid) || { total: msg.total, parts: new Array(msg.total), count: 0 };
    if (entry.parts[msg.seq] === undefined) {
      entry.parts[msg.seq] = msg.data;
      entry.count += 1;
    }
    pendingChunks.set(msg.cid, entry);
    if (entry.count === entry.total) {
      pendingChunks.delete(msg.cid);
      try {
        const bytes = base64ToBytes(entry.parts.join(""));
        const parsed = JSON.parse(new TextDecoder().decode(bytes));
        handleMessage(parsed);
      } catch (_) {}
    }
    return;
  }

  if (msg.t === "welcome") {
    state.daemonConnected = true;
    state.machineSlug = msg.machine_slug || "";
    if (msg.assigned_label) {
      state.assignedLabel = msg.assigned_label;
    }
    reconnectDelayMs = 1000;
    updateBadge();
    return;
  }

  if (msg.t === "daemon_status") {
    state.daemonConnected = Boolean(msg.connected);
    if (typeof msg.machine_slug === "string") {
      state.machineSlug = msg.machine_slug;
    }
    if (!state.daemonConnected) {
      state.machineSlug = "";
    }
    updateBadge();
    return;
  }

  if (msg.t === "rpc_req") {
    sendRaw({
      t: "rpc_res",
      req_id: msg.req_id,
      error: { code: -32601, message: "CDP relay not enabled in this extension build" },
    });
  }
}

function scheduleReconnect() {
  if (reconnectTimer) {
    return;
  }
  const wait = reconnectDelayMs;
  reconnectDelayMs = Math.min(reconnectDelayMs * 2, 10000);
  reconnectTimer = setTimeout(() => {
    reconnectTimer = null;
    void connectNative();
  }, wait);
}

async function connectNative() {
  if (!state.instanceId) {
    await initState();
  }
  if (port) {
    return;
  }
  try {
    const nextPort = chrome.runtime.connectNative(NATIVE_HOST);
    port = nextPort;
    nextPort.onMessage.addListener((msg) => handleMessage(msg));
    nextPort.onDisconnect.addListener(() => {
      if (port === nextPort) {
        port = null;
      }
      state.daemonConnected = false;
      state.machineSlug = "";
      updateBadge();
      scheduleReconnect();
    });
    sendHello();
  } catch (_) {
    port = null;
    state.daemonConnected = false;
    updateBadge();
    scheduleReconnect();
  }
}

function ensureWatchdog() {
  try {
    chrome.alarms.create(WATCHDOG_ALARM, { periodInMinutes: 1 });
  } catch (_) {}
}

chrome.alarms.onAlarm.addListener((alarm) => {
  if (alarm.name === WATCHDOG_ALARM && !port) {
    void connectNative();
  }
});

chrome.runtime.onStartup.addListener(() => {
  ensureWatchdog();
  void connectNative();
});

chrome.runtime.onInstalled.addListener(() => {
  ensureWatchdog();
  void connectNative();
});

chrome.runtime.onMessage.addListener((req, _sender, sendResponse) => {
  (async () => {
    if (!state.instanceId) {
      await initState();
    }
    if (req.type === "get_status") {
      sendResponse({
        daemonConnected: state.daemonConnected,
        machineSlug: state.machineSlug,
        instanceId: state.instanceId,
        label: state.label,
        assignedLabel: state.assignedLabel,
        browserName: state.browserName,
        isDefault: state.isDefault,
        paused: state.paused,
        attachedTabs: state.attachedTabs,
      });
      return;
    }
    if (req.type === "set_paused") {
      state.paused = Boolean(req.paused);
      await chrome.storage.local.set({ paused: state.paused });
      sendStateUpdate();
      updateBadge();
      sendResponse({ ok: true, paused: state.paused });
      return;
    }
    if (req.type === "set_label") {
      const cleaned = String(req.label || "").trim().slice(0, 48);
      if (cleaned) {
        state.label = cleaned;
        state.assignedLabel = cleaned;
        await chrome.storage.local.set({ label: state.label });
        sendStateUpdate();
      }
      sendResponse({ ok: true, label: state.label });
      return;
    }
    if (req.type === "set_default") {
      state.isDefault = Boolean(req.isDefault);
      await chrome.storage.local.set({ isDefault: state.isDefault });
      sendStateUpdate();
      sendResponse({ ok: true, isDefault: state.isDefault });
      return;
    }
    if (req.type === "reconnect") {
      reconnectDelayMs = 1000;
      if (port) {
        sendHello();
      } else {
        await connectNative();
      }
      sendResponse({ ok: true });
      return;
    }
    sendResponse({ ok: false });
  })();
  return true;
});

ensureWatchdog();
void connectNative();
