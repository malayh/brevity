const NATIVE_HOST = "dev.brevity.browser";
const CHUNK_THRESHOLD = 768 * 1024;
const CHUNK_B64_SIZE = 512 * 1024;
const WATCHDOG_ALARM = "brevity-reconnect";
const AUTO_ATTACH_CAP = 25;
const ATTACH_TIMEOUT_MS = 1500;
const BREVITY_GROUP_TITLE = "Brevity";
const BROWSER_LEVEL_METHODS = new Set([
  "Browser.getVersion",
  "Browser.getWindowForTarget",
  "Browser.setWindowBounds",
  "Browser.setDownloadBehavior",
  "Browser.grantPermissions",
  "Browser.resetPermissions",
  "Browser.cancelDownload",
  "Browser.close",
  "Target.getBrowserContexts",
  "Target.getTargets",
  "Target.createTarget",
  "Target.closeTarget",
  "Target.activateTarget",
  "Storage.getCookies",
  "Storage.setCookies",
  "Storage.clearCookies",
]);

let port = null;
let connecting = false;
let reconnectTimer = null;
let reconnectDelayMs = 1000;
let chunkSeq = 0;
let screenshotQueue = Promise.resolve();
const pendingChunks = new Map();

const attachedTabs = new Map();
const attachingTabs = new Map();
const childSessionToTab = new Map();
const clientAutoAttach = new Set();
const clientDiscover = new Set();
const brevityGroupIds = new Map();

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
  lastError: "",
};

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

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

function isDebuggableUrl(url) {
  if (!url) {
    return true;
  }
  const low = String(url).toLowerCase();
  const blocked = [
    "chrome://",
    "brave://",
    "edge://",
    "vivaldi://",
    "opera://",
    "devtools://",
    "chrome-extension://",
    "chrome-untrusted://",
    "chrome-search://",
    "view-source:",
    "https://chromewebstore.google.com/",
    "https://chrome.google.com/webstore/",
  ];
  return !blocked.some((p) => low.startsWith(p));
}

function tabTargetId(tabId) {
  return `tab-${tabId}`;
}

function parseTargetId(raw) {
  if (typeof raw === "number" && Number.isInteger(raw)) {
    return raw;
  }
  const s = String(raw || "").trim();
  const numStr = s.startsWith("tab-") ? s.slice(4) : s;
  const n = Number(numStr);
  return Number.isInteger(n) && n > 0 ? n : null;
}

function rootSessionId(tabId) {
  return `brv-tab-${tabId}`;
}

function buildTargetInfo(tab, attached) {
  return {
    targetId: tabTargetId(tab.id),
    type: "page",
    title: tab.title || "",
    url: tab.url || tab.pendingUrl || "about:blank",
    attached: Boolean(attached),
    canAccessOpener: false,
  };
}

function debuggerAttach(target) {
  return new Promise((resolve, reject) => {
    chrome.debugger.attach(target, "1.3", () => {
      if (chrome.runtime.lastError) {
        reject(new Error(chrome.runtime.lastError.message));
      } else {
        resolve();
      }
    });
  });
}

function debuggerDetach(target) {
  return new Promise((resolve) => {
    chrome.debugger.detach(target, () => resolve());
  });
}

function debuggerSendCommand(target, method, params) {
  return new Promise((resolve, reject) => {
    chrome.debugger.sendCommand(target, method, params || {}, (result) => {
      if (chrome.runtime.lastError) {
        reject(new Error(chrome.runtime.lastError.message));
      } else {
        resolve(result || {});
      }
    });
  });
}

function withTimeout(promise, ms, label) {
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error(`${label} timed out`)), ms);
    promise.then(
      (v) => {
        clearTimeout(timer);
        resolve(v);
      },
      (e) => {
        clearTimeout(timer);
        reject(e);
      },
    );
  });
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

function attachedTabsSummary() {
  return Array.from(attachedTabs.values()).map((entry) => ({
    tabId: entry.tabId,
    title: entry.title,
    url: entry.url,
  }));
}

function updateBadge() {
  if (state.paused) {
    chrome.action.setBadgeText({ text: "II" });
    chrome.action.setBadgeBackgroundColor({ color: "#d97706" });
    return;
  }
  if (state.daemonConnected) {
    const n = attachedTabs.size;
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

function emitEvent(clientId, method, params, sessionId) {
  const msg = {
    t: "cdp_event",
    method,
    params: params || {},
  };
  if (clientId) {
    msg.client_id = clientId;
  }
  if (sessionId) {
    msg.session_id = sessionId;
  }
  sendRaw(msg);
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
    attached_tabs: attachedTabs.size,
  });
}

async function groupInBrevityTabGroup(tab) {
  if (!tab || !tab.id || !chrome.tabs.group || !chrome.tabGroups) {
    return;
  }
  try {
    let groupId = brevityGroupIds.get(tab.windowId);
    if (groupId !== undefined) {
      try {
        await chrome.tabGroups.get(groupId);
      } catch (_) {
        brevityGroupIds.delete(tab.windowId);
        groupId = undefined;
      }
    }
    if (groupId === undefined) {
      const groups = await chrome.tabGroups.query({ windowId: tab.windowId, title: BREVITY_GROUP_TITLE });
      if (groups && groups.length > 0) {
        groupId = groups[0].id;
      }
    }
    const opts = groupId !== undefined ? { tabIds: [tab.id], groupId } : { tabIds: [tab.id] };
    const finalGroupId = await chrome.tabs.group(opts);
    brevityGroupIds.set(tab.windowId, finalGroupId);
    await chrome.tabGroups.update(finalGroupId, { title: BREVITY_GROUP_TITLE, color: "blue" });
  } catch (_) {}
}

async function isBrevityGroupTab(tab) {
  if (!tab || tab.groupId === undefined || tab.groupId < 0 || !chrome.tabGroups) {
    return false;
  }
  if (brevityGroupIds.get(tab.windowId) === tab.groupId) {
    return true;
  }
  try {
    const g = await chrome.tabGroups.get(tab.groupId);
    if (g && g.title === BREVITY_GROUP_TITLE) {
      brevityGroupIds.set(tab.windowId, g.id);
      return true;
    }
  } catch (_) {}
  return false;
}

async function attachTabForClient(tabId, clientId, tabHint) {
  let entry = attachedTabs.get(tabId);
  if (!entry) {
    let pending = attachingTabs.get(tabId);
    if (!pending) {
      pending = (async () => {
        await withTimeout(debuggerAttach({ tabId }), ATTACH_TIMEOUT_MS, `attach tab ${tabId}`);
        const tab = tabHint || (await chrome.tabs.get(tabId).catch(() => ({ id: tabId, title: "", url: "" })));
        const created = {
          tabId,
          clients: new Set(),
          notifiedClients: new Set(),
          childSessions: new Set(),
          title: tab.title || "",
          url: tab.url || tab.pendingUrl || "about:blank",
        };
        attachedTabs.set(tabId, created);
        try {
          await debuggerSendCommand({ tabId }, "Target.setAutoAttach", {
            autoAttach: true,
            waitForDebuggerOnStart: false,
            flatten: true,
          });
        } catch (_) {}
        try {
          await debuggerSendCommand({ tabId }, "Emulation.setFocusEmulationEnabled", {
            enabled: true,
          });
        } catch (_) {}
        updateBadge();
        sendStateUpdate();
        return created;
      })();
      attachingTabs.set(tabId, pending);
      try {
        entry = await pending;
      } finally {
        attachingTabs.delete(tabId);
      }
    } else {
      entry = await pending;
    }
  }
  if (clientId) {
    entry.clients.add(clientId);
  }
  return entry;
}

function notifyAttachedToClient(entry, clientId, tabHint) {
  if (!clientId || entry.notifiedClients.has(clientId)) {
    return;
  }
  entry.notifiedClients.add(clientId);
  const info = tabHint
    ? buildTargetInfo(tabHint, true)
    : {
        targetId: tabTargetId(entry.tabId),
        type: "page",
        title: entry.title,
        url: entry.url,
        attached: true,
        canAccessOpener: false,
      };
  emitEvent(clientId, "Target.attachedToTarget", {
    sessionId: rootSessionId(entry.tabId),
    targetInfo: info,
    waitingForDebugger: false,
  });
}

async function detachTab(tabId, notifyClients) {
  const entry = attachedTabs.get(tabId);
  if (!entry) {
    return;
  }
  attachedTabs.delete(tabId);
  const childIds = Array.from(entry.childSessions);
  for (const cid of childIds) {
    childSessionToTab.delete(cid);
  }
  await debuggerDetach({ tabId });
  if (notifyClients) {
    for (const clientId of entry.notifiedClients) {
      for (const cid of childIds) {
        emitEvent(clientId, "Target.detachedFromTarget", { sessionId: cid });
      }
      emitEvent(clientId, "Target.detachedFromTarget", {
        sessionId: rootSessionId(tabId),
        targetId: tabTargetId(tabId),
      });
    }
  }
  updateBadge();
  sendStateUpdate();
}

async function detachAllTabs() {
  const ids = Array.from(attachedTabs.keys());
  for (const tabId of ids) {
    await detachTab(tabId, true);
  }
}

async function handleClientClosed(clientId) {
  if (!clientId) {
    return;
  }
  clientAutoAttach.delete(clientId);
  clientDiscover.delete(clientId);
  const toDetach = [];
  for (const [tabId, entry] of attachedTabs.entries()) {
    entry.clients.delete(clientId);
    entry.notifiedClients.delete(clientId);
    if (entry.clients.size === 0) {
      toDetach.push(tabId);
    }
  }
  for (const tabId of toDetach) {
    await detachTab(tabId, false);
  }
}

function mapSameSiteToCdp(raw) {
  if (raw === "no_restriction") return "None";
  if (raw === "lax") return "Lax";
  if (raw === "strict") return "Strict";
  return undefined;
}

function mapSameSiteFromCdp(raw) {
  if (raw === "None") return "no_restriction";
  if (raw === "Lax") return "lax";
  if (raw === "Strict") return "strict";
  return "unspecified";
}

async function handleBrowserCommand(clientId, method, params) {
  const p = params || {};
  switch (method) {
    case "Browser.getVersion":
      return {
        protocolVersion: "1.3",
        product: state.chromiumProduct,
        revision: "",
        userAgent: state.userAgent,
        jsVersion: "",
      };

    case "Browser.getWindowForTarget": {
      const tabId = parseTargetId(p.targetId);
      if (!tabId) {
        throw new Error("Invalid targetId");
      }
      const tab = await chrome.tabs.get(tabId);
      const win = await chrome.windows.get(tab.windowId);
      return {
        windowId: win.id,
        bounds: {
          left: win.left || 0,
          top: win.top || 0,
          width: win.width || 1280,
          height: win.height || 800,
          windowState: win.state || "normal",
        },
      };
    }

    case "Browser.setWindowBounds": {
      const b = p.bounds || {};
      const upd = {};
      if (typeof b.left === "number") upd.left = Math.round(b.left);
      if (typeof b.top === "number") upd.top = Math.round(b.top);
      if (typeof b.width === "number") upd.width = Math.round(b.width);
      if (typeof b.height === "number") upd.height = Math.round(b.height);
      if (typeof b.windowState === "string") upd.state = b.windowState;
      await chrome.windows.update(p.windowId, upd);
      return {};
    }

    case "Browser.close":
    case "Browser.setDownloadBehavior":
    case "Browser.grantPermissions":
    case "Browser.resetPermissions":
    case "Browser.cancelDownload":
    case "Emulation.setFocusEmulationEnabled":
    case "Runtime.runIfWaitingForDebugger":
      return {};

    case "Target.getTargetInfo": {
      const tabId = parseTargetId(p.targetId);
      if (!tabId) {
        return {
          targetInfo: {
            targetId: state.instanceId,
            type: "browser",
            title: state.browserName,
            url: "",
            attached: true,
            canAccessOpener: false,
          },
        };
      }
      const tab = await chrome.tabs.get(tabId);
      return { targetInfo: buildTargetInfo(tab, attachedTabs.has(tabId)) };
    }

    case "Target.getBrowserContexts":
      return { browserContextIds: [] };

    case "Target.getTargets": {
      const tabs = await chrome.tabs.query({});
      const targetInfos = [];
      for (const tab of tabs) {
        if (!tab.id || !isDebuggableUrl(tab.url || tab.pendingUrl)) {
          continue;
        }
        targetInfos.push(buildTargetInfo(tab, attachedTabs.has(tab.id)));
      }
      return { targetInfos };
    }

    case "Target.setDiscoverTargets": {
      if (p.discover) {
        clientDiscover.add(clientId);
        const tabs = await chrome.tabs.query({});
        for (const tab of tabs) {
          if (!tab.id || !isDebuggableUrl(tab.url || tab.pendingUrl)) {
            continue;
          }
          emitEvent(clientId, "Target.targetCreated", {
            targetInfo: buildTargetInfo(tab, attachedTabs.has(tab.id)),
          });
        }
      } else {
        clientDiscover.delete(clientId);
      }
      return {};
    }

    case "Target.setAutoAttach": {
      if (!p.autoAttach) {
        clientAutoAttach.delete(clientId);
        return {};
      }
      clientAutoAttach.add(clientId);
      const allTabs = await chrome.tabs.query({});
      const candidates = allTabs.filter(
        (t) => t.id && !t.discarded && isDebuggableUrl(t.url || t.pendingUrl),
      );
      const scored = await Promise.all(
        candidates.map(async (tab) => {
          const inGroup = await isBrevityGroupTab(tab);
          const score = (tab.active ? 4 : 0) + (inGroup ? 2 : 0) + (attachedTabs.has(tab.id) ? 1 : 0);
          return { tab, score };
        }),
      );
      scored.sort((a, b) => b.score - a.score || (b.tab.lastAccessed || 0) - (a.tab.lastAccessed || 0));
      const selected = scored.slice(0, AUTO_ATTACH_CAP).map((s) => s.tab);

      await Promise.allSettled(
        selected.map(async (tab) => {
          try {
            const entry = await attachTabForClient(tab.id, clientId, tab);
            notifyAttachedToClient(entry, clientId, tab);
          } catch (_) {}
        }),
      );
      return {};
    }

    case "Target.attachToTarget": {
      const tabId = parseTargetId(p.targetId);
      if (!tabId) {
        throw new Error("Invalid targetId");
      }
      const tab = await chrome.tabs.get(tabId);
      if (!isDebuggableUrl(tab.url || tab.pendingUrl)) {
        throw new Error(`Cannot debug restricted URL: ${tab.url}`);
      }
      try {
        const entry = await attachTabForClient(tabId, clientId, tab);
        notifyAttachedToClient(entry, clientId, tab);
        return { sessionId: rootSessionId(tabId) };
      } catch (err) {
        const msg = String(err && err.message ? err.message : err);
        if (msg.includes("Another debugger is already attached")) {
          throw new Error("DevTools or another debugger is attached to this tab");
        }
        throw err;
      }
    }

    case "Target.detachFromTarget": {
      let tabId = parseTargetId(p.targetId);
      if (!tabId && typeof p.sessionId === "string" && p.sessionId.startsWith("brv-tab-")) {
        tabId = Number(p.sessionId.slice(8));
      }
      if (!tabId) {
        return {};
      }
      const entry = attachedTabs.get(tabId);
      if (entry) {
        entry.clients.delete(clientId);
        entry.notifiedClients.delete(clientId);
        emitEvent(clientId, "Target.detachedFromTarget", {
          sessionId: rootSessionId(tabId),
          targetId: tabTargetId(tabId),
        });
        if (entry.clients.size === 0) {
          await detachTab(tabId, false);
        }
      }
      return {};
    }

    case "Target.createTarget": {
      const url = typeof p.url === "string" && p.url.trim() ? p.url : "about:blank";
      const active = p.background === false;
      const tab = await chrome.tabs.create({ url, active });
      await groupInBrevityTabGroup(tab);
      const freshTab = await chrome.tabs.get(tab.id).catch(() => tab);

      if (clientAutoAttach.size > 0 && isDebuggableUrl(freshTab.url || freshTab.pendingUrl)) {
        for (const ac of clientAutoAttach) {
          try {
            const entry = await attachTabForClient(tab.id, ac, freshTab);
            notifyAttachedToClient(entry, ac, freshTab);
          } catch (_) {}
        }
      }
      return { targetId: tabTargetId(tab.id) };
    }

    case "Target.closeTarget": {
      const tabId = parseTargetId(p.targetId);
      if (!tabId) {
        return { success: false };
      }
      await detachTab(tabId, true);
      try {
        await chrome.tabs.remove(tabId);
      } catch (_) {}
      for (const dc of clientDiscover) {
        emitEvent(dc, "Target.targetDestroyed", { targetId: tabTargetId(tabId) });
      }
      return { success: true };
    }

    case "Target.activateTarget": {
      const tabId = parseTargetId(p.targetId);
      if (!tabId) {
        throw new Error("Invalid targetId");
      }
      const tab = await chrome.tabs.update(tabId, { active: true });
      if (tab && tab.windowId) {
        await chrome.windows.update(tab.windowId, { focused: true }).catch(() => {});
      }
      return {};
    }

    case "Storage.getCookies": {
      const all = await chrome.cookies.getAll({});
      const cookies = all.map((c) => {
        const obj = {
          name: c.name,
          value: c.value,
          domain: c.domain,
          path: c.path,
          expires: typeof c.expirationDate === "number" ? c.expirationDate : -1,
          size: (c.name ? c.name.length : 0) + (c.value ? c.value.length : 0),
          httpOnly: Boolean(c.httpOnly),
          secure: Boolean(c.secure),
          session: Boolean(c.session),
        };
        const ss = mapSameSiteToCdp(c.sameSite);
        if (ss) obj.sameSite = ss;
        return obj;
      });
      return { cookies };
    }

    case "Storage.setCookies": {
      const list = Array.isArray(p.cookies) ? p.cookies : [];
      for (const c of list) {
        const domain = String(c.domain || "");
        const host = domain.replace(/^\./, "");
        const url = c.url || `${c.secure ? "https" : "http"}://${host}${c.path || "/"}`;
        const details = {
          url,
          name: c.name,
          value: c.value,
          path: c.path || "/",
          secure: Boolean(c.secure),
          httpOnly: Boolean(c.httpOnly),
          sameSite: mapSameSiteFromCdp(c.sameSite),
        };
        if (domain) details.domain = domain;
        if (typeof c.expires === "number" && c.expires > 0) {
          details.expirationDate = c.expires;
        }
        await chrome.cookies.set(details).catch(() => {});
      }
      return {};
    }

    case "Storage.clearCookies": {
      const all = await chrome.cookies.getAll({});
      for (const c of all) {
        const host = String(c.domain || "").replace(/^\./, "");
        const url = `${c.secure ? "https" : "http"}://${host}${c.path || "/"}`;
        await chrome.cookies.remove({ url, name: c.name }).catch(() => {});
      }
      return {};
    }

    default:
      throw new Error(`Unsupported browser-level CDP method: ${method}`);
  }
}

async function captureWithActivation(tabId, debuggee, method, params) {
  const run = async () => {
    const tab = await chrome.tabs.get(tabId).catch(() => null);
    if (!tab || tab.active) {
      return debuggerSendCommand(debuggee, method, params);
    }
    const prevTabs = await chrome.tabs.query({ windowId: tab.windowId, active: true }).catch(() => []);
    const prevTab = prevTabs && prevTabs.length > 0 ? prevTabs[0] : null;
    try {
      await chrome.tabs.update(tabId, { active: true });
      await sleep(50);
      return await debuggerSendCommand(debuggee, method, params);
    } finally {
      if (prevTab && prevTab.id && prevTab.id !== tabId) {
        await chrome.tabs.update(prevTab.id, { active: true }).catch(() => {});
      }
    }
  };
  const next = screenshotQueue.then(run, run);
  screenshotQueue = next.catch(() => {});
  return next;
}

async function handleSessionCommand(clientId, sessionId, method, params) {
  let tabId = null;
  let debuggee = null;

  if (sessionId.startsWith("brv-tab-")) {
    tabId = Number(sessionId.slice(8));
    debuggee = { tabId };
  } else if (childSessionToTab.has(sessionId)) {
    tabId = childSessionToTab.get(sessionId);
    debuggee = { tabId, sessionId };
  }

  if (!tabId || !debuggee) {
    throw new Error(`Unknown sessionId: ${sessionId}`);
  }
  const entry = attachedTabs.get(tabId);
  if (!entry) {
    throw new Error(`Tab ${tabId} is not attached`);
  }
  if (clientId) {
    entry.clients.add(clientId);
  }

  if (BROWSER_LEVEL_METHODS.has(method)) {
    const forwarded = Object.assign({}, params || {});
    if (method === "Browser.getWindowForTarget" && !forwarded.targetId) {
      forwarded.targetId = tabTargetId(tabId);
    }
    return handleBrowserCommand(clientId, method, forwarded);
  }

  if (method === "Runtime.runIfWaitingForDebugger") {
    try {
      return await debuggerSendCommand(debuggee, method, params || {});
    } catch (_) {
      return {};
    }
  }

  if (method === "Page.captureScreenshot") {
    return captureWithActivation(tabId, debuggee, method, params || {});
  }

  return debuggerSendCommand(debuggee, method, params || {});
}

async function handleRpcRequest(msg) {
  const reqId = msg.req_id;
  if (state.paused) {
    sendRaw({
      t: "rpc_res",
      req_id: reqId,
      error: { code: -32000, message: "Brevity extension is paused by user" },
    });
    return;
  }
  try {
    const result = msg.session_id
      ? await handleSessionCommand(msg.client_id, msg.session_id, msg.method, msg.params)
      : await handleBrowserCommand(msg.client_id, msg.method, msg.params);
    sendRaw({ t: "rpc_res", req_id: reqId, result: result || {} });
  } catch (err) {
    sendRaw({
      t: "rpc_res",
      req_id: reqId,
      error: {
        code: -32000,
        message: String(err && err.message ? err.message : err),
      },
    });
  }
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
    state.lastError = "";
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
      void detachAllTabs();
      clientAutoAttach.clear();
      clientDiscover.clear();
    }
    updateBadge();
    return;
  }

  if (msg.t === "rpc_req") {
    void handleRpcRequest(msg);
    return;
  }

  if (msg.t === "client_closed") {
    void handleClientClosed(msg.client_id);
  }
}

chrome.debugger.onEvent.addListener((source, method, params) => {
  const tabId = source && source.tabId;
  if (!tabId) {
    return;
  }
  const entry = attachedTabs.get(tabId);
  if (!entry) {
    return;
  }
  if (method === "Target.attachedToTarget" && params && params.sessionId) {
    childSessionToTab.set(params.sessionId, tabId);
    entry.childSessions.add(params.sessionId);
  } else if (method === "Target.detachedFromTarget" && params && params.sessionId) {
    childSessionToTab.delete(params.sessionId);
    entry.childSessions.delete(params.sessionId);
  }
  const sessionId = source.sessionId || rootSessionId(tabId);
  for (const clientId of entry.clients) {
    emitEvent(clientId, method, params || {}, sessionId);
  }
});

chrome.debugger.onDetach.addListener((source) => {
  const tabId = source && source.tabId;
  if (!tabId) {
    return;
  }
  const entry = attachedTabs.get(tabId);
  if (!entry) {
    return;
  }
  attachedTabs.delete(tabId);
  const childIds = Array.from(entry.childSessions);
  for (const cid of childIds) {
    childSessionToTab.delete(cid);
  }
  for (const clientId of entry.notifiedClients) {
    for (const cid of childIds) {
      emitEvent(clientId, "Target.detachedFromTarget", { sessionId: cid });
    }
    emitEvent(clientId, "Target.detachedFromTarget", {
      sessionId: rootSessionId(tabId),
      targetId: tabTargetId(tabId),
    });
  }
  updateBadge();
  sendStateUpdate();
});

chrome.tabs.onCreated.addListener((tab) => {
  if (!tab || !tab.id) {
    return;
  }
  const url = tab.url || tab.pendingUrl || "";
  if (!isDebuggableUrl(url)) {
    return;
  }
  for (const dc of clientDiscover) {
    emitEvent(dc, "Target.targetCreated", {
      targetInfo: buildTargetInfo(tab, attachedTabs.has(tab.id)),
    });
  }
  if (!state.paused && clientAutoAttach.size > 0 && !attachedTabs.has(tab.id)) {
    void (async () => {
      for (const ac of clientAutoAttach) {
        try {
          const entry = await attachTabForClient(tab.id, ac, tab);
          notifyAttachedToClient(entry, ac, tab);
        } catch (_) {}
      }
    })();
  }
});

chrome.tabs.onUpdated.addListener((tabId, changeInfo, tab) => {
  if (!tab) {
    return;
  }
  const entry = attachedTabs.get(tabId);
  if (entry) {
    if (typeof tab.title === "string") entry.title = tab.title;
    if (typeof tab.url === "string") entry.url = tab.url;
  }
  if ((changeInfo.url || changeInfo.title) && isDebuggableUrl(tab.url)) {
    for (const dc of clientDiscover) {
      emitEvent(dc, "Target.targetInfoChanged", {
        targetInfo: buildTargetInfo(tab, attachedTabs.has(tabId)),
      });
    }
  }
});

chrome.tabs.onRemoved.addListener((tabId) => {
  const entry = attachedTabs.get(tabId);
  if (entry) {
    attachedTabs.delete(tabId);
    for (const cid of entry.childSessions) {
      childSessionToTab.delete(cid);
    }
    for (const clientId of entry.notifiedClients) {
      emitEvent(clientId, "Target.detachedFromTarget", {
        sessionId: rootSessionId(tabId),
        targetId: tabTargetId(tabId),
      });
    }
    updateBadge();
    sendStateUpdate();
  }
  for (const dc of clientDiscover) {
    emitEvent(dc, "Target.targetDestroyed", { targetId: tabTargetId(tabId) });
  }
});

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
  if (port || connecting) {
    return;
  }
  connecting = true;
  try {
    if (!state.instanceId) {
      await initState();
    }
    if (port) {
      return;
    }
    const nextPort = chrome.runtime.connectNative(NATIVE_HOST);
    port = nextPort;
    nextPort.onMessage.addListener((msg) => handleMessage(msg));
    nextPort.onDisconnect.addListener(() => {
      const errMsg = chrome.runtime.lastError ? chrome.runtime.lastError.message : "";
      if (port === nextPort) {
        port = null;
      }
      state.daemonConnected = false;
      state.machineSlug = "";
      state.lastError = errMsg || "";
      void detachAllTabs();
      clientAutoAttach.clear();
      clientDiscover.clear();
      updateBadge();
      scheduleReconnect();
    });
    sendHello();
  } catch (err) {
    port = null;
    state.daemonConnected = false;
    state.lastError = String(err && err.message ? err.message : err);
    updateBadge();
    scheduleReconnect();
  } finally {
    connecting = false;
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
        lastError: state.lastError,
        attachedTabs: attachedTabsSummary(),
      });
      return;
    }
    if (req.type === "set_paused") {
      state.paused = Boolean(req.paused);
      await chrome.storage.local.set({ paused: state.paused });
      if (state.paused) {
        await detachAllTabs();
      }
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
    if (req.type === "detach_tab") {
      if (typeof req.tabId === "number") {
        await detachTab(req.tabId, true);
      }
      sendResponse({ ok: true });
      return;
    }
    if (req.type === "detach_all") {
      await detachAllTabs();
      sendResponse({ ok: true });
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
