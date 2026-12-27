import { useMemo } from "react";
import { Link, useParams } from "react-router-dom";
import { useQuery } from "@tanstack/react-query";
import { Archive, ArrowRight, Bot, Box, Database, FolderTree, GitBranch, Monitor } from "lucide-react";
import { AppFilterDropdown, useAppFilter } from "@/components/AppFilterDropdown";
import { Badge } from "@/components/ui/badge";
import { Card } from "@/components/ui/card";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import {
  getTenantCatalogApi,
  listAuditApi,
  listMachinesSummaryApi,
  type MachineSummaryView,
} from "@/lib/api";

function machineMatchesApps(machine: MachineSummaryView, selected: string[]) {
  if (selected.length === 0) return true;
  if (machine.app_scopes.mode === "all") return true;
  return machine.app_scopes.apps.some((a) => selected.includes(a));
}

export function OverviewPage() {
  const { tenant = "" } = useParams();

  const catalogQuery = useQuery({
    queryKey: ["tenant", "catalog", tenant],
    queryFn: () => getTenantCatalogApi(tenant),
    enabled: Boolean(tenant),
    staleTime: 30_000,
  });

  const machinesQuery = useQuery({
    queryKey: ["machines", "summary", tenant],
    queryFn: () => listMachinesSummaryApi(tenant),
    enabled: Boolean(tenant),
    staleTime: 15_000,
  });

  const auditQuery = useQuery({
    queryKey: ["audit", tenant, 20],
    queryFn: () => listAuditApi(tenant, 20),
    enabled: Boolean(tenant),
  });

  const allCatalogApps = catalogQuery.data?.apps ?? [];
  const allAppSummaries = useMemo(() => allCatalogApps.map((a) => a.app), [allCatalogApps]);
  const allAppSlugs = useMemo(() => allAppSummaries.map((a) => a.slug), [allAppSummaries]);
  const { selected, setSelected, matches, querySuffix } = useAppFilter(allAppSlugs);

  const visibleApps = useMemo(
    () => allCatalogApps.filter((entry) => matches(entry.app.slug)),
    [allCatalogApps, matches],
  );

  const visibleMachines = useMemo(
    () => (machinesQuery.data ?? []).filter((m) => machineMatchesApps(m, selected)),
    [machinesQuery.data, selected],
  );
  const onlineMachines = visibleMachines.filter((m) => m.status === "online").length;

  const totalDirs = visibleApps.reduce((acc, item) => acc + item.dirs.length, 0);
  const totalBuckets = visibleApps.reduce((acc, item) => acc + item.buckets.length, 0);
  const totalRepos = visibleApps.reduce((acc, item) => acc + (item.repos?.length ?? 0), 0);
  const totalTables = visibleApps.reduce((acc, item) => acc + item.tables.length, 0);

  const auditRows = useMemo(
    () =>
      (auditQuery.data ?? []).filter(
        (row) => selected.length === 0 || !row.app_slug || selected.includes(row.app_slug),
      ),
    [auditQuery.data, selected],
  );

  return (
    <div className="flex-1 overflow-y-auto p-4 sm:p-6">
      <div className="mx-auto flex max-w-5xl flex-col gap-4 sm:gap-6">
        <header className="flex flex-wrap items-center justify-between gap-3 border-b border-line-subtle pb-4">
          <div>
            <div className="flex items-center gap-2">
              <h1 className="text-lg font-semibold tracking-tight">{tenant}</h1>
              <Badge variant="brand" className="font-mono">
                {visibleApps.length} {visibleApps.length === 1 ? "app" : "apps"}
              </Badge>
            </div>
            <p className="mt-1 text-xs text-fg-secondary">
              Unified storage surfaces and connected machines across this tenant.
            </p>
          </div>
          <AppFilterDropdown
            apps={allAppSummaries}
            selected={selected}
            onChange={setSelected}
          />
        </header>

        <section className="grid gap-4 sm:grid-cols-2 lg:grid-cols-5">
          <SurfaceCard
            to={`/${tenant}/files${querySuffix}`}
            icon={<FolderTree className="h-4 w-4 text-brand-fg" />}
            title="Files"
            metric={`${totalDirs} declared dirs`}
            desc="Browse app directories from one root, preview media, and edit text in Monaco."
          />
          <SurfaceCard
            to={`/${tenant}/blobs${querySuffix}`}
            icon={<Archive className="h-4 w-4 text-brand-fg" />}
            title="Blobs"
            metric={`${totalBuckets} buckets`}
            desc="Inspect buckets grouped by app, upload objects, generate presigned links."
          />
          <SurfaceCard
            to={`/${tenant}/code${querySuffix}`}
            icon={<GitBranch className="h-4 w-4 text-brand-fg" />}
            title="Code"
            metric={`${totalRepos} repos`}
            desc="Browse Git repos, edit files in Monaco, inspect diffs, and merge branches."
          />
          <SurfaceCard
            to={`/${tenant}/db${querySuffix}`}
            icon={<Database className="h-4 w-4 text-brand-fg" />}
            title="Database"
            metric={`${totalTables} tables`}
            desc="Grid, List, Kanban, Gallery, Calendar, Form views, SQL Console, and ERD."
          />
          <SurfaceCard
            to={`/${tenant}/machines${querySuffix}`}
            icon={<Monitor className="h-4 w-4 text-brand-fg" />}
            title="Machines"
            metric={`${onlineMachines} online · ${visibleMachines.length} enrolled`}
            desc="Connected laptops and ephemeral workers joined to this tenant fleet."
          />
        </section>

        <Card className="overflow-hidden">
          <div className="flex items-center justify-between border-b border-line-subtle px-4 py-2.5">
            <div className="flex items-center gap-2 text-xs font-semibold">
              <Box className="h-4 w-4 text-brand-fg" />
              <span>App scopes</span>
            </div>
            <span className="font-mono text-[11px] text-fg-muted">
              {visibleApps.length} of {allCatalogApps.length}
            </span>
          </div>
          {catalogQuery.isLoading ? (
            <div className="px-4 py-6 text-center text-xs text-fg-muted">Loading tenant apps...</div>
          ) : visibleApps.length === 0 ? (
            <div className="px-4 py-6 text-center text-xs text-fg-muted">
              No apps in this tenant yet. Apply a <code className="font-mono">.brevity</code> manifest
              via CLI to create an app scope.
            </div>
          ) : (
            <div className="divide-y divide-line-subtle">
              {visibleApps.map((entry) => (
                <div
                  key={entry.app.id}
                  className="flex flex-wrap items-center justify-between gap-3 px-4 py-3 text-xs"
                >
                  <div className="min-w-0">
                    <div className="flex items-center gap-2">
                      <span className="font-mono font-semibold text-fg">{entry.app.slug}</span>
                      <Badge variant="neutral" className="font-mono text-[10px]">
                        v{entry.app.schema_version}
                      </Badge>
                    </div>
                    <div className="mt-0.5 text-fg-secondary">
                      {entry.app.description || "App system of records scope."}
                    </div>
                  </div>
                  <div className="flex flex-wrap items-center gap-2 font-mono text-[11px]">
                    <Link
                      to={`/${tenant}/files/${entry.app.slug}`}
                      className="rounded border border-line bg-raised px-2 py-1 text-fg-secondary hover:border-brand-border hover:text-fg"
                    >
                      {entry.dirs.length} dirs
                    </Link>
                    <Link
                      to={`/${tenant}/blobs/${entry.app.slug}`}
                      className="rounded border border-line bg-raised px-2 py-1 text-fg-secondary hover:border-brand-border hover:text-fg"
                    >
                      {entry.buckets.length} buckets
                    </Link>
                    <Link
                      to={
                        entry.repos?.[0]
                          ? `/${tenant}/code/${entry.app.slug}/${entry.repos[0].name}`
                          : `/${tenant}/code`
                      }
                      className="rounded border border-line bg-raised px-2 py-1 text-fg-secondary hover:border-brand-border hover:text-fg"
                    >
                      {entry.repos?.length ?? 0} repos
                    </Link>
                    <Link
                      to={
                        entry.tables[0]
                          ? `/${tenant}/db/${entry.app.slug}/tables/${entry.tables[0].name}`
                          : `/${tenant}/db`
                      }
                      className="rounded border border-line bg-raised px-2 py-1 text-fg-secondary hover:border-brand-border hover:text-fg"
                    >
                      {entry.tables.length} tables
                    </Link>
                  </div>
                </div>
              ))}
            </div>
          )}
        </Card>

        <Card className="overflow-hidden">
          <div className="flex items-center justify-between border-b border-line-subtle px-4 py-2.5">
            <div className="flex items-center gap-2 text-xs font-semibold">
              <Bot className="h-4 w-4 text-brand-fg" />
              <span>Recent tenant &amp; agent activity</span>
            </div>
            <span className="font-mono text-[11px] text-fg-muted">audit_log</span>
          </div>
          {auditRows.length === 0 ? (
            <div className="px-4 py-6 text-center text-xs text-fg-muted">
              No recent activity recorded yet.
            </div>
          ) : (
            <div className="overflow-x-auto">
              <Table>
                <TableHeader>
                  <TableRow className="hover:bg-transparent">
                    <TableHead className="px-3 sm:px-4">Surface</TableHead>
                    <TableHead className="px-3 sm:px-4">App</TableHead>
                    <TableHead className="px-3 sm:px-4">Action</TableHead>
                    <TableHead className="px-3 sm:px-4">Resource</TableHead>
                    <TableHead className="px-3 sm:px-4">Actor</TableHead>
                    <TableHead className="px-3 sm:px-4">Status</TableHead>
                  </TableRow>
                </TableHeader>
                <TableBody>
                  {auditRows.slice(0, 10).map((row) => (
                    <TableRow key={row.id} className="last:border-b-0">
                      <TableCell className="px-3 font-mono text-fg-secondary sm:px-4">{row.surface}</TableCell>
                      <TableCell className="px-3 font-mono text-fg-muted sm:px-4">
                        {row.app_slug || "—"}
                      </TableCell>
                      <TableCell className="px-3 font-medium sm:px-4">{row.action}</TableCell>
                      <TableCell className="px-3 font-mono text-fg-secondary sm:px-4">{row.resource}</TableCell>
                      <TableCell className="px-3 font-mono text-fg-muted sm:px-4">
                        {row.agent_id ? `agent:${row.agent_id}` : row.user_id ? "user" : "system"}
                      </TableCell>
                      <TableCell className="px-3 font-mono sm:px-4">{row.status_code}</TableCell>
                    </TableRow>
                  ))}
                </TableBody>
              </Table>
            </div>
          )}
        </Card>
      </div>
    </div>
  );
}

function SurfaceCard({
  to,
  icon,
  title,
  metric,
  desc,
}: {
  to: string;
  icon: React.ReactNode;
  title: string;
  metric: string;
  desc: string;
}) {
  return (
    <Link to={to} className="group block">
      <Card className="flex h-full flex-col gap-2 p-4 transition-colors hover:border-brand-border">
        <div className="flex items-center justify-between">
          <div className="flex items-center gap-2 font-semibold">
            {icon}
            <span>{title}</span>
          </div>
          <ArrowRight className="h-4 w-4 text-fg-muted transition-transform group-hover:translate-x-0.5 group-hover:text-brand-fg" />
        </div>
        <div className="font-mono text-xs text-brand-fg">{metric}</div>
        <p className="text-xs text-fg-secondary">{desc}</p>
      </Card>
    </Link>
  );
}
