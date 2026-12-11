import { useEffect, useRef, useState, type FormEvent } from "react";
import RFB from "@novnc/novnc";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { buildWsUrl, createWsTicketApi } from "./api";

export function VncCanvas({
  tenant,
  slug,
  viewOnly,
  reconnectSeq,
  onError,
}: {
  tenant: string;
  slug: string;
  viewOnly: boolean;
  reconnectSeq: number;
  onError: (msg: string) => void;
}) {
  const hostRef = useRef<HTMLDivElement>(null);
  const rfbRef = useRef<RFB | null>(null);
  const onErrorRef = useRef(onError);
  onErrorRef.current = onError;
  const [status, setStatus] = useState<"connecting" | "connected" | "disconnected" | "auth">(
    "connecting",
  );
  const [password, setPassword] = useState("");

  useEffect(() => {
    const host = hostRef.current;
    if (!host) return;
    let disposed = false;
    setStatus("connecting");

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
        rfb.scaleViewport = true;
        rfbRef.current = rfb;

        rfb.addEventListener("connect", () => {
          if (!disposed) setStatus("connected");
        });
        rfb.addEventListener("disconnect", (ev) => {
          if (disposed) return;
          setStatus("disconnected");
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
  }, [tenant, slug, viewOnly, reconnectSeq]);

  const submitPassword = (e: FormEvent) => {
    e.preventDefault();
    if (!rfbRef.current) return;
    rfbRef.current.sendCredentials({ password });
    setPassword("");
    setStatus("connecting");
  };

  return (
    <div className="relative flex min-h-[360px] flex-1 flex-col overflow-hidden rounded-[8px] border border-line bg-black">
      <div className="flex items-center justify-between border-b border-line-subtle bg-surface px-3 py-1.5 text-xs">
        <span className="font-mono text-fg-secondary">RFB 3.8 Live Stream</span>
        <Badge
          variant={status === "connected" ? "ok" : status === "auth" ? "warn" : "neutral"}
          className="font-mono"
        >
          {status}
        </Badge>
      </div>
      <div ref={hostRef} className="min-h-0 flex-1 overflow-hidden" />
      {status === "auth" && (
        <div className="absolute inset-0 grid place-items-center bg-black/70 p-4">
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
}
