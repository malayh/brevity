import { lazy, Suspense, useEffect, useMemo, useState, type FormEvent } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import {
  BookmarkPlus,
  Download,
  FilePlus,
  GitBranch,
  Lock,
  Pencil,
  Play,
  Plus,
  Search,
  Trash2,
  Users,
  X,
} from "lucide-react";
import { useAuth } from "../../lib/auth";
import { useToast } from "../../lib/toast";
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
  import("../../components/MonacoCodeEditor").then((m) => ({ default: m.MonacoCodeEditor })),
);

export function SqlConsole({
  tenant,
  app,
  defaultTable,
}: {
  tenant: string;
  app: string;
  defaultTable?: string;
}) {
  const { me } = useAuth();
  const queryClient = useQueryClient();
  const toast = useToast();

  const queriesQuery = useQuery({
    queryKey: ["ui", "queries", tenant, app],
    queryFn: () => listSavedQueriesApi(tenant, app),
    enabled: Boolean(tenant),
  });

  const savedQueries = queriesQuery.data ?? [];
  const activeTenantRole = me?.tenants.find((t) => t.slug === tenant)?.role;
  const isOwner = activeTenantRole === "owner";

  const [activeId, setActiveId] = useState<string | null>(null);
  const [scope, setScope] = useState<"app" | "all">("app");
  const [sql, setSql] = useState(
    defaultTable ? `SELECT * FROM ${defaultTable} LIMIT 50;` : "SELECT 1 AS ok;",
  );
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

  useEffect(() => {
    if (!activeId && defaultTable && sql === "SELECT 1 AS ok;") {
      setSql(`SELECT * FROM ${defaultTable} LIMIT 50;`);
    }
  }, [defaultTable]);

  const filteredQueries = useMemo(() => {
    const q = search.trim().toLowerCase();
    return savedQueries.filter((sq) => !q || sq.name.toLowerCase().includes(q));
  }, [savedQueries, search]);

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
        scope === "app" ? app : null,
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

  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-hidden lg:flex-row">
      <aside className="flex max-h-48 shrink-0 flex-col border-b border-line-subtle bg-surface lg:max-h-none lg:w-64 lg:border-r lg:border-b-0">
        <div className="flex flex-col gap-2 border-b border-line-subtle p-2.5">
          <div className="flex items-center justify-between">
            <span className="text-[10px] font-semibold uppercase tracking-wider text-fg-muted">
              Saved queries ({savedQueries.length})
            </span>
            <div className="flex items-center gap-1">
              <button
                type="button"
                title="New query"
                onClick={() => {
                  setActiveId(null);
                  setSql(defaultTable ? `SELECT * FROM ${defaultTable} LIMIT 50;` : "SELECT 1;");
                  setParams([]);
                }}
                className="inline-flex h-6 w-6 items-center justify-center rounded text-fg-muted hover:bg-hover hover:text-fg cursor-pointer"
              >
                <FilePlus className="h-3.5 w-3.5" />
              </button>
              <button
                type="button"
                title="Save query"
                onClick={() =>
                  setSaveModal({ existing: savedQueries.find((x) => x.id === activeId) ?? null })
                }
                className="inline-flex h-6 w-6 items-center justify-center rounded text-fg-muted hover:bg-hover hover:text-fg cursor-pointer"
              >
                <BookmarkPlus className="h-3.5 w-3.5" />
              </button>
            </div>
          </div>
          <div className="flex h-7 items-center gap-1.5 rounded-md border border-line bg-raised px-2">
            <Search className="h-3.5 w-3.5 text-fg-muted" />
            <input
              type="search"
              value={search}
              onChange={(e) => setSearch(e.target.value)}
              placeholder="Filter queries..."
              className="w-full bg-transparent text-xs outline-none placeholder:text-fg-muted"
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
                    setActiveId(sq.id);
                    setSql(sq.sql);
                    setScope(sq.app_slug ? "app" : "all");
                    setParams(Array.isArray(sq.params) ? sq.params.map(String) : []);
                  }}
                  className={`flex cursor-pointer items-start gap-1.5 rounded-md border p-2 ${
                    activeId === sq.id
                      ? "border-brand-border bg-selected"
                      : "border-transparent hover:bg-hover"
                  }`}
                >
                  <div className="min-w-0 flex-1">
                    <div className="truncate text-xs font-medium text-fg">{sq.name}</div>
                    <div className="mt-1 flex flex-wrap items-center gap-1">
                      <span className="rounded bg-raised px-1.5 py-0.5 text-[10px] text-fg-secondary">
                        {sq.visibility}
                      </span>
                      <span className="rounded bg-raised px-1.5 py-0.5 font-mono text-[10px] text-fg-muted">
                        {sq.app_slug || "all apps"}
                      </span>
                    </div>
                  </div>
                  <div className="flex shrink-0 items-center gap-0.5" onClick={(e) => e.stopPropagation()}>
                    <button
                      type="button"
                      title="Edit query metadata"
                      onClick={() => setSaveModal({ existing: sq })}
                      className="inline-flex h-6 w-6 items-center justify-center rounded text-fg-muted hover:bg-hover hover:text-fg cursor-pointer"
                    >
                      <Pencil className="h-3 w-3" />
                    </button>
                    <button
                      type="button"
                      disabled={!canDel}
                      title={canDel ? "Delete saved query" : "Only creator or tenant owner can delete"}
                      onClick={() => setDeleteTarget(sq)}
                      className="inline-flex h-6 w-6 items-center justify-center rounded text-fg-muted hover:bg-hover hover:text-[var(--brv-error)] disabled:opacity-30 cursor-pointer"
                    >
                      <Trash2 className="h-3 w-3" />
                    </button>
                  </div>
                </div>
              );
            })
          )}
        </div>
      </aside>

      <div className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden">
        <div className="flex flex-wrap items-center justify-between gap-2 border-b border-line-subtle bg-canvas px-4 py-1.5 text-xs">
          <div className="flex flex-wrap items-center gap-2">
            <div className="inline-flex rounded-md border border-line-subtle bg-raised p-0.5">
              <button
                type="button"
                onClick={() => setScope("app")}
                className={`h-6 rounded px-2 text-xs font-medium cursor-pointer ${
                  scope === "app" ? "bg-overlay text-fg shadow-xs" : "text-fg-secondary"
                }`}
              >
                App: {app}
              </button>
              <button
                type="button"
                onClick={() => setScope("all")}
                className={`h-6 rounded px-2 text-xs font-medium cursor-pointer ${
                  scope === "all" ? "bg-overlay text-fg shadow-xs" : "text-fg-secondary"
                }`}
              >
                All tenant apps
              </button>
            </div>
            <button
              type="button"
              onClick={() => setParams((p) => [...p, ""])}
              className="inline-flex h-7 items-center gap-1 rounded border border-line bg-raised px-2 text-xs hover:border-line-strong cursor-pointer"
            >
              <Plus className="h-3 w-3" />
              Param ${params.length + 1}
            </button>
            <select
              aria-label="Statement timeout"
              value={timeoutMs}
              onChange={(e) => setTimeoutMs(Number(e.target.value))}
              className="h-7 rounded border border-line bg-raised px-2 font-mono text-xs"
            >
              <option value={5000}>5s</option>
              <option value={30000}>30s</option>
              <option value={120000}>120s</option>
            </select>
          </div>

          <div className="flex items-center gap-1.5">
            <button
              type="button"
              onClick={() =>
                setSaveModal({ existing: savedQueries.find((x) => x.id === activeId) ?? null })
              }
              className="inline-flex h-7 items-center gap-1 rounded-md border border-line bg-raised px-2.5 font-medium hover:border-line-strong cursor-pointer"
            >
              <BookmarkPlus className="h-3.5 w-3.5" />
              Save
            </button>
            <button
              type="button"
              disabled={running}
              onClick={() => void execute(true)}
              className="inline-flex h-7 items-center gap-1 rounded-md border border-line bg-raised px-2.5 font-medium hover:border-line-strong disabled:opacity-50 cursor-pointer"
            >
              <GitBranch className="h-3.5 w-3.5" />
              Explain
            </button>
            <button
              type="button"
              disabled={running}
              onClick={() => void execute(false)}
              className="inline-flex h-7 items-center gap-1 rounded-md bg-brand px-3 font-medium text-fg-on-brand hover:bg-brand-hover disabled:opacity-50 cursor-pointer"
            >
              <Play className="h-3.5 w-3.5" />
              {running ? "Running..." : "Run"}
            </button>
          </div>
        </div>

        {params.length > 0 && (
          <div className="flex flex-wrap items-center gap-2 border-b border-line-subtle bg-surface px-4 py-1.5 text-xs">
            {params.map((val, idx) => (
              <div key={idx} className="inline-flex items-center gap-1 rounded border border-line bg-raised px-2 py-0.5">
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
                  className="text-fg-muted hover:text-fg cursor-pointer"
                >
                  <X className="h-3 w-3" />
                </button>
              </div>
            ))}
          </div>
        )}

        <div className="h-56 shrink-0 border-b border-line">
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
                className={`h-8 border-b-2 px-2 text-xs font-medium cursor-pointer ${
                  resultTab === "results" ? "border-brand text-fg" : "border-transparent text-fg-secondary"
                }`}
              >
                Results {result ? `(${result.data.rows.length} rows · ${result.elapsedMs} ms)` : ""}
              </button>
              <button
                type="button"
                onClick={() => setResultTab("explain")}
                className={`h-8 border-b-2 px-2 text-xs font-medium cursor-pointer ${
                  resultTab === "explain" ? "border-brand text-fg" : "border-transparent text-fg-secondary"
                }`}
              >
                EXPLAIN plan
              </button>
            </div>
            {result && result.data.columns.length > 0 && (
              <div className="flex items-center gap-1.5">
                <button
                  type="button"
                  onClick={() => exportRowsCsv("query_result", result.data.columns, resultObjects)}
                  className="inline-flex h-6 items-center gap-1 rounded border border-line bg-raised px-2 text-[11px] cursor-pointer"
                >
                  <Download className="h-3 w-3" />
                  CSV
                </button>
                <button
                  type="button"
                  onClick={() => exportRowsJson("query_result", resultObjects)}
                  className="inline-flex h-6 items-center gap-1 rounded border border-line bg-raised px-2 text-[11px] cursor-pointer"
                >
                  JSON
                </button>
              </div>
            )}
          </div>

          {runError ? (
            <div className="m-4 rounded-md border border-[var(--brv-error)]/40 bg-[var(--brv-error)]/12 p-3 font-mono text-xs text-[var(--brv-error)]">
              {runError}
            </div>
          ) : resultTab === "explain" ? (
            <pre className="flex-1 overflow-auto p-4 font-mono text-xs leading-relaxed text-fg-secondary">
              {explainLines ? explainLines.join("\n") : "Click Explain to inspect the PostgreSQL query plan."}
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
              <table className="w-full border-collapse text-xs">
                <thead>
                  <tr className="sticky top-0 border-b border-line bg-surface text-left font-mono text-[11px] text-fg-muted">
                    {result.data.columns.map((c, idx) => (
                      <th key={`${c}-${idx}`} className="border-r border-line-subtle px-3 py-2">
                        {c}
                      </th>
                    ))}
                  </tr>
                </thead>
                <tbody>
                  {result.data.rows.map((row, rIdx) => (
                    <tr key={rIdx} className="border-b border-line-subtle hover:bg-hover">
                      {row.map((cell, cIdx) => (
                        <td
                          key={cIdx}
                          className="max-w-xs truncate border-r border-line-subtle px-3 py-1.5 font-mono"
                        >
                          {cell === null || cell === undefined
                            ? "NULL"
                            : typeof cell === "object"
                              ? JSON.stringify(cell)
                              : String(cell)}
                        </td>
                      ))}
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </div>
      </div>

      {saveModal && (
        <SaveQueryModal
          existing={saveModal.existing}
          app={app}
          defaultScope={scope}
          onClose={() => setSaveModal(null)}
          onSubmit={async ({ name, visibility, targetScope }) => {
            const appSlug = targetScope === "app" ? app : null;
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
        <div
          className="fixed inset-0 z-50 grid place-items-center bg-black/60 p-4"
          onClick={() => setDeleteTarget(null)}
        >
          <div
            className="w-full max-w-md overflow-hidden rounded-lg border border-line bg-overlay shadow-2xl"
            onClick={(e) => e.stopPropagation()}
          >
            <div className="flex items-center justify-between border-b border-line-subtle px-4 py-3">
              <b className="text-sm">Delete saved query?</b>
              <button
                type="button"
                onClick={() => setDeleteTarget(null)}
                className="text-fg-muted hover:text-fg cursor-pointer"
              >
                <X className="h-4 w-4" />
              </button>
            </div>
            <div className="p-4 text-xs text-fg-secondary">
              Delete <b>{deleteTarget.name}</b> ({deleteTarget.visibility}) permanently?
            </div>
            <div className="flex justify-end gap-2 border-t border-line-subtle px-4 py-3">
              <button
                type="button"
                onClick={() => setDeleteTarget(null)}
                className="h-8 rounded-md border border-line bg-raised px-3 text-xs cursor-pointer"
              >
                Cancel
              </button>
              <button
                type="button"
                onClick={async () => {
                  await deleteSavedQueryApi(tenant, deleteTarget.id);
                  if (activeId === deleteTarget.id) setActiveId(null);
                  toast.push(`Deleted "${deleteTarget.name}"`);
                  refreshSaved();
                  setDeleteTarget(null);
                }}
                className="h-8 rounded-md bg-[var(--brv-error)] px-3 text-xs font-medium text-white cursor-pointer"
              >
                Delete query
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}

function SaveQueryModal({
  existing,
  app,
  defaultScope,
  onClose,
  onSubmit,
}: {
  existing: SavedQueryRecord | null;
  app: string;
  defaultScope: "app" | "all";
  onClose: () => void;
  onSubmit: (v: { name: string; visibility: ViewVisibility; targetScope: "app" | "all" }) => Promise<void>;
}) {
  const [name, setName] = useState(existing?.name || "Untitled query");
  const [visibility, setVisibility] = useState<ViewVisibility>(existing?.visibility || "shared");
  const [targetScope, setTargetScope] = useState<"app" | "all">(
    existing ? (existing.app_slug ? "app" : "all") : defaultScope,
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
    <div className="fixed inset-0 z-50 grid place-items-center bg-black/60 p-4" onClick={onClose}>
      <div
        className="w-full max-w-md overflow-hidden rounded-lg border border-line bg-overlay shadow-2xl"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="flex items-center justify-between border-b border-line-subtle px-4 py-3">
          <b className="text-sm">{existing ? "Edit saved query" : "Save SQL query"}</b>
          <button type="button" onClick={onClose} className="text-fg-muted hover:text-fg cursor-pointer">
            <X className="h-4 w-4" />
          </button>
        </div>
        <form onSubmit={handleSubmit}>
          <div className="flex flex-col gap-3 p-4 text-xs">
            <label className="flex flex-col gap-1 font-medium">
              Query name *
              <input
                autoFocus
                required
                value={name}
                onChange={(e) => setName(e.target.value)}
                className="h-8 rounded-md border border-line bg-raised px-2.5 font-normal outline-none focus:border-brand-border"
              />
            </label>
            <div className="grid grid-cols-2 gap-3">
              <div className="flex flex-col gap-1 font-medium">
                <span>Visibility</span>
                <div className="inline-flex h-8 rounded-md border border-line-subtle bg-raised p-0.5">
                  <button
                    type="button"
                    onClick={() => setVisibility("shared")}
                    className={`inline-flex flex-1 items-center justify-center gap-1 rounded text-xs cursor-pointer ${
                      visibility === "shared" ? "bg-overlay text-fg" : "text-fg-secondary"
                    }`}
                  >
                    <Users className="h-3 w-3" />
                    Shared
                  </button>
                  <button
                    type="button"
                    onClick={() => setVisibility("personal")}
                    className={`inline-flex flex-1 items-center justify-center gap-1 rounded text-xs cursor-pointer ${
                      visibility === "personal" ? "bg-overlay text-fg" : "text-fg-secondary"
                    }`}
                  >
                    <Lock className="h-3 w-3" />
                    Personal
                  </button>
                </div>
              </div>
              <label className="flex flex-col gap-1 font-medium">
                Scope
                <select
                  value={targetScope}
                  onChange={(e) => setTargetScope(e.target.value as "app" | "all")}
                  className="h-8 rounded-md border border-line bg-raised px-2 font-normal"
                >
                  <option value="app">App: {app}</option>
                  <option value="all">All tenant apps</option>
                </select>
              </label>
            </div>
          </div>
          <div className="flex justify-end gap-2 border-t border-line-subtle px-4 py-3">
            <button type="button" onClick={onClose} className="h-8 rounded-md border border-line bg-raised px-3 text-xs cursor-pointer">
              Cancel
            </button>
            <button
              type="submit"
              disabled={busy}
              className="h-8 rounded-md bg-brand px-3 text-xs font-medium text-fg-on-brand disabled:opacity-50 cursor-pointer"
            >
              {busy ? "Saving..." : existing ? "Update query" : "Save query"}
            </button>
          </div>
        </form>
      </div>
    </div>
  );
}
