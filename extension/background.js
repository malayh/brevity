importScripts("humanize.js");

const NATIVE_HOST = "dev.brevity.browser";
const CHUNK_THRESHOLD = 768 * 1024;
const CHUNK_B64_SIZE = 512 * 1024;
const WATCHDOG_ALARM = "brevity-reconnect";
const AUTO_ATTACH_CAP = 25;
const ATTACH_TIMEOUT_MS = 1500;
const BREVITY_GROUP_TITLE = "Brevity";
const ACTION_CLIENT_ID = "__brevity_action__";
const ACTION_DETACH_IDLE_MS = 4000;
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
const tabInputQueues = new Map();
const tabPointers = new Map();
const cursorInjectedTabs = new Set();
const actionIdleTimers = new Map();
let brevityWindowId = null;

const state = {
  instanceId: "",
  label: "",
  assignedLabel: "",
  browserName: "Chromium",
  chromiumProduct: "Chrome/136.0.0.0",
  userAgent: "",
  isDefault: false,
  paused: false,
  humanize: true,
  dedicatedWindow: true,
  showCursor: true,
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

  const saved = await chrome.storage.local.get([
    "instanceId",
    "label",
    "isDefault",
    "paused",
    "humanize",
    "dedicatedWindow",
    "showCursor",
  ]);
  state.instanceId = typeof saved.instanceId === "string" && saved.instanceId.length >= 8 ? saved.instanceId : randomHex(4);
  state.label = typeof saved.label === "string" && saved.label.trim() ? saved.label.trim() : info.defaultLabel;
  state.assignedLabel = state.label;
  state.isDefault = Boolean(saved.isDefault);
  state.paused = Boolean(saved.paused);
  state.humanize = saved.humanize === undefined ? true : Boolean(saved.humanize);
  state.dedicatedWindow = saved.dedicatedWindow === undefined ? true : Boolean(saved.dedicatedWindow);
  state.showCursor = saved.showCursor === undefined ? true : Boolean(saved.showCursor);

  await chrome.storage.local.set({
    instanceId: state.instanceId,
    label: state.label,
    isDefault: state.isDefault,
    paused: state.paused,
    humanize: state.humanize,
    dedicatedWindow: state.dedicatedWindow,
    showCursor: state.showCursor,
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
    humanize: state.humanize,
    dedicated_window: state.dedicatedWindow,
    show_cursor: state.showCursor,
    extension_version: chrome.runtime.getManifest().version,
  });
}

function sendStateUpdate() {
  sendRaw({
    t: "state_update",
    label: state.label,
    is_default: state.isDefault,
    paused: state.paused,
    humanize: state.humanize,
    dedicated_window: state.dedicatedWindow,
    show_cursor: state.showCursor,
    attached_tabs: attachedTabs.size,
  });
}

function enqueueTabInput(tabId, fn) {
  const prev = tabInputQueues.get(tabId) || Promise.resolve();
  const next = prev.then(fn, fn);
  const tail = next.catch(() => {});
  tabInputQueues.set(tabId, tail);
  tail.finally(() => {
    if (tabInputQueues.get(tabId) === tail) {
      tabInputQueues.delete(tabId);
    }
  });
  return next;
}

function getTabPointer(tabId) {
  let ptr = tabPointers.get(tabId);
  if (!ptr) {
    ptr = {
      x: Math.round(BrevityHumanize.randRange(220, 520)),
      y: Math.round(BrevityHumanize.randRange(140, 360)),
      lastPressAtMs: 0,
      lastKeyAtMs: 0,
    };
    tabPointers.set(tabId, ptr);
  }
  return ptr;
}

async function ensureVisualCursor(tabId) {
  if (!state.humanize || !state.showCursor) {
    return false;
  }
  if (cursorInjectedTabs.has(tabId)) {
    return true;
  }
  try {
    await chrome.scripting.executeScript({
      target: { tabId },
      files: ["cursor.js"],
    });
    cursorInjectedTabs.add(tabId);
    return true;
  } catch (_) {
    return false;
  }
}

function updateVisualCursor(tabId, action, x, y) {
  if (!state.humanize || !state.showCursor || !cursorInjectedTabs.has(tabId)) {
    return;
  }
  void chrome.scripting
    .executeScript({
      target: { tabId },
      func: (a, px, py) => {
        const c = globalThis.__brevityCursor;
        if (c) {
          if (a === "click") {
            c.click(px, py);
          } else {
            c.move(px, py);
          }
        }
      },
      args: [action, x, y],
    })
    .catch(() => {
      cursorInjectedTabs.delete(tabId);
    });
}

async function destroyVisualCursor(tabId) {
  cursorInjectedTabs.delete(tabId);
  try {
    await chrome.scripting.executeScript({
      target: { tabId },
      func: () => {
        if (globalThis.__brevityCursor) {
          globalThis.__brevityCursor.destroy();
        }
      },
    });
  } catch (_) {}
}

async function destroyAllVisualCursors() {
  const ids = new Set([...cursorInjectedTabs, ...attachedTabs.keys(), ...tabPointers.keys()]);
  cursorInjectedTabs.clear();
  for (const tabId of ids) {
    await destroyVisualCursor(tabId);
  }
}

async function humanMoveMouse(tabId, debuggee, toX, toY) {
  const ptr = getTabPointer(tabId);
  const path = BrevityHumanize.planMousePath(ptr, { x: toX, y: toY });
  await ensureVisualCursor(tabId);
  for (const step of path) {
    await debuggerSendCommand(debuggee, "Input.dispatchMouseEvent", {
      type: "mouseMoved",
      x: step.x,
      y: step.y,
      buttons: 0,
    });
    ptr.x = step.x;
    ptr.y = step.y;
    updateVisualCursor(tabId, "move", step.x, step.y);
    if (step.delayMs > 0) {
      await sleep(step.delayMs);
    }
  }
}

async function humanScrollWheel(tabId, debuggee, x, y, dx, dy) {
  const ptr = getTabPointer(tabId);
  let sx = Number(x) || 0;
  let sy = Number(y) || 0;
  if (sx === 0 && sy === 0) {
    sx = ptr.x;
    sy = ptr.y;
  }
  if (Math.hypot(sx - ptr.x, sy - ptr.y) > 120) {
    await humanMoveMouse(tabId, debuggee, sx, sy);
  } else {
    ptr.x = sx;
    ptr.y = sy;
    if (await ensureVisualCursor(tabId)) {
      updateVisualCursor(tabId, "move", sx, sy);
    }
  }
  const ticks = BrevityHumanize.planScrollTicks(dx, dy);
  for (const tick of ticks) {
    await debuggerSendCommand(debuggee, "Input.dispatchMouseEvent", {
      type: "mouseWheel",
      x: sx,
      y: sy,
      deltaX: tick.dx,
      deltaY: tick.dy,
    });
    if (tick.delayMs > 0) {
      await sleep(tick.delayMs);
    }
  }
}

async function dispatchPhysicalKey(debuggee, spec, holdMs) {
  const base = {
    key: spec.key,
    code: spec.code,
    modifiers: spec.modifiers,
    windowsVirtualKeyCode: spec.vk,
    nativeVirtualKeyCode: spec.vk,
  };
  const downParams = Object.assign({ type: "keyDown" }, base);
  if (!spec.printable && spec.text) {
    downParams.text = spec.text;
  }
  await debuggerSendCommand(debuggee, "Input.dispatchKeyEvent", downParams);
  if (spec.printable && spec.text) {
    await debuggerSendCommand(
      debuggee,
      "Input.dispatchKeyEvent",
      Object.assign({ type: "char", text: spec.text }, base),
    );
  }
  if (holdMs > 0) {
    await sleep(holdMs);
  }
  await debuggerSendCommand(debuggee, "Input.dispatchKeyEvent", Object.assign({ type: "keyUp" }, base));
}

async function humanTypeText(tabId, debuggee, text, maxDurationMs) {
  const steps = BrevityHumanize.planTypingSequence(text, { maxDurationMs });
  if (steps.length === 0) {
    return;
  }
  await withTransientFocus(tabId, debuggee, async () => {
    for (const step of steps) {
      if (step.kind === "key") {
        await dispatchPhysicalKey(debuggee, step, step.holdMs);
      } else {
        await debuggerSendCommand(debuggee, "Input.insertText", { text: step.text });
      }
      if (step.afterMs > 0) {
        await sleep(step.afterMs);
      }
    }
  });
}

async function openAgentTab(url, opts) {
  const targetUrl = typeof url === "string" && url.trim() ? url : "about:blank";
  if (state.dedicatedWindow) {
    if (brevityWindowId !== null) {
      const existing = await chrome.windows.get(brevityWindowId).catch(() => null);
      if (!existing) {
        brevityWindowId = null;
      }
    }
    let tab = null;
    if (brevityWindowId !== null) {
      tab = await chrome.tabs.create({ windowId: brevityWindowId, url: targetUrl, active: true });
    } else {
      const prevWin = await chrome.windows.getLastFocused().catch(() => null);
      const createdWin = await chrome.windows.create({
        url: targetUrl,
        focused: false,
        state: "normal",
        width: 1280,
        height: 860,
      });
      if (createdWin && typeof createdWin.id === "number") {
        brevityWindowId = createdWin.id;
        if (prevWin && prevWin.focused && prevWin.id && prevWin.id !== createdWin.id) {
          await chrome.windows.update(prevWin.id, { focused: true }).catch(() => {});
        }
        if (createdWin.tabs && createdWin.tabs.length > 0) {
          tab = createdWin.tabs[0];
        } else {
          const wTabs = await chrome.tabs.query({ windowId: createdWin.id });
          tab = wTabs[0] || null;
        }
      }
    }
    if (tab) {
      await groupInBrevityTabGroup(tab);
      return chrome.tabs.get(tab.id).catch(() => tab);
    }
  }
  const active = Boolean(opts && opts.active);
  const tab = await chrome.tabs.create({ url: targetUrl, active });
  await groupInBrevityTabGroup(tab);
  return chrome.tabs.get(tab.id).catch(() => tab);
}

async function withTransientFocus(tabId, debuggee, fn) {
  const tab = await chrome.tabs.get(tabId).catch(() => null);
  const win = tab && tab.windowId ? await chrome.windows.get(tab.windowId).catch(() => null) : null;
  const shouldEmulate = Boolean(tab && (!win || win.state !== "minimized"));
  if (shouldEmulate) {
    await debuggerSendCommand(debuggee, "Emulation.setFocusEmulationEnabled", { enabled: true }).catch(() => {});
  }
  try {
    return await fn();
  } finally {
    if (shouldEmulate) {
      await debuggerSendCommand(debuggee, "Emulation.setFocusEmulationEnabled", { enabled: false }).catch(() => {});
    }
  }
}

async function ensureIsolatedWorld(tabId, debuggee, frameIdHint, originHint) {
  const entry = attachedTabs.get(tabId);
  if (!entry) {
    return null;
  }
  let frameId = frameIdHint || "";
  let origin = originHint || "";
  if (!frameId) {
    const tree = await debuggerSendCommand(debuggee, "Page.getFrameTree", {});
    const frame = tree && tree.frameTree && tree.frameTree.frame;
    if (!frame || !frame.id) {
      return null;
    }
    frameId = frame.id;
    origin = frame.securityOrigin || frame.url || "";
  }
  const iso = await debuggerSendCommand(debuggee, "Page.createIsolatedWorld", {
    frameId,
    worldName: "",
    grantUniversalAccess: false,
  });
  if (!iso || typeof iso.executionContextId !== "number") {
    return null;
  }
  const prevId = entry.isolatedWorlds.get(frameId);
  entry.isolatedWorlds.set(frameId, iso.executionContextId);
  return {
    id: iso.executionContextId,
    prevId: typeof prevId === "number" ? prevId : null,
    frameId,
    origin: origin || "://",
  };
}

function buildContextCreatedParams(ctx) {
  return {
    context: {
      id: ctx.id,
      origin: ctx.origin,
      name: "",
      auxData: {
        isDefault: true,
        type: "default",
        frameId: ctx.frameId,
      },
    },
  };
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
    const opts =
      groupId !== undefined
        ? { tabIds: [tab.id], groupId }
        : { tabIds: [tab.id], createProperties: { windowId: tab.windowId } };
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
          virtualRuntimeClients: new Set(),
          isolatedWorlds: new Map(),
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
  clearActionIdleTimer(tabId);
  if (!entry) {
    return;
  }
  attachedTabs.delete(tabId);
  tabInputQueues.delete(tabId);
  tabPointers.delete(tabId);
  void destroyVisualCursor(tabId);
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
    entry.virtualRuntimeClients.delete(clientId);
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
        entry.virtualRuntimeClients.delete(clientId);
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
      const freshTab = await openAgentTab(url, { active: p.background === false });

      if (clientAutoAttach.size > 0 && isDebuggableUrl(freshTab.url || freshTab.pendingUrl)) {
        for (const ac of clientAutoAttach) {
          try {
            const entry = await attachTabForClient(freshTab.id, ac, freshTab);
            notifyAttachedToClient(entry, ac, freshTab);
          } catch (_) {}
        }
      }
      return { targetId: tabTargetId(freshTab.id) };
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
      if (tab && tab.windowId && (!state.dedicatedWindow || tab.windowId !== brevityWindowId)) {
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

  if (state.humanize) {
    if (method === "Runtime.enable") {
      if (clientId) {
        entry.virtualRuntimeClients.add(clientId);
      }
      try {
        const ctx = await ensureIsolatedWorld(tabId, debuggee);
        if (ctx && clientId) {
          emitEvent(clientId, "Runtime.executionContextCreated", buildContextCreatedParams(ctx), sessionId);
        }
      } catch (_) {}
      return {};
    }
    if (method === "Runtime.disable") {
      if (clientId) {
        entry.virtualRuntimeClients.delete(clientId);
      }
      return {};
    }
    if (
      method === "Console.enable" ||
      method === "Console.disable" ||
      method === "Debugger.enable" ||
      method === "Debugger.disable"
    ) {
      return {};
    }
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

  if (method === "Input.dispatchMouseEvent") {
    return enqueueTabInput(tabId, async () => {
      const p = params || {};
      if (!state.humanize) {
        return debuggerSendCommand(debuggee, method, p);
      }
      const ptr = getTabPointer(tabId);
      const x = Number(p.x) || 0;
      const y = Number(p.y) || 0;
      if (p.type === "mousePressed") {
        if (Math.hypot(x - ptr.x, y - ptr.y) > 8) {
          await humanMoveMouse(tabId, debuggee, x, y);
          await sleep(Math.round(BrevityHumanize.randRange(45, 110)));
        } else {
          await ensureVisualCursor(tabId);
        }
        const res = await debuggerSendCommand(debuggee, method, p);
        ptr.x = x;
        ptr.y = y;
        ptr.lastPressAtMs = Date.now();
        updateVisualCursor(tabId, "click", x, y);
        return res;
      }
      if (p.type === "mouseReleased") {
        const elapsed = Date.now() - ptr.lastPressAtMs;
        if (ptr.lastPressAtMs > 0 && elapsed < 55) {
          const targetHold = Math.round(BrevityHumanize.randRange(55, 130));
          await sleep(Math.max(0, targetHold - elapsed));
        }
        const res = await debuggerSendCommand(debuggee, method, p);
        ptr.x = x;
        ptr.y = y;
        return res;
      }
      if (p.type === "mouseMoved") {
        const res = await debuggerSendCommand(debuggee, method, p);
        ptr.x = x;
        ptr.y = y;
        if (await ensureVisualCursor(tabId)) {
          updateVisualCursor(tabId, "move", x, y);
        }
        return res;
      }
      if (p.type === "mouseWheel") {
        const dx = Number(p.deltaX) || 0;
        const dy = Number(p.deltaY) || 0;
        if (Math.abs(dy) > 140 || Math.abs(dx) > 140) {
          await humanScrollWheel(tabId, debuggee, x, y, dx, dy);
          return {};
        }
        const res = await debuggerSendCommand(debuggee, method, p);
        if (x !== 0 || y !== 0) {
          ptr.x = x;
          ptr.y = y;
        }
        return res;
      }
      return debuggerSendCommand(debuggee, method, p);
    });
  }

  if (method === "Input.insertText") {
    return enqueueTabInput(tabId, async () => {
      const p = params || {};
      if (state.humanize && typeof p.text === "string" && p.text.length > 0) {
        await humanTypeText(tabId, debuggee, p.text, 3200);
        return {};
      }
      return withTransientFocus(tabId, debuggee, () => debuggerSendCommand(debuggee, method, p));
    });
  }

  if (method === "Input.dispatchKeyEvent") {
    return enqueueTabInput(tabId, async () => {
      const p = params || {};
      if (state.humanize && (p.type === "keyDown" || p.type === "rawKeyDown")) {
        const ptr = getTabPointer(tabId);
        const elapsed = Date.now() - ptr.lastKeyAtMs;
        if (ptr.lastKeyAtMs > 0 && elapsed < 30) {
          await sleep(Math.round(BrevityHumanize.randRange(25, 65)));
        }
        ptr.lastKeyAtMs = Date.now();
      }
      return withTransientFocus(tabId, debuggee, () => debuggerSendCommand(debuggee, method, p));
    });
  }

  if (method.startsWith("Input.")) {
    return enqueueTabInput(tabId, () => debuggerSendCommand(debuggee, method, params || {}));
  }

  return debuggerSendCommand(debuggee, method, params || {});
}

function clearActionIdleTimer(tabId) {
  const t = actionIdleTimers.get(tabId);
  if (t) {
    clearTimeout(t);
    actionIdleTimers.delete(tabId);
  }
}

async function acquireActionDebugger(tabId) {
  clearActionIdleTimer(tabId);
  await attachTabForClient(tabId, ACTION_CLIENT_ID);
  return { tabId };
}

function scheduleActionDetach(tabId) {
  clearActionIdleTimer(tabId);
  const timer = setTimeout(() => {
    actionIdleTimers.delete(tabId);
    const entry = attachedTabs.get(tabId);
    if (!entry) {
      return;
    }
    entry.clients.delete(ACTION_CLIENT_ID);
    entry.notifiedClients.delete(ACTION_CLIENT_ID);
    entry.virtualRuntimeClients.delete(ACTION_CLIENT_ID);
    if (entry.clients.size === 0) {
      void detachTab(tabId, false);
    }
  }, ACTION_DETACH_IDLE_MS);
  actionIdleTimers.set(tabId, timer);
}

async function resolveActionTabId(params, sessionId) {
  const p = params || {};
  if (p.tab_id !== undefined && p.tab_id !== null && String(p.tab_id).trim() !== "") {
    const parsed = parseTargetId(p.tab_id);
    if (!parsed) {
      throw new Error(`Invalid tab_id: ${p.tab_id}`);
    }
    return parsed;
  }
  if (typeof sessionId === "string" && sessionId.startsWith("brv-tab-")) {
    const n = Number(sessionId.slice(8));
    if (Number.isInteger(n) && n > 0) {
      return n;
    }
  }
  if (brevityWindowId !== null) {
    const bwTabs = await chrome.tabs.query({ windowId: brevityWindowId, active: true }).catch(() => []);
    const picked = bwTabs.find((t) => t.id && isDebuggableUrl(t.url || t.pendingUrl));
    if (picked) {
      return picked.id;
    }
  }
  const activeTabs = await chrome.tabs.query({ active: true, lastFocusedWindow: true }).catch(() => []);
  const active = activeTabs.find((t) => t.id && isDebuggableUrl(t.url || t.pendingUrl));
  if (active) {
    return active.id;
  }
  const all = await chrome.tabs.query({}).catch(() => []);
  const anyTab = all.find((t) => t.id && isDebuggableUrl(t.url || t.pendingUrl));
  if (anyTab) {
    return anyTab.id;
  }
  throw new Error("No debuggable browser tab is open");
}

function createTabLoadWaiter(tabId) {
  let settled = false;
  let resolveFn = null;
  let timer = null;
  const finish = () => {
    if (settled) return;
    settled = true;
    if (timer) clearTimeout(timer);
    chrome.tabs.onUpdated.removeListener(onUpd);
    if (resolveFn) resolveFn();
  };
  const onUpd = (tid, info) => {
    if (tid === tabId && info.status === "complete") {
      finish();
    }
  };
  const promise = new Promise((resolve) => {
    resolveFn = resolve;
    timer = setTimeout(finish, 15000);
  });
  chrome.tabs.onUpdated.addListener(onUpd);
  return { promise, finish };
}

async function settleAfterLoad(waitMs) {
  const settle =
    typeof waitMs === "number" && Number.isFinite(waitMs)
      ? BrevityHumanize.clamp(Math.round(waitMs), 0, 15000)
      : Math.round(BrevityHumanize.randRange(600, 1400));
  if (settle > 0) {
    await sleep(settle);
  }
}

async function waitTabLoaded(tabId, targetUrl, waitMs) {
  const waiter = createTabLoadWaiter(tabId);
  const current = await chrome.tabs.get(tabId).catch(() => null);
  const alreadyLoaded =
    current &&
    current.status === "complete" &&
    (targetUrl === "about:blank" || (current.url && current.url !== "about:blank"));
  if (alreadyLoaded) {
    waiter.finish();
  } else {
    await waiter.promise;
  }
  await settleAfterLoad(waitMs);
}

async function runReadPageScript(tabId, fnName, arg) {
  await chrome.scripting.executeScript({
    target: { tabId },
    files: ["read_page.js"],
  });
  const res = await chrome.scripting.executeScript({
    target: { tabId },
    func: (name, payload) => {
      const api = globalThis.__brevityReadPage;
      if (!api || typeof api[name] !== "function") {
        throw new Error(`read_page helper '${name}' unavailable`);
      }
      return api[name](payload);
    },
    args: [fnName, arg || {}],
  });
  return res && res[0] ? res[0].result : null;
}

function modifierNamesToBits(list) {
  if (!Array.isArray(list)) {
    return 0;
  }
  let bits = 0;
  for (const raw of list) {
    const k = String(raw || "").trim().toLowerCase();
    if (k === "alt") bits |= 1;
    else if (k === "ctrl" || k === "control") bits |= 2;
    else if (k === "meta" || k === "cmd" || k === "command") bits |= 4;
    else if (k === "shift") bits |= 8;
  }
  return bits;
}

async function clickResolvedTarget(tabId, debuggee, params) {
  const p = params || {};
  let cx = Number(p.x);
  let cy = Number(p.y);
  if (p.ref || p.selector) {
    let target = await runReadPageScript(tabId, "resolveTarget", {
      ref: p.ref,
      selector: p.selector,
    });
    if (!target || !target.found) {
      throw new Error(`Target not found: ${p.ref || p.selector}`);
    }
    let attempts = 0;
    while (!target.in_band && attempts < 6) {
      attempts += 1;
      const vh = (target.viewport && target.viewport.height) || 800;
      const vw = (target.viewport && target.viewport.width) || 1280;
      const elemCenterY = target.rect.y + target.rect.h / 2;
      const deltaY = Math.round(BrevityHumanize.clamp(elemCenterY - vh * 0.5, -720, 720));
      if (Math.abs(deltaY) < 20) {
        break;
      }
      const prevY = target.scroll ? target.scroll.y : 0;
      const scrollX = Math.round(BrevityHumanize.randRange(vw * 0.35, vw * 0.65));
      const scrollY = Math.round(BrevityHumanize.randRange(vh * 0.35, vh * 0.65));
      await humanScrollWheel(tabId, debuggee, scrollX, scrollY, 0, deltaY);
      await sleep(Math.round(BrevityHumanize.randRange(180, 320)));
      target = await runReadPageScript(tabId, "resolveTarget", {
        ref: p.ref,
        selector: p.selector,
      });
      if (!target || !target.found) {
        throw new Error(`Target lost after scroll: ${p.ref || p.selector}`);
      }
      if (target.scroll && target.scroll.y === prevY) {
        break;
      }
    }
    const pt = BrevityHumanize.pickClickPoint(target.rect);
    cx = pt.x;
    cy = pt.y;
  }
  if (!Number.isFinite(cx) || !Number.isFinite(cy)) {
    throw new Error("Provide ref, selector, or numeric x and y");
  }
  const button = p.button === "right" ? "right" : p.button === "middle" ? "middle" : "left";
  const clicks = Number(p.clicks) === 2 ? 2 : 1;
  await humanMoveMouse(tabId, debuggee, cx, cy);
  await sleep(Math.round(BrevityHumanize.randRange(50, 120)));
  const ptr = getTabPointer(tabId);
  for (let c = 1; c <= clicks; c++) {
    await debuggerSendCommand(debuggee, "Input.dispatchMouseEvent", {
      type: "mousePressed",
      x: cx,
      y: cy,
      button,
      clickCount: c,
    });
    ptr.x = cx;
    ptr.y = cy;
    ptr.lastPressAtMs = Date.now();
    updateVisualCursor(tabId, "click", cx, cy);
    await sleep(Math.round(BrevityHumanize.randRange(55, 130)));
    await debuggerSendCommand(debuggee, "Input.dispatchMouseEvent", {
      type: "mouseReleased",
      x: cx,
      y: cy,
      button,
      clickCount: c,
    });
    if (c < clicks) {
      await sleep(Math.round(BrevityHumanize.randRange(60, 110)));
    }
  }
  const fresh = await chrome.tabs.get(tabId).catch(() => null);
  return {
    clicked: true,
    x: cx,
    y: cy,
    url: (fresh && fresh.url) || "",
  };
}

async function handleBrevityAction(_clientId, method, params, sessionId) {
  const p = params || {};
  const action = method.slice("Brevity.".length);

  switch (action) {
    case "listTabs": {
      const all = await chrome.tabs.query({});
      const tabs = [];
      for (const t of all) {
        if (!t.id || !isDebuggableUrl(t.url || t.pendingUrl)) {
          continue;
        }
        tabs.push({
          tab_id: t.id,
          window_id: t.windowId,
          in_brevity_window: brevityWindowId !== null && t.windowId === brevityWindowId,
          active: Boolean(t.active),
          title: t.title || "",
          url: t.url || t.pendingUrl || "about:blank",
        });
      }
      return { tabs };
    }

    case "openTab": {
      const url = typeof p.url === "string" && p.url.trim() ? p.url.trim() : "about:blank";
      const tab = await openAgentTab(url, { active: true });
      await waitTabLoaded(tab.id, url, p.wait_ms);
      const fresh = await chrome.tabs.get(tab.id).catch(() => tab);
      return {
        tab_id: fresh.id,
        url: fresh.url || fresh.pendingUrl || url,
        title: fresh.title || "",
      };
    }

    case "closeTab": {
      const tabId = await resolveActionTabId(p, sessionId);
      await detachTab(tabId, true);
      await chrome.tabs.remove(tabId).catch(() => {});
      return { closed: true, tab_id: tabId };
    }

    case "navigate": {
      const url = typeof p.url === "string" && p.url.trim() ? p.url.trim() : "";
      if (!url) {
        throw new Error("url is required");
      }
      const tabId = await resolveActionTabId(p, sessionId);
      const waiter = createTabLoadWaiter(tabId);
      try {
        await chrome.tabs.update(tabId, { url });
      } catch (err) {
        waiter.finish();
        throw err;
      }
      await waiter.promise;
      await settleAfterLoad(p.wait_ms);
      const fresh = await chrome.tabs.get(tabId).catch(() => ({ id: tabId, url, title: "" }));
      return {
        tab_id: fresh.id,
        url: fresh.url || fresh.pendingUrl || url,
        title: fresh.title || "",
      };
    }

    case "readPage": {
      const tabId = await resolveActionTabId(p, sessionId);
      const data = await runReadPageScript(tabId, "extract", p);
      return Object.assign({ tab_id: tabId }, data || {});
    }

    case "scrollRead": {
      const tabId = await resolveActionTabId(p, sessionId);
      const steps = BrevityHumanize.clamp(Math.round(Number(p.steps) || 3), 1, 15);
      const dir = p.direction === "up" ? -1 : 1;
      const dwellMin = BrevityHumanize.clamp(Math.round(Number(p.dwell_min_ms) || 1200), 200, 6000);
      const dwellMax = BrevityHumanize.clamp(
        Math.round(Number(p.dwell_max_ms) || Math.max(dwellMin, 3200)),
        dwellMin,
        6000,
      );
      const maxChars = BrevityHumanize.clamp(Math.round(Number(p.max_chars) || 16000), 200, 200000);

      return enqueueTabInput(tabId, async () => {
        const seen = new Set();
        const collected = [];
        const mergeSnap = (snap) => {
          if (!snap || !Array.isArray(snap.items)) {
            return;
          }
          for (const item of snap.items) {
            if (!item || !item.key || seen.has(item.key)) {
              continue;
            }
            seen.add(item.key);
            collected.push({ text: item.text, links: item.links });
          }
        };

        let lastSnap = await runReadPageScript(tabId, "collectItems", {
          selector: p.selector,
          item_selector: p.item_selector,
        });
        mergeSnap(lastSnap);

        const vw = (lastSnap && lastSnap.viewport && lastSnap.viewport.width) || 1280;
        const vh = (lastSnap && lastSnap.viewport && lastSnap.viewport.height) || 860;
        const debuggee = await acquireActionDebugger(tabId);
        let stepsCompleted = 0;

        try {
          const readX = Math.round(BrevityHumanize.randRange(vw * 0.38, vw * 0.68));
          const readY = Math.round(BrevityHumanize.randRange(vh * 0.32, vh * 0.62));
          await humanMoveMouse(tabId, debuggee, readX, readY);

          for (let i = 0; i < steps; i++) {
            const prevY = lastSnap && lastSnap.scroll ? lastSnap.scroll.y : 0;
            const dist =
              typeof p.distance_px === "number" && p.distance_px > 0
                ? Math.round(p.distance_px)
                : Math.round(BrevityHumanize.randRange(420, 760));
            const ptr = getTabPointer(tabId);
            await humanScrollWheel(tabId, debuggee, ptr.x, ptr.y, 0, dir * dist);
            stepsCompleted += 1;

            if (Math.random() < 0.65) {
              const driftX = BrevityHumanize.clamp(
                ptr.x + Math.round(BrevityHumanize.randRange(-70, 70)),
                Math.round(vw * 0.2),
                Math.round(vw * 0.8),
              );
              const driftY = BrevityHumanize.clamp(
                ptr.y + Math.round(BrevityHumanize.randRange(-45, 45)),
                Math.round(vh * 0.2),
                Math.round(vh * 0.8),
              );
              await humanMoveMouse(tabId, debuggee, driftX, driftY);
            }

            await sleep(Math.round(BrevityHumanize.randRange(dwellMin, dwellMax)));
            lastSnap = await runReadPageScript(tabId, "collectItems", {
              selector: p.selector,
              item_selector: p.item_selector,
            });
            mergeSnap(lastSnap);

            const curScroll = lastSnap && lastSnap.scroll;
            if (curScroll) {
              if (dir > 0 && (curScroll.y >= curScroll.max_y - 4 || curScroll.y === prevY)) {
                break;
              }
              if (dir < 0 && (curScroll.y <= 0 || curScroll.y === prevY)) {
                break;
              }
            }
          }
        } finally {
          scheduleActionDetach(tabId);
        }

        const pageSnap = await runReadPageScript(tabId, "extract", {
          mode: "interactive",
          selector: p.selector,
        });
        const joined = collected.map((c) => c.text).join("\n\n---\n\n");
        const truncated = joined.length > maxChars;
        return {
          tab_id: tabId,
          url: (pageSnap && pageSnap.url) || (lastSnap && lastSnap.url) || "",
          title: (pageSnap && pageSnap.title) || (lastSnap && lastSnap.title) || "",
          steps_completed: stepsCompleted,
          scroll: (pageSnap && pageSnap.scroll) || (lastSnap && lastSnap.scroll) || {},
          items: collected,
          text: truncated ? joined.slice(0, maxChars) : joined,
          truncated,
          elements: (pageSnap && pageSnap.elements) || [],
        };
      });
    }

    case "click": {
      const tabId = await resolveActionTabId(p, sessionId);
      return enqueueTabInput(tabId, async () => {
        const debuggee = await acquireActionDebugger(tabId);
        try {
          return await clickResolvedTarget(tabId, debuggee, p);
        } finally {
          scheduleActionDetach(tabId);
        }
      });
    }

    case "type": {
      const tabId = await resolveActionTabId(p, sessionId);
      const text = String(p.text || "");
      return enqueueTabInput(tabId, async () => {
        const debuggee = await acquireActionDebugger(tabId);
        try {
          if (p.ref || p.selector) {
            await clickResolvedTarget(tabId, debuggee, { ref: p.ref, selector: p.selector });
            await sleep(Math.round(BrevityHumanize.randRange(120, 260)));
          }
          if (p.clear) {
            const isMac = state.userAgent.includes("Mac OS X") || state.userAgent.includes("Macintosh");
            const mod = isMac ? 4 : 2;
            await withTransientFocus(tabId, debuggee, async () => {
              await debuggerSendCommand(debuggee, "Input.dispatchKeyEvent", {
                type: "rawKeyDown",
                key: "a",
                code: "KeyA",
                modifiers: mod,
                windowsVirtualKeyCode: 65,
                nativeVirtualKeyCode: 65,
                commands: ["SelectAll"],
              });
              await sleep(Math.round(BrevityHumanize.randRange(25, 55)));
              await debuggerSendCommand(debuggee, "Input.dispatchKeyEvent", {
                type: "keyUp",
                key: "a",
                code: "KeyA",
                modifiers: mod,
                windowsVirtualKeyCode: 65,
                nativeVirtualKeyCode: 65,
              });
              await sleep(Math.round(BrevityHumanize.randRange(40, 90)));
              const bs = BrevityHumanize.resolveKeySpec("Backspace", 0);
              await dispatchPhysicalKey(debuggee, bs, Math.round(BrevityHumanize.randRange(25, 55)));
            });
            await sleep(Math.round(BrevityHumanize.randRange(60, 140)));
          }
          await humanTypeText(tabId, debuggee, text, 0);
          if (p.press_enter) {
            await sleep(Math.round(BrevityHumanize.randRange(90, 220)));
            const enterSpec = BrevityHumanize.resolveKeySpec("Enter", 0);
            await withTransientFocus(tabId, debuggee, () =>
              dispatchPhysicalKey(debuggee, enterSpec, Math.round(BrevityHumanize.randRange(35, 85))),
            );
          }
          return { typed: true, length: text.length };
        } finally {
          scheduleActionDetach(tabId);
        }
      });
    }

    case "scroll": {
      const tabId = await resolveActionTabId(p, sessionId);
      const dx = Number(p.dx) || 0;
      const dy = p.dy === undefined ? 500 : Number(p.dy) || 0;
      return enqueueTabInput(tabId, async () => {
        const debuggee = await acquireActionDebugger(tabId);
        try {
          await humanScrollWheel(tabId, debuggee, p.x || 0, p.y || 0, dx, dy);
        } finally {
          scheduleActionDetach(tabId);
        }
        const snap = await runReadPageScript(tabId, "extract", { mode: "text", max_chars: 200 });
        return { tab_id: tabId, scroll: (snap && snap.scroll) || {} };
      });
    }

    case "key": {
      const tabId = await resolveActionTabId(p, sessionId);
      const key = String(p.key || "");
      if (!key) {
        throw new Error("key is required");
      }
      const modBits = modifierNamesToBits(p.modifiers);
      const spec = BrevityHumanize.resolveKeySpec(key, modBits);
      if (!spec) {
        throw new Error(`Unsupported key: ${key}`);
      }
      return enqueueTabInput(tabId, async () => {
        const debuggee = await acquireActionDebugger(tabId);
        try {
          await withTransientFocus(tabId, debuggee, () =>
            dispatchPhysicalKey(debuggee, spec, Math.round(BrevityHumanize.randRange(35, 85))),
          );
          return { pressed: true, key };
        } finally {
          scheduleActionDetach(tabId);
        }
      });
    }

    case "screenshot": {
      const tabId = await resolveActionTabId(p, sessionId);
      const format = p.format === "jpeg" ? "jpeg" : "png";
      const quality = BrevityHumanize.clamp(Math.round(Number(p.quality) || 85), 1, 100);
      const fullPage = Boolean(p.full_page);
      const tab = await chrome.tabs.get(tabId);

      if (!fullPage && tab && tab.active && typeof tab.windowId === "number") {
        try {
          const capOpts = format === "jpeg" ? { format, quality } : { format };
          const dataUrl = await chrome.tabs.captureVisibleTab(tab.windowId, capOpts);
          const comma = dataUrl.indexOf(",");
          const b64 = comma >= 0 ? dataUrl.slice(comma + 1) : dataUrl;
          return {
            tab_id: tabId,
            format,
            data_base64: b64,
            width: tab.width || 0,
            height: tab.height || 0,
          };
        } catch (_) {}
      }

      const debuggee = await acquireActionDebugger(tabId);
      try {
        const cdpParams = { format, captureBeyondViewport: fullPage };
        if (format === "jpeg") {
          cdpParams.quality = quality;
        }
        const res = await captureWithActivation(tabId, debuggee, "Page.captureScreenshot", cdpParams);
        return {
          tab_id: tabId,
          format,
          data_base64: (res && res.data) || "",
          width: (tab && tab.width) || 0,
          height: (tab && tab.height) || 0,
        };
      } finally {
        scheduleActionDetach(tabId);
      }
    }

    case "getSettings":
      return {
        humanize: state.humanize,
        dedicated_window: state.dedicatedWindow,
        show_cursor: state.showCursor,
        paused: state.paused,
        label: state.assignedLabel || state.label,
      };

    case "setSettings": {
      if (typeof p.humanize === "boolean") state.humanize = p.humanize;
      if (typeof p.dedicated_window === "boolean") state.dedicatedWindow = p.dedicated_window;
      if (typeof p.show_cursor === "boolean") state.showCursor = p.show_cursor;
      await chrome.storage.local.set({
        humanize: state.humanize,
        dedicatedWindow: state.dedicatedWindow,
        showCursor: state.showCursor,
      });
      if (!state.humanize || !state.showCursor) {
        await destroyAllVisualCursors();
      }
      sendStateUpdate();
      return {
        humanize: state.humanize,
        dedicated_window: state.dedicatedWindow,
        show_cursor: state.showCursor,
        paused: state.paused,
        label: state.assignedLabel || state.label,
      };
    }

    default:
      throw new Error(`Unsupported Brevity action: ${action}`);
  }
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
    const result =
      typeof msg.method === "string" && msg.method.startsWith("Brevity.")
        ? await handleBrevityAction(msg.client_id, msg.method, msg.params, msg.session_id)
        : msg.session_id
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
  if (
    state.humanize &&
    method === "Page.frameNavigated" &&
    params &&
    params.frame &&
    !params.frame.parentId &&
    entry.virtualRuntimeClients.size > 0
  ) {
    const navFrame = params.frame;
    const navOrigin = navFrame.securityOrigin || navFrame.url || "://";
    const dbg = source.sessionId ? { tabId, sessionId: source.sessionId } : { tabId };
    void (async () => {
      try {
        const ctx = await ensureIsolatedWorld(tabId, dbg, navFrame.id, navOrigin);
        if (!ctx) {
          return;
        }
        const cur = attachedTabs.get(tabId);
        if (!cur) {
          return;
        }
        for (const cid of cur.virtualRuntimeClients) {
          if (ctx.prevId !== null) {
            emitEvent(cid, "Runtime.executionContextDestroyed", { executionContextId: ctx.prevId }, sessionId);
          }
          emitEvent(cid, "Runtime.executionContextCreated", buildContextCreatedParams(ctx), sessionId);
        }
      } catch (_) {}
    })();
  }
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
  clearActionIdleTimer(tabId);
  if (!entry) {
    return;
  }
  attachedTabs.delete(tabId);
  tabInputQueues.delete(tabId);
  tabPointers.delete(tabId);
  void destroyVisualCursor(tabId);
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
  if (changeInfo.status === "loading") {
    cursorInjectedTabs.delete(tabId);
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
  clearActionIdleTimer(tabId);
  tabInputQueues.delete(tabId);
  tabPointers.delete(tabId);
  cursorInjectedTabs.delete(tabId);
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

chrome.windows.onRemoved.addListener((winId) => {
  brevityGroupIds.delete(winId);
  if (winId === brevityWindowId) {
    brevityWindowId = null;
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
        humanize: state.humanize,
        dedicatedWindow: state.dedicatedWindow,
        showCursor: state.showCursor,
        lastError: state.lastError,
        attachedTabs: attachedTabsSummary(),
      });
      return;
    }
    if (req.type === "set_settings") {
      if (typeof req.humanize === "boolean") state.humanize = req.humanize;
      if (typeof req.dedicatedWindow === "boolean") state.dedicatedWindow = req.dedicatedWindow;
      if (typeof req.showCursor === "boolean") state.showCursor = req.showCursor;
      await chrome.storage.local.set({
        humanize: state.humanize,
        dedicatedWindow: state.dedicatedWindow,
        showCursor: state.showCursor,
      });
      if (!state.humanize || !state.showCursor) {
        await destroyAllVisualCursors();
      }
      sendStateUpdate();
      sendResponse({
        ok: true,
        humanize: state.humanize,
        dedicatedWindow: state.dedicatedWindow,
        showCursor: state.showCursor,
      });
      return;
    }
    if (req.type === "set_paused") {
      state.paused = Boolean(req.paused);
      await chrome.storage.local.set({ paused: state.paused });
      if (state.paused) {
        await detachAllTabs();
        await destroyAllVisualCursors();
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
