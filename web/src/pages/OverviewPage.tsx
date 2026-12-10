import { Link, useParams } from "react-router-dom";
import { useQuery } from "@tanstack/react-query";
import { Archive, ArrowRight, Bot, Database, FolderTree, Layers } from "lucide-react";
import { getAppApi, getSchemaApi, listAuditApi } from "../lib/api";

export function OverviewPage() {
  const { tenant = "", app = "" } = useParams();

  const appQuery = useQuery({
    queryKey: ["app", tenant, app],
    queryFn: () => getAppApi(tenant, app),
    enabled: Boolean(tenant && app),
  });

  const schemaQuery = useQuery({
    queryKey: ["schema", tenant, app],
    queryFn: () => getSchemaApi(tenant, app),
    enabled: Boolean(tenant && app),
  });

  const auditQuery = useQuery({
    queryKey: ["audit", tenant, 12],
    queryFn: () => listAuditApi(tenant, 12),
    enabled: Boolean(tenant),
  });

  const detail = appQuery.data;
  const tables = schemaQuery.data?.tables ?? [];
  const auditRows = (auditQuery.data ?? []).filter((r) => !r.app_slug || r.app_slug === app);

  return (
    <div className="flex-1 overflow-y-auto p-6">
      <div className="mx-auto flex max-w-5xl flex-col gap-6">
        <header className="flex flex-wrap items-center justify-between gap-3 border-b border-line-subtle pb-4">
          <div>
            <div className="flex items-center gap-2">
              <h1 className="text-lg font-semibold tracking-tight">{app}</h1>
              <span className="inline-flex h-5 items-center rounded bg-brand-subtle px-2 font-mono text-[11px] font-medium text-brand-fg ring-1 ring-inset ring-brand-border">
                schema v{detail?.app.schema_version ?? "—"}
              </span>
            </div>
            <p className="mt-1 text-fg-secondary">
              {detail?.app.description || "App system of records scope."}
            </p>
          </div>
          <div className="flex items-center gap-2 text-xs text-fg-muted">
            <Layers className="h-4 w-4" />
            <span>{detail?.migrations.length ?? 0} applied migrations</span>
          </div>
        </header>

        <section className="grid gap-4 md:grid-cols-3">
          <SurfaceCard
            to={`/${tenant}/${app}/files`}
            icon={<FolderTree className="h-4 w-4 text-brand-fg" />}
            title="Filesystem"
            metric={`${detail?.dirs.length ?? 0} declared dirs`}
            desc="Browse folders, preview images/video/PDF, and edit text files in Monaco."
          />
          <SurfaceCard
            to={`/${tenant}/${app}/blobs`}
            icon={<Archive className="h-4 w-4 text-brand-fg" />}
            title="Blob Storage"
            metric={`${detail?.buckets.length ?? 0} buckets`}
            desc="Inspect virtual folders, upload objects, generate presigned links, and preview read-only."
          />
          <SurfaceCard
            to={`/${tenant}/${app}/db`}
            icon={<Database className="h-4 w-4 text-brand-fg" />}
            title="Database Studio"
            metric={`${tables.length} tables`}
            desc="Grid, List, Kanban, Gallery, Calendar, Form views, SQL Console, and Schema ERD."
          />
        </section>

        <section className="overflow-hidden rounded-lg border border-line-subtle bg-surface">
          <div className="flex items-center justify-between border-b border-line-subtle px-4 py-2.5">
            <div className="flex items-center gap-2 text-xs font-semibold">
              <Bot className="h-4 w-4 text-brand-fg" />
              <span>Recent tenant &amp; agent activity</span>
            </div>
            <span className="font-mono text-[11px] text-fg-muted">audit_log</span>
          </div>
          {auditRows.length === 0 ? (
            <div className="px-4 py-6 text-center text-xs text-fg-muted">
              No recent activity recorded for this app yet.
            </div>
          ) : (
            <div className="overflow-x-auto">
              <table className="w-full border-collapse text-xs">
                <thead>
                  <tr className="border-b border-line-subtle text-left text-[11px] uppercase tracking-wide text-fg-muted">
                    <th className="px-4 py-2">Surface</th>
                    <th className="px-4 py-2">Action</th>
                    <th className="px-4 py-2">Resource</th>
                    <th className="px-4 py-2">Actor</th>
                    <th className="px-4 py-2">Status</th>
                  </tr>
                </thead>
                <tbody>
                  {auditRows.slice(0, 8).map((row) => (
                    <tr key={row.id} className="border-b border-line-subtle last:border-b-0">
                      <td className="px-4 py-2 font-mono text-fg-secondary">{row.surface}</td>
                      <td className="px-4 py-2 font-medium">{row.action}</td>
                      <td className="px-4 py-2 font-mono text-fg-secondary">{row.resource}</td>
                      <td className="px-4 py-2 font-mono text-fg-muted">
                        {row.agent_id ? `agent:${row.agent_id}` : row.user_id ? "user" : "system"}
                      </td>
                      <td className="px-4 py-2 font-mono">{row.status_code}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </section>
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
    <Link
      to={to}
      className="group flex flex-col gap-2 rounded-lg border border-line-subtle bg-surface p-4 transition-colors hover:border-brand-border"
    >
      <div className="flex items-center justify-between">
        <div className="flex items-center gap-2 font-semibold">
          {icon}
          <span>{title}</span>
        </div>
        <ArrowRight className="h-4 w-4 text-fg-muted transition-transform group-hover:translate-x-0.5 group-hover:text-brand-fg" />
      </div>
      <div className="font-mono text-xs text-brand-fg">{metric}</div>
      <p className="text-xs text-fg-secondary">{desc}</p>
    </Link>
  );
}
