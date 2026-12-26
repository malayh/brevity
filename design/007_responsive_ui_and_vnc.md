# 007 — Responsive Web UI & Mobile Fullscreen VNC

## Goal

Make the Brevity Web UI (`web/`) usable on phones, tablets, and narrow laptop windows without degrading desktop density. Add zero-reconnect fullscreen VNC with mobile controls (`Fit` and `1:1` zoom, `Trackpad` and `Direct` touch modes, virtual keyboard, sticky keys, and inline clipboard). Operators can then control `1920x1080` remote desktops from any screen size.

---

## Scope

### In Scope

- Global mobile viewport fixes in [index.html](file:///home/malay/Code/brevity/web/index.html), [app.css](file:///home/malay/Code/brevity/web/src/styles/app.css), [AppShell.tsx](file:///home/malay/Code/brevity/web/src/components/AppShell.tsx), [App.tsx](file:///home/malay/Code/brevity/web/src/App.tsx), [LoginPage.tsx](file:///home/malay/Code/brevity/web/src/pages/LoginPage.tsx), and [OverviewPage.tsx](file:///home/malay/Code/brevity/web/src/pages/OverviewPage.tsx).
- Shared responsive primitives: `useMediaQuery` / `useIsDesktop` / `useIsCoarsePointer`, `SheetContent` bottom variant and full-width mobile sizing, viewport-clamped `PopoverContent` and `ToastProvider`, and `dvh`-based `DialogContent`.
- Fullscreen VNC viewer and mobile interaction layer in [VncCanvas.tsx](file:///home/malay/Code/brevity/web/src/features/machines/VncCanvas.tsx), [ScreenTab.tsx](file:///home/malay/Code/brevity/web/src/features/machines/ScreenTab.tsx), [novnc.d.ts](file:///home/malay/Code/brevity/web/src/types/novnc.d.ts), and a new pure helper module `web/src/features/machines/vncInput.ts`.
- Master-detail navigation and slide-over fleet drawer in [MachinesPage.tsx](file:///home/malay/Code/brevity/web/src/features/machines/MachinesPage.tsx), mobile extra-key bar and soft-keyboard resize handling in [TerminalTab.tsx](file:///home/malay/Code/brevity/web/src/features/machines/TerminalTab.tsx), and overflow fixes in [OverviewTab.tsx](file:///home/malay/Code/brevity/web/src/features/machines/OverviewTab.tsx), [ServicesTab.tsx](file:///home/malay/Code/brevity/web/src/features/machines/ServicesTab.tsx), and [JoinTokensPanel.tsx](file:///home/malay/Code/brevity/web/src/features/machines/JoinTokensPanel.tsx).
- Slide-over navigation drawers and full-screen on-demand previews on narrow screens for [FilesPage.tsx](file:///home/malay/Code/brevity/web/src/features/files/FilesPage.tsx), [MachineFilesTab.tsx](file:///home/malay/Code/brevity/web/src/features/machines/MachineFilesTab.tsx), [BlobsPage.tsx](file:///home/malay/Code/brevity/web/src/features/blobs/BlobsPage.tsx), [FilePreviewEditor.tsx](file:///home/malay/Code/brevity/web/src/components/files/FilePreviewEditor.tsx), and [MonacoCodeEditor.tsx](file:///home/malay/Code/brevity/web/src/components/MonacoCodeEditor.tsx).
- Responsive database workspaces across `web/src/features/db/`. Include schema and saved-query drawers, compact toolbars, sticky row-drawer column, mobile calendar agenda view, kanban snap scrolling, ERD fit-to-screen zoom, and mobile-safe modals.

### Out of Scope

- Backend changes in `brevityd` or `brevity-cli`. All existing HTTP, WebSocket, and VNC contracts remain unchanged.
- PWA service workers, offline caching, push notifications, or native mobile app wrappers.
- Remote VNC resolution resizing (`rfb.resizeSession`). Remote hosts such as `vd1` lock `Xvnc` at `1920x1080` with `-AcceptSetDesktopSize=0` for anti-bot stability.
- Touch drag-and-drop reordering in `KanbanView` or `CalendarView`. Touch users tap a card to change its lane or date inside `RecordDrawer`.
- Adding new npm dependencies. Use existing Tailwind v4, Radix UI, Lucide, `@novnc/novnc`, and browser APIs.

---

## Decisions

1. **Single desktop cutoff at `lg` (`1024px`) across all workspace pages:**
   - Pages currently mix `md:` (`768px`), `min-[960px]:`, and `lg:` (`1024px`). Standardizing multi-pane workspace layouts on `lg` (`1024px`) matches the `useIsDesktop()` hook and keeps tablets in portrait mode in the clean drawer layout instead of squeezing three narrow columns.
   - `AppShell` keeps `md:` (`768px`) for the top-level primary navigation rail, because the `236px` sidebar fits cleanly on landscape tablets (`>= 768px`) when secondary panels use drawers up to `1024px`.
2. **Master-detail and slide-over drawers on viewports under `1024px`:**
   - Stacking secondary sidebars (`max-h-36` to `max-h-56`) above main content consumes 40% to 65% of phone height. Move secondary sidebars into left `Sheet` drawers. Make `Machines` master-detail on `< lg` (`/:tenant/machines` shows the fleet list without auto-selecting a machine) to recover the full viewport.
3. **In-flow full-height preview swap instead of Radix `Sheet` for Files and Blobs:**
   - Mounting `MonacoCodeEditor` inside a Radix `Dialog` or `Sheet` focus trap breaks Monaco floating popups and mobile text-selection handles. On `< lg`, selecting a file or blob hides the list pane and renders `FilePreviewPane` or `BlobPreviewPane` at full height with a Back button in the header.
4. **In-place fullscreen container with native Fullscreen API plus `fixed inset-0 h-dvh` fallback:**
   - Moving `VncCanvas` into a portal or modal unmounts the component and drops the RFB WebSocket. Mutating the existing container classes or calling `containerRef.current.requestFullscreen()` keeps the live VNC stream attached with zero reconnect.
   - iPhone Safari does not support `requestFullscreen()` on `<div>` elements. Falling back to `fixed inset-0 z-50 h-dvh w-screen bg-black` provides identical fullscreen behavior on iOS.
5. **Fullscreen HUD, soft keyboard, extra keys, and clipboard render inside the fullscreen container subtree:**
   - Browser Top Layer stacking hides any element mounted outside the fullscreen element, including Radix portals and `ToastProvider` on `document.body`. Rendering the floating HUD, keyboard proxy, extra keys, and clipboard panel inside `containerRef` keeps every control interactive during native fullscreen.
6. **Fit / `1:1` zoom plus `Trackpad` and `Direct` touch modes:**
   - A `1920x1080` desktop scaled to a `390px` phone shrinks UI buttons to ~5 CSS pixels. Combining `Fit` and `1:1` zoom with a virtual `Trackpad` overlay gives pixel-accurate cursor control without thumb occlusion, while `Direct` mode preserves fast tap-and-pan control when zoomed to `1:1`.
   - Default touch mode selects `trackpad` when `pointer: coarse` matches and `direct` on fine-pointer desktops.
7. **Collapsible clipboard panel below `xl` (`1280px`):**
   - [ScreenTab.tsx](file:///home/malay/Code/brevity/web/src/features/machines/ScreenTab.tsx#L240) permanently reserves a `290px` side column at `lg:`. Raising the side-by-side split to `xl:grid-cols-[1fr_290px]` gives laptops (`1024px–1279px`) full VNC width while keeping clipboard one click away in a toolbar drawer and inside fullscreen.
8. **Frontend-only responsive pass across all surfaces in 5 phases:**
   - Every surface (`Overview`, `Machines`, `Files`, `Blobs`, `Database`) uses the same shell and shared primitives. Shipping all five surfaces in dependency-ordered phases avoids half-responsive navigation where one tab clips on phones.

### Considered & Rejected

| Decision | Rejected Alternative | Why Rejected |
|---|---|---|
| In-flow full-height file/blob preview swap | Render `FilePreviewPane` inside Radix `Sheet` | Radix focus traps break Monaco context menus, find dialogs, and mobile text-selection handles. |
| In-place fullscreen container | Open fullscreen VNC inside a Radix `Dialog` | Remounting `VncCanvas` destroys the `RFB` instance and forces a new WebSocket ticket and reconnect. |
| Synthetic DOM `MouseEvent`/`WheelEvent` on `<canvas>` for Trackpad | Call private `rfb._sendMouse` and `rfb._display` | Private `@novnc/novnc` fields break on minor upgrades and require unsafe casts. |
| `Fit` and `1:1` zoom using noVNC public properties | CSS `transform: scale()` zoom around `<canvas>` | CSS transforms misalign `clientToElement` coordinate math inside noVNC and blur canvas pixels. |
| In-subtree clipboard drawer inside fullscreen | Reuse `ScreenTab` side card via Radix Portal | Native `requestFullscreen()` hides `document.body` portals behind the browser Top Layer. |
| Mobile `Agenda` list default in `CalendarView` | Force 7-column horizontal scroll on `390px` phones | Seven `100px` columns hide the week context and make event scanning slow on portrait phones. |
| Single `lg` (`1024px`) workspace breakpoint | Keep `min-[960px]:` on pages and `lg:` on ScreenTab | Inconsistent breakpoints cause awkward 1-column/2-column transitions on `768px–1024px` tablets. |

---

## Codebase Surprises & Constraints

Implementers must account for these verified behaviors in the codebase:

1. **Server enforces `view_only` at WebSocket open ([screen.rs:289](file:///home/malay/Code/brevity/crates/brevityd/src/machines/screen.rs#L289)):**
   `effective_view_only = query.view_only || ticket_view_only || !can_control`. Switching between `View-only` and `Control` must reconnect with a fresh ticket from `createWsTicketApi`. Do not try to flip `rfb.viewOnly = false` without reconnecting. Fullscreen, zoom, and touch mode toggles must stay out of the RFB connection `useEffect` dependencies so they never reconnect.
2. **noVNC `setCapture` leaves a `z-index: 10000` blocker on synthetic `mousedown` (`node_modules/@novnc/novnc/core/util/events.js:45-84`):**
   Every `mousedown` on `rfb._canvas` calls `setCapture(this._canvas)`, which shows `#noVNC_mouse_capture_elem` (`position: fixed; z-index: 10000`) on `document.body`. `_handleMouse` calls `ev.stopPropagation()`, so dispatching synthetic `mouseup` directly onto `canvas` never triggers `_captureProxy` on `window` or `proxyElem`, leaving the invisible `z-index: 10000` blocker stuck across the whole app. Trackpad synthetic `mouseup` must dispatch onto `#noVNC_mouse_capture_elem` (when visible) or `window` so `_captureProxy` forwards `mouseup` to `canvas` and runs `releaseCapture()`.
3. **noVNC ignores Android IME `keyCode 229` and never opens phone keyboards (`core/rfb.js:231`, `core/input/keyboard.js:65`):**
   `rfb._canvas` has `tabIndex = -1` and is not an editable control. Mobile browsers never open the virtual keyboard on canvas tap, and Android Gboard sends `keyCode === 229`, which `Keyboard._getKeyCode` drops. Mobile typing requires a dedicated `<input>` proxy that reads committed text from `input` and `compositionend` events and sends keys via `rfb.sendKey(keysym, code)`.
4. **noVNC pinch gesture sends `Ctrl+Wheel` to the remote desktop (`core/rfb.js:1421-1441`):**
   Pinching in `Direct` mode zooms the remote browser page instead of zooming the local VNC viewport. Local zoom must use an explicit `Fit` / `1:1` toggle. In `Trackpad` mode, the touch overlay uses `touch-action: none` and intercepts two-finger gestures before `GestureHandler` receives them.
5. **noVNC `ResizeObserver` handles fullscreen and rotation automatically (`core/rfb.js:284,581`):**
   `RFB` observes its internal `_screen` div and updates scale and clip bounds on container resize. Wait for `requestAnimationFrame` when recalculating Trackpad cursor coordinates after toggling fullscreen or zoom.
6. **iOS Safari auto-zooms inputs with font size under `16px`:**
   Brevity uses `13px` (`text-xs`) across forms. The VNC soft-keyboard proxy `<input>` must use `text-[16px]` (`font-size: 16px`) so opening the iOS keyboard inside fullscreen VNC never zooms the page viewport.
7. **`h-screen` clips mobile browser viewports ([AppShell.tsx:210](file:///home/malay/Code/brevity/web/src/components/AppShell.tsx#L210), [App.tsx:20](file:///home/malay/Code/brevity/web/src/App.tsx#L20), [LoginPage.tsx:27,71](file:///home/malay/Code/brevity/web/src/pages/LoginPage.tsx#L27)):**
   `100vh` includes mobile browser chrome and cuts off pagination footers, terminal prompts, and fullscreen HUD bars. Replace `h-screen` with `h-dvh` and `min-h-screen` with `min-h-dvh`.
8. **`MachinesPage` always auto-selects the first machine ([MachinesPage.tsx:113-118](file:///home/malay/Code/brevity/web/src/features/machines/MachinesPage.tsx#L113-L118)):**
   On desktop, landing on `/:tenant/machines` selects `filteredMachines[0]`. On `< lg`, auto-selecting hides the fleet list behind the detail view. Gate the `filteredMachines[0]` fallback on `isDesktop` so `/:tenant/machines` renders the full fleet list on mobile.
9. **`MonacoDiffViewer` hardcodes side-by-side layout ([MonacoCodeEditor.tsx:116](file:///home/malay/Code/brevity/web/src/components/MonacoCodeEditor.tsx#L116)):**
   `renderSideBySide: true` makes `412` conflict diffs unreadable on phones. Switch to `renderSideBySide: isDesktop` (`false` = inline diff on `< lg`).
10. **Native fullscreen hides `ToastProvider` ([toast.tsx:31](file:///home/malay/Code/brevity/web/src/lib/toast.tsx#L31)):**
    Toasts mount on `document.body` and sit behind the browser Top Layer during native fullscreen. Inside the fullscreen VNC container, render transient status feedback inline in the HUD bar (for example clipboard read/push confirmations and VNC errors).

---

## Responsive Layout & Navigation Architecture

### Breakpoints & Shared Hooks

Create [useMediaQuery.ts](file:///home/malay/Code/brevity/web/src/lib/useMediaQuery.ts) with three lightweight hooks backed by `window.matchMedia`:

- `useMediaQuery(query: string): boolean` — initializes from `window.matchMedia(query).matches` and subscribes to `change`.
- `useIsDesktop(): boolean` — `useMediaQuery("(min-width: 1024px)")`. Matches Tailwind `lg:`.
- `useIsCoarsePointer(): boolean` — `useMediaQuery("(pointer: coarse)")`. Detects touch-first phones and tablets.

### Surface Adaptation Matrix (`< 1024px` vs `>= 1024px`)

| Surface | Desktop (`>= 1024px`) | Narrow / Mobile (`< 1024px`) |
|---|---|---|
| **AppShell** | `236px` left sidebar (`>= 768px`) | `44px` top bar (`safe-area-inset-top`) + left nav `Sheet` (`w-[min(280px,85vw)]`) |
| **Overview** | 4-col surface grid, `p-6`, full audit table | 1–2-col grid, `p-4`, scrollable audit table with compact cell padding |
| **Machines** | `260px` fleet rail + detail pane side-by-side | Master-detail: `/:tenant/machines` shows full fleet list. Selecting a machine shows detail full-width with Back button + fleet `Sheet` switcher. |
| **Machines -> Screen** | `1fr 290px` split at `xl:`, full width at `lg:` | Full-width VNC canvas, compact 1-row toolbar, inline Clipboard drawer, Fullscreen HUD |
| **Machines -> Terminal** | Full-height xterm + top toolbar | Compact toolbar, collapsible mobile extra-key bar (`Esc`, `Tab`, `Ctrl`, arrows), `visualViewport`-aware resize |
| **Files** | Tree (`196px`) + File table + Preview (`46%`) | Tree moves to left `Sheet` (`Directories` button). File list takes `100%` height. Tapping a file swaps to full-height `FilePreviewPane` with Back button. |
| **Machine Files** | File table + Preview (`48%`) | File list takes `100%` height. Tapping a file swaps to full-height `FilePreviewPane` with Back button. |
| **Blobs** | Buckets (`210px`) + Table + Preview (`46%`) | Buckets move to left `Sheet` (`Buckets` button). Object list takes `100%` height. Tapping an object swaps to full-height `BlobPreviewPane` with Back button + expand toggle. |
| **Database (Tables)** | Schemas/Views (`216px`) + Data view | Schemas/Views/Tools move to left `Sheet` (`Tables` button). Secondary header buttons (`Import`, `CSV`, `JSON`) group into `More` dropdown on `< sm`. `GridView` pins the row-open button sticky left. `CalendarView` defaults to vertical `Agenda` list on `< md` with toggle to `Month` grid. |
| **Database (SQL)** | Schemas (`216px`) + Saved queries (`212px`) + Editor/Results | Both rails move to on-demand `Sheet` drawers (`Tables`, `Saved queries`). Editor height reduces to `h-44 sm:h-56`. |
| **Database (ERD)** | Multi-column canvas + zoom controls | Wrapping header + `Fit` zoom button that computes auto-scale (`35%–100%`) to fit container width. |

---

## VNC Fullscreen & Mobile Interaction Design

### Container & Fullscreen State Machine

`ScreenTab` owns `isFullscreen: boolean` and passes fullscreen state and callbacks into `VncCanvas` (which stays mounted at the exact same React tree position).

```text
  [Normal Embedded]
     │  click Fullscreen
     ├── if containerRef.current.requestFullscreen exists:
     │      await containerRef.current.requestFullscreen()
     │        ├─ succeeds ──▶ [Native Fullscreen] (document.fullscreenElement === container)
     │        └─ rejects  ──▶ [CSS Fallback Fullscreen] (fixed inset-0 z-50 h-dvh w-screen bg-black)
     └── else (iOS Safari):
            ──▶ [CSS Fallback Fullscreen]
```

- Listen to `fullscreenchange` on `document` so pressing browser `Esc` or swipe-exit updates `isFullscreen` back to `false`.
- On exiting native fullscreen, call `document.exitFullscreen()` only when `document.fullscreenElement === containerRef.current`.
- On unmount while in CSS fallback fullscreen, restore `document.body.style.overflow`.
- Never allow `Escape` keydown to exit CSS fallback fullscreen when the VNC canvas or soft-keyboard proxy holds keyboard focus. Remote desktop users need `Escape` inside remote apps. Users exit via the HUD `Exit` button.
- Do not include `isFullscreen`, `zoomMode`, `touchMode`, or HUD state in the RFB connection `useEffect` dependency array.

### Zoom & Touch Input Matrix

`VncCanvas` exposes two orthogonal controls (`zoomMode: "fit" | "1:1"` and `touchMode: "trackpad" | "direct"`):

| State | `rfb.scaleViewport` | `rfb.clipViewport` | `rfb.dragViewport` | Touch Overlay | User Behavior |
|---|---|---|---|---|---|
| `View-only` + `Fit` | `true` | `false` | `false` | Off | Full `1920x1080` screen scaled to fit. |
| `View-only` + `1:1` | `false` | `true` | `true` | Off | Native pixels. 1-finger drag pans smoothly without sending input. |
| `Control` + `Direct` + `Fit` | `true` | `false` | `false` | Off | Desktop mouse works natively. Touch uses noVNC `GestureHandler` (tap = click, 2-finger tap / long-press = right-click, 2-finger drag = scroll). |
| `Control` + `Direct` + `1:1` | `false` | `true` | `true` | Off | Native pixels. 1-finger drag pans viewport, 1-finger tap clicks exact pixel, long-press right-clicks, 2-finger drag scrolls. |
| `Control` + `Trackpad` + `Fit` | `true` | `false` | `false` | On (`touch-action: none`) | Virtual cursor glides across full scaled canvas with sub-pixel accuracy. |
| `Control` + `Trackpad` + `1:1` | `false` | `false` | `false` | On (`touch-action: none`) | Native pixels. Virtual cursor glides inside canvas and auto-scrolls `rfb._screen` (`scrollLeft`/`scrollTop`) when within `36px` of a viewport edge. |

Set `rfb.showDotCursor = true` whenever `Control` is active so remote desktop screens that hide hardware cursors remain visible in `Direct` mode.

### Trackpad Touch Protocol (`web/src/features/machines/vncInput.ts`)

The Trackpad overlay sits directly over `hostRef` (`position: absolute; inset: 0; touch-action: none`) and tracks virtual cursor coordinates `(canvasX, canvasY)` in canvas-local CSS pixels (initialized to the visible center of `<canvas>`):

1. **1-finger drag (movement `> 6px`):** Update `(canvasX, canvasY)` by `(dx * 1.35, dy * 1.35)`, clamped to `[0, canvas.clientWidth] × [0, canvas.clientHeight]`. In `1:1` mode, adjust `screenEl.scrollLeft` and `screenEl.scrollTop` when the cursor enters a `36px` margin around the visible `screenEl` box. Dispatch `mousemove` (`buttons: dragActive ? 1 : 0`, `bubbles: false`) onto `<canvas>`.
2. **1-finger tap (`< 240ms`, movement `<= 6px`):** Dispatch `mousemove`, `mousedown` (`buttons: 1`), then `mouseup` (`buttons: 0`) via `releaseNoVncCapture` at `(canvasX, canvasY)`.
3. **Double-tap and hold (second `touchstart` within `280ms` of first tap, then drag):** Dispatch `mousedown` (`buttons: 1`) on `<canvas>`, move with `buttons: 1` during drag, and release via `releaseNoVncCapture` on `touchend` or `touchcancel`.
4. **2-finger tap (`< 280ms`, movement `<= 12px`):** Dispatch right-click (`buttons: 2` down, then `0` up via `releaseNoVncCapture`) at `(canvasX, canvasY)`.
5. **2-finger drag:** Accumulate midpoint `(dx, dy)` and dispatch `WheelEvent("wheel", { clientX, clientY, deltaX: -dx * 1.8, deltaY: -dy * 1.8, deltaMode: 0, bubbles: false })` onto `<canvas>`.
6. **Capture cleanup (`releaseNoVncCapture`):** Query `document.getElementById("noVNC_mouse_capture_elem")`. If present and visible (`style.display !== "none"`), dispatch `new MouseEvent("mouseup", { clientX, clientY, buttons: 0 })` onto that proxy element so noVNC forwards `mouseup` to `<canvas>` and runs `releaseCapture()`. Otherwise dispatch `mouseup` directly onto `<canvas>`. Always run cleanup on `touchcancel`, mode switch, and unmount.

### Floating HUD, Soft Keyboard Proxy, Extra Keys, and Clipboard

All HUD elements render inside `containerRef` above the canvas (`z-20`) with safe-area padding (`env(safe-area-inset-*)`):

- **Collapsed state (fullscreen default after 2.5s idle or manual collapse):** Render one compact translucent pill anchored top-right (`Control` dot, status, expand chevron, `Exit` icon). Keep 98% of the screen unobstructed.
- **Expanded HUD bar:** Single scrollable horizontal pill row:
  - `View-only` / `Control` button (red when active, respects `canControlHost`).
  - `Fit` / `1:1` zoom toggle.
  - `Trackpad` / `Direct` toggle (enabled when `Control` is active).
  - `Keyboard` toggle (focuses the soft-keyboard proxy `<input>`).
  - `Keys` toggle (opens the extra-keys strip).
  - `Clipboard` toggle (opens the inline clipboard panel).
  - `Reconnect` button.
  - `Exit fullscreen` / `Fullscreen` button.
- **Soft-keyboard proxy:** A docked single-line `<input type="text">` (`text-[16px]`, `autoComplete="off"`, `autoCorrect="off"`, `autoCapitalize="none"`, `spellCheck={false}`) shown in a slim bar at the bottom of `containerRef` when `Keyboard` is active.
  - Use `window.visualViewport` (`resize` / `scroll` events) to compute keyboard inset (`Math.max(0, window.innerHeight - visualViewport.height - visualViewport.offsetTop)`) and lift the docked keyboard + extra-keys bar directly above the OS keyboard.
  - On `input` (when `!isComposing`) and `compositionend`, iterate each committed character, map via `charToKeysym(ch)`, send through `rfb.sendKey(keysym, code)`, release any active sticky modifiers, and clear the input value.
  - On `keydown` for `Backspace`, `Enter`, `Tab`, `Escape`, and arrow keys, call `e.preventDefault()` and call `rfb.sendKey(...)` directly.
- **Extra-keys strip:** Horizontal scrollable button strip above the keyboard bar: `Esc`, `Tab`, sticky `Ctrl`, sticky `Alt`, sticky `Super`, `←`, `↑`, `↓`, `→`, `Home`, `End`, `PgUp`, `PgDn`, `Ctrl+Alt+Del`.
  - Tapping a sticky modifier toggles it active and sends `rfb.sendKey(keysym, code, true)`. The next non-modifier key press sends its key and releases all active sticky modifiers (`down = false`). Tapping an active sticky modifier releases it. Releasing all held modifiers runs on disconnect, view-only switch, and unmount.
- **Inline Clipboard drawer:** Anchored sheet inside `containerRef` (`max-h-[45dvh]`) showing `Read (GET)` and `Push (PUT)` actions via `getClipboardApi` and `putClipboardApi`. When the host disables `machine:clipboard`, offer a `Send to VNC` fallback (`rfb.clipboardPasteFrom`). Show inline status text inside the drawer so feedback stays visible in native fullscreen.

---

## Implementation Phases

### Phase 1 — Mobile Viewport Foundation, AppShell, Overview, and Shared Primitives · deps: none · ✅ DONE

- **Deliverables:**
  - [web/index.html](file:///home/malay/Code/brevity/web/index.html): add `viewport-fit=cover` to the viewport meta tag.
  - [web/src/styles/app.css](file:///home/malay/Code/brevity/web/src/styles/app.css): add safe-area helper utilities and ensure `html, body, #root` use `height: 100%; overflow: hidden` cleanly with `dvh` containers.
  - [web/src/lib/useMediaQuery.ts](file:///home/malay/Code/brevity/web/src/lib/useMediaQuery.ts): add `useMediaQuery`, `useIsDesktop` (`>= 1024px`), and `useIsCoarsePointer` (`pointer: coarse`).
  - [web/src/components/AppShell.tsx](file:///home/malay/Code/brevity/web/src/components/AppShell.tsx), [web/src/App.tsx](file:///home/malay/Code/brevity/web/src/App.tsx), [web/src/pages/LoginPage.tsx](file:///home/malay/Code/brevity/web/src/pages/LoginPage.tsx): switch `h-screen` / `min-h-screen` to `h-dvh` / `min-h-dvh`. Apply top safe-area padding to the mobile header, widen the mobile nav `Sheet` to `w-[min(280px,85vw)]`, and prevent `ThemeSwitch` overlap on short login viewports.
  - [web/src/components/ui/dialog.tsx](file:///home/malay/Code/brevity/web/src/components/ui/dialog.tsx), [web/src/components/ui/sheet.tsx](file:///home/malay/Code/brevity/web/src/components/ui/sheet.tsx), [web/src/components/ui/popover.tsx](file:///home/malay/Code/brevity/web/src/components/ui/popover.tsx), [web/src/lib/toast.tsx](file:///home/malay/Code/brevity/web/src/lib/toast.tsx): update `DialogContent` to `max-h-[90dvh]`. Add `side="bottom"` and `max-w-full sm:max-w-[480px]` to `SheetContent`. Clamp `PopoverContent` to `max-w-[calc(100vw-1.5rem)]` and `ToastProvider` to `max-w-[calc(100vw-2rem)]` with bottom safe-area offset.
  - [web/src/pages/OverviewPage.tsx](file:///home/malay/Code/brevity/web/src/pages/OverviewPage.tsx): tighten mobile container padding (`p-4 sm:p-6`) and compact audit table cell spacing on narrow viewports.
- **Verify:**
  - Run `npm --prefix web run build` and verify zero TypeScript or Vite build errors.
  - Open the UI at `390x844` (mobile) and `1440x900` (desktop). Verify zero horizontal page overflow on Login and Overview. Verify the mobile nav drawer opens and closes, and `AppShell` uses `100dvh` with no bottom clipping.
- **Checklist:**
  - [x] Add `viewport-fit=cover` in `web/index.html` and safe-area helpers in `app.css`
  - [x] Add `useMediaQuery`, `useIsDesktop`, and `useIsCoarsePointer` in `web/src/lib/useMediaQuery.ts`
  - [x] Switch `AppShell`, `App`, and `LoginPage` to `dvh` and safe-area-aware mobile chrome
  - [x] Update `DialogContent`, `SheetContent`, `PopoverContent`, and `ToastProvider` for narrow screens
  - [x] Polish `OverviewPage` mobile spacing and run `npm --prefix web run build`

### Phase 2 — VNC Fullscreen, Mobile Touch Controls, and Floating HUD · deps: P1 · ✅ DONE

- **Deliverables:**
  - [web/src/types/novnc.d.ts](file:///home/malay/Code/brevity/web/src/types/novnc.d.ts): add type declarations for `clipViewport`, `dragViewport`, `showDotCursor`, `focusOnClick`, `sendKey`, `clipboardPasteFrom`, `focus`, and `blur`.
  - [web/src/features/machines/vncInput.ts](file:///home/malay/Code/brevity/web/src/features/machines/vncInput.ts): implement pure helpers `charToKeysym`, `SPECIAL_KEYS`, `dispatchCanvasMouse`, `dispatchCanvasWheel`, and `releaseNoVncCapture`.
  - [web/src/features/machines/VncCanvas.tsx](file:///home/malay/Code/brevity/web/src/features/machines/VncCanvas.tsx): implement in-place native fullscreen and `fixed inset-0 z-50 h-dvh w-screen` fallback. Add `Fit` / `1:1` zoom and `Trackpad` / `Direct` touch modes with virtual cursor and edge auto-pan. Render the collapsible HUD, `visualViewport`-aware `16px` keyboard proxy, sticky extra keys, and inline clipboard drawer inside `containerRef`.
  - [web/src/features/machines/ScreenTab.tsx](file:///home/malay/Code/brevity/web/src/features/machines/ScreenTab.tsx): raise the side-by-side clipboard layout to `xl:grid-cols-[1fr_290px]`. Add toolbar `Fullscreen` and `Clipboard` triggers on `< xl`, wire clipboard callbacks into `VncCanvas`, and wrap `Snapshot + Input` controls cleanly on phones.
- **Verify:**
  - Run `npm --prefix web run build` and verify zero errors.
  - Open `Machines -> vd1 -> Screen` at `1440x900` during an active VNC session. Enter and exit fullscreen and verify zero WebSocket reconnects (`status` stays `connected` with no new `ws-ticket` call). Verify HUD controls, Clipboard drawer, and `View-only` -> `Control` toggle work inside native fullscreen.
  - Test at `390x844` touch emulation and with CSS fallback fullscreen. Verify `Fit` / `1:1` zoom switches cleanly. Verify `Trackpad` moves the cursor and clicks without leaving `#noVNC_mouse_capture_elem` stuck visible. Verify `Keyboard` sends typed text, `Backspace`, `Enter`, and auto-releasing sticky `Ctrl` combos.
- **Checklist:**
  - [x] Extend `web/src/types/novnc.d.ts` with public RFB methods and properties
  - [x] Build `web/src/features/machines/vncInput.ts` with keysym mapping and capture-safe pointer helpers
  - [x] Implement in-place fullscreen, zoom modes, Trackpad overlay, floating HUD, keyboard proxy, sticky extra keys, and inline clipboard inside `VncCanvas.tsx`
  - [x] Update `ScreenTab.tsx` layout (`xl:` clipboard column, fullscreen trigger, mobile toolbar)
  - [x] Verify live against `vd1` on desktop and mobile viewport and run `npm --prefix web run build`

### Phase 3 — Responsive Machines Fleet, Mobile Terminal, and Machine Tabs · deps: P1, P2 · ✅ DONE

- **Deliverables:**
  - [web/src/features/machines/MachinesPage.tsx](file:///home/malay/Code/brevity/web/src/features/machines/MachinesPage.tsx): replace `min-[960px]:` with `lg:`. On `< lg`, show the full-screen fleet list at `/:tenant/machines` by disabling `filteredMachines[0]` auto-selection when `!isDesktop`. Hide the inline fleet `<aside>` on detail and tokens routes, add a Back button and fleet switcher `Sheet`, and shorten mobile header and tab labels.
  - [web/src/features/machines/TerminalTab.tsx](file:///home/malay/Code/brevity/web/src/features/machines/TerminalTab.tsx): compact the mobile toolbar. Add a collapsible extra-key strip (`Esc`, `Tab`, sticky `Ctrl`, `Ctrl+C`, arrows, `/`) that sends ANSI bytes over the PTY WebSocket. Subscribe to `window.visualViewport` resize so `FitAddon.fit()` resizes the terminal above the soft keyboard.
  - [web/src/features/machines/OverviewTab.tsx](file:///home/malay/Code/brevity/web/src/features/machines/OverviewTab.tsx), [web/src/features/machines/ServicesTab.tsx](file:///home/malay/Code/brevity/web/src/features/machines/ServicesTab.tsx), [web/src/features/machines/JoinTokensPanel.tsx](file:///home/malay/Code/brevity/web/src/features/machines/JoinTokensPanel.tsx): responsive padding (`p-3 sm:p-5`), `grid-cols-1 sm:grid-cols-2` in `AcquireLeaseModal`, and scrollable/truncating `<code>` command rows in `ServicesTab` so narrow viewports never overflow horizontally.
- **Verify:**
  - Run `npm --prefix web run build` and verify zero errors.
  - At `390x844`, open `/:tenant/machines` and verify the full-height fleet list appears without a detail pane below it. Tap `vd1` and verify the fleet list hides, Back returns to the list, and the fleet `Sheet` switches machines. Verify the `Screen` canvas receives at least 55% of viewport height before fullscreen.
  - Open `Terminal` at `390x844`: verify extra-key strip sends `Ctrl+C`, `Tab`, and arrow keys to the live PTY on `vd1`, and verify `Services` and `Overview` have zero horizontal page overflow.
- **Checklist:**
  - [x] Convert `MachinesPage.tsx` to `lg:` desktop rail and `< lg` master-detail + fleet switcher `Sheet`
  - [x] Compact `MachinesPage` header and tab labels on small viewports
  - [x] Add mobile extra-key bar and `visualViewport` resize handling to `TerminalTab.tsx`
  - [x] Fix overflow and modal grids in `OverviewTab.tsx`, `ServicesTab.tsx`, and `JoinTokensPanel.tsx`
  - [x] Verify live on `vd1` at `390x844` and `1440x900` and run `npm --prefix web run build`

### Phase 4 — Responsive Files, Machine Files, and Blobs Workspaces · deps: P1 · ✅ DONE

- **Deliverables:**
  - [web/src/components/MonacoCodeEditor.tsx](file:///home/malay/Code/brevity/web/src/components/MonacoCodeEditor.tsx): pass `renderSideBySide: isDesktop` in `MonacoDiffViewer` so `412` conflict diffs render inline on `< lg`.
  - [web/src/components/files/FilePreviewEditor.tsx](file:///home/malay/Code/brevity/web/src/components/files/FilePreviewEditor.tsx): add optional `onBack?: () => void` prop for mobile full-height preview header, hide desktop-only expand icon when `onBack` is active, and wrap/compact preview toolbar controls cleanly on `< sm`.
  - [web/src/features/files/FilesPage.tsx](file:///home/malay/Code/brevity/web/src/features/files/FilesPage.tsx): replace `min-[960px]:` with `lg:`. On `< lg`, move the directory tree into a left `Sheet` (`Directories` button) and remove the empty `h-1/2` preview pane. Make search fluid (`w-full sm:w-60`), hide `Modified` below `sm`, and swap to full-height `FilePreviewPane` when the user selects a file.
  - [web/src/features/machines/MachineFilesTab.tsx](file:///home/malay/Code/brevity/web/src/features/machines/MachineFilesTab.tsx): apply the identical `< lg` full-height list / on-demand preview swap, fluid search input (`w-full sm:w-56`), and mobile column hiding.
  - [web/src/features/blobs/BlobsPage.tsx](file:///home/malay/Code/brevity/web/src/features/blobs/BlobsPage.tsx): replace `min-[960px]:` with `lg:`. On `< lg`, move the buckets sidebar into a left `Sheet` (`Buckets` button) and remove the empty `h-1/2` preview pane. Add desktop expand/collapse, add `< lg` full-height preview swap with Back button, make search fluid, and hide `Last modified` below `sm`.
- **Verify:**
  - Run `npm --prefix web run build` and verify zero errors.
  - At `390x844`, open `Files`, `Blobs`, and `Machines -> vd1 -> Remote Files`. Verify no empty preview box occupies the bottom half and zero horizontal page overflow occurs. Verify `Directories` / `Buckets` drawers navigate and close on selection, and tapping a file opens full-height preview/Monaco with a working Back button.
  - At `1440x900`, verify 3-column (`Files`/`Blobs`) and 2-column (`Machine Files`) split panes work unchanged.
- **Checklist:**
  - [x] Switch `MonacoDiffViewer` to inline diff on `< lg`
  - [x] Add `onBack` mobile preview header support and compact toolbar to `FilePreviewEditor.tsx`
  - [x] Refactor `FilesPage.tsx` to `lg:` desktop split and `< lg` directory drawer + full-height preview swap
  - [x] Refactor `MachineFilesTab.tsx` to `< lg` full-height preview swap and responsive table
  - [x] Refactor `BlobsPage.tsx` to `lg:` desktop split and `< lg` buckets drawer + full-height preview swap
  - [x] Verify at `390x844` and `1440x900` and run `npm --prefix web run build`

### Phase 5 — Responsive Database Views, SQL Console, ERD, and Modals · deps: P1 · IN PROGRESS

- **Deliverables:**
  - [web/src/features/db/DbPage.tsx](file:///home/malay/Code/brevity/web/src/features/db/DbPage.tsx): replace `min-[960px]:` with `lg:`. On `< lg`, move Schemas/Tables/Views/Tools into a left `Sheet` (`Tables` button), group `Import`, `CSV`, and `JSON` into a `More` dropdown on `< sm`, make search `w-full sm:w-56`, and clamp the Sort popover width (`w-[min(20rem,calc(100vw-1.5rem))]`).
  - [web/src/features/db/GridView.tsx](file:///home/malay/Code/brevity/web/src/features/db/GridView.tsx): make the row-open button column (`Maximize2`) sticky on the left (`sticky left-0 z-[5] bg-canvas`) so single-tap access to `RecordDrawer` stays visible while horizontally scrolling wide tables.
  - [web/src/features/db/SqlConsole.tsx](file:///home/malay/Code/brevity/web/src/features/db/SqlConsole.tsx): replace `min-[960px]:` with `lg:`. On `< lg`, move `Saved queries` into a left `Sheet` triggered from the SQL toolbar, adjust editor height to `h-44 sm:h-56`, wrap SQL controls cleanly, and change `SaveQueryModal` grid to `grid-cols-1 sm:grid-cols-2`.
  - [web/src/features/db/FilterBuilder.tsx](file:///home/malay/Code/brevity/web/src/features/db/FilterBuilder.tsx): make condition inputs fluid (`w-full sm:w-40` / `sm:w-32` / `sm:w-44`) and reduce nested indentation on mobile (`ml-2 sm:ml-4`).
  - [web/src/features/db/ExtraViews.tsx](file:///home/malay/Code/brevity/web/src/features/db/ExtraViews.tsx): add `snap-x snap-mandatory` and `w-[min(280px,85vw)] snap-start` to `KanbanView`, add a mobile `Agenda` list mode (default on `< md`, with `Agenda` / `Month` switcher) to `CalendarView`, and wrap `ListView` badges cleanly on narrow cards.
  - [web/src/features/db/SchemaErdView.tsx](file:///home/malay/Code/brevity/web/src/features/db/SchemaErdView.tsx): wrap the header cleanly and add a `Fit` zoom action that auto-scales the diagram (`35%–100%`) to fit container width.
  - [web/src/features/db/ViewConfigModal.tsx](file:///home/malay/Code/brevity/web/src/features/db/ViewConfigModal.tsx), [web/src/features/db/CrossSurfaceModal.tsx](file:///home/malay/Code/brevity/web/src/features/db/CrossSurfaceModal.tsx), [web/src/features/db/CsvModal.tsx](file:///home/malay/Code/brevity/web/src/features/db/CsvModal.tsx): change fixed `grid-cols-2` blocks to `grid-cols-1 sm:grid-cols-2` and allow `DialogFooter` rows to wrap cleanly on `360px` screens.
- **Verify:**
  - Run `npm --prefix web run build` and verify zero errors.
  - At `390x844`, test `Database` across Grid, List, Kanban, Gallery, Calendar, Form, SQL Console, and Schema ERD.
  - Verify `Tables` and `Saved queries` drawers switch targets cleanly, and SQL results render below the editor without stacked rails.
  - Verify `GridView` pins the row-open icon sticky left during horizontal scroll, and `CalendarView` opens in `Agenda` mode with a `Month` toggle.
  - Verify `SchemaErdView` `Fit` button fits all table cards in view, and every DB modal fits within `390px` width without clipped footers.
- **Checklist:**
  - [ ] Convert `DbPage.tsx` sidebar to `< lg` `Sheet`, compact mobile header actions, and fluid search/popover widths
  - [ ] Pin row-open column sticky left in `GridView.tsx`
  - [ ] Move `SqlConsole.tsx` saved queries to `< lg` `Sheet` and make editor/toolbar/modal responsive
  - [ ] Make `FilterBuilder.tsx` inputs fluid on mobile
  - [ ] Add Kanban snap sizing and Calendar mobile `Agenda` mode in `ExtraViews.tsx`
  - [ ] Add `Fit` zoom and wrapping header in `SchemaErdView.tsx`
  - [ ] Fix responsive grids and wrapping footers in `ViewConfigModal.tsx`, `CrossSurfaceModal.tsx`, and `CsvModal.tsx`
  - [ ] Verify across all DB views at `390x844` and `1440x900` and run `npm --prefix web run build`

### Conventions (all phases)

- No code comments anywhere in TypeScript, TSX, CSS, or HTML edits.
- Apply Ponytail at full intensity: prefer Tailwind responsive utilities, native browser APIs, and existing Radix primitives over new dependencies or wrappers.
- Run `npm --prefix web run typecheck && npm --prefix web run build` before marking any phase done.
- Verify both mobile (`390x844`) and desktop (`1440x900`) viewports on every touched surface before marking a phase done.
- **Contract freeze:** Phases 1 and 2 freeze `useIsDesktop()` (`>= 1024px`), `useIsCoarsePointer()`, `SheetContent` (`side="bottom"`), and `VncCanvas` in-place fullscreen container props. Changing them requires updating this spec first.

### Keeping this spec current

- Update the status marker on each phase heading (`—` -> `IN PROGRESS` -> `CODE DONE, VERIFICATION PENDING` -> `✅ DONE`) and tick checklist items as you go.
- Update the plan to current truth. Add one brief deviation note only when behavior, scope, contracts, or phase boundaries materially change.
- After a phase lands, add only detail that would surprise the next reader. Skip anything the code already says plainly.
- Put unresolved problems in Open Decisions or a Follow-up note with enough detail to act later. Do not fix them outside the requested phase.

---

## Open Decisions

- **VNC Trackpad sensitivity multiplier:** Default is `1.35x` (`1:1` and `Fit`). Implementer should keep this as a single constant in `vncInput.ts` so tuning or exposing a slider later needs no architecture change.
- **Fullscreen HUD auto-collapse delay:** Default is `2500ms` of pointer/touch inactivity after entering fullscreen (paused while any HUD drawer, keyboard bar, or extra-keys strip is open). Implementer may keep this static without adding a settings toggle.
- **Persistent mobile view preference on `CalendarView`:** Default resets to `Agenda` on `< md` and `Month` on `>= md` per mount without persisting to `localStorage`.
- **Follow-up (backend out of scope):** `ViewOnlyRfbFilter` in [rfb.rs:436](file:///home/malay/Code/brevity/crates/brevity-cli/src/machine/rfb.rs#L436) disconnects TigerVNC `view_only` sessions after ~1.5s when extended RFB frames arrive (`Control` mode stays stably connected via raw `pump_bidirectional`). Fix in a separate `brevity-cli` task.

---

## Risks

- **iOS Safari `visualViewport` timing drift when opening soft keyboards:** On some iOS versions, `visualViewport.resize` fires before keyboard animation finishes. Debouncing or syncing on both `resize` and `scroll` events on `window.visualViewport` keeps the VNC keyboard bar and `TerminalTab` PTY height aligned.
- **Synthetic mouse events versus non-English IME input in VNC:** `charToKeysym` covers ASCII (`0x0020..0x007e`) and standard Unicode keysyms (`0x01000000 | codePoint`), which Xorg/TigerVNC supports for most scripts. Complex dead-key or CJK IME composition may still work better via the inline Clipboard drawer (`Push (PUT)` then `Ctrl+V`).
- **Auto-pan speed in Trackpad `1:1` mode:** Edge auto-pan during a fast drag can overshoot without a scroll cap. Clamp per-frame edge pan delta to `24px` and run only while `touchmove` moves into the `36px` edge zone.
- **Desktop density regressions:** Widening buttons or padding globally would shrink table and tree density on desktop monitors. Keep mobile-only sizing scoped under responsive prefixes (`sm:`, `md:`, `lg:`) or `@media (pointer: coarse)` so desktop layouts stay tight.
