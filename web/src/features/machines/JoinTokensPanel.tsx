import { useState, type FormEvent } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Check, Copy, KeyRound, Plus, Trash2 } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { Checkbox } from "@/components/ui/checkbox";
import {
  Dialog,
  DialogContent,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { getApiBaseUrl, getGrpcBaseUrl, type AppSummaryView } from "@/lib/api";
import { useToast } from "@/lib/toast";
import {
  createJoinTokenApi,
  formatAppScope,
  listJoinTokensApi,
  revokeJoinTokenApi,
  type AppScopeJson,
  type CreateJoinTokenResponse,
} from "./api";

export function JoinTokensPanel({
  tenant,
  apps,
  onOpenMint,
}: {
  tenant: string;
  apps: AppSummaryView[];
  onOpenMint: () => void;
}) {
  const queryClient = useQueryClient();
  const toast = useToast();
  const [revokingId, setRevokingId] = useState<string | null>(null);

  const tokensQuery = useQuery({
    queryKey: ["machines", "join-tokens", tenant],
    queryFn: () => listJoinTokensApi(tenant),
    enabled: Boolean(tenant),
  });

  const tokens = tokensQuery.data ?? [];

  const handleRevoke = async (id: string, name: string) => {
    setRevokingId(id);
    try {
      await revokeJoinTokenApi(tenant, id);
      toast.push(`Revoked join token "${name}"`);
      await queryClient.invalidateQueries({ queryKey: ["machines", "join-tokens", tenant] });
    } catch (err) {
      toast.push(err instanceof Error ? err.message : "Revoke failed", "error");
    } finally {
      setRevokingId(null);
    }
  };

  return (
    <div className="flex flex-1 flex-col gap-3 overflow-y-auto p-3 sm:gap-4 sm:p-5">
      <div className="flex flex-wrap items-center justify-between gap-3 border-b border-line-subtle pb-3">
        <div>
          <h2 className="flex items-center gap-2 text-sm font-semibold">
            <KeyRound className="h-4 w-4 text-brand-fg" />
            <span>Machine join tokens ({tokens.length})</span>
          </h2>
          <p className="mt-0.5 text-xs text-fg-secondary">
            Mint <code className="font-mono">brv_join_</code> tokens to enroll laptops or ephemeral
            workers into <code className="font-mono">{tenant}</code>.
          </p>
        </div>
        <Button variant="default" size="sm" onClick={onOpenMint}>
          <Plus />
          Mint join token
        </Button>
      </div>

      {tokensQuery.isLoading ? (
        <div className="py-8 text-center text-xs text-fg-muted">Loading join tokens...</div>
      ) : tokens.length === 0 ? (
        <Card className="p-8 text-center">
          <div className="text-sm font-semibold">No join tokens yet</div>
          <p className="mt-1 text-xs text-fg-secondary">
            Create a join token to enroll a machine with <code className="font-mono">brevity machine join</code>.
          </p>
          <div className="mt-4">
            <Button variant="default" size="sm" onClick={onOpenMint}>
              <Plus />
              Mint join token
            </Button>
          </div>
        </Card>
      ) : (
        <Card className="divide-y divide-line-subtle overflow-hidden">
          {tokens.map((jt) => {
            const revoked = Boolean(jt.revoked_at);
            const expired = Boolean(jt.expires_at && new Date(jt.expires_at) <= new Date());
            return (
              <div
                key={jt.id}
                className="flex flex-wrap items-center justify-between gap-3 px-4 py-3 text-xs"
              >
                <div className="min-w-0 space-y-1">
                  <div className="flex flex-wrap items-center gap-2">
                    <span className="font-semibold text-fg">{jt.name}</span>
                    <code className="font-mono text-[11px] text-fg-muted">{jt.token_prefix}...</code>
                    {jt.ephemeral_only && <Badge variant="warn">ephemeral-only</Badge>}
                    {revoked && <Badge variant="error">revoked</Badge>}
                    {!revoked && expired && <Badge variant="neutral">expired</Badge>}
                    {!revoked && !expired && <Badge variant="ok">active</Badge>}
                  </div>
                  <div className="flex flex-wrap items-center gap-3 font-mono text-[11px] text-fg-secondary">
                    <span>apps: {formatAppScope(jt.app_scopes)}</span>
                    <span>
                      uses: {jt.uses_count}/{jt.max_uses ?? "∞"}
                    </span>
                    {jt.forced_tags.length > 0 && <span>tags: {jt.forced_tags.join(", ")}</span>}
                    {jt.expires_at && (
                      <span>expires: {new Date(jt.expires_at).toLocaleString()}</span>
                    )}
                  </div>
                </div>
                {!revoked && (
                  <Button
                    variant="destructive"
                    size="xs"
                    disabled={revokingId === jt.id}
                    onClick={() => void handleRevoke(jt.id, jt.name)}
                  >
                    <Trash2 />
                    Revoke
                  </Button>
                )}
              </div>
            );
          })}
        </Card>
      )}
      {apps.length === 0 && (
        <p className="text-xs text-fg-muted">
          Tokens default to all tenant apps when no apps are declared yet.
        </p>
      )}
    </div>
  );
}

export function MintJoinTokenModal({
  tenant,
  apps,
  onClose,
}: {
  tenant: string;
  apps: AppSummaryView[];
  onClose: () => void;
}) {
  const queryClient = useQueryClient();
  const toast = useToast();

  const [name, setName] = useState("workstation-join");
  const [allApps, setAllApps] = useState(true);
  const [selectedApps, setSelectedApps] = useState<string[]>([]);
  const [forcedTags, setForcedTags] = useState("");
  const [ephemeralOnly, setEphemeralOnly] = useState(false);
  const [maxUses, setMaxUses] = useState("1");
  const [ttlHours, setTtlHours] = useState("24");
  const [busy, setBusy] = useState(false);
  const [created, setCreated] = useState<CreateJoinTokenResponse | null>(null);
  const [copied, setCopied] = useState(false);

  const apiBase = getApiBaseUrl();
  const grpcBase = getGrpcBaseUrl();
  const installUrl = "https://raw.githubusercontent.com/malayh/brevity/main/scripts/install.sh";
  const joinCmd = created
    ? `curl -fsSL ${installUrl} | sh && "$HOME/.local/bin/brevity" machine setup --api-url ${apiBase} --grpc-url ${grpcBase} --join-token ${created.token}`
    : "";

  const handleSubmit = async (e: FormEvent) => {
    e.preventDefault();
    if (!name.trim() || busy) return;
    setBusy(true);
    try {
      const appScopes: AppScopeJson =
        allApps || selectedApps.length === 0
          ? { mode: "all" }
          : { mode: "list", apps: selectedApps };
      const parsedMax = maxUses.trim() ? Number(maxUses) : null;
      const parsedHours = ttlHours.trim() ? Number(ttlHours) : null;
      const expiresAt =
        parsedHours && parsedHours > 0
          ? new Date(Date.now() + parsedHours * 3600 * 1000).toISOString()
          : null;
      const tags = forcedTags
        .split(",")
        .map((t) => t.trim())
        .filter(Boolean);

      const res = await createJoinTokenApi(tenant, {
        name: name.trim(),
        app_scopes: appScopes,
        forced_tags: tags,
        ephemeral_only: ephemeralOnly,
        max_uses: parsedMax && parsedMax > 0 ? parsedMax : null,
        expires_at: expiresAt,
      });
      setCreated(res);
      await queryClient.invalidateQueries({ queryKey: ["machines", "join-tokens", tenant] });
      toast.push(`Minted join token "${res.metadata.name}"`);
    } catch (err) {
      toast.push(err instanceof Error ? err.message : "Failed to mint join token", "error");
    } finally {
      setBusy(false);
    }
  };

  return (
    <Dialog open onOpenChange={(open) => !open && onClose()}>
      <DialogContent className="max-w-lg">
        <DialogHeader>
          <DialogTitle>{created ? "Join token created" : "Mint machine join token"}</DialogTitle>
        </DialogHeader>

        {created ? (
          <div className="flex flex-col gap-3 p-4 text-xs">
            <div className="rounded-[6px] border border-ok-border bg-ok-subtle p-3 text-fg">
              Copy this token now. Brevity does not store the raw secret and will not show it again.
            </div>
            <div className="space-y-1">
              <Label>Raw join token</Label>
              <code className="block break-all rounded-[6px] border border-line bg-raised p-2.5 font-mono text-[11px]">
                {created.token}
              </code>
            </div>
            <div className="space-y-1">
              <Label>Enroll command</Label>
              <code className="block break-all rounded-[6px] border border-line bg-raised p-2.5 font-mono text-[11px]">
                {joinCmd}
              </code>
            </div>
            <DialogFooter className="px-0 pb-0">
              <Button
                variant="secondary"
                size="default"
                onClick={() => {
                  void navigator.clipboard?.writeText(joinCmd);
                  setCopied(true);
                  toast.push("Copied join command");
                }}
              >
                {copied ? <Check /> : <Copy />}
                {copied ? "Copied" : "Copy command"}
              </Button>
              <Button variant="default" size="default" onClick={onClose}>
                Done
              </Button>
            </DialogFooter>
          </div>
        ) : (
          <form onSubmit={handleSubmit}>
            <div className="flex flex-col gap-3 p-4 text-xs">
              <div className="grid gap-3 sm:grid-cols-2">
                <div className="flex flex-col gap-1.5">
                  <Label htmlFor="jt-name">Token name *</Label>
                  <Input
                    id="jt-name"
                    autoFocus
                    required
                    value={name}
                    onChange={(e) => setName(e.target.value)}
                  />
                </div>
                <div className="flex flex-col gap-1.5">
                  <Label htmlFor="jt-tags">Forced tags (comma-separated)</Label>
                  <Input
                    id="jt-tags"
                    value={forcedTags}
                    onChange={(e) => setForcedTags(e.target.value)}
                    placeholder="laptop, dev"
                    className="font-mono"
                  />
                </div>
                <div className="flex flex-col gap-1.5">
                  <Label htmlFor="jt-max-uses">Max uses (blank = unlimited)</Label>
                  <Input
                    id="jt-max-uses"
                    type="number"
                    min="1"
                    value={maxUses}
                    onChange={(e) => setMaxUses(e.target.value)}
                    className="font-mono"
                  />
                </div>
                <div className="flex flex-col gap-1.5">
                  <Label htmlFor="jt-ttl">Expires in hours (blank = never)</Label>
                  <Input
                    id="jt-ttl"
                    type="number"
                    min="1"
                    value={ttlHours}
                    onChange={(e) => setTtlHours(e.target.value)}
                    className="font-mono"
                  />
                </div>
              </div>

              <label className="flex cursor-pointer items-center gap-2 rounded-[6px] border border-line bg-raised px-3 py-2">
                <Checkbox
                  checked={ephemeralOnly}
                  onCheckedChange={(v) => setEphemeralOnly(v === true)}
                />
                <span>Allow ephemeral machines only</span>
              </label>

              {apps.length > 0 && (
                <div className="flex flex-col gap-1.5">
                  <Label>App scope</Label>
                  <div className="flex flex-col gap-1 rounded-[6px] border border-line bg-raised p-2.5">
                    <label className="flex cursor-pointer items-center gap-2">
                      <Checkbox
                        checked={allApps}
                        onCheckedChange={(v) => {
                          const isAll = v === true;
                          setAllApps(isAll);
                          if (isAll) setSelectedApps([]);
                        }}
                      />
                      <span className="font-medium">All tenant apps</span>
                    </label>
                    {!allApps && (
                      <div className="mt-1 flex flex-wrap gap-3 pl-5">
                        {apps.map((a) => (
                          <label key={a.id} className="flex cursor-pointer items-center gap-1.5 font-mono">
                            <Checkbox
                              checked={selectedApps.includes(a.slug)}
                              onCheckedChange={(v) =>
                                setSelectedApps((prev) =>
                                  v === true
                                    ? [...prev, a.slug]
                                    : prev.filter((s) => s !== a.slug),
                                )
                              }
                            />
                            <span>{a.slug}</span>
                          </label>
                        ))}
                      </div>
                    )}
                  </div>
                </div>
              )}
            </div>

            <DialogFooter>
              <Button type="button" variant="secondary" size="default" onClick={onClose}>
                Cancel
              </Button>
              <Button type="submit" variant="default" size="default" disabled={busy}>
                {busy ? "Creating..." : "Create token"}
              </Button>
            </DialogFooter>
          </form>
        )}
      </DialogContent>
    </Dialog>
  );
}
