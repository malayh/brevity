# 006 — Humanized Browser Automation & Stealth Extension

## Goal

Reduce bot detection on sites such as `x.com` by upgrading the Brevity browser extension and machine CLI with two complementary layers.
First, add transparent CDP stealth, a dedicated non-focus-stealing Brevity window, and human-like input physics. Existing CDP clients (`browser-harness`, Playwright, Chrome DevTools MCP) gain these protections with zero code changes.
Second, add Claude-in-Chrome-style high-level browser actions (`read`, `scroll-read`, `click`, `type`, `scroll`, `navigate`, `shot`) backed by isolated-world `chrome.scripting` and on-demand `chrome.debugger` input with 90-second timeouts and zero `Runtime.enable` exposure.

---

## Scope

### In Scope

- CDP stealth inside [background.js](file:///home/malay/Code/brevity/extension/background.js): suppress persistent `Runtime.enable`, `Console.enable`, and `Debugger.enable` when humanization is active, emulate context creation via `Page.createIsolatedWorld`, and remove unconditional `Emulation.setFocusEmulationEnabled` on hidden tabs.
- Dedicated non-focus-stealing Brevity window (`dedicatedWindow` toggle, default `true`) so agent tabs render as visible active tabs without interrupting the user's active window.
- Pure-JS humanized input physics engine (`extension/humanize.js`) for cubic Bézier pointer trajectories, hover settle, realistic click hold duration, multi-tick inertial wheel scrolling, and Gaussian physical keystrokes.
- Toggleable closed-Shadow-DOM visual cursor and click-ripple overlay (`extension/cursor.js`, `showCursor` toggle, default `true`).
- Per-tab FIFO input serialization in [background.js](file:///home/malay/Code/brevity/extension/background.js) so humanized `Input.*` commands never execute out of order under concurrent WebSocket dispatch.
- Extension popup toggles (`Humanize CDP`, `Dedicated window`, `Visual cursor`) persisted in `chrome.storage.local` and synced in `system_info.browsers` and the Web UI [ServicesTab.tsx](file:///home/malay/Code/brevity/web/src/features/machines/ServicesTab.tsx).
- Isolated-world accessibility and DOM extractor (`extension/read_page.js`) with opaque element refs (`e1`, `e2`, ...) invisible to page scripts.
- High-level `Brevity.*` browser actions in [background.js](file:///home/malay/Code/brevity/extension/background.js) using on-demand `chrome.debugger` attach with a 4-second idle auto-detach timer.
- Single additive unary RPC (`BrowserActionRequest` / `BrowserActionResponse`) in [machine.proto](file:///home/malay/Code/brevity/crates/brevity-proto/proto/machine.proto), HTTP endpoint `POST /v1/machines/{machine}/browser/action` in [net.rs](file:///home/malay/Code/brevity/crates/brevityd/src/machines/net.rs), and CLI subcommand tree `brevity machine browse <action> <machine>`.
- Extended 90-second RPC timeout for `Brevity.*` commands on [cdp_relay.rs](file:///home/malay/Code/brevity/crates/brevity-cli/src/machine/cdp_relay.rs) and updated documentation in [how-to.md](file:///home/malay/Code/brevity/docs/how-to.md) and [README.md](file:///home/malay/Code/brevity/README.md).

### Out of Scope

- Per-domain rate limiting, page-visit quotas, or navigation cooldowns inside Brevity. Application code (such as `scout`'s `x_ops.py`) owns all rate limits and budgets.
- CAPTCHA, Arkose, Turnstile, or account-challenge solving.
- Changing external repositories (`assistant`, `selfhosting`) or patching third-party `browser-harness` code.
- Spoofing TLS, WebGL, Canvas, or navigator hardware fingerprints. Brevity drives the user's real local Chromium or Brave profile.
- Firefox WebExtensions or Windows Native Messaging.

---

## Decisions

1. **Hybrid architecture (transparent CDP humanization plus high-level `Brevity.*` actions):**
   - Existing agents already depend on `browser-harness` and Playwright over CDP, so transparent stealth and input physics in [background.js](file:///home/malay/Code/brevity/extension/background.js) immediately harden every client with zero migration.
   - Raw `browser-harness` enforces a 5-second per-command IPC timeout and runs `Runtime.evaluate`, which blocks multi-second reading passes. High-level `Brevity.*` actions solve this with isolated-world `chrome.scripting` reads, on-demand `chrome.debugger` input, and a 90-second timeout.
2. **Dedicated visible Brevity window with popup toggle (`dedicatedWindow`, default `true`):**
   - Running agent tabs in the background inside the user's window causes `document.visibilityState === "hidden"`, and pairing that with `Emulation.setFocusEmulationEnabled` creates a detectable focus contradiction.
   - Opening agent tabs inside one separate normal window (`focused: false`, `active: true`) keeps `visibilityState === "visible"` without stealing tabs or keyboard focus from the user's work. Users who prefer one window can disable the toggle in the popup.
3. **Toggleable visual cursor overlay (`showCursor`, default `true`):**
   - A closed-Shadow-DOM cursor arrow and click ripple let the user watch agent actions clearly inside the Brevity window.
   - Disabling the toggle skips `cursor.js` injection completely so strict pages see zero added DOM nodes.
4. **Zero rate limiting inside Brevity:**
   - Brevity stays domain-agnostic and handles stealth and human-like execution only. Each application enforces its own domain caps and wait intervals.
5. **Keep `brevity machine browser <machine>` untouched and add `brevity machine browse <action> <machine>`:**
   - Existing scripts invoke `brevity machine browser <machine> --local-port 19222` and `brevity machine browser <machine> --list`. Adding a sibling `browse` subcommand tree avoids breaking clap positional parsing or colliding with machine slugs.
6. **One generic unary RPC (`BrowserAction`) and one HTTP endpoint (`POST /v1/machines/{machine}/browser/action`):**
   - Packing `action` and `params_json` into one unary protobuf message mirrors `Brevity.*` RPC dispatch in `BrowserBridge` and avoids maintaining ten separate protobuf schemas.
7. **On-demand `chrome.debugger` attach with 4-second idle detach for high-level actions:**
   - `openTab`, `navigate`, `readPage`, `listTabs`, `closeTab`, and viewport `screenshot` (`chrome.tabs.captureVisibleTab`) run with zero debugger attached. Anti-bot load scripts never see an active debugger during page hydration.
   - `click`, `type`, `scroll`, `scrollRead`, and `key` attach `chrome.debugger` only for trusted `Input.*` calls (`isTrusted === true`) and detach 4 seconds after the last action unless a raw CDP client still holds the tab.

### Considered & Rejected

| Decision | Rejected Alternative | Why Rejected |
|---|---|---|
| Hybrid CDP plus `Brevity.*` actions | CDP-only interception in `background.js` | Cannot support 10-to-20-second `scroll-read` loops inside `browser-harness`'s 5-second IPC timeout and still relies on `Runtime.evaluate` for page reads. |
| Hybrid CDP plus `Brevity.*` actions | Replace CDP with Brevity-only browser API | Breaks drop-in Playwright, `agent-browser`, `browser-harness`, and Chrome DevTools MCP compatibility. |
| Dedicated normal window (`focused: false`) | Activate agent tab inside the user's current window | Interrupts the user's active tab whenever a scheduled agent runs. |
| No rate limiting in Brevity | Per-domain cooldown and budget store in `machine.toml` | Couples Brevity infrastructure to site-specific policies that applications already track in PostgreSQL. |
| Sibling `brevity machine browse <action>` CLI | Turn `brevity machine browser` into a subcommand enum | Breaks existing `brevity machine browser <machine>` invocations and risks machine-slug collisions. |
| Classic service worker plus `importScripts` | Add a TypeScript and bundler build step for `extension/` | Reintroduces Node build tooling into Rust core releases for ~700 lines of vanilla JS. |

---

## Codebase Surprises

Implementers must account for these verified constraints:

1. **Hard 5-second IPC timeout in `browser-harness` (`browser_harness/helpers.py:42`):** `DEFAULT_IPC_RESPONSE_TIMEOUT_SECONDS = 5.0`. Keep transparent CDP humanization fast: clicks 250 to 700 ms, wheel scrolls 200 to 650 ms, and `Input.insertText` capped at `<= 3200 ms`. Long typing and multi-step `scroll-read` belong in `Brevity.*` actions with a 90-second timeout.
2. **Concurrent CDP RPC execution breaks input ordering ([cdp_relay.rs:322](file:///home/malay/Code/brevity/crates/brevity-cli/src/machine/cdp_relay.rs#L322), [background.js:945](file:///home/malay/Code/brevity/extension/background.js#L945)):** `cdp_relay.rs` spawns a new Tokio task per incoming WebSocket frame, and `background.js` dispatches `handleRpcRequest` without waiting. If `mousePressed` awaits a 350 ms mouse curve while `mouseReleased` runs concurrently, `mouseReleased` fires first. `background.js` must serialize all `Input.*` and `Brevity.*` calls per `tabId` in a FIFO promise queue.
3. **Unconditional focus emulation in [background.js:402-406](file:///home/malay/Code/brevity/extension/background.js#L402-L406):** `attachTabForClient()` enables `Emulation.setFocusEmulationEnabled({ enabled: true })` on every attached tab, including background tabs. That creates an impossible `document.visibilityState === "hidden"` plus `document.hasFocus() === true` contradiction.
4. **`Target.activateTarget` steals OS window focus ([background.js:732-735](file:///home/malay/Code/brevity/extension/background.js#L732-L735)):** Calling `chrome.windows.update(tab.windowId, { focused: true })` interrupts the user's current desktop window. When `dedicatedWindow === true`, activating a tab inside `brevityWindowId` must switch tabs without focusing that window.
5. **Linux and macOS compositors can raise a new window despite `focused: false`:** Creating the first dedicated Brevity window may briefly raise it on some Wayland compositors. Reusing `brevityWindowId` across subsequent tabs never raises the window again. If the user's own Chromium window held focus before creation, restore focus to it once immediately after creating `brevityWindowId`.
6. **Explicit embedded extension file list ([browser_ext.rs:15-45](file:///home/malay/Code/brevity/crates/brevity-cli/src/machine/browser_ext.rs#L15-L45)):** `EXT_FILES` embeds each file individually via `include_bytes!`. Every new file under `extension/` (`humanize.js`, `cursor.js`, `read_page.js`) must appear in `EXT_FILES`. Adding `"scripting"` to [manifest.json](file:///home/malay/Code/brevity/extension/manifest.json) requires users to run `brevity machine browser-ext install` and click Reload in `brave://extensions` or `chrome://extensions`.
7. **Fixed `RPC_TIMEOUT = 30s` in [cdp_relay.rs:22](file:///home/malay/Code/brevity/crates/brevity-cli/src/machine/cdp_relay.rs#L22) and `15s` in [net.rs:203](file:///home/malay/Code/brevity/crates/brevityd/src/machines/net.rs#L203):** Both `cdp_relay.rs` (for `Brevity.*` methods) and the new `browser_action` handler need a 90-second default timeout (clamped `5..=120` seconds).
8. **Classic MV3 service worker loading:** [manifest.json](file:///home/malay/Code/brevity/extension/manifest.json#L19-L21) omits `"type": "module"`. Load `extension/humanize.js` at the top of `background.js` with `importScripts("humanize.js")` and attach exports to `globalThis.BrevityHumanize` (plus `module.exports` when `typeof module !== "undefined"`) so Node unit tests import the identical file.
9. **Backward compatibility with older extension versions ([browser_bridge.rs:26-36](file:///home/malay/Code/brevity/crates/brevity-cli/src/machine/browser_bridge.rs#L26-L36)):** New settings fields (`humanize`, `dedicated_window`, `show_cursor`) on `BrowserSnapshot` must use `#[serde(default)]` so older `1.0.0` extensions still connect without parse errors.
10. **Chrome `chrome.tabs.captureVisibleTab` permissions and rate limit:** `captureVisibleTab` requires `<all_urls>` host permission (already declared in `manifest.json:16-18`) and enforces Chrome's `MAX_CAPTURE_VISIBLE_TAB_CALLS_PER_SECOND` (~2/s). If `captureVisibleTab` rejects due to rate limit or an inactive tab, use `chrome.debugger` `Page.captureScreenshot` instead.
11. **`chrome.tabs.group` defaults to the focused window:** Calling `chrome.tabs.group({ tabIds: [tab.id] })` without `createProperties: { windowId: tab.windowId }` pulls a tab out of an unfocused dedicated Brevity window into the user's focused window. Always pass `createProperties: { windowId: tab.windowId }` when creating a new Brevity tab group.

---

## Architecture & Data Flow

```text
  Path A — Existing CDP Clients (browser-harness / Playwright / DevTools MCP)
    Agent ──▶ brevity machine browser <m> ──▶ brevityd /tunnel?service=cdp
                                                   │
                                                   ▼
                                         cdp_relay.rs (Unix sock)
                                                   │
                                                   ▼
  Path B — Zero-Tunnel High-Level Actions (Claude-style, no Runtime.enable)
    Agent ──▶ brevity machine browse <act> <m> ──▶ POST /v1/machines/<m>/browser/action
                                                   │  gRPC UnaryRequest::BrowserAction
                                                   ▼
                                         daemon.rs ──▶ BrowserBridge::call_rpc("Brevity.<act>")
                                                   │
                                                   ▼  (shared Native Messaging bridge)
  Brevity MV3 Extension (extension/)
    ├─ background.js
    │    ├─ Stealth interceptor (suppresses Runtime/Console/Debugger.enable, isolated worlds)
    │    ├─ Dedicated Brevity window manager (focused: false, active: true)
    │    ├─ Per-tab FIFO input queue + virtual pointer state
    │    ├─ Transparent Input.* humanizer (calls humanize.js)
    │    └─ Brevity.* action engine (chrome.scripting reads + on-demand debugger Input.*)
    ├─ humanize.js   (pure JS: Bézier paths, inertial wheel ticks, Gaussian keystrokes)
    ├─ cursor.js     (closed Shadow DOM visual pointer + click ripple)
    └─ read_page.js  (isolated-world accessibility tree + ref map + text extractor)
```

---

## Stealth, Window Model & Extension Settings

### Persisted Settings & Wire Sync

Store three boolean flags in `chrome.storage.local` alongside existing `instanceId`, `label`, `isDefault`, and `paused`:

| Storage Key | Wire Key (`hello` / `state_update` / `BrowserSnapshot`) | Default | Behavior |
|---|---|---|---|
| `humanize` | `humanize` | `true` | Enables stealth `Runtime.enable` suppression, curved mouse paths, inertial wheel scroll, and humanized typing on raw CDP traffic. |
| `dedicatedWindow` | `dedicated_window` | `true` | Opens agent tabs inside one separate normal window (`focused: false`, `active: true`) instead of the user's current window. |
| `showCursor` | `show_cursor` | `true` | Injects the visual cursor and click-ripple overlay into controlled tabs when `humanize === true`. |

Popup controls (`extension/popup.html`, `popup.js`) add one compact **Humanize** card containing three checkboxes or switches with clear hints:
- **Humanize CDP** — Stealth mode and human input curves
- **Dedicated window** — Keep agent tabs in a separate window
- **Visual cursor** — Show live pointer and click ripple (disabled when Humanize CDP is off)

Toggling `showCursor` off immediately invokes cleanup across all tracked tabs so no overlay nodes remain in any page.

### `Runtime.enable` Stealth Interception (`humanize === true`)

1. Track `entry.virtualRuntimeClients` (`Set<clientId>`) and `entry.isolatedWorlds` (`Map<frameId, executionContextId>`) per attached tab.
2. When a client sends `Runtime.enable`:
   - Do not send `Runtime.enable` to `chrome.debugger.sendCommand`.
   - Add `clientId` to `entry.virtualRuntimeClients`.
   - Call `ensureIsolatedWorld(tabId, debuggee)` which calls `Page.getFrameTree` (never leaks) and `Page.createIsolatedWorld({ frameId, worldName: "", grantUniversalAccess: false })`.
   - Emit synthetic `Runtime.executionContextCreated` to `clientId` containing `{ context: { id: executionContextId, origin, name: "", auxData: { isDefault: true, type: "default", frameId } } }`.
   - Reply `{}`.
3. When a client sends `Console.enable` or `Debugger.enable` while `humanize === true`, reply `{}` without forwarding to `chrome.debugger`.
4. When `chrome.debugger.onEvent` receives `Page.frameNavigated` for the top frame (`!params.frame.parentId`) and `entry.virtualRuntimeClients.size > 0`:
   - Emit `Runtime.executionContextDestroyed` for the previous `executionContextId` if present.
   - Create a fresh isolated world for the new frame document and emit `Runtime.executionContextCreated` to every client in `entry.virtualRuntimeClients`.
5. When a client sends `Runtime.evaluate`:
   - Forward directly to `chrome.debugger.sendCommand(debuggee, "Runtime.evaluate", params)` (Chromium executes one-shot `Runtime.evaluate` with `returnByValue: true` without needing `Runtime.enable`, and accepts real `contextId` values returned by `Page.createIsolatedWorld`).
6. When `humanize === false`, forward `Runtime.enable`, `Console.enable`, and `Debugger.enable` unchanged to `chrome.debugger.sendCommand`.

### Dedicated Window & Focus Discipline

- Maintain `let brevityWindowId = null` in `background.js` and clear it in `chrome.windows.onRemoved`.
- `openAgentTab(url, opts)`:
  - When `state.dedicatedWindow === true`:
    1. Verify `brevityWindowId` via `chrome.windows.get(brevityWindowId)`. If missing, clear `brevityWindowId`.
    2. If `brevityWindowId !== null`: create the tab with `chrome.tabs.create({ windowId: brevityWindowId, url, active: true })`. Never call `chrome.windows.update(brevityWindowId, { focused: true })`.
    3. If `brevityWindowId === null`: inspect `prevWin = await chrome.windows.getLastFocused().catch(() => null)`. Call `chrome.windows.create({ url, focused: false, state: "normal", width: 1280, height: 860 })`. Record `brevityWindowId = win.id`. If `prevWin && prevWin.focused && prevWin.id !== win.id`, call `chrome.windows.update(prevWin.id, { focused: true }).catch(() => {})` once to counter compositors that raise newly created windows.
    4. Group the tab into the blue `"Brevity"` tab group inside `brevityWindowId`.
  - When `state.dedicatedWindow === false`:
    - Create the tab in the current window (`active: opts.active === true`, default `false`) and group into `"Brevity"`, matching `005_browser_extension.md`.
- `Target.activateTarget`:
  - Call `chrome.tabs.update(tabId, { active: true })`.
  - Call `chrome.windows.update(tab.windowId, { focused: true })` only when `!state.dedicatedWindow || tab.windowId !== brevityWindowId`.
- Focus emulation (`Emulation.setFocusEmulationEnabled`):
  - Remove unconditional `Emulation.setFocusEmulationEnabled({ enabled: true })` from `attachTabForClient()`.
  - Wrap keystroke dispatch (`Input.dispatchKeyEvent`, `Input.insertText`, `Brevity.type`, `Brevity.key`) in `withTransientFocus(tabId, debuggee, fn)`. Read `chrome.tabs.get(tabId)` and `chrome.windows.get(tab.windowId)`. Enable `Emulation.setFocusEmulationEnabled({ enabled: true })` only while the key sequence runs, then reset to `enabled: false` in `finally`.

---

## Humanized Input Physics & Visual Cursor

### Pure Physics Module (`extension/humanize.js`)

All functions accept an optional `rng` (`() => number` in `[0, 1)`, default `Math.random`) so unit tests run deterministically:

1. **`planMousePath(from, to, opts)`** -> `Array<{ x, y, delayMs }>`:
   - Computes Euclidean distance `d = hypot(to.x - from.x, to.y - from.y)`.
   - If `d <= 8`, returns a single final point with `delayMs: 12`.
   - Total duration follows Fitts's Law: `clamp(120 + 65 * Math.log2(d / 10 + 1), 140, 520)` ms.
   - Chooses two cubic Bézier control points offset perpendicularly by `8%..22%` of `d` (random side), with slight asymmetry along the arc.
   - Step count: `clamp(Math.round(durationMs / 16), 8, 34)` steps spaced by `12..20 ms` (60 to 80 Hz).
   - Applies smooth ease-in-out timing `t' = t < 0.5 ? 4*t*t*t : 1 - Math.pow(-2*t + 2, 3) / 2` and `0.5..1.6 px` perpendicular micro-jitter decaying to `0` at the final point.
   - When `d > 220` and `rng() < 0.25`, adds a `4..12 px` overshoot along the arrival tangent followed by 2 to 3 short settle steps back onto `(to.x, to.y)`.
2. **`pickClickPoint(rect, opts)`** -> `{ x, y }`:
   - Samples a clamped normal offset (mean `0`, stddev `0.16`, clamped `[-0.30, 0.30]`) across `rect.width` and `rect.height` so clicks land naturally near the interior center without hitting exact pixel halves every time.
3. **`planScrollTicks(dx, dy, opts)`** -> `Array<{ dx, dy, delayMs }>`:
   - Splits `dx` and `dy` into `clamp(Math.round(Math.max(Math.abs(dx), Math.abs(dy)) / 75), 5, 14)` ticks.
   - Weights each tick along an ease-out momentum decay curve with `±12%` jitter, normalizes weights so rounded integer deltas sum exactly to `(Math.round(dx), Math.round(dy))`, and assigns `25..65 ms` intervals.
4. **`planTypingSequence(text, opts)`** -> `Array<KeyStep>`:
   - Maps printable ASCII characters (letters, digits, US punctuation, shifted symbols, space, newline, tab) to `{ kind: "key", key, code, vk, modifiers, text, holdMs, afterMs }`. Output uses standard US physical key codes (`KeyA`, `Digit1`, `Period`) and Shift bit `8` for uppercase or shifted symbols.
   - Maps non-ASCII characters (emoji, accented letters, CJK) to `{ kind: "insertText", text: ch, afterMs }`.
   - Hold duration: `20..55 ms`. Inter-character delay: clamped Gaussian `45..135 ms`, with `110..260 ms` pauses after spaces, punctuation (`. , ! ? ; :`), and newlines.
   - When the caller passes `opts.maxDurationMs` (such as `3200` for raw CDP `Input.insertText`) and the planned sum exceeds it, scale `holdMs` and `afterMs` down (floor `4 ms`). This keeps every single RPC below the client timeout.

### Transparent CDP Interception (`background.js`, when `humanize === true`)

All `Input.*` commands on a tab pass through `enqueueTabInput(tabId, fn)` and update `tabPointers.get(tabId)` (initialized on first use to a random point inside `(220..520, 140..360)`):

- **`Input.dispatchMouseEvent` (`type === "mousePressed"`):**
  - If distance from `tabPointers.get(tabId)` to `(x, y)` exceeds `8 px`, dispatch `planMousePath` `mouseMoved` steps first, update the visual cursor along each step, then pause `45..110 ms` before forwarding `mousePressed`. Trigger cursor click ripple. Record `lastPressAtMs`.
- **`Input.dispatchMouseEvent` (`type === "mouseReleased"`):**
  - If `Date.now() - lastPressAtMs < 55`, sleep the remaining dwell up to `55..130 ms` before forwarding `mouseReleased`.
- **`Input.dispatchMouseEvent` (`type === "mouseMoved"`):**
  - Forward as-is, update `tabPointers`, and update the visual cursor.
- **`Input.dispatchMouseEvent` (`type === "mouseWheel"`):**
  - If `Math.abs(deltaY) > 140 || Math.abs(deltaX) > 140`: if `(x, y)` is `(0, 0)`, replace with current pointer position. If pointer distance exceeds `120 px`, curve pointer to `(x, y)` first. Dispatch `planScrollTicks(deltaX, deltaY)` via `Input.dispatchMouseEvent`.
- **`Input.insertText`:**
  - Execute `planTypingSequence(params.text, { maxDurationMs: 3200 })` wrapped in `withTransientFocus`, dispatching `keyDown`, `char`, and `keyUp` for ASCII keys and `Input.insertText` for non-ASCII clusters.
- **`Input.dispatchKeyEvent` (`type === "keyDown"` or `"rawKeyDown"`):**
  - If less than `30 ms` elapsed since the previous `keyDown` on this tab, sleep `25..65 ms` (bounded) before dispatching.

### Visual Cursor Overlay (`extension/cursor.js`)

- Injected lazily via `chrome.scripting.executeScript({ target: { tabId }, files: ["cursor.js"] })` only when `state.humanize && state.showCursor`.
- Creates one fixed overlay host on `document.documentElement` with `host.attachShadow({ mode: "closed" })`, `pointer-events: none`, and `z-index: 2147483647`.
- Exposes isolated-world functions on `globalThis.__brevityCursor`: `move(x, y)`, `click(x, y)`, `destroy()`.
- `move(x, y)` translates an inline SVG arrow pointer (`#0ea5e9` fill, `#ffffff` stroke). `click(x, y)` animates a 28 px expanding ring that fades out over `320 ms`.
- `destroy()` removes the host node completely. Called on tab detach, Pause, or disabling `showCursor`.

---

## High-Level `Brevity.*` Action Contract

### On-Demand Debugger Lifecycle

- Read-only and tab-management actions (`listTabs`, `openTab`, `closeTab`, `navigate`, `readPage`, `getSettings`, `setSettings`, and active-tab viewport `screenshot`) never attach `chrome.debugger`.
- Input actions (`click`, `type`, `scroll`, `scrollRead`, `key`, and `fullPage` `screenshot`) acquire `attachTabForClient(tabId, "__brevity_action__")` and refresh a per-tab `4000 ms` idle timer.
- When the 4-second timer expires, `background.js` removes `"__brevity_action__"` from `entry.clients` and detaches `chrome.debugger` if `entry.clients.size === 0` (never disturbing an active raw CDP client).

### Isolated-World Page Extractor (`extension/read_page.js`)

Executed via `chrome.scripting.executeScript({ target: { tabId }, files: ["read_page.js"] })` and invoked with options `{ mode, selector, maxChars, includeHidden }`:

- Maintains `globalThis.__brevityRefMap` (`Map<string, WeakRef<Element>>`) inside the extension's isolated world so page JavaScript cannot inspect it.
- Assigns sequential refs (`e1`, `e2`, ...) on each read pass and returns:
  ```json
  {
    "url": "https://x.com/home",
    "title": "Home / X",
    "viewport": { "width": 1280, "height": 860 },
    "scroll": { "x": 0, "y": 420, "max_y": 6400, "percent": 7 },
    "elements": [
      {
        "ref": "e12",
        "role": "button",
        "tag": "button",
        "name": "Like",
        "testid": "like",
        "href": "",
        "value": "",
        "checked": null,
        "disabled": false,
        "rect": { "x": 412, "y": 510, "w": 36, "h": 36 },
        "in_viewport": true
      }
    ],
    "text": "...",
    "truncated": false
  }
  ```
- Modes:
  - `"interactive"` — buttons, links, inputs, textareas, `[contenteditable="true"]`, `[role="button|link|textbox|tab|menuitem|checkbox|switch|option"]`.
  - `"full"` (default) — interactive elements plus headings and `<article>` landmarks, plus visible cleaned `innerText` capped at `maxChars` (default `16000`).
  - `"text"` — metadata plus cleaned visible text only (`elements: []`).

### `Brevity.*` Methods (`extension/background.js`)

`handleRpcRequest` intercepts `method.startsWith("Brevity.")` before browser/session branching so unary `BrowserAction` calls, browser-level CDP WebSockets, and page-level CDP WebSockets share one handler.
Each method returns a JSON object and accepts optional `tab_id` (integer `42` or `"tab-42"` parsed by `parseTargetId()`).
If the caller omits `tab_id`, infer it from `session_id` if present. Otherwise select the active tab in `brevityWindowId` (or the current window when `dedicatedWindow === false`).

| Action (`Brevity.<action>`) | Parameters | Behavior & Return Fields |
|---|---|---|
| `listTabs` | `{}` | Lists debuggable tabs (`tab_id`, `window_id`, `in_brevity_window`, `active`, `title`, `url`). |
| `openTab` | `{ url, wait_ms? }` | Opens a tab via `openAgentTab(url)` with zero debugger attach, waits for `status === "complete"` (timeout `15 s`) plus `600..1400 ms` settle (or `wait_ms`), returns `{ tab_id, url, title }`. |
| `closeTab` | `{ tab_id }` | Detaches if attached, removes tab, returns `{ closed: true }`. |
| `navigate` | `{ tab_id?, url, wait_ms? }` | Navigates existing tab via `chrome.tabs.update(tabId, { url })` with zero debugger attach, waits for `status === "complete"` plus settle delay, returns `{ tab_id, url, title }`. |
| `readPage` | `{ tab_id?, mode?, selector?, max_chars?, include_hidden? }` | Runs `read_page.js` in isolated world with zero debugger attach. Returns structured page snapshot above. |
| `scrollRead` | `{ tab_id?, steps?, direction?, distance_px?, dwell_min_ms?, dwell_max_ms?, selector?, max_chars? }` | Moves pointer naturally into the reading area and loops `steps` times (default `3`, max `15`). Each step dispatches inertial `mouseWheel` ticks (`420..760 px`), drifts the pointer, pauses `dwell_min_ms..dwell_max_ms` (`1200..3200 ms`), and collects deduplicated isolated-world items across stops (preserving virtualized X `<article>` cards). Returns `{ tab_id, url, title, steps_completed, scroll, items, text, elements }`. |
| `click` | `{ tab_id?, ref?, selector?, x?, y?, button?, clicks? }` | Resolves `ref` or `selector` in isolated world. Scrolls off-screen targets smoothly via inertial `mouseWheel` ticks into the middle 15% to 85% viewport band. Re-measures bounds, picks an interior point via `pickClickPoint`, curves pointer with `planMousePath`, hovers `50..120 ms`, and clicks with `55..130 ms` hold. Returns `{ clicked: true, x, y, url }`. |
| `type` | `{ tab_id?, ref?, selector?, text, clear?, press_enter? }` | Optionally runs humanized `click` on `ref` or `selector`, optionally sends Ctrl/Cmd+A plus Backspace when `clear === true`, types `text` via full unclipped `planTypingSequence` under `withTransientFocus`, optionally presses Enter. Returns `{ typed: true, length }`. |
| `scroll` | `{ tab_id?, dx?, dy?, x?, y? }` | Dispatches inertial wheel ticks via `planScrollTicks`. Returns `{ scroll }` with updated viewport scroll position. |
| `key` | `{ tab_id?, key, modifiers? }` | Sends physical `keyDown`, optional `char`, and `keyUp` with `35..85 ms` hold under `withTransientFocus`. `modifiers` accepts array of `"alt"`, `"ctrl"`, `"meta"`, `"shift"`. Returns `{ pressed: true }`. |
| `screenshot` | `{ tab_id?, format?, quality?, full_page? }` | Uses `chrome.tabs.captureVisibleTab` (zero debugger attach) when `full_page !== true` and tab is active in its window, otherwise uses `chrome.debugger` `Page.captureScreenshot`. Returns `{ format, data_base64, width, height }`. |
| `getSettings` | `{}` | Returns `{ humanize, dedicated_window, show_cursor, paused, label }`. |
| `setSettings` | `{ humanize?, dedicated_window?, show_cursor? }` | Updates persisted flags, notifies daemon via `state_update`, cleans up cursor overlay if `show_cursor` becomes `false`, returns updated settings. |

---

## Proto, HTTP API & CLI Contract

### Protobuf ([machine.proto](file:///home/malay/Code/brevity/crates/brevity-proto/proto/machine.proto))

Additive, wire-compatible fields only:

```protobuf
message BrowserActionRequest {
  string browser = 1;
  string action = 2;
  string params_json = 3;
  uint32 timeout_secs = 4;
}

message BrowserActionResponse {
  string result_json = 1;
  string browser_id = 2;
}
```

- `UnaryRequest.payload`: add `BrowserActionRequest browser_action = 18;`
- `UnaryResponse.result`: add `BrowserActionResponse browser_reply_action = 17;`

### HTTP Endpoint ([net.rs](file:///home/malay/Code/brevity/crates/brevityd/src/machines/net.rs), [control/mod.rs](file:///home/malay/Code/brevity/crates/brevityd/src/control/mod.rs))

- Route: `POST /v1/machines/{machine}/browser/action?tenant=<t>&wait=<s>`
- Auth and lease verification: identical to `browser_ensure` (`Capability::MachineTunnel` and `check_lease_conflict(..., "browser")`).
- Request JSON:
  ```json
  {
    "browser": "brave",
    "action": "scrollRead",
    "params": { "tab_id": 42, "steps": 4 },
    "timeout_secs": 90
  }
  ```
- Timeout handling: clamp `timeout_secs` to `5..=120` (default `90`), pass `Duration::from_secs(timeout + 5)` to `state.machines.call_unary`.
- Response JSON (`200 OK`): `{ "browser_id": "<id>", "result": { ... } }`.
- Errors: daemon errors preserve exact status and code through `MachineApiError::Rpc` (`503 browser_paused`, `503 browser_extension_not_connected`, `409 browser_ambiguous`, `404 browser_not_found`, `400 browser_action_failed`).

### CLI (`brevity machine browse <action> <machine>`)

Keep `brevity machine browser <machine>` unchanged. Add `MachineAction::Browse` (`brevity machine browse`):

| Command | Flags | Mapped Action |
|---|---|---|
| `brevity machine browse tabs <m>` | `--browser`, `--tenant`, `--wait` | `listTabs` |
| `brevity machine browse open <m> <url>` | `--browser`, `--wait-ms`, `--tenant`, `--wait` | `openTab` |
| `brevity machine browse close <m> --tab <id>` | `--browser`, `--tenant`, `--wait` | `closeTab` |
| `brevity machine browse navigate <m> <url>` | `--tab`, `--browser`, `--wait-ms`, `--tenant`, `--wait` | `navigate` |
| `brevity machine browse read <m>` | `--tab`, `--mode <full\|interactive\|text>`, `--selector`, `--max-chars`, `--browser`, `--tenant`, `--wait` | `readPage` |
| `brevity machine browse scroll-read <m>` | `--tab`, `--steps <3>`, `--direction <down\|up>`, `--distance <px>`, `--dwell-min <1200>`, `--dwell-max <3200>`, `--selector`, `--max-chars`, `--browser`, `--tenant`, `--wait` | `scrollRead` |
| `brevity machine browse click <m>` | `--tab`, `--ref <eN>`, `--selector <css>`, `--x <f64>`, `--y <f64>`, `--button <left\|right>`, `--double`, `--browser`, `--tenant`, `--wait` | `click` |
| `brevity machine browse type <m> <text>` | `--tab`, `--ref`, `--selector`, `--clear`, `--enter`, `--browser`, `--tenant`, `--wait` | `type` |
| `brevity machine browse scroll <m>` | `--tab`, `--dy <500>`, `--dx <0>`, `--x`, `--y`, `--browser`, `--tenant`, `--wait` | `scroll` |
| `brevity machine browse key <m> <key>` | `--tab`, `--modifiers <ctrl,shift>`, `--browser`, `--tenant`, `--wait` | `key` |
| `brevity machine browse shot <m>` | `--tab`, `-o/--output <path>`, `--format <png\|jpeg>`, `--quality <85>`, `--full-page`, `--browser`, `--tenant`, `--wait` | `screenshot` (writes binary file when caller passes `-o`, prints metadata JSON) |

---

## Implementation Phases

### Phase 1 — Stealth CDP Layer, Dedicated Window & Extension Controls · deps: none · CODE DONE, VERIFICATION PENDING

**Deliverables**
- [manifest.json](file:///home/malay/Code/brevity/extension/manifest.json): bump version to `1.1.0`, add `"scripting"` to `permissions`, keep `"key"` identical.
- [background.js](file:///home/malay/Code/brevity/extension/background.js):
  - Persist `humanize` (`true`), `dedicatedWindow` (`true`), and `showCursor` (`true`) in `chrome.storage.local` and include them in `hello`, `state_update`, and popup `get_status` / `set_settings` messages.
  - Intercept `Runtime.enable`, `Console.enable`, and `Debugger.enable` when `state.humanize === true`: reply `{}` without calling `chrome.debugger.sendCommand`, create isolated worlds via `Page.getFrameTree` and `Page.createIsolatedWorld`, emit synthetic `Runtime.executionContextCreated` events, and refresh isolated worlds on top-frame `Page.frameNavigated`.
  - Implement `openAgentTab()` with dedicated `brevityWindowId` (`focused: false`, `state: "normal"`, `active: true`) when `state.dedicatedWindow === true`. Restore focus to the prior Chromium window if the compositor raises the new window, clear `brevityWindowId` on `chrome.windows.onRemoved`, and stop `Target.activateTarget` from stealing OS focus.
  - Remove unconditional `Emulation.setFocusEmulationEnabled({ enabled: true })` from `attachTabForClient()` and add `withTransientFocus()` plus a per-tab FIFO queue (`enqueueTabInput()`).
- [popup.html](file:///home/malay/Code/brevity/extension/popup.html), [popup.js](file:///home/malay/Code/brevity/extension/popup.js), [popup.css](file:///home/malay/Code/brevity/extension/popup.css): add the **Humanize** card with toggles for **Humanize CDP**, **Dedicated window**, and **Visual cursor**.
- [browser_bridge.rs](file:///home/malay/Code/brevity/crates/brevity-cli/src/machine/browser_bridge.rs): add `#[serde(default)]` `humanize`, `dedicated_window`, and `show_cursor` fields to `BrowserSnapshot` and sync them on `hello` and `state_update`.
- [api.ts](file:///home/malay/Code/brevity/web/src/features/machines/api.ts), [ServicesTab.tsx](file:///home/malay/Code/brevity/web/src/features/machines/ServicesTab.tsx): type the new optional booleans and render a `Humanize` badge on connected browser cards.

**Verify**
- `cargo test --workspace` passes unit tests proving `BrowserSnapshot` decodes both legacy `1.0.0` `hello` frames (missing new booleans) and `1.1.0` `hello` / `state_update` frames.
- `npm --prefix web run build` compiles with zero TypeScript errors.
- Install and reload the unpacked extension in Brave (`brevity machine browser-ext install`). Toggle each popup switch, reopen the popup, and verify `brevity machine browser <slug> --list` reflects the updated flags.
- Connect Playwright `connectOverCDP` through `brevity machine browser <slug> --local-port 19222`:
  1. Open a new page and verify it opens inside the separate Brevity window without pulling focus from the user's working window.
  2. Evaluate `document.visibilityState` and verify it returns `"visible"`.
  3. Run a page script containing a `console.debug` `Error.prototype.stack` getter probe and verify the getter does not fire with `Humanize CDP` active.

**Checklist**
- [x] Add `"scripting"` permission and bump version to `1.1.0` in `extension/manifest.json`
- [x] Implement persisted humanize settings and popup toggles in `extension/popup.*` and `background.js`
- [x] Implement `Runtime.enable` / `Console.enable` / `Debugger.enable` stealth interception and isolated-world context sync in `background.js`
- [x] Implement dedicated non-focus-stealing Brevity window, `Target.activateTarget` focus fix, `withTransientFocus`, and `enqueueTabInput` in `background.js`
- [x] Add backward-compatible settings fields to `BrowserSnapshot` in `browser_bridge.rs` with unit tests
- [x] Show `Humanize` badge in Web UI `ServicesTab.tsx` and build `web/`
- [ ] Run live Brave + Playwright verification for focus, `visibilityState`, and `Runtime.enable` probe

---

### Phase 2 — Transparent Input Physics Engine & Visual Cursor Overlay · deps: P1 · CODE DONE, VERIFICATION PENDING

**Deliverables**
- `extension/humanize.js`: implement pure, seedable `planMousePath`, `pickClickPoint`, `planScrollTicks`, and `planTypingSequence` (US key mapping plus Gaussian inter-key delays and `maxDurationMs` ceiling), exportable via both `globalThis.BrevityHumanize` and `module.exports`.
- `extension/cursor.js`: implement closed-Shadow-DOM visual pointer (`move`, `click` ripple, `destroy`) with zero page-world leaks.
- [background.js](file:///home/malay/Code/brevity/extension/background.js):
  - Load `humanize.js` via `importScripts("humanize.js")`.
  - Track per-tab virtual pointer coordinates (`tabPointers`, initialized inside `(220..520, 140..360)`, cleared on tab detach or close).
  - Intercept `Input.dispatchMouseEvent` (`mousePressed` teleport curve + hover settle, `mouseReleased` dwell, large `mouseWheel` inertial ticks), `Input.insertText` (physical keystrokes capped at `3200 ms` under `withTransientFocus`), and rapid `Input.dispatchKeyEvent` bursts through `enqueueTabInput` when `state.humanize === true`.
  - Inject and animate `cursor.js` via `chrome.scripting.executeScript` only when `state.humanize && state.showCursor`, and invoke `destroy()` on detach, Pause, or toggling `showCursor` off.
- [browser_ext.rs](file:///home/malay/Code/brevity/crates/brevity-cli/src/machine/browser_ext.rs): add `humanize.js` and `cursor.js` to `EXT_FILES` and add a unit test verifying embedded files match expected extension assets.
- `extension/tests/humanize.test.js`: Node stdlib `node:test` suite covering Bézier curvature and duration bounds, overshoot convergence, inertial wheel sum invariants, `pickClickPoint` interior bounds, US Shift key mapping, and `maxDurationMs <= 3200` scaling.

**Verify**
- `node --test extension/tests/humanize.test.js` passes all physics and timing invariants.
- `cargo test --workspace` passes including the `EXT_FILES` asset test.
- Live Brave test against a local HTML telemetry page recording `mousemove`, `mousedown`, `mouseup`, `wheel`, and `keydown` events with `e.isTrusted` and `performance.now()` timestamps:
  1. Issue raw CDP teleport click (`mousePressed` + `mouseReleased`), single-impulse wheel (`deltaY = 600`), and `Input.insertText("hello world")` over `brevity machine browser <slug> --local-port 19222`.
  2. Verify `>= 8` curved `isTrusted === true` `mousemove` events precede `mousedown`, hold time sits between `55` and `130 ms`, `wheel` splits into `>= 5` decaying ticks summing to `600`, and `keydown` fires physical key codes with non-uniform intervals under `3.2 s`.
  3. Verify the visual pointer and ripple render when `Visual cursor` stays active, and verify zero overlay host nodes exist in `document.documentElement` when the user disables `Visual cursor`.

**Checklist**
- [x] Author `extension/humanize.js` with `planMousePath`, `pickClickPoint`, `planScrollTicks`, and `planTypingSequence`
- [x] Add `extension/tests/humanize.test.js` and pass `node --test`
- [x] Author `extension/cursor.js` closed-Shadow-DOM overlay with clean `destroy()`
- [x] Wire `Input.*` interception, pointer state, and cursor lifecycle in `extension/background.js`
- [x] Embed `humanize.js` and `cursor.js` in `browser_ext.rs` with asset tests
- [ ] Verify live `isTrusted` telemetry and cursor toggle in Brave

---

### Phase 3 — Claude-Style High-Level Actions (`Brevity.*`), API & `brevity machine browse` CLI · deps: P2 · ✅ DONE

**Deliverables**
- `extension/read_page.js`: isolated-world DOM and ARIA extractor producing `{ url, title, viewport, scroll, elements, text, truncated }` and storing ref handles in an isolated-world `Map` (`e1`, `e2`, ...).
- `extension/tests/read_page.test.js`: Node unit tests verifying ref assignment, visibility filtering, text truncation, and deduplicated item capture.
- [background.js](file:///home/malay/Code/brevity/extension/background.js):
  - Implement `Brevity.*` handlers (`listTabs`, `openTab`, `closeTab`, `navigate`, `readPage`, `scrollRead`, `click`, `type`, `scroll`, `key`, `screenshot`, `getSettings`, `setSettings`).
  - Keep `chrome.debugger` detached during `openTab`, `navigate`, `readPage`, `listTabs`, `closeTab`, and active-window viewport `screenshot` (`chrome.tabs.captureVisibleTab`).
  - Attach `chrome.debugger` on demand under client `"__brevity_action__"` for `click`, `type`, `scroll`, `scrollRead`, `key`, and `full_page` screenshots, with a 4-second idle auto-detach timer.
  - Implement smooth inertial wheel-scrolling into view inside `Brevity.click` (no `scrollIntoView`) and multi-stop deduplicated feed capture inside `Brevity.scrollRead`.
- [browser_ext.rs](file:///home/malay/Code/brevity/crates/brevity-cli/src/machine/browser_ext.rs): add `read_page.js` to `EXT_FILES`.
- [machine.proto](file:///home/malay/Code/brevity/crates/brevity-proto/proto/machine.proto): add `BrowserActionRequest`, `BrowserActionResponse`, `UnaryRequest.browser_action = 18`, and `UnaryResponse.browser_reply_action = 17`.
- [net.rs](file:///home/malay/Code/brevity/crates/brevityd/src/machines/net.rs), [control/mod.rs](file:///home/malay/Code/brevity/crates/brevityd/src/control/mod.rs): add `POST /v1/machines/{machine}/browser/action` with `Capability::MachineTunnel`, `browser` lease enforcement, `5..=120 s` timeout clamping (default `90 s`), audit log entry, and `MachineApiError::Rpc` passthrough.
- [daemon.rs](file:///home/malay/Code/brevity/crates/brevity-cli/src/machine/daemon.rs), [browser.rs](file:///home/malay/Code/brevity/crates/brevity-cli/src/machine/browser.rs), [cdp_relay.rs](file:///home/malay/Code/brevity/crates/brevity-cli/src/machine/cdp_relay.rs): handle `UnaryRequest::BrowserAction` via `BrowserBridge::resolve` + `call_rpc("Brevity.<action>")`, and use a 90-second RPC timeout for `Brevity.*` methods in `cdp_relay.rs`.
- [main.rs](file:///home/malay/Code/brevity/crates/brevity-cli/src/main.rs) (and `crates/brevity-cli/src/machine/browse_cli.rs`): add `brevity machine browse <tabs|open|close|navigate|read|scroll-read|click|type|scroll|key|shot> <machine>` while keeping `brevity machine browser <machine>` unchanged.
- [how-to.md](file:///home/malay/Code/brevity/docs/how-to.md), [README.md](file:///home/malay/Code/brevity/README.md): document humanized mode toggles, `brevity machine browse` workflow, and `BH_TAB_MARKER=0` for `browser-harness` users.

**Verify**
- `node --test extension/tests/humanize.test.js extension/tests/read_page.test.js` passes all JS unit tests.
- `cargo test --workspace` passes tests covering `BrowserAction` proto handling, `POST /v1/machines/{machine}/browser/action` lease conflict (`409 machine_leased`) and paused error (`503 browser_paused`), and `cdp_relay.rs` `Brevity.*` routing.
- `python3 /home/malay/.agents/skills/asd-ste100/scripts/ste-lint.py docs/how-to.md README.md` reports `0` hard violations.
- Live read-only end-to-end verification in Brave against `x.com`:
  1. Run `brevity machine browse open <slug> https://x.com/home` and verify the tab loads in the dedicated Brevity window with zero focus steal and zero Chromium debugging banner.
  2. Run `brevity machine browse scroll-read <slug> --tab <id> --steps 3` and verify curved cursor motion, inertial scrolling with reading pauses, deduplicated feed output, and debugger detach 4 seconds later.
  3. Run `brevity machine browse read <slug> --tab <id>` and `brevity machine browse shot <slug> --tab <id> -o /tmp/x-shot.png` and verify interactive refs and PNG output succeed without a bot wall.
  4. Run `brevity machine browse close <slug> --tab <id>`.

**Checklist**
- [x] Author `extension/read_page.js` and `extension/tests/read_page.test.js`
- [x] Implement `Brevity.*` actions and on-demand 4-second idle debugger detach in `extension/background.js`
- [x] Embed `read_page.js` in `browser_ext.rs`
- [x] Add `BrowserAction` proto messages, `brevityd` HTTP route, daemon handler, and 90-second `cdp_relay.rs` timeout
- [x] Add `brevity machine browse` CLI commands without changing `brevity machine browser`
- [x] Update `docs/how-to.md` and `README.md` and pass `ste-lint.py`
- [x] Run `cargo test --workspace`, `node --test`, and live read-only `x.com` verification

---

### Conventions (all phases)

- Follow [AGENTS.md](file:///home/malay/Code/brevity/AGENTS.md): **NO CODE COMMENTS AT ALL** in Rust, JS, HTML, CSS, TS, proto, or shell files. Line-1 shebang `#!...` in shell scripts is the only exception.
- Apply Ponytail at full intensity: minimal code, zero external JS packages, zero new Rust crates, reuse existing `BrowserBridge` framing and chunking.
- Write docs and responses in ASD-STE100 and lint changed docs with `python3 /home/malay/.agents/skills/asd-ste100/scripts/ste-lint.py`.
- Run `cargo test --workspace` (plus `node --test` in Phases 2 and 3, and `npm --prefix web run build` in Phase 1) before marking any phase done.
- **Contract freeze:** Extension settings keys (`humanize`, `dedicated_window`, `show_cursor`) freeze in Phase 1. `Brevity.*` action names, `BrowserActionRequest`/`BrowserActionResponse` proto fields, `POST /v1/machines/{machine}/browser/action`, and `brevity machine browse` CLI subcommands freeze in Phase 3. Update this spec before changing any frozen contract.

### Keeping this spec current

- Update the status marker on each phase heading (`—` -> `IN PROGRESS` -> `CODE DONE, VERIFICATION PENDING` -> `✅ DONE`) and tick checklist items as work completes.
- Update the plan to current truth. Add one brief deviation note only when behavior, scope, contracts, or phase boundaries change materially.
- Record only details that would surprise the next implementer after a phase lands. Skip details that the code states plainly.
- Park unresolved issues in Open Decisions instead of crossing phase boundaries without user approval.

---

## Open Decisions

- **Idle debugger detach delay (`4000 ms` default):** Detaching 4 seconds after the last `Brevity.*` input action keeps multi-step clicks fast. It also clears the Chromium infobar during page loads and reading. Adjust via a constant if testing shows flicker or late detach.
- **Dedicated Brevity window size (`1280 x 860` default):** Matches a standard laptop viewport so sites render desktop layouts cleanly. If the user resizes the Brevity window manually, Chrome remembers the size while the window stays open.
- **Follow-up in `assistant` repository:** After Phase 3 ships and releases, update `agents/_shared/skills/brevity-browser-cdp/SKILL.md` and `scout` scripts in `/home/malay/Code/assistant`. Switch `x_cdp_action.py`, `social-scout`, `x-profiler`, and `x-reply-drafter` to `brevity machine browse` for X workflows.

---

## Risks

- **Playwright main-world evaluation under `Runtime.enable` suppression:** Synthetic `Runtime.executionContextCreated` events backed by `Page.createIsolatedWorld` keep DOM queries and Playwright locators working without leaking `Runtime.enable`. Page-world globals (such as `window.__INITIAL_STATE__`) stay unreachable in an isolated world. Users can disable `Humanize CDP` in the popup when debugging page globals, and agents should prefer `Brevity.*` actions.
- **Wayland compositor focus steal on first Brevity window creation:** Some Linux Wayland compositors raise newly created browser windows even with `focused: false`. Mitigate by reusing one `brevityWindowId` for all subsequent tabs, restoring focus to the prior Chromium window when applicable, and offering the `Dedicated window` toggle in the popup.
- **X account-level or behavioral rate limits independent of CDP stealth:** Humanized pointer paths and zero `Runtime.enable` remove protocol and input-biometric tells. High daily request volume still triggers X `403` limits, so application budgets and spacing (such as `scout`'s `x_ops.py`) remain required.
- **DOM overlay fingerprinting on strict sites:** Even a closed Shadow DOM host on `document.documentElement` increases `document.documentElement.children.length` by one while active. Mitigate by keeping `Visual cursor` toggleable in the popup (zero injection when off) and removing the host immediately on detach.
- **Long `scrollRead` runs exceeding 90 seconds:** A caller requesting `steps: 15` with `dwell_max_ms: 8000` could exceed `90 s`. Clamp `steps <= 15` and `dwell_max_ms <= 6000` in `background.js`, and allow callers to pass `timeout_secs` up to `120` on `POST /v1/machines/{machine}/browser/action`.
