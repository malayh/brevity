import {
  lazy,
  Suspense,
  useEffect,
  useRef,
  useState,
  type FormEvent,
  type MouseEvent,
} from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import {
  AlertTriangle,
  Camera,
  Clipboard,
  Eye,
  Monitor,
  MousePointerClick,
  RefreshCw,
  Send,
  Unlock,
} from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Tabs, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { Textarea } from "@/components/ui/textarea";
import { useAuth } from "@/lib/auth";
import { useToast } from "@/lib/toast";
import {
  fetchScreenshotApi,
  getClipboardApi,
  getScreenInfoApi,
  putClipboardApi,
  releaseLeaseApi,
  sendScreenInputApi,
  type MachineDetailResponse,
} from "./api";
import type { VncCanvasHandle } from "./VncCanvas";

const LazyVnc = lazy(() =>
  import("./VncCanvas").then((m) => ({ default: m.VncCanvas })),
);

const MAX_CLIPBOARD_CHARS = 1024 * 1024;

export function ScreenTab({
  tenant,
  detail,
}: {
  tenant: string;
  detail: MachineDetailResponse;
}) {
  const { me } = useAuth();
  const queryClient = useQueryClient();
  const toast = useToast();
  const vncRef = useRef<VncCanvasHandle>(null);

  const online = detail.status === "online";
  const hasScreen = detail.offered_capabilities.includes("machine:screen:read");
  const hasClipboard = detail.offered_capabilities.includes("machine:clipboard");
  const isOwner = me?.tenants.find((t) => t.slug === tenant)?.role === "owner";

  const infoQuery = useQuery({
    queryKey: ["machine-screen", "info", tenant, detail.slug],
    queryFn: () => getScreenInfoApi(tenant, detail.slug),
    enabled: Boolean(online && hasScreen),
    retry: false,
  });

  const info = infoQuery.data;
  const vncSupported = info?.backend === "vnc";
  const canControlHost = Boolean(info?.control_enabled);

  const [modeOverride, setModeOverride] = useState<"vnc" | "snapshot" | null>(null);
  const mode: "vnc" | "snapshot" = modeOverride ?? (vncSupported ? "vnc" : "snapshot");
  const [controlEnabled, setControlEnabled] = useState(false);
  const [reconnectSeq, setReconnectSeq] = useState(0);
  const [vncError, setVncError] = useState<string | null>(null);
  const [snapClipOpen, setSnapClipOpen] = useState(false);

  const [shotUrl, setShotUrl] = useState<string | null>(null);
  const [shotDims, setShotDims] = useState({ w: 0, h: 0 });
  const [shotBusy, setShotBusy] = useState(false);
  const [pollMs, setPollMs] = useState<number>(0);
  const [typeText, setTypeText] = useState("");
  const [lastInput, setLastInput] = useState<string | null>(null);

  const [clipText, setClipText] = useState("");
  const [clipBusy, setClipBusy] = useState(false);

  useEffect(() => {
    setModeOverride(null);
    setControlEnabled(false);
    setVncError(null);
    setLastInput(null);
    setSnapClipOpen(false);
  }, [detail.slug]);

  const screenLease = detail.leases.find((l) => l.surface === "screen" || l.surface === "all");
  const leaseBlocked = Boolean(
    screenLease && !(screenLease.holder_user_id === me?.user.id && !screenLease.holder_token_id),
  );

  const captureShot = async () => {
    if (!online || !hasScreen || shotBusy) return;
    setShotBusy(true);
    try {
      const res = await fetchScreenshotApi(tenant, detail.slug, "jpeg", 80);
      const nextUrl = URL.createObjectURL(res.blob);
      setShotUrl((prev) => {
        if (prev) URL.revokeObjectURL(prev);
        return nextUrl;
      });
      setShotDims({
        w: res.screenWidth || info?.width || res.imageWidth,
        h: res.screenHeight || info?.height || res.imageHeight,
      });
    } catch (err) {
      toast.push(err instanceof Error ? err.message : "Screenshot failed", "error");
    } finally {
      setShotBusy(false);
    }
  };

  const infoReady = Boolean(info);

  useEffect(() => {
    if (mode !== "snapshot" || !online || !hasScreen || !infoReady) return;
    void captureShot();
    if (pollMs <= 0) return;
    const id = window.setInterval(() => void captureShot(), pollMs);
    return () => window.clearInterval(id);
  }, [mode, online, hasScreen, infoReady, detail.slug, pollMs]);

  useEffect(() => {
    return () => {
      if (shotUrl) URL.revokeObjectURL(shotUrl);
    };
  }, [shotUrl]);

  const handleForceRelease = async () => {
    if (!screenLease) return;
    try {
      await releaseLeaseApi(tenant, detail.slug, screenLease.surface, true);
      toast.push(`Force-released "${screenLease.surface}" lease`);
      await queryClient.invalidateQueries({ queryKey: ["machines", "detail", tenant, detail.slug] });
      setVncError(null);
      setReconnectSeq((n) => n + 1);
    } catch (err) {
      toast.push(err instanceof Error ? err.message : "Force release failed", "error");
    }
  };

  const mapCoords = (e: MouseEvent<HTMLImageElement>) => {
    const rect = e.currentTarget.getBoundingClientRect();
    const w = shotDims.w || info?.width || 1280;
    const h = shotDims.h || info?.height || 720;
    const x = Math.round(((e.clientX - rect.left) / rect.width) * w);
    const y = Math.round(((e.clientY - rect.top) / rect.height) * h);
    return { x: Math.max(0, Math.min(w - 1, x)), y: Math.max(0, Math.min(h - 1, y)) };
  };

  const handleShotClick = async (
    e: MouseEvent<HTMLImageElement>,
    action: "click" | "double_click",
    button = "left",
  ) => {
    if (!controlEnabled || !canControlHost) {
      toast.push("Switch to Control mode to send mouse clicks", "warn");
      return;
    }
    const { x, y } = mapCoords(e);
    try {
      await sendScreenInputApi(tenant, detail.slug, { action, x, y, button });
      setLastInput(`${action} (${x}, ${y})`);
      setTimeout(() => void captureShot(), 250);
    } catch (err) {
      toast.push(err instanceof Error ? err.message : "Input failed", "error");
    }
  };

  const handleSendKeys = async (keys: string[]) => {
    if (!controlEnabled || !canControlHost) {
      toast.push("Switch to Control mode to send keys", "warn");
      return;
    }
    try {
      await sendScreenInputApi(tenant, detail.slug, { action: "key", keys });
      setLastInput(`key ${keys.join("+")}`);
      setTimeout(() => void captureShot(), 250);
    } catch (err) {
      toast.push(err instanceof Error ? err.message : "Key input failed", "error");
    }
  };

  const handleTypeSubmit = async (e: FormEvent) => {
    e.preventDefault();
    if (!typeText || !controlEnabled || !canControlHost) return;
    try {
      await sendScreenInputApi(tenant, detail.slug, { action: "type", text: typeText });
      setLastInput(`typed ${typeText.length} chars`);
      setTypeText("");
      setTimeout(() => void captureShot(), 250);
    } catch (err) {
      toast.push(err instanceof Error ? err.message : "Type failed", "error");
    }
  };

  const handlePullClipboard = async (): Promise<string | null> => {
    setClipBusy(true);
    try {
      const txt = await getClipboardApi(tenant, detail.slug);
      setClipText(txt);
      toast.push(`Read ${txt.length} chars from remote clipboard`);
      return txt;
    } catch (err) {
      toast.push(err instanceof Error ? err.message : "Clipboard read failed", "error");
      return null;
    } finally {
      setClipBusy(false);
    }
  };

  const handlePushClipboard = async (): Promise<boolean> => {
    if (clipText.length > MAX_CLIPBOARD_CHARS) {
      toast.push("Clipboard text exceeds 1 MiB limit", "error");
      return false;
    }
    setClipBusy(true);
    try {
      await putClipboardApi(tenant, detail.slug, clipText);
      toast.push("Updated remote clipboard");
      return true;
    } catch (err) {
      toast.push(err instanceof Error ? err.message : "Clipboard write failed", "error");
      return false;
    } finally {
      setClipBusy(false);
    }
  };

  const toggleControl = () => {
    if (!canControlHost) return;
    setVncError(null);
    setControlEnabled((v) => !v);
  };

  const triggerReconnect = () => {
    setVncError(null);
    setReconnectSeq((n) => n + 1);
  };

  if (!online) {
    return (
      <div className="grid flex-1 place-items-center p-6 text-xs text-fg-muted">
        Machine is offline. Screen and clipboard require an active tunnel.
      </div>
    );
  }

  const clipboardCard = (
    <Card className="flex h-fit flex-col gap-3 p-4">
      <div className="flex items-center justify-between gap-2">
        <div className="flex items-center gap-2 font-semibold">
          <Clipboard className="h-4 w-4 text-brand-fg" />
          <span>Remote clipboard</span>
        </div>
        <Badge variant={hasClipboard ? "ok" : "neutral"} className="font-mono text-[10px]">
          {hasClipboard ? "enabled" : "off"}
        </Badge>
      </div>
      {!hasClipboard ? (
        <p className="text-fg-muted">
          Clipboard access is disabled in <code className="font-mono">machine.toml</code>.
        </p>
      ) : (
        <>
          <Textarea
            rows={8}
            value={clipText}
            onChange={(e) => setClipText(e.target.value)}
            placeholder="Click Read to pull remote clipboard or enter text to push..."
            className="font-mono text-xs"
          />
          <div className="flex items-center gap-2">
            <Button
              variant="secondary"
              size="sm"
              className="flex-1"
              disabled={clipBusy}
              onClick={() => void handlePullClipboard()}
            >
              Read (GET)
            </Button>
            <Button
              variant="default"
              size="sm"
              className="flex-1"
              disabled={clipBusy}
              onClick={() => void handlePushClipboard()}
            >
              Push (PUT)
            </Button>
          </div>
          <div className="text-[11px] text-fg-muted">
            UTF-8 text up to 1 MiB. Writing respects active <code className="font-mono">all</code>{" "}
            leases.
          </div>
        </>
      )}
    </Card>
  );

  return (
    <div className="flex min-h-0 min-w-0 flex-1 flex-col gap-3 overflow-y-auto p-3 text-xs sm:gap-4 sm:p-4">
      <div className="grid min-h-0 min-w-0 flex-1 gap-4 xl:grid-cols-[minmax(0,1fr)_290px]">
        <div className="flex min-h-0 min-w-0 flex-col gap-2.5 sm:gap-3">
          {!hasScreen ? (
            <Card className="grid min-h-[260px] flex-1 place-items-center p-6 text-center text-fg-muted">
              <div className="space-y-1.5">
                <Monitor className="mx-auto h-5 w-5" />
                <div className="font-semibold text-fg">Screen capability disabled</div>
                <p className="max-w-sm">
                  Enable <code className="font-mono">[screen]</code> in{" "}
                  <code className="font-mono">machine.toml</code> on {detail.slug} to use Live VNC
                  or Screenshots.
                </p>
              </div>
            </Card>
          ) : infoQuery.isLoading ? (
            <Card className="grid min-h-[260px] flex-1 place-items-center p-6 text-center text-fg-muted">
              Probing screen backend on {detail.slug}...
            </Card>
          ) : infoQuery.isError ? (
            <Card className="grid min-h-[260px] flex-1 place-items-center p-6 text-center text-fg-muted">
              <div className="space-y-2">
                <AlertTriangle className="mx-auto h-5 w-5 text-warn" />
                <div className="font-semibold text-fg">Screen backend unavailable</div>
                <p className="max-w-sm text-fg-secondary">
                  {infoQuery.error instanceof Error
                    ? infoQuery.error.message
                    : "Could not reach display server on this machine."}
                </p>
                <Button variant="secondary" size="xs" onClick={() => void infoQuery.refetch()}>
                  <RefreshCw />
                  Retry probe
                </Button>
              </div>
            </Card>
          ) : (
            <>
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex flex-wrap items-center gap-2">
                  <Tabs value={mode} onValueChange={(v) => setModeOverride(v as "vnc" | "snapshot")}>
                    <TabsList>
                      <TabsTrigger value="vnc" disabled={!vncSupported}>
                        Live VNC
                      </TabsTrigger>
                      <TabsTrigger value="snapshot">Snapshot</TabsTrigger>
                    </TabsList>
                  </Tabs>
                  {info && (
                    <Badge variant="neutral" className="hidden font-mono sm:inline-flex">
                      {info.width}×{info.height} · {info.backend}
                    </Badge>
                  )}
                </div>

                <div className="flex flex-wrap items-center gap-1.5">
                  <Button
                    variant={controlEnabled ? "destructive" : "secondary"}
                    size="xs"
                    disabled={!canControlHost}
                    title={
                      !canControlHost
                        ? "Host machine has allow_control = false in machine.toml"
                        : undefined
                    }
                    onClick={toggleControl}
                  >
                    {controlEnabled ? <MousePointerClick /> : <Eye />}
                    <span>{controlEnabled ? "Control active" : "View-only"}</span>
                  </Button>

                  <Button
                    variant={snapClipOpen && mode === "snapshot" ? "selected" : "secondary"}
                    size="xs"
                    className="xl:hidden"
                    onClick={() => {
                      if (mode === "vnc" && vncSupported) vncRef.current?.toggleClipboard();
                      else setSnapClipOpen((v) => !v);
                    }}
                  >
                    <Clipboard />
                    <span className="hidden sm:inline">Clipboard</span>
                  </Button>

                  {mode === "vnc" && vncSupported ? (
                    <Button
                      variant="secondary"
                      size="xs"
                      onClick={triggerReconnect}
                    >
                      <RefreshCw />
                      <span className="hidden sm:inline">Reconnect</span>
                    </Button>
                  ) : (
                    <>
                      <Select value={String(pollMs)} onValueChange={(v) => setPollMs(Number(v))}>
                        <SelectTrigger uiSize="sm" aria-label="Auto refresh" className="w-24 sm:w-28">
                          <SelectValue />
                        </SelectTrigger>
                        <SelectContent>
                          <SelectItem value="0">Manual</SelectItem>
                          <SelectItem value="2000">Every 2s</SelectItem>
                          <SelectItem value="5000">Every 5s</SelectItem>
                        </SelectContent>
                      </Select>
                      <Button
                        variant="secondary"
                        size="xs"
                        disabled={shotBusy}
                        onClick={() => void captureShot()}
                      >
                        <Camera />
                        <span>Capture</span>
                      </Button>
                    </>
                  )}
                </div>
              </div>

              {leaseBlocked && screenLease && (
                <div className="flex flex-wrap items-center justify-between gap-2 rounded-[6px] border border-[var(--brv-warn-border)] bg-[var(--brv-warn-subtle)] px-3 py-2 text-warn">
                  <span className="flex items-center gap-1.5">
                    <AlertTriangle className="h-4 w-4 shrink-0" />
                    <span>
                      <code className="font-mono font-semibold">{screenLease.holder_agent_id}</code>{" "}
                      holds <code className="font-mono">{screenLease.surface}</code> lease.{" "}
                      {controlEnabled
                        ? "Control calls will fail with 409 Conflict."
                        : "View-Only mode remains available."}
                    </span>
                  </span>
                  {isOwner && (
                    <Button
                      variant="destructive"
                      size="xs"
                      onClick={() => void handleForceRelease()}
                    >
                      <Unlock />
                      Force release
                    </Button>
                  )}
                </div>
              )}

              {vncError && (
                <div className="rounded-[6px] border border-error-border bg-error-subtle px-3 py-2 text-error">
                  {vncError}
                </div>
              )}

              {mode === "vnc" && vncSupported ? (
                <Suspense
                  fallback={
                    <Card className="grid min-h-[300px] flex-1 place-items-center text-fg-muted sm:min-h-[360px]">
                      Loading VNC client...
                    </Card>
                  }
                >
                  <LazyVnc
                    ref={vncRef}
                    tenant={tenant}
                    slug={detail.slug}
                    viewOnly={!controlEnabled}
                    canControlHost={canControlHost}
                    onToggleControl={toggleControl}
                    reconnectSeq={reconnectSeq}
                    onReconnect={triggerReconnect}
                    hasClipboard={hasClipboard}
                    clipText={clipText}
                    onClipTextChange={setClipText}
                    clipBusy={clipBusy}
                    onPullClipboard={handlePullClipboard}
                    onPushClipboard={handlePushClipboard}
                    vncError={vncError}
                    onError={(msg) => setVncError(msg)}
                  />
                </Suspense>
              ) : (
                <Card className="flex min-h-[300px] flex-1 flex-col overflow-hidden sm:min-h-[340px]">
                  <div className="flex flex-wrap items-center justify-between gap-2 border-b border-line-subtle bg-raised px-3 py-1.5">
                    <span className="min-w-0 truncate font-mono text-[11px] text-fg-secondary">
                      {lastInput || "Tap snapshot to send clicks when Control is active"}
                    </span>
                    <div className="flex flex-wrap items-center gap-1">
                      {[
                        ["Esc", ["Escape"]],
                        ["Enter", ["Enter"]],
                        ["Tab", ["Tab"]],
                        ["Ctrl+C", ["Ctrl", "c"]],
                        ["Cmd+L", ["Meta", "l"]],
                      ].map(([label, keys]) => (
                        <Button
                          key={label as string}
                          variant="secondary"
                          size="xs"
                          disabled={!controlEnabled || !canControlHost}
                          onClick={() => void handleSendKeys(keys as string[])}
                          className="font-mono"
                        >
                          {label as string}
                        </Button>
                      ))}
                    </div>
                  </div>

                  <div className="flex flex-1 items-center justify-center overflow-auto bg-black/90 p-2">
                    {shotUrl ? (
                      <img
                        src={shotUrl}
                        alt={`${detail.slug} screen`}
                        onClick={(e) => void handleShotClick(e, "click", "left")}
                        onDoubleClick={(e) => void handleShotClick(e, "double_click", "left")}
                        onContextMenu={(e) => {
                          e.preventDefault();
                          void handleShotClick(e, "click", "right");
                        }}
                        className="max-h-[460px] max-w-full cursor-crosshair select-none rounded border border-line object-contain"
                      />
                    ) : (
                      <div className="text-fg-muted">
                        {shotBusy ? "Capturing screenshot..." : "Click Capture to load screen."}
                      </div>
                    )}
                  </div>

                  <form
                    onSubmit={handleTypeSubmit}
                    className="flex items-center gap-2 border-t border-line-subtle bg-surface p-2.5"
                  >
                    <Input
                      uiSize="sm"
                      disabled={!controlEnabled || !canControlHost}
                      value={typeText}
                      onChange={(e) => setTypeText(e.target.value)}
                      placeholder={
                        controlEnabled
                          ? "Type text to send to remote screen..."
                          : "Enable Control mode to type text"
                      }
                    />
                    <Button
                      type="submit"
                      variant="default"
                      size="xs"
                      disabled={!controlEnabled || !canControlHost || !typeText}
                    >
                      <Send />
                      Type
                    </Button>
                  </form>
                </Card>
              )}

              {mode === "snapshot" && snapClipOpen && (
                <div className="xl:hidden">{clipboardCard}</div>
              )}
            </>
          )}
        </div>

        <div className="hidden xl:block">{clipboardCard}</div>
      </div>
    </div>
  );
}
