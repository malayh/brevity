import { useState } from "react";
import { Copy, Globe, Network, Terminal } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { Checkbox } from "@/components/ui/checkbox";
import { useToast } from "@/lib/toast";
import {
  ensureBrowserApi,
  type BrowserEnsureResponse,
  type MachineDetailResponse,
} from "./api";

export function ServicesTab({
  tenant,
  detail,
}: {
  tenant: string;
  detail: MachineDetailResponse;
}) {
  const toast = useToast();
  const [headless, setHeadless] = useState(false);
  const [ensuring, setEnsuring] = useState(false);
  const [browserState, setBrowserState] = useState<BrowserEnsureResponse | null>(null);

  const online = detail.status === "online";
  const hasBrowser = detail.services.some((s) => s.name === "cdp" && s.builtin);
  const serviceFlags = detail.services.map((s) => `--services ${s.name}`).join(" ");
  const attachCmd = `brevity machine attach ${detail.slug} --mount /tmp/${detail.slug} ${serviceFlags} --lease 300`.replace(
    /\s+/g,
    " ",
  );
  const browserCmd = `brevity machine browser ${detail.slug} --local-port 9222`;

  const copyText = (text: string, label: string) => {
    void navigator.clipboard?.writeText(text);
    toast.push(`Copied ${label}`);
  };

  const handleEnsureBrowser = async () => {
    setEnsuring(true);
    try {
      const res = await ensureBrowserApi(tenant, detail.slug, headless);
      setBrowserState(res);
      toast.push(`Browser CDP ready on port ${res.remote_port}`);
    } catch (err) {
      toast.push(err instanceof Error ? err.message : "Browser ensure failed", "error");
    } finally {
      setEnsuring(false);
    }
  };

  return (
    <div className="flex flex-1 flex-col gap-4 overflow-y-auto p-5 text-xs">
      <Card className="overflow-hidden">
        <div className="flex items-center justify-between border-b border-line-subtle px-4 py-2.5">
          <div className="flex items-center gap-2 font-semibold">
            <Network className="h-4 w-4 text-brand-fg" />
            <span>Declared services ({detail.services.length})</span>
          </div>
          <span className="font-mono text-[11px] text-fg-muted">machine.toml</span>
        </div>
        {detail.services.length === 0 ? (
          <div className="px-4 py-5 text-fg-muted">
            No loopback services declared on this machine.
          </div>
        ) : (
          <div className="divide-y divide-line-subtle">
            {detail.services.map((svc) => {
              const cmd = `brevity machine tunnel ${detail.slug} --service ${svc.name}`;
              return (
                <div
                  key={svc.name}
                  className="flex flex-wrap items-center justify-between gap-3 px-4 py-3"
                >
                  <div className="flex items-center gap-2">
                    <span className="font-mono font-semibold text-fg">{svc.name}</span>
                    <Badge variant="neutral" className="font-mono text-[10px]">
                      {svc.protocol}
                    </Badge>
                    {svc.builtin && <Badge variant="brand">builtin</Badge>}
                  </div>
                  <div className="flex items-center gap-2">
                    <code className="rounded border border-line bg-raised px-2 py-1 font-mono text-[11px] text-fg-secondary">
                      {cmd}
                    </code>
                    <Button
                      variant="ghost"
                      size="icon-xs"
                      title="Copy tunnel command"
                      onClick={() => copyText(cmd, "tunnel command")}
                    >
                      <Copy />
                    </Button>
                  </div>
                </div>
              );
            })}
          </div>
        )}
      </Card>

      <Card className="flex flex-col gap-3 p-4">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="space-y-0.5">
            <div className="flex items-center gap-2 font-semibold">
              <Globe className="h-4 w-4 text-brand-fg" />
              <span>Browser CDP session</span>
            </div>
            <p className="text-fg-secondary">
              Attach to a running Chromium/Brave instance or launch one on{" "}
              <code className="font-mono">{detail.slug}</code>.
            </p>
          </div>
          <div className="flex items-center gap-3">
            <label className="flex cursor-pointer items-center gap-1.5 text-fg-secondary">
              <Checkbox
                checked={headless}
                onCheckedChange={(v) => setHeadless(v === true)}
                disabled={!online || !hasBrowser}
              />
              <span>Headless</span>
            </label>
            <Button
              variant="default"
              size="sm"
              disabled={!online || !hasBrowser || ensuring}
              onClick={() => void handleEnsureBrowser()}
            >
              {ensuring ? "Starting..." : "Ensure browser"}
            </Button>
          </div>
        </div>

        {!hasBrowser && (
          <div className="rounded-[6px] border border-line bg-raised px-3 py-2 text-fg-muted">
            The <code className="font-mono">browser</code> capability is disabled in{" "}
            <code className="font-mono">machine.toml</code> on this host.
          </div>
        )}

        {browserState && (
          <div className="flex flex-col gap-2 rounded-[6px] border border-ok-border bg-ok-subtle p-3 font-mono text-[11px]">
            <div>
              status: {browserState.cdp_ready ? "ready" : "starting"} · browser:{" "}
              {browserState.browser} · remote port: {browserState.remote_port}
            </div>
            <div className="flex items-center justify-between gap-2">
              <code className="truncate">{browserCmd}</code>
              <Button
                variant="secondary"
                size="xs"
                onClick={() => copyText(browserCmd, "browser command")}
              >
                <Copy />
                Copy
              </Button>
            </div>
          </div>
        )}
      </Card>

      <Card className="flex flex-col gap-2 p-4">
        <div className="flex items-center justify-between gap-2">
          <div className="flex items-center gap-2 font-semibold">
            <Terminal className="h-4 w-4 text-brand-fg" />
            <span>Composite local attach</span>
          </div>
          <Button
            variant="secondary"
            size="xs"
            onClick={() => copyText(attachCmd, "attach command")}
          >
            <Copy />
            Copy
          </Button>
        </div>
        <code className="block overflow-x-auto rounded-[6px] border border-line bg-raised p-2.5 font-mono text-[11px] text-fg-secondary">
          {attachCmd}
        </code>
      </Card>
    </div>
  );
}
