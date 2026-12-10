import { useEffect, useMemo, useState } from "react";
import { useNavigate, useParams } from "react-router-dom";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import {
  ArrowUpDown,
  Bot,
  Calendar,
  ChevronLeft,
  ChevronRight,
  ClipboardList,
  Columns3,
  Database,
  Download,
  Filter,
  Kanban,
  Layers,
  LayoutGrid,
  List,
  Lock,
  Network,
  Plus,
  Search,
  SlidersHorizontal,
  Table2,
  Terminal,
  Trash2,
  Upload,
} from "lucide-react";
import { getSchemaApi, listAuditApi, type ColumnSchema } from "../../lib/api";
import { useAuth } from "../../lib/auth";
import { useToast } from "../../lib/toast";
import {
  createViewApi,
  deleteRowByPkApi,
  deleteViewApi,
  listViewsApi,
  patchRowByPkApi,
  queryTableApi,
  updateViewApi,
} from "./api";
import { CrossSurfaceModal } from "./CrossSurfaceModal";
import { exportRowsCsv, exportRowsJson, ImportModal } from "./CsvModal";
import { CalendarView, FormView, GalleryView, KanbanView, ListView } from "./ExtraViews";
import { cleanFilterGroup, countFilterConditions, FilterBuilder } from "./FilterBuilder";
import { GridView } from "./GridView";
import { RecordDrawer } from "./RecordDrawer";
import { SchemaErdView } from "./SchemaErdView";
import { SqlConsole } from "./SqlConsole";
import type {
  AggregateFn,
  AggregateSpec,
  FilterGroup,
  RowHeightMode,
  SortSpec,
  UiViewRecord,
  ViewConfig,
  ViewType,
} from "./types";
import { ViewConfigModal } from "./ViewConfigModal";

const PAGE_SIZE = 100;

export function DbPage({ section = "tables" }: { section?: "tables" | "sql" | "schema" }) {
  const { tenant = "", app = "", table: routeTable, viewId: routeViewId } = useParams();
  const navigate = useNavigate();
  const queryClient = useQueryClient();
  const { me } = useAuth();
  const toast = useToast();

  const schemaQuery = useQuery({
    queryKey: ["schema", tenant, app],
    queryFn: () => getSchemaApi(tenant, app),
    enabled: Boolean(tenant && app),
  });

  const viewsQuery = useQuery({
    queryKey: ["ui", "views", tenant, app],
    queryFn: () => listViewsApi(tenant, app),
    enabled: Boolean(tenant && app),
  });

  const auditQuery = useQuery({
    queryKey: ["audit", tenant, 20],
    queryFn: () => listAuditApi(tenant, 20),
    enabled: Boolean(tenant),
  });

  const catalog = schemaQuery.data;
  const tables = catalog?.tables ?? [];
  const activeTable = useMemo(() => {
    if (routeTable) return tables.find((t) => t.name === routeTable) ?? tables[0] ?? null;
    return tables[0] ?? null;
  }, [tables, routeTable]);

  const tableViews = useMemo(
    () => (viewsQuery.data ?? []).filter((v) => v.table_name === activeTable?.name),
    [viewsQuery.data, activeTable?.name],
  );

  const activeView = useMemo<UiViewRecord | null>(() => {
    if (!routeViewId) return null;
    return tableViews.find((v) => v.id === routeViewId) ?? null;
  }, [tableViews, routeViewId]);

  const [viewMode, setViewMode] = useState<ViewType>("grid");
  const [filterOpen, setFilterOpen] = useState(false);
  const [filterGroup, setFilterGroup] = useState<FilterGroup>({ op: "and", conditions: [] });
  const [sortSpecs, setSortSpecs] = useState<SortSpec[]>([]);
  const [sortOpen, setSortOpen] = useState(false);
  const [fieldsOpen, setFieldsOpen] = useState(false);
  const [groupBy, setGroupBy] = useState<string | null>(null);
  const [rowHeight, setRowHeight] = useState<RowHeightMode>("medium");
  const [hiddenCols, setHiddenCols] = useState<Set<string>>(new Set());
  const [aggregations, setAggregations] = useState<Record<string, AggregateFn>>({});
  const [searchInput, setSearchInput] = useState("");
  const [debouncedSearch, setDebouncedSearch] = useState("");
  const [offset, setOffset] = useState(0);
  const [selectedKeys, setSelectedKeys] = useState<Set<string>>(new Set());
  const [drawerState, setDrawerState] = useState<null | { isNew: boolean; row: Record<string, unknown> | null }>(null);
  const [surfaceRef, setSurfaceRef] = useState<string | null>(null);
  const [importOpen, setImportOpen] = useState(false);
  const [viewModal, setViewModal] = useState<null | { mode: "create" | "settings"; view: UiViewRecord | null }>(null);

  useEffect(() => {
    const t = window.setTimeout(() => setDebouncedSearch(searchInput), 250);
    return () => window.clearTimeout(t);
  }, [searchInput]);

  useEffect(() => {
    setOffset(0);
    setSelectedKeys(new Set());
    if (activeView) {
      setViewMode(activeView.view_type);
      setFilterGroup(activeView.config.filter ?? { op: "and", conditions: [] });
      setSortSpecs(activeView.config.sort ?? []);
      setGroupBy(activeView.config.groupBy ?? null);
      setRowHeight(activeView.config.rowHeight ?? "medium");
      setHiddenCols(new Set(activeView.config.hiddenColumns ?? []));
      setAggregations(activeView.config.aggregations ?? {});
    } else {
      setViewMode("grid");
      setFilterGroup({ op: "and", conditions: [] });
      setSortSpecs([]);
      setGroupBy(null);
      setRowHeight("medium");
      setHiddenCols(new Set());
      setAggregations({});
    }
  }, [activeTable?.name, activeView?.id]);

  const cleanedFilter = useMemo(() => cleanFilterGroup(filterGroup), [filterGroup]);
  const aggregateSpecs = useMemo<AggregateSpec[]>(
    () =>
      Object.entries(aggregations)
        .filter(([, fn]) => Boolean(fn))
        .map(([column, fn]) => ({ column, fn })),
    [aggregations],
  );

  const queryPayload = useMemo(
    () => ({
      filter: cleanedFilter,
      search: debouncedSearch.trim() || undefined,
      sort: sortSpecs,
      group_by: groupBy,
      aggregates: aggregateSpecs,
      limit: PAGE_SIZE,
      offset,
      include_total: true,
    }),
    [cleanedFilter, debouncedSearch, sortSpecs, groupBy, aggregateSpecs, offset],
  );

  const dataQuery = useQuery({
    queryKey: ["db", "query", tenant, app, activeTable?.name, queryPayload],
    queryFn: () => queryTableApi(tenant, app, activeTable!.name, queryPayload),
    enabled: section === "tables" && Boolean(tenant && app && activeTable),
  });

  const rows = dataQuery.data?.rows ?? [];
  const total = dataQuery.data?.total ?? rows.length;

  const activeTenantMembership = me?.tenants.find((t) => t.slug === tenant);
  const isOwner = activeTenantMembership?.role === "owner";

  const lastAgentWrite = useMemo(() => {
    const list = auditQuery.data ?? [];
    return list.find(
      (r) =>
        r.agent_id &&
        r.app_slug === app &&
        (r.surface === "db_rest" || r.surface === "db_sql" || r.surface === "pg_wire") &&
        r.action !== "select" &&
        r.action !== "query",
    );
  }, [auditQuery.data, app]);

  const refreshData = () => {
    void queryClient.invalidateQueries({ queryKey: ["db", "query", tenant, app, activeTable?.name] });
  };

  const refreshViews = () => {
    void queryClient.invalidateQueries({ queryKey: ["ui", "views", tenant, app] });
  };

  const persistActiveViewPatch = async (patch: Partial<ViewConfig>) => {
    if (!activeView) return;
    try {
      await updateViewApi(tenant, app, activeView.id, {
        config: { ...activeView.config, ...patch },
      });
      refreshViews();
    } catch {
      return;
    }
  };

  const handleInlinePatch = async (
    row: Record<string, unknown>,
    col: ColumnSchema,
    nextVal: unknown,
  ) => {
    if (!activeTable || activeTable.primary_key.length === 0) return;
    const pkMap: Record<string, unknown> = {};
    for (const pk of activeTable.primary_key) pkMap[pk] = row[pk];
    try {
      await patchRowByPkApi(tenant, app, activeTable.name, pkMap, { [col.name]: nextVal });
      toast.push(`Updated ${col.name}`);
      refreshData();
    } catch (err) {
      toast.push(err instanceof Error ? err.message : "Update failed", "error");
    }
  };

  const handleBulkDelete = async () => {
    if (!activeTable || activeTable.primary_key.length === 0 || selectedKeys.size === 0) return;
    let deleted = 0;
    for (const r of rows) {
      const key = activeTable.primary_key.map((k) => String(r[k] ?? "")).join("::");
      if (!selectedKeys.has(key)) continue;
      const pkMap: Record<string, unknown> = {};
      for (const pk of activeTable.primary_key) pkMap[pk] = r[pk];
      await deleteRowByPkApi(tenant, app, activeTable.name, pkMap);
      deleted += 1;
    }
    setSelectedKeys(new Set());
    toast.push(`Deleted ${deleted} row${deleted === 1 ? "" : "s"}`);
    refreshData();
  };

  const viewIcon = (t: ViewType) => {
    if (t === "kanban") return <Kanban className="h-3.5 w-3.5 shrink-0" />;
    if (t === "list") return <List className="h-3.5 w-3.5 shrink-0" />;
    if (t === "gallery") return <LayoutGrid className="h-3.5 w-3.5 shrink-0" />;
    if (t === "calendar") return <Calendar className="h-3.5 w-3.5 shrink-0" />;
    if (t === "form") return <ClipboardList className="h-3.5 w-3.5 shrink-0" />;
    return <Table2 className="h-3.5 w-3.5 shrink-0" />;
  };

  const activeFilterCount = countFilterConditions(cleanedFilter);

  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
      <header className="flex flex-wrap items-center justify-between gap-2 border-b border-line-subtle bg-surface px-4 py-2">
        <div className="flex min-w-0 flex-wrap items-center gap-2">
          <span className="inline-flex items-center gap-1.5 text-sm font-semibold">
            <Database className="h-4 w-4 text-brand-fg" />
            {section === "sql"
              ? "SQL Console"
              : section === "schema"
                ? "Schema ERD & Migrations"
                : activeTable?.name || "Database"}
          </span>
          <span className="inline-flex h-5 items-center gap-1 rounded bg-raised px-2 font-mono text-[11px] text-fg-secondary ring-1 ring-inset ring-line">
            <Lock className="h-3 w-3" />
            schema v{catalog?.schema_version ?? "—"} · read-only
          </span>
          {lastAgentWrite && (
            <span className="inline-flex h-5 items-center gap-1 rounded bg-[var(--brv-info)]/15 px-2 text-[11px] font-medium text-[var(--brv-info)] ring-1 ring-inset ring-[var(--brv-info)]/35">
              <Bot className="h-3 w-3" />
              agent:{lastAgentWrite.agent_id}
            </span>
          )}
        </div>

        {section === "tables" && activeTable && (
          <div className="flex flex-wrap items-center gap-1.5">
            <button
              type="button"
              onClick={() => setImportOpen(true)}
              className="inline-flex h-7 items-center gap-1 rounded-md border border-line bg-raised px-2.5 text-xs font-medium hover:border-line-strong cursor-pointer"
            >
              <Upload className="h-3.5 w-3.5" />
              Import
            </button>
            <button
              type="button"
              onClick={() =>
                exportRowsCsv(
                  activeTable.name,
                  activeTable.columns.filter((c) => !hiddenCols.has(c.name)).map((c) => c.name),
                  rows,
                )
              }
              className="inline-flex h-7 items-center gap-1 rounded-md border border-line bg-raised px-2.5 text-xs font-medium hover:border-line-strong cursor-pointer"
            >
              <Download className="h-3.5 w-3.5" />
              CSV
            </button>
            <button
              type="button"
              onClick={() => exportRowsJson(activeTable.name, rows)}
              className="inline-flex h-7 items-center gap-1 rounded-md border border-line bg-raised px-2.5 text-xs font-medium hover:border-line-strong cursor-pointer"
            >
              JSON
            </button>
            <button
              type="button"
              onClick={() => setDrawerState({ isNew: true, row: null })}
              className="inline-flex h-7 items-center gap-1 rounded-md bg-brand px-2.5 text-xs font-medium text-fg-on-brand hover:bg-brand-hover cursor-pointer"
            >
              <Plus className="h-3.5 w-3.5" />
              Add row
            </button>
          </div>
        )}
      </header>

      <div className="flex min-h-0 flex-1 flex-col overflow-hidden lg:flex-row">
        <aside className="max-h-44 shrink-0 overflow-y-auto border-b border-line-subtle bg-surface p-2 lg:max-h-none lg:w-56 lg:border-r lg:border-b-0">
          <div className="px-2 py-1 text-[10px] font-semibold uppercase tracking-wider text-fg-muted">
            Tables ({tables.length})
          </div>
          {tables.map((t) => {
            const isAct = section === "tables" && t.name === activeTable?.name;
            return (
              <button
                key={t.name}
                type="button"
                onClick={() => navigate(`/${tenant}/${app}/db/tables/${encodeURIComponent(t.name)}`)}
                className={`flex h-7 w-full items-center justify-between gap-1.5 rounded-md px-2 text-left text-xs cursor-pointer ${
                  isAct
                    ? "bg-selected font-medium text-fg"
                    : "text-fg-secondary hover:bg-hover hover:text-fg"
                }`}
              >
                <span className="flex min-w-0 items-center gap-1.5">
                  <Table2 className={`h-3.5 w-3.5 shrink-0 ${isAct ? "text-brand-fg" : "text-fg-muted"}`} />
                  <span className="truncate font-mono">{t.name}</span>
                </span>
                <span className="font-mono text-[10px] text-fg-muted">{t.row_estimate}</span>
              </button>
            );
          })}

          {activeTable && (
            <>
              <div className="mt-3 flex items-center justify-between px-2 py-1">
                <span className="truncate text-[10px] font-semibold uppercase tracking-wider text-fg-muted">
                  Views · {activeTable.name}
                </span>
                <button
                  type="button"
                  title="Create view"
                  onClick={() => setViewModal({ mode: "create", view: null })}
                  className="inline-flex h-5 w-5 items-center justify-center rounded text-fg-muted hover:bg-hover hover:text-fg cursor-pointer"
                >
                  <Plus className="h-3.5 w-3.5" />
                </button>
              </div>
              <button
                type="button"
                onClick={() => navigate(`/${tenant}/${app}/db/tables/${encodeURIComponent(activeTable.name)}`)}
                className={`flex h-7 w-full items-center gap-1.5 rounded-md px-2 text-left text-xs cursor-pointer ${
                  section === "tables" && !activeView
                    ? "bg-selected font-medium text-fg"
                    : "text-fg-secondary hover:bg-hover hover:text-fg"
                }`}
              >
                <Table2 className="h-3.5 w-3.5 text-fg-muted" />
                <span className="truncate">Default grid</span>
              </button>
              {tableViews.map((v) => {
                const isAct = section === "tables" && activeView?.id === v.id;
                return (
                  <div key={v.id} className="flex items-center gap-0.5">
                    <button
                      type="button"
                      onClick={() =>
                        navigate(
                          `/${tenant}/${app}/db/tables/${encodeURIComponent(activeTable.name)}/views/${encodeURIComponent(v.id)}`,
                        )
                      }
                      className={`flex h-7 min-w-0 flex-1 items-center gap-1.5 rounded-md px-2 text-left text-xs cursor-pointer ${
                        isAct
                          ? "bg-selected font-medium text-fg"
                          : "text-fg-secondary hover:bg-hover hover:text-fg"
                      }`}
                    >
                      {viewIcon(v.view_type)}
                      <span className="truncate">{v.name}</span>
                      {v.visibility === "personal" && <Lock className="ml-auto h-3 w-3 shrink-0 text-fg-muted" />}
                    </button>
                    <button
                      type="button"
                      title="Configure view"
                      onClick={() => setViewModal({ mode: "settings", view: v })}
                      className="inline-flex h-6 w-6 shrink-0 items-center justify-center rounded text-fg-muted hover:bg-hover hover:text-fg cursor-pointer"
                    >
                      <SlidersHorizontal className="h-3 w-3" />
                    </button>
                  </div>
                );
              })}
            </>
          )}

          <div className="mt-3 px-2 py-1 text-[10px] font-semibold uppercase tracking-wider text-fg-muted">
            Tools
          </div>
          <button
            type="button"
            onClick={() => navigate(`/${tenant}/${app}/db/sql`)}
            className={`flex h-7 w-full items-center gap-1.5 rounded-md px-2 text-left text-xs cursor-pointer ${
              section === "sql" ? "bg-selected font-medium text-fg" : "text-fg-secondary hover:bg-hover hover:text-fg"
            }`}
          >
            <Terminal className="h-3.5 w-3.5 text-fg-muted" />
            <span>SQL Console</span>
          </button>
          <button
            type="button"
            onClick={() => navigate(`/${tenant}/${app}/db/schema`)}
            className={`flex h-7 w-full items-center gap-1.5 rounded-md px-2 text-left text-xs cursor-pointer ${
              section === "schema" ? "bg-selected font-medium text-fg" : "text-fg-secondary hover:bg-hover hover:text-fg"
            }`}
          >
            <Network className="h-3.5 w-3.5 text-fg-muted" />
            <span>Schema ERD</span>
          </button>
        </aside>

        <section className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden bg-canvas">
          {section === "sql" ? (
            <SqlConsole tenant={tenant} app={app} defaultTable={activeTable?.name} />
          ) : section === "schema" ? (
            catalog ? (
              <SchemaErdView
                tenant={tenant}
                app={app}
                catalog={catalog}
                onJumpTable={(tableName) =>
                  navigate(`/${tenant}/${app}/db/tables/${encodeURIComponent(tableName)}`)
                }
              />
            ) : (
              <div className="grid flex-1 place-items-center text-xs text-fg-muted">
                Loading schema...
              </div>
            )
          ) : !activeTable || !catalog ? (
            <div className="grid flex-1 place-items-center p-6 text-center text-xs text-fg-muted">
              {schemaQuery.isLoading ? "Introspecting schema..." : "No tables found in this app schema."}
            </div>
          ) : (
            <>
              <div className="flex items-center gap-1 overflow-x-auto border-b border-line-subtle bg-surface px-4">
                {(["grid", "list", "kanban", "gallery", "calendar", "form"] as ViewType[]).map((vt) => (
                  <button
                    key={vt}
                    type="button"
                    onClick={() => setViewMode(vt)}
                    className={`inline-flex h-9 shrink-0 items-center gap-1.5 border-b-2 px-2.5 text-xs font-medium capitalize cursor-pointer ${
                      viewMode === vt
                        ? "border-brand text-fg"
                        : "border-transparent text-fg-secondary hover:text-fg"
                    }`}
                  >
                    {viewIcon(vt)}
                    {vt}
                  </button>
                ))}
                <button
                  type="button"
                  onClick={() => setViewModal({ mode: "create", view: null })}
                  className="ml-auto inline-flex h-7 shrink-0 items-center gap-1 rounded px-2 text-xs text-fg-secondary hover:bg-hover hover:text-fg cursor-pointer"
                >
                  <Plus className="h-3.5 w-3.5" />
                  New view
                </button>
                {activeView && (
                  <button
                    type="button"
                    onClick={() => setViewModal({ mode: "settings", view: activeView })}
                    className="inline-flex h-7 shrink-0 items-center gap-1 rounded px-2 text-xs text-fg-secondary hover:bg-hover hover:text-fg cursor-pointer"
                  >
                    <SlidersHorizontal className="h-3.5 w-3.5" />
                    Configure
                  </button>
                )}
              </div>

              {viewMode !== "form" && (
                <div className="flex flex-wrap items-center justify-between gap-2 border-b border-line-subtle bg-canvas px-4 py-1.5 text-xs">
                  <div className="flex flex-wrap items-center gap-1.5">
                    <button
                      type="button"
                      onClick={() => {
                        setFilterOpen((v) => !v);
                        if (!filterOpen && filterGroup.conditions.length === 0 && activeTable.columns[0]) {
                          setFilterGroup({
                            op: "and",
                            conditions: [{ column: activeTable.columns[0].name, op: "eq", value: "" }],
                          });
                        }
                      }}
                      className={`inline-flex h-7 items-center gap-1 rounded-md border px-2.5 font-medium cursor-pointer ${
                        filterOpen || activeFilterCount > 0
                          ? "border-transparent bg-brand text-fg-on-brand"
                          : "border-line bg-raised hover:border-line-strong"
                      }`}
                    >
                      <Filter className="h-3.5 w-3.5" />
                      Filter{activeFilterCount > 0 ? ` (${activeFilterCount})` : ""}
                    </button>

                    <div className="relative">
                      <button
                        type="button"
                        onClick={() => setSortOpen((v) => !v)}
                        className={`inline-flex h-7 items-center gap-1 rounded-md border px-2.5 font-medium cursor-pointer ${
                          sortSpecs.length > 0
                            ? "border-brand-border bg-selected text-fg"
                            : "border-line bg-raised hover:border-line-strong"
                        }`}
                      >
                        <ArrowUpDown className="h-3.5 w-3.5" />
                        Sort{sortSpecs.length > 0 ? ` (${sortSpecs.length})` : ""}
                      </button>
                      {sortOpen && (
                        <div className="absolute top-8 left-0 z-30 w-72 rounded-lg border border-line bg-overlay p-3 shadow-2xl">
                          <div className="mb-2 flex items-center justify-between font-semibold">
                            <span>Sort order</span>
                            <button
                              type="button"
                              onClick={() => {
                                const first = activeTable.columns[0]?.name;
                                if (first) setSortSpecs((s) => [...s, { column: first, dir: "asc" }]);
                              }}
                              className="text-brand-fg hover:underline cursor-pointer"
                            >
                              + Add
                            </button>
                          </div>
                          {sortSpecs.length === 0 ? (
                            <div className="py-2 text-fg-muted">No sorts applied.</div>
                          ) : (
                            <div className="flex flex-col gap-1.5">
                              {sortSpecs.map((s, idx) => (
                                <div key={idx} className="flex items-center gap-1">
                                  <select
                                    value={s.column}
                                    onChange={(e) => {
                                      const next = [...sortSpecs];
                                      next[idx] = { ...s, column: e.target.value };
                                      setSortSpecs(next);
                                      void persistActiveViewPatch({ sort: next });
                                    }}
                                    className="h-7 flex-1 rounded border border-line bg-raised px-1.5 font-mono"
                                  >
                                    {activeTable.columns.map((c) => (
                                      <option key={c.name} value={c.name}>
                                        {c.name}
                                      </option>
                                    ))}
                                  </select>
                                  <select
                                    value={s.dir}
                                    onChange={(e) => {
                                      const next = [...sortSpecs];
                                      next[idx] = { ...s, dir: e.target.value as "asc" | "desc" };
                                      setSortSpecs(next);
                                      void persistActiveViewPatch({ sort: next });
                                    }}
                                    className="h-7 w-16 rounded border border-line bg-raised px-1"
                                  >
                                    <option value="asc">ASC</option>
                                    <option value="desc">DESC</option>
                                  </select>
                                  <button
                                    type="button"
                                    onClick={() => {
                                      const next = sortSpecs.filter((_, i) => i !== idx);
                                      setSortSpecs(next);
                                      void persistActiveViewPatch({ sort: next });
                                    }}
                                    className="text-fg-muted hover:text-[var(--brv-error)] cursor-pointer"
                                  >
                                    <Trash2 className="h-3.5 w-3.5" />
                                  </button>
                                </div>
                              ))}
                            </div>
                          )}
                        </div>
                      )}
                    </div>

                    <label className="inline-flex h-7 items-center gap-1 rounded-md border border-line bg-raised px-2">
                      <Layers className="h-3.5 w-3.5 text-fg-muted" />
                      <select
                        aria-label="Group by"
                        value={groupBy || ""}
                        onChange={(e) => {
                          const next = e.target.value || null;
                          setGroupBy(next);
                          void persistActiveViewPatch({ groupBy: next });
                        }}
                        className="bg-transparent font-mono text-xs outline-none"
                      >
                        <option value="">Group: off</option>
                        {activeTable.columns.map((c) => (
                          <option key={c.name} value={c.name}>
                            Group: {c.name}
                          </option>
                        ))}
                      </select>
                    </label>

                    <div className="relative">
                      <button
                        type="button"
                        onClick={() => setFieldsOpen((v) => !v)}
                        className="inline-flex h-7 items-center gap-1 rounded-md border border-line bg-raised px-2.5 hover:border-line-strong cursor-pointer"
                      >
                        <Columns3 className="h-3.5 w-3.5" />
                        Fields ({activeTable.columns.length - hiddenCols.size}/{activeTable.columns.length})
                      </button>
                      {fieldsOpen && (
                        <div className="absolute top-8 left-0 z-30 max-h-64 w-56 overflow-y-auto rounded-lg border border-line bg-overlay p-2 shadow-2xl">
                          {activeTable.columns.map((c) => (
                            <label
                              key={c.name}
                              className="flex cursor-pointer items-center gap-2 rounded px-2 py-1 font-mono hover:bg-hover"
                            >
                              <input
                                type="checkbox"
                                checked={!hiddenCols.has(c.name)}
                                onChange={() => {
                                  const next = new Set(hiddenCols);
                                  if (next.has(c.name)) next.delete(c.name);
                                  else next.add(c.name);
                                  setHiddenCols(next);
                                  void persistActiveViewPatch({ hiddenColumns: [...next] });
                                }}
                              />
                              <span className="truncate">{c.name}</span>
                            </label>
                          ))}
                        </div>
                      )}
                    </div>

                    <select
                      aria-label="Row height"
                      value={rowHeight}
                      onChange={(e) => {
                        const next = e.target.value as RowHeightMode;
                        setRowHeight(next);
                        void persistActiveViewPatch({ rowHeight: next });
                      }}
                      className="h-7 rounded-md border border-line bg-raised px-2 text-xs"
                    >
                      <option value="short">Short</option>
                      <option value="medium">Medium</option>
                      <option value="tall">Tall</option>
                      <option value="extra">Extra tall</option>
                    </select>

                    {selectedKeys.size > 0 && activeTable.primary_key.length > 0 && (
                      <button
                        type="button"
                        onClick={() => void handleBulkDelete()}
                        className="inline-flex h-7 items-center gap-1 rounded-md bg-[var(--brv-error)] px-2.5 font-medium text-white cursor-pointer"
                      >
                        <Trash2 className="h-3.5 w-3.5" />
                        Delete ({selectedKeys.size})
                      </button>
                    )}
                  </div>

                  <div className="flex h-7 w-52 items-center gap-1.5 rounded-md border border-line bg-raised px-2 focus-within:border-brand-border">
                    <Search className="h-3.5 w-3.5 text-fg-muted" />
                    <input
                      type="search"
                      value={searchInput}
                      onChange={(e) => {
                        setSearchInput(e.target.value);
                        setOffset(0);
                      }}
                      placeholder="Quick search rows..."
                      className="w-full bg-transparent text-xs outline-none placeholder:text-fg-muted"
                    />
                  </div>
                </div>
              )}

              {filterOpen && viewMode !== "form" && (
                <FilterBuilder
                  columns={activeTable.columns}
                  value={filterGroup}
                  onChange={(next) => {
                    setFilterGroup(next);
                    setOffset(0);
                    void persistActiveViewPatch({ filter: cleanFilterGroup(next) });
                  }}
                  onClear={() => {
                    const empty: FilterGroup = { op: "and", conditions: [] };
                    setFilterGroup(empty);
                    setFilterOpen(false);
                    setOffset(0);
                    void persistActiveViewPatch({ filter: null });
                  }}
                />
              )}

              {viewMode === "grid" ? (
                <GridView
                  table={activeTable}
                  rows={rows}
                  groups={dataQuery.data?.groups ?? null}
                  groupBy={groupBy}
                  hiddenColumns={hiddenCols}
                  rowHeight={rowHeight}
                  aggregations={aggregations}
                  aggregateResults={dataQuery.data?.aggregates ?? {}}
                  selectedKeys={selectedKeys}
                  onToggleSelect={(key) => {
                    const next = new Set(selectedKeys);
                    if (next.has(key)) next.delete(key);
                    else next.add(key);
                    setSelectedKeys(next);
                  }}
                  onInlinePatch={handleInlinePatch}
                  onOpenDrawer={(r) => setDrawerState({ isNew: false, row: r })}
                  onOpenSurfaceRef={(r) => setSurfaceRef(r)}
                  onChangeAggregation={(colName, fn) => {
                    const next = { ...aggregations };
                    if (fn) next[colName] = fn;
                    else delete next[colName];
                    setAggregations(next);
                    void persistActiveViewPatch({ aggregations: next });
                  }}
                />
              ) : viewMode === "list" ? (
                <ListView
                  table={activeTable}
                  rows={rows}
                  config={activeView?.config ?? {}}
                  onOpenDrawer={(r) => setDrawerState({ isNew: false, row: r })}
                />
              ) : viewMode === "kanban" ? (
                <KanbanView
                  tenant={tenant}
                  app={app}
                  table={activeTable}
                  rows={rows}
                  config={activeView?.config ?? {}}
                  onOpenDrawer={(r) => setDrawerState({ isNew: false, row: r })}
                  onChanged={refreshData}
                  onAddCardInLane={(colName, laneVal) =>
                    setDrawerState({ isNew: true, row: { [colName]: laneVal } })
                  }
                />
              ) : viewMode === "gallery" ? (
                <GalleryView
                  tenant={tenant}
                  app={app}
                  table={activeTable}
                  rows={rows}
                  config={activeView?.config ?? {}}
                  onOpenDrawer={(r) => setDrawerState({ isNew: false, row: r })}
                />
              ) : viewMode === "calendar" ? (
                <CalendarView
                  tenant={tenant}
                  app={app}
                  table={activeTable}
                  rows={rows}
                  config={activeView?.config ?? {}}
                  onOpenDrawer={(r) => setDrawerState({ isNew: false, row: r })}
                  onChanged={refreshData}
                />
              ) : (
                <FormView
                  tenant={tenant}
                  app={app}
                  table={activeTable}
                  config={activeView?.config ?? {}}
                  onSubmitted={refreshData}
                />
              )}

              {viewMode !== "form" && (
                <footer className="flex items-center justify-between border-t border-line-subtle bg-surface px-4 py-1.5 font-mono text-[11px] text-fg-muted">
                  <span>
                    Showing {rows.length === 0 ? 0 : offset + 1}–{offset + rows.length} of {total}
                  </span>
                  <div className="flex items-center gap-1">
                    <button
                      type="button"
                      disabled={offset === 0}
                      onClick={() => setOffset((o) => Math.max(0, o - PAGE_SIZE))}
                      className="inline-flex h-6 w-6 items-center justify-center rounded border border-line bg-raised disabled:opacity-40 cursor-pointer"
                    >
                      <ChevronLeft className="h-3.5 w-3.5" />
                    </button>
                    <button
                      type="button"
                      disabled={offset + rows.length >= total}
                      onClick={() => setOffset((o) => o + PAGE_SIZE)}
                      className="inline-flex h-6 w-6 items-center justify-center rounded border border-line bg-raised disabled:opacity-40 cursor-pointer"
                    >
                      <ChevronRight className="h-3.5 w-3.5" />
                    </button>
                  </div>
                </footer>
              )}
            </>
          )}
        </section>
      </div>

      {drawerState && activeTable && catalog && (
        <RecordDrawer
          tenant={tenant}
          app={app}
          catalog={catalog}
          table={activeTable}
          row={drawerState.row}
          isNew={drawerState.isNew}
          onClose={() => setDrawerState(null)}
          onChanged={refreshData}
          onOpenSurfaceRef={(r) => setSurfaceRef(r)}
        />
      )}

      {surfaceRef && (
        <CrossSurfaceModal
          tenant={tenant}
          app={app}
          refStr={surfaceRef}
          onClose={() => setSurfaceRef(null)}
        />
      )}

      {importOpen && activeTable && (
        <ImportModal
          tenant={tenant}
          app={app}
          table={activeTable}
          onClose={() => setImportOpen(false)}
          onImported={refreshData}
        />
      )}

      {viewModal && activeTable && (
        <ViewConfigModal
          mode={viewModal.mode}
          table={activeTable}
          existingView={viewModal.view}
          allViews={tableViews}
          canDelete={Boolean(
            viewModal.view &&
              (viewModal.view.created_by === me?.user.id ||
                (viewModal.view.visibility === "shared" && isOwner)),
          )}
          onClose={() => setViewModal(null)}
          onCreate={async (payload) => {
            const created = await createViewApi(tenant, app, {
              table_name: activeTable.name,
              ...payload,
            });
            refreshViews();
            toast.push(`Created ${created.view_type} view "${created.name}"`);
            navigate(
              `/${tenant}/${app}/db/tables/${encodeURIComponent(activeTable.name)}/views/${encodeURIComponent(created.id)}`,
            );
          }}
          onUpdate={async (id, payload) => {
            const updated = await updateViewApi(tenant, app, id, payload);
            refreshViews();
            toast.push(`Updated view "${updated.name}"`);
          }}
          onDuplicate={async (view) => {
            const dup = await createViewApi(tenant, app, {
              table_name: view.table_name,
              name: `${view.name} (copy)`,
              view_type: view.view_type,
              visibility: view.visibility,
              config: view.config,
            });
            refreshViews();
            toast.push(`Duplicated "${dup.name}"`);
            navigate(
              `/${tenant}/${app}/db/tables/${encodeURIComponent(activeTable.name)}/views/${encodeURIComponent(dup.id)}`,
            );
          }}
          onDelete={async (view) => {
            await deleteViewApi(tenant, app, view.id);
            refreshViews();
            toast.push(`Deleted view "${view.name}"`);
            navigate(`/${tenant}/${app}/db/tables/${encodeURIComponent(activeTable.name)}`);
          }}
        />
      )}
    </div>
  );
}
