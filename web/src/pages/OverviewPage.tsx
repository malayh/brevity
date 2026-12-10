import { Link, useParams } from "react-router-dom";
import { useQuery } from "@tanstack/react-query";
import { Archive, ArrowRight, Bot, Database, FolderTree, Layers } from "lucide-react";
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
import { getAppApi, getSchemaApi, listAuditApi } from "@/lib/api";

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
              <Badge variant="brand" className="font-mono">
                schema v{detail?.app.schema_version ?? "—"}
              </Badge>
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
              No recent activity recorded for this app yet.
            </div>
          ) : (
            <div className="overflow-x-auto">
              <Table>
                <TableHeader>
                  <TableRow className="hover:bg-transparent">
                    <TableHead className="px-4">Surface</TableHead>
                    <TableHead className="px-4">Action</TableHead>
                    <TableHead className="px-4">Resource</TableHead>
                    <TableHead className="px-4">Actor</TableHead>
                    <TableHead className="px-4">Status</TableHead>
                  </TableRow>
                </TableHeader>
                <TableBody>
                  {auditRows.slice(0, 8).map((row) => (
                    <TableRow key={row.id} className="last:border-b-0">
                      <TableCell className="px-4 font-mono text-fg-secondary">{row.surface}</TableCell>
                      <TableCell className="px-4 font-medium">{row.action}</TableCell>
                      <TableCell className="px-4 font-mono text-fg-secondary">{row.resource}</TableCell>
                      <TableCell className="px-4 font-mono text-fg-muted">
                        {row.agent_id ? `agent:${row.agent_id}` : row.user_id ? "user" : "system"}
                      </TableCell>
                      <TableCell className="px-4 font-mono">{row.status_code}</TableCell>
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
