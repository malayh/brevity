import { useState } from "react";
import { Copy, Globe, Network, Terminal } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { Checkbox } from "@/components/ui/checkbox";
import { useToast } from "@/lib/toast";
import {
  ensureBrowserApi,
  parseConnectedBrowsers,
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
  const [selectedBrowser, setSelectedBrowser] = useState<string>("");
  const [ensuring, setEnsuring] = useState(false);
  const [browserState, setBrowserState] = useState<BrowserEnsureResponse | null>(null);

  const online = detail.status === "online";
  const hasBrowser = detail.services.some((s) => s.name === "cdp" && s.builtin);
  const connectedBrowsers = parseConnectedBrowsers(detail.system_info);
  const serviceFlags = detail.services.map((s) => `--services ${s.name}`).join(" ");
  const attachCmd = `brevity machine attach ${detail.slug} --mount /tmp/${detail.slug} ${serviceFlags} --lease 300`.replace(
    /\s+/g,
    " ",
  );
  const browserCmd = selectedBrowser
    ? `brevity machine browser ${detail.slug} --browser ${selectedBrowser} --local-port 9222`
    : `brevity machine browser ${detail.slug} --local-port 9222`;

  const copyText = (text: string, label: string) => {
    void navigator.clipboard?.writeText(text);
    toast.push(`Copied ${label}`);
  };

  const handleEnsureBrowser = async (browserLabel?: string) => {
    const target = browserLabel ?? (selectedBrowser || undefined);
    setEnsuring(true);
    try {
      const res = await ensureBrowserApi(tenant, detail.slug, headless, target);
      setBrowserState(res);
      toast.push(`Browser CDP ready (${res.browser})`);
    } catch (err) {
      toast.push(err instanceof Error ? err.message : "Browser ensure failed", "error");
    } finally {
      setEnsuring(false);
    }
  };

  return (
    <div className="flex flex-1 flex-col gap-3 overflow-y-auto p-3 text-xs sm:gap-4 sm:p-5">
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
                  <div className="flex min-w-0 max-w-full items-center gap-2">
                    <code className="min-w-0 flex-1 overflow-x-auto whitespace-nowrap rounded border border-line bg-raised px-2 py-1 font-mono text-[11px] text-fg-secondary">
                      {cmd}
                    </code>
                    <Button
                      variant="ghost"
                      size="icon-xs"
                      className="shrink-0"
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
              Connect via the Brevity browser extension or CDP on{" "}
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

        {hasBrowser && connectedBrowsers.length > 0 && (
          <div className="flex flex-col gap-2">
            <div className="text-[11px] font-medium text-fg-muted">
              Connected extension browsers ({connectedBrowsers.length})
            </div>
            <div className="divide-y divide-line-subtle rounded-[6px] border border-line bg-raised">
              {connectedBrowsers.map((br) => {
                const cmd = `brevity machine browser ${detail.slug} --browser ${br.label} --local-port 9222`;
                const isSelected = selectedBrowser === br.label;
                return (
                  <div
                    key={br.id}
                    className="flex flex-wrap items-center justify-between gap-2 px-3 py-2"
                  >
                    <div className="flex flex-wrap items-center gap-2">
                      <button
                        type="button"
                        onClick={() => setSelectedBrowser(isSelected ? "" : br.label)}
                        className="font-mono font-semibold text-fg hover:underline"
                      >
                        {br.label}
                      </button>
                      <span className="text-fg-secondary">{br.browser}</span>
                      {br.is_default && <Badge variant="brand">default</Badge>}
                      {br.humanize && <Badge variant="brand">humanize</Badge>}
                      {br.paused ? (
                        <Badge variant="neutral">paused</Badge>
                      ) : (
                        <Badge variant="ok">connected</Badge>
                      )}
                      {br.attached_tabs > 0 && (
                        <Badge variant="neutral">{br.attached_tabs} tabs</Badge>
                      )}
                      {isSelected && <Badge variant="brand">selected</Badge>}
                    </div>
                    <div className="flex items-center gap-1.5">
                      <Button
                        variant="ghost"
                        size="xs"
                        disabled={!online || br.paused || ensuring}
                        onClick={() => {
                          setSelectedBrowser(br.label);
                          void handleEnsureBrowser(br.label);
                        }}
                      >
                        Ensure
                      </Button>
                      <Button
                        variant="ghost"
                        size="icon-xs"
                        title="Copy browser command"
                        onClick={() => copyText(cmd, "browser command")}
                      >
                        <Copy />
                      </Button>
                    </div>
                  </div>
                );
              })}
            </div>
          </div>
        )}

        {hasBrowser && connectedBrowsers.length === 0 && (
          <div className="rounded-[6px] border border-line bg-raised px-3 py-2 text-fg-muted">
            No browser extension connected yet. Run{" "}
            <code className="font-mono">brevity machine browser-ext install</code> on{" "}
            <code className="font-mono">{detail.slug}</code> and load{" "}
            <code className="font-mono">~/.brevity/extension</code> in Brave or Chrome.
          </div>
        )}

        {!hasBrowser && (
          <div className="rounded-[6px] border border-line bg-raised px-3 py-2 text-fg-muted">
            The <code className="font-mono">browser</code> capability is disabled in{" "}
            <code className="font-mono">machine.toml</code> on this host.
          </div>
        )}

        {browserState && (
          <div className="flex flex-col gap-2 rounded-[6px] border border-ok-border bg-ok-subtle p-3 font-mono text-[11px]">
            <div>
              status: {browserState.cdp_ready ? "ready" : "starting"} · mode:{" "}
              {browserState.mode ?? "cdp"} · browser: {browserState.browser} · remote port:{" "}
              {browserState.remote_port}
            </div>
            <div className="flex min-w-0 items-center justify-between gap-2">
              <code className="min-w-0 flex-1 overflow-x-auto whitespace-nowrap">{browserCmd}</code>
              <Button
                variant="secondary"
                size="xs"
                className="shrink-0"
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
