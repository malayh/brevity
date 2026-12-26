import {
  forwardRef,
  useCallback,
  useEffect,
  useImperativeHandle,
  useRef,
  useState,
  type FormEvent,
  type KeyboardEvent,
  type TouchEvent,
} from "react";
import RFB from "@novnc/novnc";
import {
  ChevronDown,
  ChevronUp,
  Clipboard,
  Command,
  Eye,
  Hand,
  Keyboard,
  Maximize2,
  Minimize2,
  MousePointer2,
  MousePointerClick,
  RefreshCw,
  Send,
  X,
  ZoomIn,
  ZoomOut,
} from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Textarea } from "@/components/ui/textarea";
import { useIsCoarsePointer } from "@/lib/useMediaQuery";
import { cn } from "@/lib/utils";
import { buildWsUrl, createWsTicketApi } from "./api";
import {
  charToKeysym,
  dispatchCanvasMouse,
  dispatchCanvasWheel,
  EDGE_PAN_MARGIN,
  EDGE_PAN_MAX_DELTA,
  forceReleaseNoVncCapture,
  MODIFIER_KEYS,
  SPECIAL_KEYS,
  TRACKPAD_GAIN,
  type ModifierKeyName,
} from "./vncInput";

export interface VncCanvasHandle {
  toggleFullscreen: () => void;
  toggleClipboard: () => void;
}

interface VncCanvasProps {
  tenant: string;
  slug: string;
  viewOnly: boolean;
  canControlHost: boolean;
  onToggleControl: () => void;
  reconnectSeq: number;
  onReconnect: () => void;
  hasClipboard: boolean;
  clipText: string;
  onClipTextChange: (next: string) => void;
  clipBusy: boolean;
  onPullClipboard: () => Promise<string | null>;
  onPushClipboard: () => Promise<boolean>;
  vncError: string | null;
  onError: (msg: string) => void;
  onFullscreenChange?: (isFullscreen: boolean) => void;
}

const HUD_IDLE_MS = 2500;

export const VncCanvas = forwardRef<VncCanvasHandle, VncCanvasProps>(function VncCanvas(
  {
    tenant,
    slug,
    viewOnly,
    canControlHost,
    onToggleControl,
    reconnectSeq,
    onReconnect,
    hasClipboard,
    clipText,
    onClipTextChange,
    clipBusy,
    onPullClipboard,
    onPushClipboard,
    vncError,
    onError,
    onFullscreenChange,
  },
  ref,
) {
  const isCoarse = useIsCoarsePointer();
  const containerRef = useRef<HTMLDivElement>(null);
  const hostRef = useRef<HTMLDivElement>(null);
  const overlayRef = useRef<HTMLDivElement>(null);
  const rfbRef = useRef<RFB | null>(null);
  const kbdInputRef = useRef<HTMLInputElement>(null);
  const composingRef = useRef(false);
  const onErrorRef = useRef(onError);
  onErrorRef.current = onError;

  const [status, setStatus] = useState<"connecting" | "connected" | "disconnected" | "auth">(
    "connecting",
  );
  const [password, setPassword] = useState("");
  const [nativeFullscreen, setNativeFullscreen] = useState(false);
  const [cssFullscreen, setCssFullscreen] = useState(false);
  const [zoomMode, setZoomMode] = useState<"fit" | "1:1">("fit");
  const [touchMode, setTouchMode] = useState<"trackpad" | "direct">(() =>
    isCoarse ? "trackpad" : "direct",
  );
  const [hudExpanded, setHudExpanded] = useState(true);
  const [kbdOpen, setKbdOpen] = useState(false);
  const [keysOpen, setKeysOpen] = useState(false);
  const [clipOpen, setClipOpen] = useState(false);
  const [hudNotice, setHudNotice] = useState<string | null>(null);
  const [activeMods, setActiveMods] = useState<ModifierKeyName[]>([]);
  const [keyboardInset, setKeyboardInset] = useState(0);
  const [cursorOverlayPos, setCursorOverlayPos] = useState<{ x: number; y: number } | null>(null);

  const isFullscreen = nativeFullscreen || cssFullscreen;
  const trackpadActive = !viewOnly && status === "connected" && touchMode === "trackpad";

  const zoomModeRef = useRef(zoomMode);
  zoomModeRef.current = zoomMode;
  const touchModeRef = useRef(touchMode);
  touchModeRef.current = touchMode;
  const activeModsRef = useRef<ModifierKeyName[]>(activeMods);
  activeModsRef.current = activeMods;
  const cursorCanvasRef = useRef<{ x: number; y: number } | null>(null);
  const touchStateRef = useRef<{
    mode: "none" | "one" | "two";
    startX: number;
    startY: number;
    lastX: number;
    lastY: number;
    moved: boolean;
    startTime: number;
    dragButtonDown: boolean;
    lastTapTime: number;
  }>({
    mode: "none",
    startX: 0,
    startY: 0,
    lastX: 0,
    lastY: 0,
    moved: false,
    startTime: 0,
    dragButtonDown: false,
    lastTapTime: 0,
  });

  const flashNotice = useCallback((msg: string) => {
    setHudNotice(msg);
  }, []);

  useEffect(() => {
    if (!hudNotice) return;
    const id = window.setTimeout(() => setHudNotice(null), 2600);
    return () => window.clearTimeout(id);
  }, [hudNotice]);

  useEffect(() => {
    onFullscreenChange?.(isFullscreen);
  }, [isFullscreen, onFullscreenChange]);

  useEffect(() => {
    const onFsChange = () => {
      setNativeFullscreen(document.fullscreenElement === containerRef.current);
    };
    document.addEventListener("fullscreenchange", onFsChange);
    return () => document.removeEventListener("fullscreenchange", onFsChange);
  }, []);

  useEffect(() => {
    if (!cssFullscreen) return;
    const prev = document.body.style.overflow;
    document.body.style.overflow = "hidden";
    return () => {
      document.body.style.overflow = prev;
    };
  }, [cssFullscreen]);

  useEffect(() => {
    const vv = window.visualViewport;
    if (!vv) return;
    const update = () => {
      const inset = Math.max(0, Math.round(window.innerHeight - vv.height - vv.offsetTop));
      setKeyboardInset(inset);
    };
    update();
    vv.addEventListener("resize", update);
    vv.addEventListener("scroll", update);
    return () => {
      vv.removeEventListener("resize", update);
      vv.removeEventListener("scroll", update);
    };
  }, []);

  const exitFullscreen = useCallback(() => {
    if (document.fullscreenElement === containerRef.current && document.exitFullscreen) {
      void document.exitFullscreen().catch(() => setNativeFullscreen(false));
    }
    setCssFullscreen(false);
  }, []);

  const enterFullscreen = useCallback(() => {
    const el = containerRef.current;
    if (!el) return;
    setHudExpanded(true);
    if (document.fullscreenEnabled && typeof el.requestFullscreen === "function") {
      try {
        const res = el.requestFullscreen();
        if (res && typeof res.then === "function") {
          void res.then(
            () => {
              if (document.fullscreenElement !== el) setCssFullscreen(true);
            },
            () => setCssFullscreen(true),
          );
        }
        window.setTimeout(() => {
          if (document.fullscreenElement !== el) setCssFullscreen(true);
        }, 180);
      } catch {
        setCssFullscreen(true);
      }
    } else {
      setCssFullscreen(true);
    }
  }, []);

  const toggleFullscreen = useCallback(() => {
    if (isFullscreen) exitFullscreen();
    else enterFullscreen();
  }, [isFullscreen, exitFullscreen, enterFullscreen]);

  useImperativeHandle(
    ref,
    () => ({
      toggleFullscreen,
      toggleClipboard: () => setClipOpen((v) => !v),
    }),
    [toggleFullscreen],
  );

  const releaseAllModifiers = useCallback(() => {
    const rfb = rfbRef.current;
    const mods = activeModsRef.current;
    if (mods.length === 0) return;
    if (rfb) {
      for (const m of mods) {
        const spec = MODIFIER_KEYS[m];
        rfb.sendKey(spec.keysym, spec.code, false);
      }
    }
    setActiveMods([]);
  }, []);

  const applyRfbViewport = useCallback(
    (rfb: RFB, nextZoom: "fit" | "1:1", nextTouch: "trackpad" | "direct", nextViewOnly: boolean) => {
      if (nextViewOnly) {
        rfb.scaleViewport = nextZoom === "fit";
        rfb.clipViewport = nextZoom === "1:1";
        rfb.dragViewport = nextZoom === "1:1";
        rfb.showDotCursor = false;
        return;
      }
      if (nextTouch === "trackpad") {
        rfb.scaleViewport = nextZoom === "fit";
        rfb.clipViewport = false;
        rfb.dragViewport = false;
        rfb.showDotCursor = false;
      } else {
        rfb.scaleViewport = nextZoom === "fit";
        rfb.clipViewport = nextZoom === "1:1";
        rfb.dragViewport = nextZoom === "1:1";
        rfb.showDotCursor = true;
      }
    },
    [],
  );

  useEffect(() => {
    const host = hostRef.current;
    if (!host) return;
    let disposed = false;
    setStatus("connecting");
    setActiveMods([]);
    forceReleaseNoVncCapture();

    (async () => {
      try {
        const { ticket } = await createWsTicketApi(tenant, slug, "vnc", viewOnly);
        if (disposed) return;
        const url = buildWsUrl(`/v1/machines/${encodeURIComponent(slug)}/screen/vnc`, {
          ticket,
          view_only: viewOnly ? "true" : "false",
        });
        const rfb = new RFB(host, url, { wsProtocols: [] });
        rfb.viewOnly = viewOnly;
        rfb.focusOnClick = true;
        applyRfbViewport(rfb, zoomModeRef.current, touchModeRef.current, viewOnly);
        rfbRef.current = rfb;

        rfb.addEventListener("connect", () => {
          if (!disposed) setStatus("connected");
        });
        rfb.addEventListener("disconnect", (ev) => {
          if (rfbRef.current === rfb) rfbRef.current = null;
          if (disposed) return;
          setStatus("disconnected");
          setActiveMods([]);
          forceReleaseNoVncCapture();
          const clean = Boolean((ev.detail as { clean?: boolean } | null)?.clean);
          if (!clean) onErrorRef.current("VNC disconnected unexpectedly");
        });
        rfb.addEventListener("credentialsrequired", () => {
          if (!disposed) setStatus("auth");
        });
        rfb.addEventListener("securityfailure", (ev) => {
          if (!disposed) {
            const reason = (ev.detail as { reason?: string } | null)?.reason || "VNC auth failed";
            onErrorRef.current(reason);
          }
        });
      } catch (err) {
        if (!disposed) {
          setStatus("disconnected");
          onErrorRef.current(err instanceof Error ? err.message : "Failed to open VNC stream");
        }
      }
    })();

    return () => {
      disposed = true;
      forceReleaseNoVncCapture();
      const rfb = rfbRef.current;
      rfbRef.current = null;
      if (rfb) {
        try {
          rfb.disconnect();
        } catch {
          return;
        }
      }
      host.innerHTML = "";
    };
  }, [tenant, slug, viewOnly, reconnectSeq, applyRfbViewport]);

  useEffect(() => {
    const rfb = rfbRef.current;
    if (!rfb) return;
    applyRfbViewport(rfb, zoomMode, touchMode, viewOnly);
    forceReleaseNoVncCapture();
  }, [zoomMode, touchMode, viewOnly, status, applyRfbViewport]);

  useEffect(() => {
    if (viewOnly) {
      releaseAllModifiers();
      setKbdOpen(false);
      setKeysOpen(false);
    }
  }, [viewOnly, releaseAllModifiers]);

  useEffect(() => {
    if (!isFullscreen || !hudExpanded) return;
    if (kbdOpen || keysOpen || clipOpen || status !== "connected") return;
    const id = window.setTimeout(() => setHudExpanded(false), HUD_IDLE_MS);
    return () => window.clearTimeout(id);
  }, [isFullscreen, hudExpanded, kbdOpen, keysOpen, clipOpen, status]);

  const getCanvas = useCallback((): HTMLCanvasElement | null => {
    return hostRef.current?.querySelector("canvas") ?? null;
  }, []);

  const getScreenEl = useCallback((): HTMLElement | null => {
    const el = hostRef.current?.firstElementChild;
    return el instanceof HTMLElement ? el : null;
  }, []);

  const syncCursorOverlay = useCallback(() => {
    const canvas = getCanvas();
    const overlay = overlayRef.current;
    if (!canvas || !overlay || canvas.clientWidth === 0 || canvas.clientHeight === 0) return;
    const cRect = canvas.getBoundingClientRect();
    const oRect = overlay.getBoundingClientRect();
    const cur = cursorCanvasRef.current;
    if (!cur) {
      const visibleCenterX = Math.max(
        0,
        Math.min(canvas.clientWidth, oRect.left + oRect.width / 2 - cRect.left),
      );
      const visibleCenterY = Math.max(
        0,
        Math.min(canvas.clientHeight, oRect.top + oRect.height / 2 - cRect.top),
      );
      cursorCanvasRef.current = { x: visibleCenterX, y: visibleCenterY };
    } else {
      cursorCanvasRef.current = {
        x: Math.max(0, Math.min(canvas.clientWidth, cur.x)),
        y: Math.max(0, Math.min(canvas.clientHeight, cur.y)),
      };
    }
    const pos = cursorCanvasRef.current;
    setCursorOverlayPos({
      x: cRect.left - oRect.left + pos.x,
      y: cRect.top - oRect.top + pos.y,
    });
  }, [getCanvas]);

  useEffect(() => {
    if (!trackpadActive) {
      setCursorOverlayPos(null);
      return;
    }
    const raf = window.requestAnimationFrame(() => {
      cursorCanvasRef.current = null;
      syncCursorOverlay();
    });
    const onResize = () => window.requestAnimationFrame(syncCursorOverlay);
    window.addEventListener("resize", onResize);
    return () => {
      window.cancelAnimationFrame(raf);
      window.removeEventListener("resize", onResize);
      forceReleaseNoVncCapture();
    };
  }, [trackpadActive, zoomMode, isFullscreen, syncCursorOverlay]);

  const canvasToClient = useCallback(
    (pos: { x: number; y: number }): { clientX: number; clientY: number } | null => {
      const canvas = getCanvas();
      if (!canvas) return null;
      const rect = canvas.getBoundingClientRect();
      return { clientX: rect.left + pos.x, clientY: rect.top + pos.y };
    },
    [getCanvas],
  );

  const handleTouchStart = (e: TouchEvent<HTMLDivElement>) => {
    if (!trackpadActive) return;
    const canvas = getCanvas();
    if (!canvas) return;
    if (!cursorCanvasRef.current) syncCursorOverlay();
    const st = touchStateRef.current;
    const now = Date.now();

    if (e.touches.length === 1) {
      const t = e.touches[0];
      const isDoubleHold = now - st.lastTapTime <= 280;
      st.mode = "one";
      st.startX = t.clientX;
      st.startY = t.clientY;
      st.lastX = t.clientX;
      st.lastY = t.clientY;
      st.moved = false;
      st.startTime = now;
      st.dragButtonDown = false;
      if (isDoubleHold && cursorCanvasRef.current) {
        const pt = canvasToClient(cursorCanvasRef.current);
        if (pt) {
          dispatchCanvasMouse(canvas, "mousemove", pt.clientX, pt.clientY, 0);
          dispatchCanvasMouse(canvas, "mousedown", pt.clientX, pt.clientY, 1);
          st.dragButtonDown = true;
          st.lastTapTime = 0;
        }
      }
    } else if (e.touches.length === 2) {
      if (st.dragButtonDown && cursorCanvasRef.current) {
        const pt = canvasToClient(cursorCanvasRef.current);
        if (pt) dispatchCanvasMouse(canvas, "mouseup", pt.clientX, pt.clientY, 0);
        st.dragButtonDown = false;
      }
      const midX = (e.touches[0].clientX + e.touches[1].clientX) / 2;
      const midY = (e.touches[0].clientY + e.touches[1].clientY) / 2;
      st.mode = "two";
      st.startX = midX;
      st.startY = midY;
      st.lastX = midX;
      st.lastY = midY;
      st.moved = false;
      st.startTime = now;
    }
  };

  const handleTouchMove = (e: TouchEvent<HTMLDivElement>) => {
    if (!trackpadActive) return;
    const canvas = getCanvas();
    if (!canvas || !cursorCanvasRef.current) return;
    const st = touchStateRef.current;

    if (st.mode === "one" && e.touches.length === 1) {
      const t = e.touches[0];
      const dx = t.clientX - st.lastX;
      const dy = t.clientY - st.lastY;
      st.lastX = t.clientX;
      st.lastY = t.clientY;
      if (Math.hypot(t.clientX - st.startX, t.clientY - st.startY) > 6) {
        st.moved = true;
      }
      const nextX = Math.max(
        0,
        Math.min(canvas.clientWidth, cursorCanvasRef.current.x + dx * TRACKPAD_GAIN),
      );
      const nextY = Math.max(
        0,
        Math.min(canvas.clientHeight, cursorCanvasRef.current.y + dy * TRACKPAD_GAIN),
      );
      cursorCanvasRef.current = { x: nextX, y: nextY };

      if (zoomMode === "1:1") {
        const screenEl = getScreenEl();
        if (screenEl) {
          const visLeft = screenEl.scrollLeft;
          const visTop = screenEl.scrollTop;
          const visRight = visLeft + screenEl.clientWidth;
          const visBottom = visTop + screenEl.clientHeight;
          if (nextX < visLeft + EDGE_PAN_MARGIN && dx < 0) {
            screenEl.scrollLeft = Math.max(
              0,
              visLeft - Math.min(EDGE_PAN_MAX_DELTA, Math.abs(dx * TRACKPAD_GAIN)),
            );
          } else if (nextX > visRight - EDGE_PAN_MARGIN && dx > 0) {
            screenEl.scrollLeft = visLeft + Math.min(EDGE_PAN_MAX_DELTA, Math.abs(dx * TRACKPAD_GAIN));
          }
          if (nextY < visTop + EDGE_PAN_MARGIN && dy < 0) {
            screenEl.scrollTop = Math.max(
              0,
              visTop - Math.min(EDGE_PAN_MAX_DELTA, Math.abs(dy * TRACKPAD_GAIN)),
            );
          } else if (nextY > visBottom - EDGE_PAN_MARGIN && dy > 0) {
            screenEl.scrollTop = visTop + Math.min(EDGE_PAN_MAX_DELTA, Math.abs(dy * TRACKPAD_GAIN));
          }
        }
      }

      syncCursorOverlay();
      const pt = canvasToClient(cursorCanvasRef.current);
      if (pt) {
        dispatchCanvasMouse(canvas, "mousemove", pt.clientX, pt.clientY, st.dragButtonDown ? 1 : 0);
      }
    } else if (st.mode === "two" && e.touches.length === 2) {
      const midX = (e.touches[0].clientX + e.touches[1].clientX) / 2;
      const midY = (e.touches[0].clientY + e.touches[1].clientY) / 2;
      const dx = midX - st.lastX;
      const dy = midY - st.lastY;
      st.lastX = midX;
      st.lastY = midY;
      if (Math.hypot(midX - st.startX, midY - st.startY) > 12) {
        st.moved = true;
      }
      const pt = canvasToClient(cursorCanvasRef.current);
      if (pt && st.moved) {
        dispatchCanvasWheel(canvas, pt.clientX, pt.clientY, -dx * 1.8, -dy * 1.8);
      }
    }
  };

  const handleTouchEnd = (e: TouchEvent<HTMLDivElement>) => {
    if (!trackpadActive) return;
    const canvas = getCanvas();
    const st = touchStateRef.current;
    const now = Date.now();
    const elapsed = now - st.startTime;

    if (st.dragButtonDown) {
      if (e.touches.length === 0) {
        const pt = cursorCanvasRef.current ? canvasToClient(cursorCanvasRef.current) : null;
        if (canvas && pt) {
          dispatchCanvasMouse(canvas, "mouseup", pt.clientX, pt.clientY, 0);
        } else {
          forceReleaseNoVncCapture();
        }
        st.dragButtonDown = false;
        st.mode = "none";
      }
      return;
    }

    if (st.mode === "one" && e.touches.length === 0) {
      if (!st.moved && elapsed < 240 && canvas && cursorCanvasRef.current) {
        const pt = canvasToClient(cursorCanvasRef.current);
        if (pt) {
          dispatchCanvasMouse(canvas, "mousemove", pt.clientX, pt.clientY, 0);
          dispatchCanvasMouse(canvas, "mousedown", pt.clientX, pt.clientY, 1);
          dispatchCanvasMouse(canvas, "mouseup", pt.clientX, pt.clientY, 0);
          st.lastTapTime = now;
        }
      }
      st.mode = "none";
    } else if (st.mode === "two" && e.touches.length === 0) {
      if (!st.moved && elapsed < 280 && canvas && cursorCanvasRef.current) {
        const pt = canvasToClient(cursorCanvasRef.current);
        if (pt) {
          dispatchCanvasMouse(canvas, "mousemove", pt.clientX, pt.clientY, 0);
          dispatchCanvasMouse(canvas, "mousedown", pt.clientX, pt.clientY, 2);
          dispatchCanvasMouse(canvas, "mouseup", pt.clientX, pt.clientY, 0);
        }
      }
      st.mode = "none";
    }
  };

  const handleTouchCancel = () => {
    touchStateRef.current.dragButtonDown = false;
    touchStateRef.current.mode = "none";
    forceReleaseNoVncCapture();
  };

  const sendSpecialKey = (keyName: string) => {
    const rfb = rfbRef.current;
    const spec = SPECIAL_KEYS[keyName];
    if (!rfb || !spec || viewOnly) return;
    rfb.sendKey(spec.keysym, spec.code);
    releaseAllModifiers();
  };

  const toggleStickyModifier = (mod: ModifierKeyName) => {
    const rfb = rfbRef.current;
    if (!rfb || viewOnly) return;
    const spec = MODIFIER_KEYS[mod];
    const active = activeModsRef.current.includes(mod);
    if (active) {
      rfb.sendKey(spec.keysym, spec.code, false);
      setActiveMods((prev) => prev.filter((m) => m !== mod));
    } else {
      rfb.sendKey(spec.keysym, spec.code, true);
      setActiveMods((prev) => [...prev, mod]);
    }
  };

  const sendCommittedText = (text: string) => {
    const rfb = rfbRef.current;
    if (!rfb || viewOnly || !text) return;
    for (const ch of text) {
      const spec = charToKeysym(ch);
      if (spec) {
        rfb.sendKey(spec.keysym, spec.code);
      }
    }
    releaseAllModifiers();
  };

  const handleProxyKeyDown = (e: KeyboardEvent<HTMLInputElement>) => {
    if (composingRef.current) return;
    if (SPECIAL_KEYS[e.key]) {
      e.preventDefault();
      sendSpecialKey(e.key);
    }
  };

  const handleProxyInput = (e: FormEvent<HTMLInputElement>) => {
    if (composingRef.current) return;
    const target = e.currentTarget;
    if (!target.value) return;
    sendCommittedText(target.value);
    target.value = "";
  };

  const handleToggleKeyboard = () => {
    if (viewOnly) return;
    const next = !kbdOpen;
    setKbdOpen(next);
    if (next) {
      setClipOpen(false);
      window.requestAnimationFrame(() => kbdInputRef.current?.focus());
    } else {
      kbdInputRef.current?.blur();
      rfbRef.current?.focus({ preventScroll: true });
    }
  };

  const submitPassword = (e: FormEvent) => {
    e.preventDefault();
    if (!rfbRef.current) return;
    rfbRef.current.sendCredentials({ password });
    setPassword("");
    setStatus("connecting");
  };

  const handleHudPull = async () => {
    const txt = await onPullClipboard();
    if (txt !== null) flashNotice(`Read ${txt.length} chars from remote clipboard`);
  };

  const handleHudPush = async () => {
    const ok = await onPushClipboard();
    if (ok) flashNotice("Updated remote clipboard");
  };

  const handleRfbPaste = () => {
    if (!rfbRef.current || viewOnly || !clipText) return;
    rfbRef.current.clipboardPasteFrom(clipText);
    flashNotice("Sent text to VNC clipboard");
  };

  return (
    <div
      ref={containerRef}
      className={cn(
        "relative flex min-w-0 flex-1 flex-col overflow-hidden bg-black",
        isFullscreen
          ? "fixed inset-0 z-50 h-dvh w-screen"
          : "min-h-[300px] rounded-[8px] border border-line sm:min-h-[360px]",
      )}
    >
      {!isFullscreen && (
        <div className="flex flex-wrap items-center justify-between gap-1.5 border-b border-line-subtle bg-surface px-2.5 py-1.5 text-xs">
          <div className="flex items-center gap-2">
            <Badge
              variant={status === "connected" ? "ok" : status === "auth" ? "warn" : "neutral"}
              className="font-mono"
            >
              {status}
            </Badge>
            <span className="hidden font-mono text-fg-secondary sm:inline">RFB 3.8</span>
          </div>

          <div className="flex flex-wrap items-center gap-1">
            <Button
              variant={zoomMode === "1:1" ? "selected" : "secondary"}
              size="xs"
              onClick={() => setZoomMode((z) => (z === "fit" ? "1:1" : "fit"))}
              title={zoomMode === "fit" ? "Switch to 1:1 native zoom" : "Fit screen to viewport"}
            >
              {zoomMode === "fit" ? <ZoomIn /> : <ZoomOut />}
              <span>{zoomMode === "fit" ? "Fit" : "1:1"}</span>
            </Button>

            {!viewOnly && (
              <>
                <Button
                  variant={touchMode === "trackpad" ? "selected" : "secondary"}
                  size="xs"
                  onClick={() => setTouchMode((m) => (m === "trackpad" ? "direct" : "trackpad"))}
                  title={
                    touchMode === "trackpad"
                      ? "Trackpad mode active (tap to switch to Direct)"
                      : "Direct touch mode active (tap to switch to Trackpad)"
                  }
                >
                  {touchMode === "trackpad" ? <MousePointer2 /> : <Hand />}
                  <span className="hidden sm:inline">
                    {touchMode === "trackpad" ? "Trackpad" : "Direct"}
                  </span>
                </Button>
                <Button
                  variant={kbdOpen ? "selected" : "secondary"}
                  size="icon-xs"
                  onClick={handleToggleKeyboard}
                  title="Toggle virtual keyboard"
                  aria-label="Toggle virtual keyboard"
                >
                  <Keyboard />
                </Button>
                <Button
                  variant={keysOpen ? "selected" : "secondary"}
                  size="icon-xs"
                  onClick={() => setKeysOpen((v) => !v)}
                  title="Toggle extra keys"
                  aria-label="Toggle extra keys"
                >
                  <Command />
                </Button>
              </>
            )}

            <Button
              variant="default"
              size="xs"
              onClick={toggleFullscreen}
              title="Enter fullscreen"
              aria-label="Enter fullscreen"
            >
              <Maximize2 />
              <span>Fullscreen</span>
            </Button>
          </div>
        </div>
      )}

      {isFullscreen && (
        <div
          className="pointer-events-none absolute inset-x-0 top-0 z-20 flex flex-col items-end gap-1.5 px-2.5 pt-[max(0.5rem,env(safe-area-inset-top))] pr-[max(0.625rem,env(safe-area-inset-right))] pl-[max(0.625rem,env(safe-area-inset-left))]"
        >
          {!hudExpanded ? (
            <div className="pointer-events-auto inline-flex items-center gap-1 rounded-full border border-line-strong bg-surface/85 px-2 py-1 text-xs shadow-lg backdrop-blur">
              <span
                className={cn(
                  "h-2 w-2 rounded-full",
                  status === "connected" ? (viewOnly ? "bg-ok" : "bg-error") : "bg-warn",
                )}
              />
              <button
                type="button"
                onClick={() => setHudExpanded(true)}
                className="inline-flex cursor-pointer items-center gap-1 px-1 font-mono text-[11px] font-medium text-fg"
                aria-label="Expand VNC controls"
              >
                <span>{viewOnly ? "View" : "Ctrl"}</span>
                <ChevronDown className="h-3.5 w-3.5 text-fg-muted" />
              </button>
              <Button
                variant="ghost"
                size="icon-xs"
                onClick={exitFullscreen}
                aria-label="Exit fullscreen"
                title="Exit fullscreen"
              >
                <Minimize2 />
              </Button>
            </div>
          ) : (
            <div className="pointer-events-auto flex max-w-full items-center gap-1 overflow-x-auto rounded-lg border border-line-strong bg-surface/90 px-2 py-1.5 text-xs shadow-xl backdrop-blur">
              <Badge
                variant={status === "connected" ? "ok" : status === "auth" ? "warn" : "neutral"}
                className="shrink-0 font-mono"
              >
                {status}
              </Badge>

              <Button
                variant={!viewOnly ? "destructive" : "secondary"}
                size="xs"
                disabled={!canControlHost}
                onClick={onToggleControl}
              >
                {!viewOnly ? <MousePointerClick /> : <Eye />}
                <span>{!viewOnly ? "Control" : "View-only"}</span>
              </Button>

              <Button
                variant={zoomMode === "1:1" ? "selected" : "secondary"}
                size="xs"
                onClick={() => setZoomMode((z) => (z === "fit" ? "1:1" : "fit"))}
              >
                {zoomMode === "fit" ? <ZoomIn /> : <ZoomOut />}
                <span>{zoomMode === "fit" ? "Fit" : "1:1"}</span>
              </Button>

              {!viewOnly && (
                <>
                  <Button
                    variant={touchMode === "trackpad" ? "selected" : "secondary"}
                    size="xs"
                    onClick={() => setTouchMode((m) => (m === "trackpad" ? "direct" : "trackpad"))}
                  >
                    {touchMode === "trackpad" ? <MousePointer2 /> : <Hand />}
                    <span>{touchMode === "trackpad" ? "Trackpad" : "Direct"}</span>
                  </Button>

                  <Button
                    variant={kbdOpen ? "selected" : "secondary"}
                    size="xs"
                    onClick={handleToggleKeyboard}
                    title="Toggle virtual keyboard"
                    aria-label="Toggle virtual keyboard"
                  >
                    <Keyboard />
                    <span className="hidden sm:inline">Keyboard</span>
                  </Button>

                  <Button
                    variant={keysOpen ? "selected" : "secondary"}
                    size="xs"
                    onClick={() => setKeysOpen((v) => !v)}
                    title="Toggle extra keys"
                    aria-label="Toggle extra keys"
                  >
                    <Command />
                    <span className="hidden sm:inline">Keys</span>
                  </Button>
                </>
              )}

              <Button
                variant={clipOpen ? "selected" : "secondary"}
                size="xs"
                onClick={() => {
                  setClipOpen((v) => !v);
                  setKbdOpen(false);
                }}
                title="Toggle remote clipboard"
                aria-label="Toggle remote clipboard"
              >
                <Clipboard />
                <span className="hidden sm:inline">Clipboard</span>
              </Button>

              <Button
                variant="secondary"
                size="icon-xs"
                onClick={onReconnect}
                title="Reconnect VNC"
                aria-label="Reconnect VNC"
              >
                <RefreshCw />
              </Button>

              <Button
                variant="ghost"
                size="icon-xs"
                onClick={() => setHudExpanded(false)}
                title="Collapse toolbar"
                aria-label="Collapse toolbar"
              >
                <ChevronUp />
              </Button>

              <Button
                variant="secondary"
                size="xs"
                onClick={exitFullscreen}
                aria-label="Exit fullscreen"
              >
                <Minimize2 />
                <span className="hidden sm:inline">Exit</span>
              </Button>
            </div>
          )}

          {(hudNotice || vncError) && (
            <div
              className={cn(
                "pointer-events-auto max-w-sm rounded-md border px-2.5 py-1 text-[11px] shadow-md backdrop-blur",
                vncError
                  ? "border-error-border bg-surface/95 text-error"
                  : "border-brand-border bg-surface/95 text-fg",
              )}
            >
              {vncError || hudNotice}
            </div>
          )}
        </div>
      )}

      <div className="relative min-h-0 min-w-0 flex-1 overflow-hidden">
        <div ref={hostRef} className="h-full w-full min-w-0 overflow-hidden" />

        {trackpadActive && (
          <div
            ref={overlayRef}
            onTouchStart={handleTouchStart}
            onTouchMove={handleTouchMove}
            onTouchEnd={handleTouchEnd}
            onTouchCancel={handleTouchCancel}
            className="absolute inset-0 z-10 touch-none select-none bg-transparent"
            aria-label="VNC trackpad surface"
          >
            {cursorOverlayPos && (
              <div
                style={{
                  transform: `translate(${Math.round(cursorOverlayPos.x)}px, ${Math.round(cursorOverlayPos.y)}px)`,
                }}
                className="pointer-events-none absolute top-0 left-0 -translate-x-1/2 -translate-y-1/2"
              >
                <span className="block h-5 w-5 rounded-full border-2 border-brand bg-brand/25 shadow-[0_0_0_1px_rgba(0,0,0,0.85)]" />
                <span className="absolute top-1/2 left-1/2 block h-1.5 w-1.5 -translate-x-1/2 -translate-y-1/2 rounded-full bg-white shadow-[0_0_2px_rgba(0,0,0,0.9)]" />
              </div>
            )}
          </div>
        )}
      </div>

      {clipOpen && (
        <div
          style={{ bottom: keyboardInset > 0 ? keyboardInset : 0 }}
          className="absolute inset-x-0 z-20 flex max-h-[45dvh] flex-col gap-2.5 border-t border-line-strong bg-surface/95 p-3 pb-[max(0.75rem,env(safe-area-inset-bottom))] text-xs shadow-2xl backdrop-blur"
        >
          <div className="flex items-center justify-between gap-2">
            <div className="flex items-center gap-2 font-semibold text-fg">
              <Clipboard className="h-3.5 w-3.5 text-brand-fg" />
              <span>Remote clipboard</span>
              <Badge variant={hasClipboard ? "ok" : "neutral"} className="font-mono text-[10px]">
                {hasClipboard ? "enabled" : "off"}
              </Badge>
            </div>
            <Button
              variant="ghost"
              size="icon-xs"
              onClick={() => setClipOpen(false)}
              aria-label="Close clipboard"
            >
              <X />
            </Button>
          </div>

          <Textarea
            rows={4}
            value={clipText}
            onChange={(e) => onClipTextChange(e.target.value)}
            placeholder="Read remote clipboard or enter text to push..."
            className="font-mono text-[16px] sm:text-xs"
          />

          <div className="flex flex-wrap items-center gap-2">
            {hasClipboard && (
              <>
                <Button
                  variant="secondary"
                  size="sm"
                  className="flex-1"
                  disabled={clipBusy}
                  onClick={() => void handleHudPull()}
                >
                  Read (GET)
                </Button>
                <Button
                  variant="default"
                  size="sm"
                  className="flex-1"
                  disabled={clipBusy}
                  onClick={() => void handleHudPush()}
                >
                  Push (PUT)
                </Button>
              </>
            )}
            {!viewOnly && !hasClipboard && (
              <Button
                variant="default"
                size="sm"
                className="flex-1"
                disabled={!clipText || status !== "connected"}
                onClick={handleRfbPaste}
              >
                <Send />
                Send to VNC
              </Button>
            )}
          </div>
        </div>
      )}

      {!viewOnly && (keysOpen || kbdOpen) && !clipOpen && (
        <div
          style={{ bottom: keyboardInset > 0 ? keyboardInset : 0 }}
          className="absolute inset-x-0 z-20 flex flex-col gap-1.5 border-t border-line-strong bg-surface/95 px-2.5 py-2 pb-[max(0.5rem,env(safe-area-inset-bottom))] text-xs shadow-2xl backdrop-blur"
        >
          {keysOpen && (
            <div className="flex items-center gap-1 overflow-x-auto pb-0.5">
              {(["Control", "Alt", "Super"] as ModifierKeyName[]).map((mod) => {
                const active = activeMods.includes(mod);
                return (
                  <Button
                    key={mod}
                    variant={active ? "default" : "secondary"}
                    size="xs"
                    className="shrink-0 font-mono"
                    onClick={() => toggleStickyModifier(mod)}
                  >
                    {mod === "Control" ? "Ctrl" : mod}
                  </Button>
                );
              })}
              {[
                ["Esc", "Escape"],
                ["Tab", "Tab"],
                ["←", "ArrowLeft"],
                ["↑", "ArrowUp"],
                ["↓", "ArrowDown"],
                ["→", "ArrowRight"],
                ["Home", "Home"],
                ["End", "End"],
                ["PgUp", "PageUp"],
                ["PgDn", "PageDown"],
              ].map(([label, keyName]) => (
                <Button
                  key={keyName}
                  variant="secondary"
                  size="xs"
                  className="shrink-0 font-mono"
                  onClick={() => sendSpecialKey(keyName)}
                >
                  {label}
                </Button>
              ))}
              <Button
                variant="destructive"
                size="xs"
                className="shrink-0 font-mono"
                onClick={() => {
                  rfbRef.current?.sendCtrlAltDel();
                  releaseAllModifiers();
                }}
              >
                Ctrl+Alt+Del
              </Button>
            </div>
          )}

          {kbdOpen && (
            <div className="flex items-center gap-1.5">
              <input
                ref={kbdInputRef}
                type="text"
                autoComplete="off"
                autoCorrect="off"
                autoCapitalize="none"
                spellCheck={false}
                onCompositionStart={() => {
                  composingRef.current = true;
                }}
                onCompositionEnd={(e) => {
                  composingRef.current = false;
                  const val = e.currentTarget.value;
                  if (val) {
                    sendCommittedText(val);
                    e.currentTarget.value = "";
                  }
                }}
                onInput={handleProxyInput}
                onKeyDown={handleProxyKeyDown}
                placeholder="Type here to send keys to remote desktop..."
                className="h-9 min-w-0 flex-1 rounded-[6px] border border-line bg-raised px-2.5 font-mono text-[16px] text-fg outline-none focus:border-brand"
              />
              <Button
                variant="secondary"
                size="sm"
                onClick={() => sendSpecialKey("Backspace")}
                aria-label="Send Backspace"
              >
                Bksp
              </Button>
              <Button
                variant="secondary"
                size="sm"
                onClick={() => sendSpecialKey("Enter")}
                aria-label="Send Enter"
              >
                Enter
              </Button>
              <Button
                variant="ghost"
                size="icon-sm"
                onClick={handleToggleKeyboard}
                aria-label="Close keyboard"
              >
                <X />
              </Button>
            </div>
          )}
        </div>
      )}

      {status === "auth" && (
        <div className="absolute inset-0 z-30 grid place-items-center bg-black/70 p-4">
          <form
            onSubmit={submitPassword}
            className="flex w-full max-w-xs flex-col gap-3 rounded-[8px] border border-line bg-surface p-4 text-xs"
          >
            <div className="font-semibold text-fg">VNC password required</div>
            <Input
              type="password"
              autoFocus
              value={password}
              onChange={(e) => setPassword(e.target.value)}
              placeholder="Enter VNC password"
            />
            <Button type="submit" variant="default" size="sm">
              Authenticate
            </Button>
          </form>
        </div>
      )}
    </div>
  );
});
