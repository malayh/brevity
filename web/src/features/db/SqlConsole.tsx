import { lazy, Suspense, useEffect, useMemo, useState, type FormEvent } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import {
  BookmarkPlus,
  Download,
  FilePlus,
  GitBranch,
  Lock,
  PanelLeft,
  Pencil,
  Play,
  Plus,
  Search,
  Trash2,
  Users,
  X,
} from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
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
import { Sheet, SheetContent, SheetTitle } from "@/components/ui/sheet";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { Tabs, TabsList, TabsTrigger } from "@/components/ui/tabs";
import type { AppSummaryView } from "@/lib/api";
import { useAuth } from "@/lib/auth";
import { useToast } from "@/lib/toast";
import { cn } from "@/lib/utils";
import {
  createSavedQueryApi,
  deleteSavedQueryApi,
  listSavedQueriesApi,
  runSqlApi,
  updateSavedQueryApi,
} from "./api";
import { exportRowsCsv, exportRowsJson } from "./CsvModal";
import type { SavedQueryRecord, SqlResponse, ViewVisibility } from "./types";

const LazyMonaco = lazy(() =>
  import("@/components/MonacoCodeEditor").then((m) => ({ default: m.MonacoCodeEditor })),
);

const ALL_SCHEMAS = "__all__";

export function SqlConsole({
  tenant,
  apps,
  selectedApps,
  defaultApp,
  defaultTable,
}: {
  tenant: string;
  apps: AppSummaryView[];
  selectedApps: string[];
  defaultApp?: string;
  defaultTable?: string;
}) {
  const { me } = useAuth();
  const queryClient = useQueryClient();
  const toast = useToast();

  const queriesQuery = useQuery({
    queryKey: ["ui", "queries", tenant],
    queryFn: () => listSavedQueriesApi(tenant),
    enabled: Boolean(tenant),
  });

  const savedQueries = queriesQuery.data ?? [];
  const activeTenantRole = me?.tenants.find((t) => t.slug === tenant)?.role;
  const isOwner = activeTenantRole === "owner";

  const initialSql =
    defaultApp && defaultTable
      ? `SELECT * FROM ${defaultApp}.${defaultTable} LIMIT 50;`
      : "SELECT 1 AS ok;";

  const [activeId, setActiveId] = useState<string | null>(null);
  const [scope, setScope] = useState<string>(ALL_SCHEMAS);
  const [sql, setSql] = useState(initialSql);
  const [params, setParams] = useState<string[]>([]);
  const [timeoutMs, setTimeoutMs] = useState(30000);
  const [search, setSearch] = useState("");
  const [running, setRunning] = useState(false);
  const [resultTab, setResultTab] = useState<"results" | "explain">("results");
  const [result, setResult] = useState<{ data: SqlResponse; elapsedMs: number } | null>(null);
  const [explainLines, setExplainLines] = useState<string[] | null>(null);
  const [runError, setRunError] = useState<string | null>(null);
  const [saveModal, setSaveModal] = useState<null | { existing: SavedQueryRecord | null }>(null);
  const [deleteTarget, setDeleteTarget] = useState<SavedQueryRecord | null>(null);
  const [savedDrawerOpen, setSavedDrawerOpen] = useState(false);

  useEffect(() => {
    if (!activeId && defaultApp && defaultTable && sql === "SELECT 1 AS ok;") {
      setSql(`SELECT * FROM ${defaultApp}.${defaultTable} LIMIT 50;`);
    }
  }, [defaultApp, defaultTable]);

  const filteredQueries = useMemo(() => {
    const q = search.trim().toLowerCase();
    return savedQueries.filter((sq) => {
      if (q && !sq.name.toLowerCase().includes(q)) return false;
      if (selectedApps.length > 0 && sq.app_slug && !selectedApps.includes(sq.app_slug)) {
        return false;
      }
      return true;
    });
  }, [savedQueries, search, selectedApps]);

  const parseParamValue = (raw: string): unknown => {
    if (raw === "") return "";
    if (raw === "null") return null;
    if (raw === "true") return true;
    if (raw === "false") return false;
    if (/^-?\d+(\.\d+)?$/.test(raw)) return Number(raw);
    return raw;
  };

  const execute = async (explain: boolean) => {
    const trimmed = sql.trim();
    if (!trimmed || running) return;
    setRunning(true);
    setRunError(null);
    const start = performance.now();
    try {
      const targetSql = explain ? `EXPLAIN ${trimmed}` : trimmed;
      const res = await runSqlApi(
        tenant,
        scope === ALL_SCHEMAS ? null : scope,
        targetSql,
        params.map(parseParamValue),
        timeoutMs,
      );
      const elapsedMs = Math.round(performance.now() - start);
      if (explain) {
        setExplainLines(res.rows.map((r) => String(r[0] ?? "")));
        setResultTab("explain");
      } else {
        setResult({ data: res, elapsedMs });
        setResultTab("results");
      }
    } catch (err) {
      setRunError(err instanceof Error ? err.message : "Query failed");
    } finally {
      setRunning(false);
    }
  };

  const refreshSaved = () => {
    void queryClient.invalidateQueries({ queryKey: ["ui", "queries", tenant] });
  };

  const resultObjects = useMemo(() => {
    if (!result) return [];
    return result.data.rows.map((r) => {
      const obj: Record<string, unknown> = {};
      result.data.columns.forEach((c, i) => {
        obj[c] = r[i];
      });
      return obj;
    });
  }, [result]);

  const savedQueriesInner = (
    <div className="flex h-full flex-col bg-surface">
      <div className="flex flex-col gap-2 border-b border-line-subtle p-2.5">
        <div className="flex items-center justify-between">
          <span className="text-[11px] font-semibold uppercase tracking-[0.03em] text-fg-muted">
            Saved queries ({savedQueries.length})
          </span>
          <div className="flex items-center gap-0.5">
            <Button
              variant="ghost"
              size="icon-xs"
              title="New query"
              onClick={() => {
                setSavedDrawerOpen(false);
                setActiveId(null);
                setSql(
                  defaultApp && defaultTable
                    ? `SELECT * FROM ${defaultApp}.${defaultTable} LIMIT 50;`
                    : "SELECT 1;",
                );
                setParams([]);
              }}
            >
              <FilePlus />
            </Button>
            <Button
              variant="ghost"
              size="icon-xs"
              title="Save query"
              onClick={() => {
                setSavedDrawerOpen(false);
                setSaveModal({ existing: savedQueries.find((x) => x.id === activeId) ?? null });
              }}
            >
              <BookmarkPlus />
            </Button>
          </div>
        </div>
        <div className="relative">
          <Search className="pointer-events-none absolute top-1/2 left-2.5 h-3.5 w-3.5 -translate-y-1/2 text-fg-muted" />
          <Input
            uiSize="sm"
            type="search"
            value={search}
            onChange={(e) => setSearch(e.target.value)}
            placeholder="Filter queries..."
            className="pl-8"
          />
        </div>
      </div>

      <div className="flex flex-1 flex-col gap-1 overflow-y-auto p-1.5">
        {filteredQueries.length === 0 ? (
          <div className="p-3 text-center text-xs text-fg-muted">No saved queries yet.</div>
        ) : (
          filteredQueries.map((sq) => {
            const canDel =
              sq.created_by === me?.user.id || (sq.visibility === "shared" && isOwner);
            return (
              <div
                key={sq.id}
                onClick={() => {
                  setSavedDrawerOpen(false);
                  setActiveId(sq.id);
                  setSql(sq.sql);
                  setScope(sq.app_slug || ALL_SCHEMAS);
                  setParams(Array.isArray(sq.params) ? sq.params.map(String) : []);
                }}
                className={cn(
                  "flex cursor-pointer items-start gap-1.5 rounded-[6px] border p-2 transition-colors",
                  activeId === sq.id
                    ? "border-brand-border bg-selected"
                    : "border-transparent hover:bg-hover",
                )}
              >
                <div className="min-w-0 flex-1">
                  <div className="truncate text-xs font-medium text-fg">{sq.name}</div>
                  <div className="mt-1 flex flex-wrap items-center gap-1">
                    <Badge variant="neutral">{sq.visibility}</Badge>
                    <Badge variant="neutral" className="font-mono">
                      {sq.app_slug || "all apps"}
                    </Badge>
                  </div>
                </div>
                <div
                  className="flex shrink-0 items-center gap-0.5"
                  onClick={(e) => e.stopPropagation()}
                >
                  <Button
                    variant="ghost"
                    size="icon-xs"
                    title="Edit query metadata"
                    onClick={() => {
                      setSavedDrawerOpen(false);
                      setSaveModal({ existing: sq });
                    }}
                  >
                    <Pencil />
                  </Button>
                  <Button
                    variant="ghost"
                    size="icon-xs"
                    disabled={!canDel}
                    title={
                      canDel ? "Delete saved query" : "Only creator or tenant owner can delete"
                    }
                    className="hover:text-error"
                    onClick={() => {
                      setSavedDrawerOpen(false);
                      setDeleteTarget(sq);
                    }}
                  >
                    <Trash2 />
                  </Button>
                </div>
              </div>
            );
          })
        )}
      </div>
    </div>
  );

  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-hidden lg:flex-row">
      <aside className="hidden shrink-0 border-r border-line-subtle bg-surface lg:flex lg:w-[212px] lg:flex-col xl:w-[248px]">
        {savedQueriesInner}
      </aside>

      <Sheet open={savedDrawerOpen} onOpenChange={setSavedDrawerOpen}>
        <SheetContent side="left" className="p-0 lg:hidden">
          <SheetTitle className="sr-only">Saved queries</SheetTitle>
          {savedQueriesInner}
        </SheetContent>
      </Sheet>

      <div className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden">
        <div className="flex flex-wrap items-center justify-between gap-2 border-b border-line-subtle bg-canvas px-3 py-2 text-xs sm:px-4">
          <div className="flex flex-wrap items-center gap-1.5 sm:gap-2">
            <Button
              variant="secondary"
              size="sm"
              className="lg:hidden"
              onClick={() => setSavedDrawerOpen(true)}
            >
              <PanelLeft />
              Saved ({savedQueries.length})
            </Button>
            <Select value={scope} onValueChange={setScope}>
              <SelectTrigger uiSize="sm" aria-label="SQL execution schema" className="w-36 font-mono sm:w-44">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value={ALL_SCHEMAS}>All tenant schemas</SelectItem>
                {apps.map((a) => (
                  <SelectItem key={a.id} value={a.slug} className="font-mono">
                    schema: {a.slug}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>

            <Button variant="secondary" size="sm" onClick={() => setParams((p) => [...p, ""])}>
              <Plus />
              Param ${params.length + 1}
            </Button>

            <Select value={String(timeoutMs)} onValueChange={(v) => setTimeoutMs(Number(v))}>
              <SelectTrigger uiSize="sm" aria-label="Statement timeout" className="w-20 font-mono">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="5000" className="font-mono">
                  5s
                </SelectItem>
                <SelectItem value="30000" className="font-mono">
                  30s
                </SelectItem>
                <SelectItem value="120000" className="font-mono">
                  120s
                </SelectItem>
              </SelectContent>
            </Select>
          </div>

          <div className="flex flex-wrap items-center gap-1.5">
            <Button
              variant="secondary"
              size="sm"
              onClick={() =>
                setSaveModal({ existing: savedQueries.find((x) => x.id === activeId) ?? null })
              }
            >
              <BookmarkPlus />
              Save
            </Button>
            <Button variant="secondary" size="sm" disabled={running} onClick={() => void execute(true)}>
              <GitBranch />
              Explain
            </Button>
            <Button variant="default" size="sm" disabled={running} onClick={() => void execute(false)}>
              <Play />
              {running ? "Running..." : "Run"}
            </Button>
          </div>
        </div>

        {params.length > 0 && (
          <div className="flex flex-wrap items-center gap-2 border-b border-line-subtle bg-surface px-3 py-1.5 text-xs sm:px-4">
            {params.map((val, idx) => (
              <div
                key={idx}
                className="inline-flex h-7 items-center gap-1 rounded-[6px] border border-line bg-raised px-2"
              >
                <span className="font-mono text-fg-muted">${idx + 1}</span>
                <input
                  value={val}
                  onChange={(e) => {
                    const next = [...params];
                    next[idx] = e.target.value;
                    setParams(next);
                  }}
                  className="w-24 bg-transparent font-mono text-xs outline-none"
                />
                <button
                  type="button"
                  onClick={() => setParams((p) => p.filter((_, i) => i !== idx))}
                  className="cursor-pointer text-fg-muted hover:text-fg"
                >
                  <X className="h-3 w-3" />
                </button>
              </div>
            ))}
          </div>
        )}

        <div className="h-44 shrink-0 border-b border-line sm:h-56">
          <Suspense fallback={<div className="p-4 text-xs text-fg-muted">Loading SQL editor...</div>}>
            <LazyMonaco
              value={sql}
              language="sql"
              onChange={setSql}
              onRun={() => void execute(false)}
            />
          </Suspense>
        </div>

        <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
          <div className="flex items-center justify-between border-b border-line-subtle bg-surface px-4">
            <div className="flex items-center gap-2">
              <button
                type="button"
                onClick={() => setResultTab("results")}
                className={cn(
                  "h-9 cursor-pointer border-b-2 px-2 text-xs font-medium transition-colors",
                  resultTab === "results"
                    ? "border-brand text-fg"
                    : "border-transparent text-fg-secondary hover:text-fg",
                )}
              >
                Results {result ? `(${result.data.rows.length} rows · ${result.elapsedMs} ms)` : ""}
              </button>
              <button
                type="button"
                onClick={() => setResultTab("explain")}
                className={cn(
                  "h-9 cursor-pointer border-b-2 px-2 text-xs font-medium transition-colors",
                  resultTab === "explain"
                    ? "border-brand text-fg"
                    : "border-transparent text-fg-secondary hover:text-fg",
                )}
              >
                EXPLAIN plan
              </button>
            </div>
            {result && result.data.columns.length > 0 && (
              <div className="flex items-center gap-1.5">
                <Button
                  variant="secondary"
                  size="xs"
                  onClick={() => exportRowsCsv("query_result", result.data.columns, resultObjects)}
                >
                  <Download />
                  CSV
                </Button>
                <Button
                  variant="secondary"
                  size="xs"
                  onClick={() => exportRowsJson("query_result", resultObjects)}
                >
                  JSON
                </Button>
              </div>
            )}
          </div>

          {runError ? (
            <div className="m-4 rounded-[6px] border border-[var(--brv-error-border)] bg-[var(--brv-error-subtle)] p-3 font-mono text-xs text-error">
              {runError}
            </div>
          ) : resultTab === "explain" ? (
            <pre className="flex-1 overflow-auto p-4 font-mono text-xs leading-relaxed text-fg-secondary">
              {explainLines
                ? explainLines.join("\n")
                : "Click Explain to inspect the PostgreSQL query plan."}
            </pre>
          ) : !result ? (
            <div className="grid flex-1 place-items-center text-xs text-fg-muted">
              Press Run or Cmd/Ctrl+Enter to execute SQL.
            </div>
          ) : result.data.columns.length === 0 ? (
            <div className="p-4 font-mono text-xs text-fg-secondary">
              Statement succeeded. Rows affected: {result.data.rows_affected} ({result.elapsedMs} ms)
            </div>
          ) : (
            <div className="flex-1 overflow-auto">
              <Table>
                <TableHeader>
                  <TableRow className="hover:bg-transparent">
                    {result.data.columns.map((c, idx) => (
                      <TableHead
                        key={`${c}-${idx}`}
                        className="border-r border-line-subtle font-mono normal-case"
                      >
                        {c}
                      </TableHead>
                    ))}
                  </TableRow>
                </TableHeader>
                <TableBody>
                  {result.data.rows.map((row, rIdx) => (
                    <TableRow key={rIdx}>
                      {row.map((cell, cIdx) => (
                        <TableCell
                          key={cIdx}
                          className="max-w-xs truncate border-r border-line-subtle py-1.5 font-mono"
                        >
                          {cell === null || cell === undefined
                            ? "NULL"
                            : typeof cell === "object"
                              ? JSON.stringify(cell)
                              : String(cell)}
                        </TableCell>
                      ))}
                    </TableRow>
                  ))}
                </TableBody>
              </Table>
            </div>
          )}
        </div>
      </div>

      {saveModal && (
        <SaveQueryModal
          existing={saveModal.existing}
          apps={apps}
          defaultScope={scope}
          onClose={() => setSaveModal(null)}
          onSubmit={async ({ name, visibility, targetScope }) => {
            const appSlug = targetScope === ALL_SCHEMAS ? null : targetScope;
            if (saveModal.existing) {
              await updateSavedQueryApi(tenant, saveModal.existing.id, {
                name,
                visibility,
                app_slug: appSlug,
                sql,
                params,
              });
              toast.push(`Updated "${name}"`);
            } else {
              const created = await createSavedQueryApi(tenant, {
                app_slug: appSlug,
                name,
                sql,
                params,
                visibility,
              });
              setActiveId(created.id);
              toast.push(`Saved "${created.name}"`);
            }
            refreshSaved();
            setSaveModal(null);
          }}
        />
      )}

      {deleteTarget && (
        <Dialog open onOpenChange={(open) => !open && setDeleteTarget(null)}>
          <DialogContent className="max-w-md">
            <DialogHeader>
              <DialogTitle>Delete saved query?</DialogTitle>
            </DialogHeader>
            <div className="p-4 text-xs text-fg-secondary">
              Delete <b>{deleteTarget.name}</b> ({deleteTarget.visibility}) permanently?
            </div>
            <DialogFooter>
              <Button variant="secondary" size="default" onClick={() => setDeleteTarget(null)}>
                Cancel
              </Button>
              <Button
                variant="destructive"
                size="default"
                onClick={async () => {
                  await deleteSavedQueryApi(tenant, deleteTarget.id);
                  if (activeId === deleteTarget.id) setActiveId(null);
                  toast.push(`Deleted "${deleteTarget.name}"`);
                  refreshSaved();
                  setDeleteTarget(null);
                }}
              >
                Delete query
              </Button>
            </DialogFooter>
          </DialogContent>
        </Dialog>
      )}
    </div>
  );
}

function SaveQueryModal({
  existing,
  apps,
  defaultScope,
  onClose,
  onSubmit,
}: {
  existing: SavedQueryRecord | null;
  apps: AppSummaryView[];
  defaultScope: string;
  onClose: () => void;
  onSubmit: (v: {
    name: string;
    visibility: ViewVisibility;
    targetScope: string;
  }) => Promise<void>;
}) {
  const [name, setName] = useState(existing?.name || "Untitled query");
  const [visibility, setVisibility] = useState<ViewVisibility>(existing?.visibility || "shared");
  const [targetScope, setTargetScope] = useState<string>(
    existing ? (existing.app_slug || ALL_SCHEMAS) : defaultScope,
  );
  const [busy, setBusy] = useState(false);

  const handleSubmit = async (e: FormEvent) => {
    e.preventDefault();
    if (!name.trim()) return;
    setBusy(true);
    try {
      await onSubmit({ name: name.trim(), visibility, targetScope });
    } finally {
      setBusy(false);
    }
  };

  return (
    <Dialog open onOpenChange={(open) => !open && onClose()}>
      <DialogContent className="max-w-md">
        <DialogHeader>
          <DialogTitle>{existing ? "Edit saved query" : "Save SQL query"}</DialogTitle>
        </DialogHeader>
        <form onSubmit={handleSubmit}>
          <div className="flex flex-col gap-3 p-4 text-xs">
            <div className="flex flex-col gap-1.5">
              <Label htmlFor="sql-query-name">Query name *</Label>
              <Input
                id="sql-query-name"
                autoFocus
                required
                value={name}
                onChange={(e) => setName(e.target.value)}
              />
            </div>
            <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
              <div className="flex flex-col gap-1.5">
                <Label>Visibility</Label>
                <Tabs
                  value={visibility}
                  onValueChange={(v) => setVisibility(v as ViewVisibility)}
                >
                  <TabsList className="grid h-8 w-full grid-cols-2">
                    <TabsTrigger value="shared" className="h-7 w-full">
                      <Users className="h-3 w-3" />
                      Shared
                    </TabsTrigger>
                    <TabsTrigger value="personal" className="h-7 w-full">
                      <Lock className="h-3 w-3" />
                      Personal
                    </TabsTrigger>
                  </TabsList>
                </Tabs>
              </div>
              <div className="flex flex-col gap-1.5">
                <Label>Scope</Label>
                <Select value={targetScope} onValueChange={setTargetScope}>
                  <SelectTrigger uiSize="default">
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    <SelectItem value={ALL_SCHEMAS}>All tenant schemas</SelectItem>
                    {apps.map((a) => (
                      <SelectItem key={a.id} value={a.slug} className="font-mono">
                        schema: {a.slug}
                      </SelectItem>
                    ))}
                  </SelectContent>
                </Select>
              </div>
            </div>
          </div>
          <DialogFooter>
            <Button variant="secondary" size="default" onClick={onClose}>
              Cancel
            </Button>
            <Button type="submit" variant="default" size="default" disabled={busy}>
              {busy ? "Saving..." : existing ? "Update query" : "Save query"}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
