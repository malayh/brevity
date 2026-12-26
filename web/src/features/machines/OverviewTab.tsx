import { useState, type FormEvent } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Bot, Lock, Plus, ShieldAlert, Trash2, Unlock } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import {
  Dialog,
  DialogContent,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { listAuditApi } from "@/lib/api";
import { useAuth } from "@/lib/auth";
import { useToast } from "@/lib/toast";
import {
  acquireLeaseApi,
  formatAppScope,
  releaseLeaseApi,
  revokeMachineApi,
  type MachineDetailResponse,
  type MachineLeaseView,
} from "./api";

const ALL_CAPS = [
  "machine:read",
  "machine:fs:read",
  "machine:fs:write",
  "machine:exec",
  "machine:tunnel",
  "machine:screen:read",
  "machine:screen:control",
  "machine:clipboard",
];

export function OverviewTab({
  tenant,
  detail,
  onRevoked,
}: {
  tenant: string;
  detail: MachineDetailResponse;
  onRevoked: () => void;
}) {
  const { me } = useAuth();
  const queryClient = useQueryClient();
  const toast = useToast();

  const isOwner = me?.tenants.find((t) => t.slug === tenant)?.role === "owner";
  const [leaseModalOpen, setLeaseModalOpen] = useState(false);
  const [revokeConfirmOpen, setRevokeConfirmOpen] = useState(false);
  const [busyAction, setBusyAction] = useState(false);

  const auditQuery = useQuery({
    queryKey: ["audit", tenant, 25],
    queryFn: () => listAuditApi(tenant, 25),
    enabled: Boolean(tenant),
  });

  const machineAudit = (auditQuery.data ?? [])
    .filter((r) => r.surface.startsWith("machine") && r.resource.includes(detail.slug))
    .slice(0, 8);

  const refreshMachine = async () => {
    await queryClient.invalidateQueries({ queryKey: ["machines", "detail", tenant, detail.slug] });
    await queryClient.invalidateQueries({ queryKey: ["machines", "list", tenant] });
  };

  const handleRelease = async (lease: MachineLeaseView, force: boolean) => {
    setBusyAction(true);
    try {
      await releaseLeaseApi(tenant, detail.slug, lease.surface, force);
      toast.push(`Released "${lease.surface}" lease`);
      await refreshMachine();
    } catch (err) {
      toast.push(err instanceof Error ? err.message : "Failed to release lease", "error");
    } finally {
      setBusyAction(false);
    }
  };

  const handleRevoke = async () => {
    setBusyAction(true);
    try {
      await revokeMachineApi(tenant, detail.slug);
      toast.push(`Revoked machine "${detail.slug}"`);
      setRevokeConfirmOpen(false);
      await queryClient.invalidateQueries({ queryKey: ["machines", "list", tenant] });
      onRevoked();
    } catch (err) {
      toast.push(err instanceof Error ? err.message : "Revoke failed", "error");
    } finally {
      setBusyAction(false);
    }
  };

  const sysEntries = Object.entries(detail.system_info ?? {}).slice(0, 4);

  return (
    <div className="flex flex-1 flex-col gap-3 overflow-y-auto p-3 sm:gap-4 sm:p-5">
      <div className="grid gap-3 sm:grid-cols-2 lg:grid-cols-4">
        <Card className="p-3.5 text-xs">
          <div className="text-fg-muted">Host / OS</div>
          <div className="mt-1 truncate font-mono font-semibold text-fg">
            {detail.hostname || detail.slug}
          </div>
          <div className="mt-0.5 font-mono text-[11px] text-fg-secondary">
            {detail.os || "—"} / {detail.arch || "—"} · v{detail.agent_version || "—"}
          </div>
        </Card>

        <Card className="p-3.5 text-xs">
          <div className="text-fg-muted">Scope &amp; Lifecycle</div>
          <div className="mt-1 truncate font-mono font-semibold text-fg">
            {formatAppScope(detail.app_scopes)}
          </div>
          <div className="mt-0.5 font-mono text-[11px] text-fg-secondary">
            {detail.ephemeral ? `ephemeral (${detail.ephemeral_grace_secs}s grace)` : "persistent"}
          </div>
        </Card>

        <Card className="p-3.5 text-xs">
          <div className="text-fg-muted">FS Roots &amp; Services</div>
          <div className="mt-1 font-mono font-semibold text-fg">
            {detail.fs_roots.length} roots · {detail.services.length} services
          </div>
          <div className="mt-0.5 truncate font-mono text-[11px] text-fg-secondary">
            {detail.tags.length > 0 ? `tags: ${detail.tags.join(", ")}` : "no tags"}
          </div>
        </Card>

        <Card className="p-3.5 text-xs">
          <div className="text-fg-muted">System Info</div>
          {sysEntries.length === 0 ? (
            <div className="mt-1 font-mono text-fg-secondary">
              {detail.last_seen_at
                ? `seen ${new Date(detail.last_seen_at).toLocaleTimeString()}`
                : "not connected yet"}
            </div>
          ) : (
            <div className="mt-1 space-y-0.5 font-mono text-[11px] text-fg-secondary">
              {sysEntries.map(([k, v]) => (
                <div key={k} className="truncate">
                  {k}: <span className="text-fg">{String(v)}</span>
                </div>
              ))}
            </div>
          )}
        </Card>
      </div>

      <Card className="p-4">
        <div className="text-xs font-semibold">Offered capabilities</div>
        <div className="mt-2.5 flex flex-wrap gap-1.5">
          {ALL_CAPS.map((cap) => {
            const enabled = detail.offered_capabilities.includes(cap);
            return (
              <Badge
                key={cap}
                variant={enabled ? "ok" : "neutral"}
                className={enabled ? "font-mono" : "font-mono opacity-45"}
              >
                {cap}
              </Badge>
            );
          })}
        </div>
      </Card>

      <Card className="overflow-hidden">
        <div className="flex flex-wrap items-center justify-between gap-2 border-b border-line-subtle px-4 py-2.5">
          <div className="flex items-center gap-2 text-xs font-semibold">
            <Lock className="h-4 w-4 text-brand-fg" />
            <span>Active surface leases ({detail.leases.length})</span>
          </div>
          <Button
            variant="secondary"
            size="xs"
            disabled={detail.status !== "online"}
            onClick={() => setLeaseModalOpen(true)}
          >
            <Plus />
            Acquire lease
          </Button>
        </div>
        {detail.leases.length === 0 ? (
          <div className="px-4 py-5 text-xs text-fg-muted">
            No active leases. Agents and tenant users share machine surfaces freely.
          </div>
        ) : (
          <div className="divide-y divide-line-subtle">
            {detail.leases.map((lease) => {
              const isMine = lease.holder_user_id === me?.user.id && !lease.holder_token_id;
              return (
                <div
                  key={`${lease.surface}:${lease.holder_agent_id}`}
                  className="flex flex-wrap items-center justify-between gap-3 px-4 py-3 text-xs"
                >
                  <div className="space-y-0.5">
                    <div className="flex flex-wrap items-center gap-2">
                      <Badge variant="warn" className="font-mono">
                        {lease.surface}
                      </Badge>
                      <span className="font-mono font-semibold text-fg">
                        {lease.holder_agent_id}
                      </span>
                      <span className="font-mono text-[11px] text-fg-muted">
                        expires {new Date(lease.expires_at).toLocaleTimeString()}
                      </span>
                    </div>
                    {lease.reason && (
                      <div className="text-fg-secondary">Reason: {lease.reason}</div>
                    )}
                  </div>
                  <div className="flex items-center gap-1.5">
                    {isMine && (
                      <Button
                        variant="secondary"
                        size="xs"
                        disabled={busyAction}
                        onClick={() => void handleRelease(lease, false)}
                      >
                        <Unlock />
                        Release
                      </Button>
                    )}
                    {!isMine && isOwner && (
                      <Button
                        variant="destructive"
                        size="xs"
                        disabled={busyAction}
                        onClick={() => void handleRelease(lease, true)}
                      >
                        <Unlock />
                        Force release
                      </Button>
                    )}
                  </div>
                </div>
              );
            })}
          </div>
        )}
      </Card>

      <Card className="overflow-hidden">
        <div className="flex items-center justify-between border-b border-line-subtle px-4 py-2.5">
          <div className="flex items-center gap-2 text-xs font-semibold">
            <Bot className="h-4 w-4 text-brand-fg" />
            <span>Recent machine activity</span>
          </div>
          <span className="font-mono text-[11px] text-fg-muted">audit_log</span>
        </div>
        {machineAudit.length === 0 ? (
          <div className="px-4 py-5 text-xs text-fg-muted">
            No recent audit entries for {detail.slug}.
          </div>
        ) : (
          <div className="overflow-x-auto">
            <Table>
              <TableHeader>
                <TableRow className="hover:bg-transparent">
                  <TableHead className="px-4">Surface</TableHead>
                  <TableHead className="px-4">Action</TableHead>
                  <TableHead className="px-4">Actor</TableHead>
                  <TableHead className="px-4">Status</TableHead>
                  <TableHead className="px-4">Latency</TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {machineAudit.map((row) => (
                  <TableRow key={row.id} className="last:border-b-0">
                    <TableCell className="px-4 font-mono text-fg-secondary">{row.surface}</TableCell>
                    <TableCell className="px-4 font-medium">{row.action}</TableCell>
                    <TableCell className="px-4 font-mono text-fg-muted">
                      {row.agent_id ? `agent:${row.agent_id}` : row.user_id ? "user" : "system"}
                    </TableCell>
                    <TableCell className="px-4 font-mono">{row.status_code}</TableCell>
                    <TableCell className="px-4 font-mono text-fg-muted">{row.latency_ms}ms</TableCell>
                  </TableRow>
                ))}
              </TableBody>
            </Table>
          </div>
        )}
      </Card>

      <Card className="flex flex-wrap items-center justify-between gap-3 border-error-border p-4 text-xs">
        <div className="flex items-start gap-2.5">
          <ShieldAlert className="mt-0.5 h-4 w-4 shrink-0 text-error" />
          <div>
            <div className="font-semibold text-fg">Revoke machine</div>
            <div className="text-fg-secondary">
              Disconnects the active gRPC tunnel immediately and removes the machine credential.
            </div>
          </div>
        </div>
        <Button variant="destructive" size="sm" onClick={() => setRevokeConfirmOpen(true)}>
          <Trash2 />
          Revoke machine
        </Button>
      </Card>

      {leaseModalOpen && (
        <AcquireLeaseModal
          tenant={tenant}
          slug={detail.slug}
          onClose={() => setLeaseModalOpen(false)}
          onAcquired={refreshMachine}
        />
      )}

      {revokeConfirmOpen && (
        <Dialog open onOpenChange={(open) => !open && setRevokeConfirmOpen(false)}>
          <DialogContent className="max-w-md">
            <DialogHeader>
              <DialogTitle>Revoke {detail.slug}?</DialogTitle>
            </DialogHeader>
            <div className="p-4 text-xs text-fg-secondary">
              This drops the live machine session and permanently revokes{" "}
              <code className="font-mono text-fg">{detail.slug}</code>.
            </div>
            <DialogFooter>
              <Button variant="secondary" size="default" onClick={() => setRevokeConfirmOpen(false)}>
                Cancel
              </Button>
              <Button
                variant="destructive"
                size="default"
                disabled={busyAction}
                onClick={() => void handleRevoke()}
              >
                Revoke machine
              </Button>
            </DialogFooter>
          </DialogContent>
        </Dialog>
      )}
    </div>
  );
}

function AcquireLeaseModal({
  tenant,
  slug,
  onClose,
  onAcquired,
}: {
  tenant: string;
  slug: string;
  onClose: () => void;
  onAcquired: () => Promise<void>;
}) {
  const toast = useToast();
  const [surface, setSurface] = useState("all");
  const [ttlSecs, setTtlSecs] = useState("300");
  const [reason, setReason] = useState("interactive session");
  const [busy, setBusy] = useState(false);

  const handleSubmit = async (e: FormEvent) => {
    e.preventDefault();
    setBusy(true);
    try {
      await acquireLeaseApi(tenant, slug, {
        surface,
        ttl_secs: Math.max(10, Math.min(3600, Number(ttlSecs) || 300)),
        reason: reason.trim(),
      });
      toast.push(`Acquired "${surface}" lease on ${slug}`);
      await onAcquired();
      onClose();
    } catch (err) {
      toast.push(err instanceof Error ? err.message : "Failed to acquire lease", "error");
    } finally {
      setBusy(false);
    }
  };

  return (
    <Dialog open onOpenChange={(open) => !open && onClose()}>
      <DialogContent className="max-w-md">
        <DialogHeader>
          <DialogTitle>Acquire surface lease</DialogTitle>
        </DialogHeader>
        <form onSubmit={handleSubmit}>
          <div className="flex flex-col gap-3 p-4 text-xs">
            <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
              <div className="flex flex-col gap-1.5">
                <Label>Surface</Label>
                <Select value={surface} onValueChange={setSurface}>
                  <SelectTrigger uiSize="default">
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    {["all", "screen", "browser", "exec", "fs"].map((s) => (
                      <SelectItem key={s} value={s} className="font-mono">
                        {s}
                      </SelectItem>
                    ))}
                  </SelectContent>
                </Select>
              </div>
              <div className="flex flex-col gap-1.5">
                <Label htmlFor="lease-ttl">TTL (seconds)</Label>
                <Input
                  id="lease-ttl"
                  type="number"
                  min="10"
                  max="3600"
                  value={ttlSecs}
                  onChange={(e) => setTtlSecs(e.target.value)}
                  className="font-mono"
                />
              </div>
            </div>
            <div className="flex flex-col gap-1.5">
              <Label htmlFor="lease-reason">Reason</Label>
              <Input
                id="lease-reason"
                value={reason}
                onChange={(e) => setReason(e.target.value)}
              />
            </div>
          </div>
          <DialogFooter>
            <Button type="button" variant="secondary" size="default" onClick={onClose}>
              Cancel
            </Button>
            <Button type="submit" variant="default" size="default" disabled={busy}>
              {busy ? "Acquiring..." : "Acquire lease"}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
