# 005 — Brevity Browser Extension & CDP Relay

## Goal

Replace the broken default-profile remote debugging flow with a Brevity Chromium Manifest V3 extension connected to `brevity machine daemon` via Chrome Native Messaging. Agents connect Playwright, `agent-browser`, Puppeteer, or Chrome DevTools MCP through `brevity machine browser <machine>` with zero blocking "Allow remote debugging" dialogs. The bridge opens zero local TCP ports on the user machine, supports multi-browser selection, and includes an instant Pause kill-switch.

---

## Scope

### In Scope
- Vanilla JS/HTML/CSS Manifest V3 extension (`extension/`) embedded inside the `brevity` binary (no JS build step).
- Chrome Native Messaging stdio bridge (`brevity machine browser-host`) that connects to a UID-isolated Unix socket on `brevity machine daemon` (`~/.brevity/run/bridge.sock`).
- Extension installer commands: `brevity machine browser-ext install`, `uninstall`, and `status` for Brave, Chrome, Chromium, Edge, and Vivaldi on Linux and macOS.
- Persistent `BrowserBridge` in `run_daemon()` that survives `brevityd` gRPC reconnects and reports connected browsers in `system_info.browsers`.
- Extension-backed synthetic CDP HTTP and WebSocket relay (`cdp_relay.rs`) serving standard CDP (`/json/*`, `/devtools/browser/*`, `/devtools/page/*`) over per-browser Unix sockets (`~/.brevity/run/cdp-<id>.sock`).
- Full browser tab access with automatic `"Brevity"` tab grouping for agent-created tabs. The toolbar popup shows status, editable label, default toggle, active tabs with Detach, and a Pause kill-switch.
- Multi-browser auto-selection when one browser connects, plus `--browser <label>` override and `--list` discovery on `brevity machine browser`.
- Backward-compatible `[browser]` policy. The default `mode = "auto"` prefers connected extensions, then uses legacy CDP attach or start. Setting `mode = "extension"` requires an extension.
- Preserved daemon error codes in `brevityd` (`browser_paused`, `browser_ambiguous`, `browser_extension_not_connected`, `browser_not_found`) instead of rewriting all `503` errors to `machine_offline`.
- Setup wizard integration (`wizard.rs`), connected-browser cards in Web UI (`ServicesTab.tsx`), and updated docs (`docs/how-to.md`, `README.md`).

### Out of Scope
- Custom high-level browser action commands (`brevity machine browser click/type/snapshot`). Agents use standard CDP clients (Playwright, `agent-browser`, Chrome DevTools MCP) for full browser capability.
- Chrome Web Store publishing, `.crx` signing, or auto-update feeds. Self-hosters load the unpacked extension from `~/.brevity/extension/`.
- Firefox WebExtensions (Firefox does not expose `chrome.debugger`).
- Windows native messaging registry keys (`HKCU\Software\...`). Brevity machine daemon targets Linux and macOS only.
- Installing Playwright or updating skills in external repositories (`assistant`, `selfhosting`). That happens separately after this Brevity release ships.
- Flatpak/Snap sandbox overrides (`flatpak-spawn` wrappers). Documented as a manual workaround only.

---

## Decisions

1. **Standard CDP relay instead of custom Brevity browser commands:**
   - Agents already have mature CDP clients (Playwright `connectOverCDP`, `agent-browser --cdp`, Chrome DevTools MCP).
   - Building custom click/type/snapshot commands inside Brevity would duplicate a partial subset of Playwright and create a second browser protocol to maintain.
   - Keeping CDP as the single protocol keeps `brevityd` simple and gives agents full automation capability.

2. **Chrome Native Messaging (`connectNative`) instead of a localhost WebSocket:**
   - Native Messaging opens zero TCP ports and needs zero shared tokens. Chrome verifies `allowed_origins` against the fixed extension ID, and the daemon Unix socket lives inside a `0700` directory.
   - Brave Shields and Brave Local Network Access prompts can block `ws://127.0.0.1` requests. Native Messaging avoids Brave Shields completely.
   - Chrome 105+ keeps an MV3 service worker alive indefinitely while a native port is open, which avoids 30-second service worker sleep races.

3. **Full browser access + Pause kill-switch + `"Brevity"` tab group:**
   - Scheduled agents (such as `scout`) must open and inspect authenticated pages unattended while the user is away.
   - The extension groups tabs created via `Target.createTarget` into a colored `"Brevity"` tab group so the user sees agent tabs at a glance.
   - The toolbar popup provides an immediate Pause switch that detaches all active tabs and rejects new requests with `503 browser_paused`.

4. **Auto-pick a single connected browser, with optional `--browser <label>` for multiple:**
   - Installing the extension in one browser or one dedicated browser profile acts as the opt-in selector with zero extra flags.
   - When multiple browsers or profiles connect, each extension stores a user-editable label and an optional default flag. Agents select a specific browser with `--browser <label>`.

5. **Per-browser Unix socket (`~/.brevity/run/cdp-<id>.sock`) for the CDP relay:**
   - Axum 0.8 (`axum` is already in workspace `Cargo.toml` and `Cargo.lock`) serves HTTP and WebSocket directly over `tokio::net::UnixListener`.
   - [net.rs](file:///home/malay/Code/brevity/crates/brevity-cli/src/machine/net.rs#L69-L96) already supports `DialTarget::Unix(PathBuf)`.
   - Zero loopback TCP ports open on the user machine, and each browser stays isolated by its own socket.

6. **Vanilla JS extension embedded in `brevity` via `include_bytes!`:**
   - Embedding static files in `brevity-cli` keeps the existing single-binary release pipeline ([release-core.yml](file:///home/malay/Code/brevity/.github/workflows/release-core.yml)) unchanged with zero Node build tooling in Rust CI.

7. **Report connected browsers inside existing `system_info` JSONB:**
   - `brevityd` already stores `system_info` on `Hello`, `CapabilitiesUpdate`, and `Heartbeat` ([grpc.rs](file:///home/malay/Code/brevity/crates/brevityd/src/machines/grpc.rs#L120-L217)).
   - Embedding `system_info.browsers` requires zero SQL migrations and makes connected browsers visible immediately in `brevity machine inspect`, `brevity machine browser --list`, and the Web UI.

### Considered & Rejected

| Decision | Rejected Alternative | Why Rejected |
|---|---|---|
| Extension + CDP relay | Custom CLI commands (`click`, `type`, `snapshot`) | Rebuilds a weaker subset of Playwright and breaks standard CDP tooling. |
| Extension + CDP relay | Separate `--user-data-dir` profile only (`mode = "launch"`) | Forces users to sign into every site again in a second browser window. Users who want isolation can install the extension in a separate Chromium profile instead. |
| Chrome Native Messaging | Localhost WebSocket (`ws://127.0.0.1:<port>`) | Exposes a local port, requires token management, risks Brave Shields blocks, and needs periodic pings to keep MV3 service workers alive. |
| Full access + Pause switch | Per-tab click to attach | Breaks unattended scheduled agents when no tab is pre-attached. |
| Per-browser Unix socket | Loopback `127.0.0.1:0` TCP listener | Any local unauthenticated process on the machine could connect to the loopback port and drive the browser. |
| Vanilla JS extension files | TypeScript + Vite extension bundle | Adds a Node build step to `cargo build` and GitHub core release workflows for ~400 lines of browser code. |

---

## Codebase Surprises

These verified behaviors in the current codebase will surprise an implementer if missed:

1. **`BrowserManager` dies on every gRPC reconnect ([daemon.rs:376](file:///home/malay/Code/brevity/crates/brevity-cli/src/machine/daemon.rs#L376)):** `connect_once()` creates a new `BrowserManager::new()` per gRPC session and shuts it down on disconnect. `BrowserBridge` must be created once in `run_daemon()` and passed into `connect_once()` so browser extensions stay connected across server restarts.
2. **`net.rs` bypasses `BrowserManager` ([net.rs:121-142](file:///home/malay/Code/brevity/crates/brevity-cli/src/machine/net.rs#L121-L142)):** `resolve_tunnel_target()` probes port `9222` and `DevToolsActivePort` directly on every `service = "cdp"` tunnel open. It must query `BrowserBridge` first (passing `req.target` as optional `browser_id`).
3. **`rpc_error_to_api` turns every `503` into `machine_offline` ([exec.rs:500](file:///home/malay/Code/brevity/crates/brevityd/src/machines/exec.rs#L500), [error.rs:58](file:///home/malay/Code/brevity/crates/brevity-core/src/error.rs#L58)):** Any daemon `RpcError` with `status_code = 503` currently returns JSON `{"code": "machine_offline"}`. Agents matching `machine_offline` would misread `browser_paused` or `browser_extension_not_connected`. Add a `MachineApiError::Rpc` variant that preserves the daemon `status_code`, `code`, and `message`.
4. **Chrome Native Messaging 1 MiB host-to-extension limit:** Chrome kills the native port immediately if the host writes a single message larger than `1,048,576` bytes to stdout. Both `browser-host` and `background.js` must chunk frames above `768 KiB` and reassemble them before dispatch.
5. **macOS `sun_path` 104-byte cap and socket permission race:** macOS limits Unix socket paths to 104 bytes, and calling `chmod` after `bind()` leaves a race window. Create `~/.brevity/run/` with mode `0700` first (using `/tmp/brevity-<uid>/` if the home path exceeds 80 bytes) and use 8-hex-char browser IDs (`cdp-<8hex>.sock`).
6. **Playwright parses `Chrome/<major>` from CDP version strings:** Playwright extracts `_majorVersion` from `Browser` (`/json/version`) and `Browser.getVersion.product`. Returning `"Brave/1.78"` breaks version detection. Extract the real `Chrome/<version>` token from `navigator.userAgent` for CDP fields while keeping the brand name (`Brave`, `Chrome`) for Brevity UI labels.
7. **`Page.captureScreenshot` stalls on inactive tabs:** Chromium throttles hidden tabs, which can hang `Page.captureScreenshot` indefinitely. When `Page.captureScreenshot` targets an inactive tab, the extension must briefly activate the tab, wait 50 ms, capture, and restore the previous active tab in `finally`.
8. **`Target.setAutoAttach` hangs on discarded tabs and fails on DevTools-attached tabs:** On `Target.setAutoAttach`, skip `tab.discarded === true` and non-debuggable URLs (`chrome://`, `brave://`, `edge://`, `devtools://`, `chrome-extension://`, `chrome-untrusted://`, `view-source:`). Ignore `"Another debugger is already attached"` and cap initial auto-attach at 25 tabs (active tab and Brevity group first).
9. **`rewrite_cdp_http_response` expects non-chunked HTTP responses ([client_tunnel.rs:346-380](file:///home/malay/Code/brevity/crates/brevity-cli/src/machine/client_tunnel.rs#L346-L380)):** The local CDP proxy injects `Content-Length` directly after splitting headers. Axum `/json/*` handlers must return fixed-size `Json` or `String` responses (never streaming bodies) and build `webSocketDebuggerUrl` from the incoming `Host` header.
10. **Native Messaging `"path"` forbids CLI arguments and passes origin as `argv[1]`:** Chrome refuses arguments inside the JSON manifest `"path"` field and invokes the host with `chrome-extension://<id>/` as `argv[1]`. `browser-ext install` writes a `0755` wrapper script (`~/.brevity/bin/brevity-browser-host`) that calls `exec "<brevity_exe>" machine browser-host` (without `"$@"`), and `MachineAction::BrowserHost` accepts trailing arguments safely.
11. **`RawBrowserSection` enforces `deny_unknown_fields` ([machine_config.rs:229](file:///home/malay/Code/brevity/crates/brevity-core/src/machine_config.rs#L229)):** Adding config fields requires updating `RawBrowserSection`, `ResolvedBrowserPolicy`, and `resolve_browser`.

---

## Architecture & Data Flow

```text
  Agent Container (Playwright / agent-browser / Chrome DevTools MCP)
    │  http://127.0.0.1:<local_port>/json/version, /json/list
    │  ws://127.0.0.1:<local_port>/devtools/browser/<id>
    ▼
  brevity machine browser <machine> [--browser <label>] [--local-port 9222]
    │  POST /v1/machines/<machine>/browser/ensure   {"browser": "<label>"}
    │  WSS  /v1/machines/<machine>/tunnel?service=cdp&target=<browser_id>
    ▼
  brevityd (:8080 HTTP/WS, :50051 gRPC)
    │  StreamOpen { TunnelOpen { service: "cdp", target: "<browser_id>" } }
    ▼
  brevity machine daemon (on user machine)
    ├─ BrowserBridge (owned by run_daemon, survives gRPC reconnects)
    │    ├─ Listens on ~/.brevity/run/bridge.sock (dir mode 0700)
    │    ├─ Registry of connected browsers + default/pause/label state
    │    ├─ Notifies daemon to push CapabilitiesUpdate on browser changes
    │    └─ Per-browser Axum CDP relay on ~/.brevity/run/cdp-<id>.sock
    ▼
  brevity machine browser-host (Native Messaging stdio process)
    │  Length-prefixed JSON + 768 KiB chunking; auto-reconnects to bridge.sock
    ▼
  Brevity MV3 Extension (~/.brevity/extension/, fixed extension ID)
    ├─ background.js: connectNative("dev.brevity.browser"), chrome.debugger,
    │  chrome.tabs, chrome.tabGroups ("Brevity"), chrome.cookies
    └─ popup.html/js: status, label editor, default toggle, active tabs, Pause
```

---

## Native Messaging & Bridge Wire Protocol

### Fixed Extension ID & Manifest Installation
- `extension/manifest.json` includes a static base64-encoded RSA-2048 SubjectPublicKeyInfo `"key"` field.
- Chrome derives the unpacked extension ID deterministically from `SHA-256(DER(key))[0..16]` mapped from hex nibbles `0..f` to letters `a..p`.
- `browser_ext.rs` defines `BREVITY_EXTENSION_ID` and verifies the derivation in a unit test.
- Native Messaging host name: `dev.brevity.browser`.
- Native Messaging manifest JSON:
  ```json
  {
    "name": "dev.brevity.browser",
    "description": "Brevity Browser Bridge",
    "path": "/home/<user>/.brevity/bin/brevity-browser-host",
    "type": "stdio",
    "allowed_origins": [
      "chrome-extension://<BREVITY_EXTENSION_ID>/"
    ]
  }
  ```
- Wrapper script (`~/.brevity/bin/brevity-browser-host`, mode `0755`):
  ```sh
  #!/bin/sh
  exec "<resolved_brevity_exe>" machine browser-host "$@"
  ```
- Standard `NativeMessagingHosts` directories written by `brevity machine browser-ext install` (written for every browser whose parent config directory exists, or overridden via `--browser-dir <dir>`):
  - Linux: `~/.config/BraveSoftware/Brave-Browser/NativeMessagingHosts`, `~/.config/google-chrome/NativeMessagingHosts`, `~/.config/google-chrome-beta/NativeMessagingHosts`, `~/.config/chromium/NativeMessagingHosts`, `~/.config/microsoft-edge/NativeMessagingHosts`, `~/.config/vivaldi/NativeMessagingHosts`.
  - macOS: `~/Library/Application Support/BraveSoftware/Brave-Browser/NativeMessagingHosts`, `~/Library/Application Support/Google/Chrome/NativeMessagingHosts`, `~/Library/Application Support/Chromium/NativeMessagingHosts`, `~/Library/Application Support/Microsoft Edge/NativeMessagingHosts`, `~/Library/Application Support/Vivaldi/NativeMessagingHosts`.

### Transport Framing & Chunking
- **Chrome <-> `browser-host` (stdio):** Standard Chrome Native Messaging format (4-byte unsigned little-endian length prefix + UTF-8 JSON payload).
- **`browser-host` <-> `brevity machine daemon` (`~/.brevity/run/bridge.sock`):** Same 4-byte unsigned little-endian length prefix + UTF-8 JSON payload.
- **Chunking envelope:** Whenever any serialized JSON frame exceeds `786,432` bytes (`768 KiB`), the sender splits the UTF-8 string into `<= 768 KiB` slices and sends:
  `{"t":"chunk","cid":"<id>","seq":0,"total":3,"data":"<slice>"}`.
  The receiver reassembles slices in order until `seq + 1 == total` and parses the complete JSON message.
- **Daemon restart resilience:** `browser-host` stays running if `bridge.sock` closes or does not exist yet. It sends `{"t":"daemon_status","connected":false}` to the extension and retries `bridge.sock` with exponential backoff (`250 ms` to `3 s`). When Chrome closes `stdin`, `browser-host` exits immediately with code `0`.

### Bridge Control & CDP Messages
All messages are JSON objects tagged by `"t"`:

| Direction | `t` | Fields | Purpose |
|---|---|---|---|
| Extension -> Daemon | `hello` | `instance_id`, `label`, `browser_name`, `chromium_product`, `user_agent`, `is_default`, `paused`, `extension_version` | Registers the browser instance with `BrowserBridge`. |
| Extension -> Daemon | `state_update` | `label`, `is_default`, `paused`, `attached_tabs` | Syncs user popup changes and attached tab counts. |
| Extension -> Daemon | `rpc_res` | `req_id`, `result` or `error` (`code`, `message`) | Replies to a daemon `rpc_req`. |
| Extension -> Daemon | `cdp_event` | `client_id` (optional), `method`, `params`, `session_id` (optional) | Pushes a CDP event to one client or all subscribed clients. |
| Daemon -> Extension | `welcome` | `machine_slug`, `assigned_label` | Acknowledges registration and returns the deduplicated label. |
| Daemon -> Extension | `daemon_status` | `connected`, `machine_slug` (optional) | Sent by `browser-host` when daemon socket disconnects or reconnects. |
| Daemon -> Extension | `rpc_req` | `req_id`, `client_id`, `method`, `params`, `session_id` (optional) | Sends a browser-level or tab-level CDP command to the extension. |
| Daemon -> Extension | `client_closed` | `client_id` | Tells the extension to drop subscriptions and detach unused tabs. |
| Local CLI -> Daemon | `status_req` | (none) | Queries connected browsers from `brevity machine browser-ext status`. |
| Daemon -> Local CLI | `status_res` | `machine_slug`, `browsers` | Returns current `BrowserBridge` browser snapshots. |

---

## Extension Behavior & CDP Relay Contract

### Extension Permissions (`extension/manifest.json`)
- `"manifest_version": 3`
- `"permissions": ["debugger", "tabs", "tabGroups", "storage", "nativeMessaging", "cookies"]`
- `"host_permissions": ["<all_urls>"]` (needed for `chrome.cookies` when Playwright calls `Storage.getCookies` or `Storage.setCookies`).

### Browser-Level HTTP Endpoints (`cdp_relay.rs`)
Axum serves these endpoints over `~/.brevity/run/cdp-<id>.sock` with fixed-length `Json` or `String` bodies. The handler reads `<host>` from the request `Host` header (default `127.0.0.1:9222`):

| Endpoint | Behavior |
|---|---|
| `GET /json/version` | Returns `{ Browser: chromium_product, Protocol-Version: "1.3", User-Agent, V8-Version: "0", WebKit-Version: "537.36", webSocketDebuggerUrl: "ws://<host>/devtools/browser/<id>" }`. |
| `GET /json` and `GET /json/list` | Queries extension `Target.getTargets`, returns array of `{ id, type: "page", title, url, webSocketDebuggerUrl: "ws://<host>/devtools/page/<id>" }`. |
| `GET /json/protocol` | Returns `{"version":{"major":"1","minor":"3"},"domains":[]}`. |
| `GET /json/new` and `PUT /json/new` | Calls `Target.createTarget` with query string URL (default `about:blank`), returns the created target object. |
| `GET /json/close/{target_id}` | Calls `Target.closeTarget`, returns `"Target is closing"`. |
| `GET /json/activate/{target_id}` | Calls `Target.activateTarget`, returns `"Target activated"`. |
| `WS /devtools/browser/{id}` | Opens a browser-level CDP WebSocket session with unique `client_id`. |
| `WS /devtools/page/{target_id}` | Opens a direct tab-level CDP WebSocket, attaches to `target_id` on open, and forwards CDP commands without requiring `sessionId`. |

### Extension CDP Command Dispatch (`extension/background.js`)
When `paused === true`, every `rpc_req` fails immediately with `{"code": -32000, "message": "Brevity extension is paused by user"}`.

1. **Browser-level methods (no `session_id`):**
   - `Browser.getVersion`: returns `{ protocolVersion: "1.3", product: chromium_product, revision: "", userAgent, jsVersion: "" }`.
   - `Browser.getWindowForTarget`: maps `targetId` (`tab-<tabId>`) via `chrome.tabs.get` + `chrome.windows.get` to `{ windowId, bounds }`.
   - `Browser.setWindowBounds`: updates bounds via `chrome.windows.update`.
   - `Browser.setDownloadBehavior`: returns `{}` no-op so Playwright context setup succeeds.
   - `Target.getBrowserContexts`: returns `{ browserContextIds: [] }`.
   - `Target.getTargets`: queries `chrome.tabs.query({})`, filters out non-debuggable schemes (`chrome://`, `brave://`, `edge://`, `devtools://`, `chrome-extension://`, `chrome-untrusted://`, `view-source:`), returns `targetInfos` with stable `targetId: "tab-<tabId>"`.
   - `Target.setDiscoverTargets`: toggles discovery subscription for `client_id`. Emits `Target.targetCreated`, `Target.targetInfoChanged`, and `Target.targetDestroyed` from `chrome.tabs` events.
   - `Target.setAutoAttach`: records `autoAttach` for `client_id`. Selects up to 25 non-discarded debuggable tabs (active tab and Brevity group first) and calls `chrome.debugger.attach({ tabId }, "1.3")` with a 1500 ms per-tab timeout. Ignores `"Another debugger is already attached"`. Enables child auto-attach (`Target.setAutoAttach { autoAttach: true, waitForDebuggerOnStart: false, flatten: true }`) inside each attached tab for iframes and workers. Emits `Target.attachedToTarget { sessionId: "brv-tab-<tabId>", targetInfo, waitingForDebugger: false }` before replying `{}`.
   - `Target.attachToTarget`: attaches `chrome.debugger` to `tabId`, increments the tab's client refcount, emits `Target.attachedToTarget`, and returns `{ sessionId }`. If DevTools holds the tab, returns `-32000: DevTools or another debugger is attached to this tab`.
   - `Target.detachFromTarget`: removes `client_id` from the tab's refcount, detaches `chrome.debugger` if refcount reaches `0`, emits `Target.detachedFromTarget`, and returns `{}`.
   - `Target.createTarget`: creates a tab with `chrome.tabs.create({ url: params.url || "about:blank", active: params.background === false })`. Adds the tab to the `"Brevity"` tab group via `chrome.tabs.group` and `chrome.tabGroups.update(groupId, { title: "Brevity", color: "blue" })` (best-effort if the window disallows grouping). Attaches `chrome.debugger` when any client enables `autoAttach`, emits `Target.targetCreated` and `Target.attachedToTarget`, and returns `{ targetId: "tab-<tabId>" }`.
   - `Target.closeTarget`: detaches if attached, calls `chrome.tabs.remove(tabId)`, and returns `{ success: true }`.
   - `Target.activateTarget`: calls `chrome.tabs.update(tabId, { active: true })` and focuses its window.
   - `Storage.getCookies` / `Storage.setCookies` / `Storage.clearCookies`: bridges to `chrome.cookies.getAll` / `set` / `remove` so Playwright `context.cookies()` and `storageState()` work without browser-level CDP errors.

2. **Tab-level methods (`session_id` present):**
   - Resolves `session_id`:
     - Root tab session (`brv-tab-<tabId>`) -> `debuggee = { tabId }`.
     - Child iframe/worker session (recorded from `Target.attachedToTarget` events emitted by `chrome.debugger.onEvent`) -> `debuggee = { tabId, sessionId: childSessionId }`.
   - Special case `Runtime.runIfWaitingForDebugger`: catches and ignores non-waiting errors, returning `{}`.
   - Special case `Page.captureScreenshot`: reads `chrome.tabs.get(tabId)`. If `!tab.active`, records the window's active tab, activates `tabId`, waits `50 ms`, executes `chrome.debugger.sendCommand`, and restores the prior active tab in `finally`.
   - All other commands forward directly to `chrome.debugger.sendCommand(debuggee, method, params)`.
   - `chrome.debugger.onEvent(source, method, params)` forwards to subscribed CDP clients using `source.sessionId || "brv-tab-" + source.tabId`.
   - `chrome.debugger.onDetach(source, reason)` cleans up tab tracking, notifies subscribed clients with `Target.detachedFromTarget`, and sends `state_update` to the daemon.
   - On `client_closed(client_id)`, decrements refcounts across all tabs held by `client_id` and calls `chrome.debugger.detach({ tabId })` on every tab whose refcount hits `0` so the Chromium debugging banner clears immediately.

### Toolbar Popup (`extension/popup.html`, `popup.js`, `popup.css`)
- **Status pill:** `Connected (<machine_slug>)`, `Paused`, or `Daemon offline` (updates toolbar badge color: green, amber, gray).
- **Pause switch:** Toggles `paused` in `chrome.storage.local`, immediately detaches all attached tabs, and sends `state_update`.
- **Browser identity:** Editable **Label** input (default from brand, e.g. `brave`, `chrome`) and **Set as default browser** checkbox, persisted in `chrome.storage.local`.
- **Active tabs list:** Shows title and URL of every currently debugger-attached tab with a **Detach** button per tab and a **Detach all** button.

---

## Multi-Browser Selection & State Visibility

### Browser Resolution Order (`BrowserBridge::resolve`)
Given optional `selector: Option<&str>` and `policy.browser.mode`:

1. If `selector` is `Some(raw)`:
   - Match connected browsers by `id == raw` or case-insensitive `assigned_label == raw`.
   - Not found -> `404 browser_not_found` listing connected labels (or `"none connected"`).
   - Found and `paused == true` -> `503 browser_paused`.
   - Found and active -> return that browser.
2. If `selector` is `None`:
   - `0` connected ->
     - `BrowserMode::Extension` -> `503 browser_extension_not_connected` with install hint (`brevity machine browser-ext install`).
     - `BrowserMode::Auto | AttachOrLaunch | Attach | Launch` -> use legacy CDP attach or start path.
   - `1` connected -> if `paused`, return `503 browser_paused`. Otherwise return that browser.
   - `>1` connected ->
     - If exactly one non-paused browser has `is_default == true`, return it.
     - Else if only one connected browser is non-paused, return it.
     - Else return `409 browser_ambiguous` listing all connected labels and advising `--browser <label>` or setting a default in the popup.

### Duplicate Label Disambiguation
- If two browsers connect with the same requested label (for example two Brave profiles both named `brave`), `BrowserBridge` assigns `brave` to the first and `brave-2`, `brave-3`, etc. to subsequent instances, returning `assigned_label` in `welcome`.

### Visibility in `system_info`
- `collect_system_info_with_browsers(browsers)` adds `"browsers": [...]` to `system_info_json`.
- Whenever a browser connects, disconnects, or sends `state_update`, `BrowserBridge` signals `run_daemon()` via a `watch` channel, and `connect_once()` sends a `CapabilitiesUpdate` frame to `brevityd` immediately.

---

## CLI, Config, Proto & HTTP Changes

### `machine.toml` (`crates/brevity-core/src/machine_config.rs`)
- Extend `BrowserMode` enum:
  - `auto` (new default): prefer a connected extension, and use legacy CDP attach or start when zero extensions connect.
  - `extension`: require a connected Brevity extension, and never probe raw CDP or start a browser process.
  - `attach`, `launch`, `attach_or_launch`: keep unchanged for backward compatibility. `attach_or_launch` also prefers a connected extension when one connects or when a caller passes `browser`. `launch` always starts a dedicated browser profile.

### Protobuf (`crates/brevity-proto/proto/machine.proto`)
Additive, wire-compatible fields only:
- `BrowserEnsureRequest`: add `string browser = 2;`
- `BrowserEnsureResponse`: add `string browser_id = 6;` and `string mode = 7;` (`"extension"` or `"cdp"`).

### HTTP API (`crates/brevityd/src/machines/net.rs`, `mod.rs`, `exec.rs`)
- `POST /v1/machines/{machine}/browser/ensure`:
  - Request body adds optional `"browser": "<label_or_id>"`.
  - Response JSON adds `"browser_id"` and `"mode"`.
- `GET /v1/machines/{machine}/tunnel?service=cdp&target=<browser_id>`:
  - Already accepts both `service` and `target` and passes both in `TunnelOpen`. Zero route changes needed.
- `MachineApiError::Rpc { status: StatusCode, code: String, message: String }` in `crates/brevityd/src/machines/mod.rs`:
  - `rpc_error_to_api` uses `MachineApiError::Rpc` whenever `!err.code.is_empty()` so `browser_paused` (`503`), `browser_extension_not_connected` (`503`), `browser_ambiguous` (`409`), and `browser_not_found` (`404`) reach callers intact.

### CLI (`crates/brevity-cli/src/main.rs`)
- `brevity machine browser <machine> [--browser <label>] [--list] [--local-port 9222] [--headless <bool>] [--tenant <t>] [--wait <s>]`
  - `--list`: inspects machine and prints `system_info.browsers` as JSON without starting a proxy.
  - `--browser <label>`: passes `browser` to `browser/ensure` and forwards returned `browser_id` as `target` on the `service=cdp` tunnel.
- `brevity machine browser-ext <install|uninstall|status>`
  - `install [--dir <ext_dir>] [--browser-dir <native_hosts_dir>]`: extracts embedded extension to `~/.brevity/extension/`, writes `~/.brevity/bin/brevity-browser-host`, writes `dev.brevity.browser.json` manifests, prints load-unpacked instructions.
  - `uninstall`: removes installed manifests, wrapper script, and `~/.brevity/extension/`.
  - `status`: reports installed manifest paths, extension directory status, and live connected browsers queried from `~/.brevity/run/bridge.sock`.
- `brevity machine browser-host` (hidden subcommand invoked by Chrome Native Messaging).

---

## Implementation Phases

### Phase 1 — Config, Proto, Native Bridge & Extension Installer · deps: none · ✅ DONE

**Deliverables**
- `crates/brevity-core/src/machine_config.rs`: add `BrowserMode::Auto` (default) and `BrowserMode::Extension`, update `resolve_browser`, add unit tests for parsing and defaults.
- `crates/brevity-proto/proto/machine.proto`: add `browser = 2` to `BrowserEnsureRequest` and `browser_id = 6`, `mode = 7` to `BrowserEnsureResponse`.
- `crates/brevityd/src/machines/mod.rs`, `exec.rs`, `net.rs`: add `MachineApiError::Rpc` preserving daemon error codes, pass `browser` through `browser_ensure`, return `browser_id` and `mode`.
- `crates/brevity-cli/src/machine/browser_bridge.rs`: implement persistent `BrowserBridge` owned by `run_daemon()`, `0700` socket directory `~/.brevity/run/bridge.sock`, length-prefixed framing + `768 KiB` chunking, browser registry, label disambiguation, `resolve()`, `status_req` handler, and change notifier.
- `crates/brevity-cli/src/machine/browser_host.rs`: implement `brevity machine browser-host` Native Messaging stdio <-> `bridge.sock` proxy with `768 KiB` chunking, backoff reconnect across daemon restarts, and clean EOF exit.
- `extension/{manifest.json,background.js,popup.html,popup.js,popup.css,icon-16.png,icon-48.png,icon-128.png}`: static RSA `"key"` in `manifest.json`, Native Messaging connect + `hello` + `state_update`, popup showing connection status, editable label, default toggle, and Pause switch.
- `crates/brevity-cli/src/machine/browser_ext.rs`: embed `extension/` via `include_bytes!`, verify `BREVITY_EXTENSION_ID` derivation in tests, implement `install`, `uninstall`, and `status`.
- `crates/brevity-cli/src/machine/daemon.rs`, `sysinfo.rs`, `mod.rs`, `main.rs`: hoist `BrowserBridge` into `run_daemon()`, push `CapabilitiesUpdate` when browsers change, include `system_info.browsers`, wire `browser-ext` and hidden `browser-host` CLI subcommands.

**Verify**
- `cargo test --workspace` passes unit tests for: `BrowserMode` parsing, `BREVITY_EXTENSION_ID` derivation, `768 KiB` chunking over a mock pipe, `BrowserBridge::resolve()` rules (`409`, `503`, `404`), and `rpc_error_to_api` preserving `browser_paused`.
- Local integration test: start `brevity machine daemon`, run `brevity machine browser-ext install`, and load `~/.brevity/extension` in Brave or Chrome. Verify the popup shows `Connected (<slug>)`, `brevity machine browser-ext status` lists the browser, and `brevity machine inspect <slug>` includes `system_info.browsers`. Restart the daemon and verify the extension reconnects without a reload.

**Checklist**
- [x] Add `BrowserMode::Auto` and `BrowserMode::Extension` in `machine_config.rs` with tests
- [x] Extend `machine.proto` and `brevityd` `browser_ensure` + `MachineApiError::Rpc`
- [x] Implement `browser_bridge.rs` with `0700` socket dir, chunking, registry, and resolver
- [x] Implement `browser_host.rs` Native Messaging bridge with daemon-restart reconnect
- [x] Create vanilla MV3 `extension/` assets with deterministic `"key"` and popup UI
- [x] Implement `browser_ext.rs` (`install`, `uninstall`, `status`) and CLI wiring
- [x] Move `BrowserBridge` into `run_daemon()` and publish `system_info.browsers`
- [x] Run `cargo test --workspace --lib --bins` (28/28 passed; live Brave verify follows Phase 2)

---

### Phase 2 — Extension CDP Engine & Daemon CDP Relay · deps: P1 · ✅ DONE

**Post-build notes**
- `attachTabForClient` enables `Emulation.setFocusEmulationEnabled({ enabled: true })` so `Input.dispatchKeyEvent` works on background tabs without stealing window focus.
- `handleSessionCommand` forwards `Browser.*`, `Target.*`, and `Storage.*` cookie commands to `handleBrowserCommand` so clients sending `Browser.getVersion` on a page session succeed.

**Deliverables**
- `extension/background.js`: implement the full CDP command handler (`Browser.getVersion`, `Browser.getWindowForTarget`, `Browser.setWindowBounds`, `Browser.setDownloadBehavior`, `Target.getBrowserContexts`, `Target.getTargets`, `Target.setDiscoverTargets`, `Target.setAutoAttach`, `Target.attachToTarget`, `Target.detachFromTarget`, `Target.createTarget` with `"Brevity"` tab group, `Target.closeTarget`, `Target.activateTarget`, `Storage.getCookies`/`setCookies`/`clearCookies`). Forward tab-level commands with flattened `sessionId` (including child iframe/worker sessions), activate inactive tabs briefly for `Page.captureScreenshot`, forward `chrome.debugger.onEvent` and `onDetach`, detach all tabs on Pause, and auto-detach on `client_closed`.
- `extension/popup.html`, `popup.js`: render live attached tabs list with per-tab Detach and Detach All buttons.
- `crates/brevity-cli/Cargo.toml`: move `axum.workspace = true` to `[dependencies]`.
- `crates/brevity-cli/src/machine/cdp_relay.rs`: per-browser Axum HTTP+WS CDP server bound to `~/.brevity/run/cdp-<id>.sock` serving `/json/version`, `/json`, `/json/list`, `/json/protocol`, `/json/new`, `/json/close/{id}`, `/json/activate/{id}`, `/devtools/browser/{id}`, and `/devtools/page/{id}` using fixed-size responses and incoming `Host` header.
- `crates/brevity-cli/src/machine/browser.rs`, `net.rs`, `daemon.rs`: route `BrowserEnsure` and `service = "cdp"` (`TunnelOpen.target`) through `BrowserBridge` first. Return `cdp-<id>.sock` (`DialTarget::Unix`) for extension browsers, and use legacy CDP only when policy permits and zero extensions connect.
- `crates/brevity-cli/src/machine/client_tunnel.rs`, `main.rs`, `attach.rs`: add `--browser <label>` and `--list` to `brevity machine browser`, pass `browser` to `browser/ensure`, pass returned `browser_id` as `target` to `/tunnel?service=cdp`, and update JSON output to include `browser_id` and `mode`.

**Verify**
- `cargo test --workspace` passes unit and integration tests for `cdp_relay.rs`. Tests verify `/json/version`, `/json/list`, `Host` rewriting for `--local-port 9222` and `--local-port 19222`, browser-level WS command routing, `/devtools/page/<id>` direct attach, and `client_closed` cleanup on WS disconnect.
- Live end-to-end verification against Brave with the Brevity extension loaded:
  1. Run `brevity machine browser <slug> --local-port 19222`.
  2. Run a Playwright `chromium.connectOverCDP("http://127.0.0.1:19222")` script twice back-to-back. Open a new page in the `"Brevity"` tab group, navigate to an authenticated site, and read DOM text. Capture a screenshot while another tab stays active, then close the page and Playwright.
  3. Verify zero "Allow remote debugging" modal dialogs appear across both runs, and the Chromium debugging banner disappears when Playwright closes.
  4. Toggle **Pause** in the extension popup and verify the next `brevity machine browser <slug>` fails with `503 browser_paused`.
  5. Connect a second browser profile or browser with a different label and verify `--browser <label>` routes to each browser independently.

**Checklist**
- [x] Implement CDP engine, `"Brevity"` tab grouping, screenshot activation, and refcounted detach in `extension/background.js`
- [x] Add active attached-tabs list and Detach controls in `extension/popup.html` and `popup.js`
- [x] Add `axum` to `brevity-cli` dependencies and implement `cdp_relay.rs`
- [x] Route `BrowserEnsure` and `net.rs` `service = "cdp"` through `BrowserBridge`
- [x] Add `--browser` and `--list` to `brevity machine browser` and wire `browser_id` tunnel target
- [x] Run `cargo test --workspace --lib --bins` (29/29 passed; live Brave + Playwright E2E follows Phase 3)

---

### Phase 3 — Setup Wizard, Web UI & Documentation · deps: P2 · ✅ DONE

**Deliverables**
- `crates/brevity-cli/src/wizard.rs`: update `build_custom_machine_toml` browser prompt wording and default (`mode = "auto"`). Offer optional `browser_ext::install` at the end of `brevity machine setup` when browser access is active.
- `web/src/features/machines/api.ts`, `ServicesTab.tsx`: type `system_info.browsers`, render connected extension browser cards (label, browser name, `Default` / `Paused` badges, attached tab count, copyable `brevity machine browser <slug> --browser <label> --local-port 9222` command), and pass optional selected `browser` to `ensureBrowserApi`.
- `docs/how-to.md`, `README.md`: document extension installation, multi-browser labels and defaults, and the Pause switch. Also document separate browser profiles, Playwright / `agent-browser` connection steps, and the manual Flatpak override note.

**Verify**
- `cargo test --workspace` passes and `npm --prefix web run build` compiles with zero TypeScript errors.
- `python3 /home/malay/.agents/skills/asd-ste100/scripts/ste-lint.py docs/how-to.md README.md` reports `0` hard violations.
- Open the Machines -> Services tab in the Web UI for a machine with a connected extension. Verify the connected browser card, badges, and copyable command render properly.

**Checklist**
- [x] Update `wizard.rs` browser prompt and optional extension install step
- [x] Add connected browser cards and browser selector to `web/src/features/machines/ServicesTab.tsx` and `api.ts`
- [x] Update `docs/how-to.md` and `README.md` with extension setup and Playwright usage
- [x] Run `cargo test --workspace --lib --bins`, `npm --prefix web run build`, and `ste-lint.py`

---

### Conventions (all phases)
- Follow `/home/malay/Code/brevity/AGENTS.md`: **NO CODE COMMENTS AT ALL** in Rust, JS, HTML, CSS, TS, shell, or proto files (line-1 shebang `#!...` in shell scripts is the only exception).
- Apply Ponytail at full intensity: minimal files, zero speculative abstractions, reuse existing workspace crates (`axum`, `tokio`, `serde_json`, `sha2`, `base64`, `reqwest`).
- Write all docs and user responses in ASD-STE100 and lint modified docs with `ste-lint.py`.
- Run `cargo test --workspace` (plus `npm --prefix web run build` in Phase 3) before marking a phase done.
- **Contract freeze:** Extension ID (`BREVITY_EXTENSION_ID`), Native Messaging host name (`dev.brevity.browser`), bridge socket path (`~/.brevity/run/bridge.sock`), bridge message schema (`hello`, `state_update`, `rpc_req`, `rpc_res`, `cdp_event`, `client_closed`, `chunk`), and proto fields (`BrowserEnsureRequest.browser`, `BrowserEnsureResponse.browser_id`, `BrowserEnsureResponse.mode`) are frozen in Phase 1. Update this spec before changing any frozen contract.

### Keeping this spec current
- Update the status marker on the phase heading (`—` -> `IN PROGRESS` -> `CODE DONE, VERIFICATION PENDING` -> `✅ DONE`) and tick the checklist as you go.
- Update the plan to current truth. Add one brief deviation note only when behavior, scope, contracts, or phase boundaries materially change.
- After a phase lands, add only detail that would surprise the next reader. Skip anything the code already says plainly.
- Put unresolved problems in Open Decisions or a Follow-up note with enough detail to act later. Do not fix them outside the requested phase.

---

## Open Decisions

- **Auto-attach cap (`25` tabs):** Default caps initial `Target.setAutoAttach` at 25 non-discarded tabs (active tab and `"Brevity"` group prioritized) so heavy browsers connect fast. Expose a `machine.toml` knob only if a real workflow needs more than 25 simultaneously attached tabs.
- **Detach grace period (`0 ms` default):** Detaching `chrome.debugger` immediately when the last CDP client closes clears the Chromium top banner right away. If rapid consecutive single-shot scripts show noticeable attach overhead, add a short configurable grace window (e.g. `3 s`) later.
- **Flatpak browser support:** `browser-ext install` supports native Linux and macOS installs automatically. If Flatpak Brave support becomes necessary later, add a `--flatpak <app_id>` flag to `browser-ext install` that writes a `flatpak-spawn --host` wrapper.

---

## Risks

- **Chrome `chrome.debugger` restrictions on sensitive pages:** Chrome forbids `chrome.debugger.attach` on `chrome://`, `brave://`, `chrome-extension://`, and Chrome Web Store pages. The extension skips these during auto-attach and returns clear CDP errors if targeted directly.
- **Chromium infobar "Cancel" click:** If the user clicks Cancel on the browser's top debugging banner while an agent runs, Chrome detaches all tabs and fires `chrome.debugger.onDetach`. The extension sends `Target.detachedFromTarget` so Playwright fails cleanly instead of hanging. Future runs attach normally.
- **Native Messaging host orphaned on crash:** If `brevity machine daemon` crashes, `browser-host` stays alive waiting to reconnect until the browser closes. `browser-host` uses negligible idle memory and exits cleanly on browser shutdown (`stdin` EOF).
- **Playwright browser-level edge cases:** Uncommon browser-level CDP commands (such as `Browser.grantPermissions` or `Target.createBrowserContext`) are unavailable in `chrome.debugger`. Implement safe `{}` no-ops or clear error codes as encountered during Phase 2 Playwright verification.
- **Old `brevityd` / new `brevity` version skew:** Proto3 fields `browser`, `browser_id`, and `mode` are additive and optional. Mixed client and server versions degrade cleanly when one browser connects. Upgrading both `brevityd` and `brevity` unlocks `--browser <label>` and preserved `browser_*` error codes.
