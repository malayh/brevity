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
  MoreHorizontal,
  Network,
  PanelLeft,
  Plus,
  Rows3,
  Search,
  SlidersHorizontal,
  Table2,
  Terminal,
  Trash2,
  Upload,
} from "lucide-react";
import { AppFilterDropdown, useAppFilter } from "@/components/AppFilterDropdown";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { Input } from "@/components/ui/input";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Sheet, SheetContent, SheetTitle } from "@/components/ui/sheet";
import {
  getTenantCatalogApi,
  listAuditApi,
  type ColumnSchema,
  type SchemaCatalog,
} from "@/lib/api";
import { useAuth } from "@/lib/auth";
import { useToast } from "@/lib/toast";
import { cn } from "@/lib/utils";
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
const GROUP_OFF = "__off__";

export function DbPage({ section = "tables" }: { section?: "tables" | "sql" | "schema" }) {
  const { tenant = "", app: routeApp = "", table: routeTable, viewId: routeViewId } = useParams();
  const navigate = useNavigate();
  const queryClient = useQueryClient();
  const { me } = useAuth();
  const toast = useToast();

  const tenantCatalogQuery = useQuery({
    queryKey: ["tenant", "catalog", tenant],
    queryFn: () => getTenantCatalogApi(tenant),
    enabled: Boolean(tenant),
    staleTime: 30_000,
  });

  const allCatalogApps = tenantCatalogQuery.data?.apps ?? [];
  const allAppSummaries = useMemo(() => allCatalogApps.map((a) => a.app), [allCatalogApps]);
  const allAppSlugs = useMemo(() => allAppSummaries.map((a) => a.slug), [allAppSummaries]);
  const { selected: selectedApps, setSelected: setSelectedApps, matches: appMatches, querySuffix } =
    useAppFilter(allAppSlugs);

  const visibleCatalogApps = useMemo(
    () => allCatalogApps.filter((entry) => appMatches(entry.app.slug)),
    [allCatalogApps, appMatches],
  );

  const resolvedTarget = useMemo(() => {
    if (routeApp) {
      const appEntry = allCatalogApps.find((e) => e.app.slug === routeApp);
      if (appEntry) {
        const tbl =
          (routeTable ? appEntry.tables.find((t) => t.name === routeTable) : null) ??
          appEntry.tables[0] ??
          null;
        return { entry: appEntry, table: tbl };
      }
    }
    for (const entry of visibleCatalogApps) {
      if (entry.tables[0]) return { entry, table: entry.tables[0] };
    }
    return { entry: visibleCatalogApps[0] ?? allCatalogApps[0] ?? null, table: null };
  }, [routeApp, routeTable, allCatalogApps, visibleCatalogApps]);

  const app = resolvedTarget.entry?.app.slug ?? "";
  const activeTable = resolvedTarget.table;
  const catalog = useMemo<SchemaCatalog | undefined>(() => {
    if (!resolvedTarget.entry) return undefined;
    return {
      app: resolvedTarget.entry.app.slug,
      schema_version: resolvedTarget.entry.app.schema_version,
      tables: resolvedTarget.entry.tables,
    };
  }, [resolvedTarget.entry]);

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

  const totalVisibleTables = useMemo(
    () => visibleCatalogApps.reduce((acc, e) => acc + e.tables.length, 0),
    [visibleCatalogApps],
  );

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
  const [groupBy, setGroupBy] = useState<string | null>(null);
  const [rowHeight, setRowHeight] = useState<RowHeightMode>("medium");
  const [hiddenCols, setHiddenCols] = useState<Set<string>>(new Set());
  const [aggregations, setAggregations] = useState<Record<string, AggregateFn>>({});
  const [searchInput, setSearchInput] = useState("");
  const [debouncedSearch, setDebouncedSearch] = useState("");
  const [offset, setOffset] = useState(0);
  const [selectedKeys, setSelectedKeys] = useState<Set<string>>(new Set());
  const [drawerState, setDrawerState] = useState<
    null | { isNew: boolean; row: Record<string, unknown> | null }
  >(null);
  const [surfaceRef, setSurfaceRef] = useState<string | null>(null);
  const [importOpen, setImportOpen] = useState(false);
  const [tablesDrawerOpen, setTablesDrawerOpen] = useState(false);
  const [viewModal, setViewModal] = useState<
    null | { mode: "create" | "settings"; view: UiViewRecord | null }
  >(null);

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

  const sidebarInner = (
    <div className="h-full overflow-y-auto bg-surface px-2 py-2.5">
      <div className="px-2 py-1 text-[11px] font-semibold uppercase tracking-[0.03em] text-fg-muted">
        Schemas &amp; tables ({totalVisibleTables})
      </div>
      {visibleCatalogApps.length === 0 ? (
        <div className="px-2 py-2 text-xs text-fg-muted">No app schemas in tenant.</div>
      ) : (
        <div className="flex flex-col gap-2.5">
          {visibleCatalogApps.map((entry) => (
            <div key={entry.app.id} className="flex flex-col gap-0.5">
              <div className="flex items-center justify-between px-2 py-0.5 font-mono text-[11px] font-semibold text-fg-muted">
                <span className="truncate">{entry.app.slug}</span>
                <span className="text-[10px]">v{entry.app.schema_version}</span>
              </div>
              {entry.tables.length === 0 ? (
                <div className="px-2 py-1 text-[11px] text-fg-muted">No tables</div>
              ) : (
                entry.tables.map((t) => {
                  const isAct =
                    section === "tables" &&
                    entry.app.slug === app &&
                    t.name === activeTable?.name;
                  return (
                    <button
                      key={`${entry.app.slug}.${t.name}`}
                      type="button"
                      onClick={() => {
                        setTablesDrawerOpen(false);
                        navigate(
                          `/${tenant}/db/${encodeURIComponent(entry.app.slug)}/tables/${encodeURIComponent(t.name)}${querySuffix}`,
                        );
                      }}
                      className={cn(
                        "flex h-7 w-full cursor-pointer items-center justify-between gap-1.5 rounded-[6px] px-2 text-left text-xs transition-colors",
                        isAct
                          ? "bg-selected font-medium text-fg"
                          : "text-fg-secondary hover:bg-hover hover:text-fg",
                      )}
                    >
                      <span className="flex min-w-0 items-center gap-1.5">
                        <Table2
                          className={cn(
                            "h-3.5 w-3.5 shrink-0",
                            isAct ? "text-brand-fg" : "text-fg-muted",
                          )}
                        />
                        <span className="truncate font-mono">{t.name}</span>
                      </span>
                      <span className="font-mono text-[10px] text-fg-muted tabular-nums">
                        {t.row_estimate}
                      </span>
                    </button>
                  );
                })
              )}
            </div>
          ))}
        </div>
      )}

      {activeTable && app && (
        <>
          <div className="mt-3 flex items-center justify-between px-2 py-1">
            <span className="truncate text-[11px] font-semibold uppercase tracking-[0.03em] text-fg-muted">
              Views · {activeTable.name}
            </span>
            <Button
              variant="ghost"
              size="icon-xs"
              title="Create view"
              onClick={() => {
                setTablesDrawerOpen(false);
                setViewModal({ mode: "create", view: null });
              }}
            >
              <Plus />
            </Button>
          </div>
          <button
            type="button"
            onClick={() => {
              setTablesDrawerOpen(false);
              navigate(
                `/${tenant}/db/${encodeURIComponent(app)}/tables/${encodeURIComponent(activeTable.name)}${querySuffix}`,
              );
            }}
            className={cn(
              "flex h-7 w-full cursor-pointer items-center gap-1.5 rounded-[6px] px-2 text-left text-xs transition-colors",
              section === "tables" && !activeView
                ? "bg-selected font-medium text-fg"
                : "text-fg-secondary hover:bg-hover hover:text-fg",
            )}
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
                  onClick={() => {
                    setTablesDrawerOpen(false);
                    navigate(
                      `/${tenant}/db/${encodeURIComponent(app)}/tables/${encodeURIComponent(activeTable.name)}/views/${encodeURIComponent(v.id)}${querySuffix}`,
                    );
                  }}
                  className={cn(
                    "flex h-7 min-w-0 flex-1 cursor-pointer items-center gap-1.5 rounded-[6px] px-2 text-left text-xs transition-colors",
                    isAct
                      ? "bg-selected font-medium text-fg"
                      : "text-fg-secondary hover:bg-hover hover:text-fg",
                  )}
                >
                  {viewIcon(v.view_type)}
                  <span className="truncate">{v.name}</span>
                  {v.visibility === "personal" && (
                    <Lock className="ml-auto h-3 w-3 shrink-0 text-fg-muted" />
                  )}
                </button>
                <Button
                  variant="ghost"
                  size="icon-xs"
                  title="Configure view"
                  onClick={() => {
                    setTablesDrawerOpen(false);
                    setViewModal({ mode: "settings", view: v });
                  }}
                >
                  <SlidersHorizontal />
                </Button>
              </div>
            );
          })}
        </>
      )}

      <div className="mt-3 px-2 py-1 text-[11px] font-semibold uppercase tracking-[0.03em] text-fg-muted">
        Tenant tools
      </div>
      <button
        type="button"
        onClick={() => {
          setTablesDrawerOpen(false);
          navigate(`/${tenant}/db/sql${querySuffix}`);
        }}
        className={cn(
          "flex h-7 w-full cursor-pointer items-center gap-1.5 rounded-[6px] px-2 text-left text-xs transition-colors",
          section === "sql"
            ? "bg-selected font-medium text-fg"
            : "text-fg-secondary hover:bg-hover hover:text-fg",
        )}
      >
        <Terminal className="h-3.5 w-3.5 text-fg-muted" />
        <span>SQL Console</span>
      </button>
      <button
        type="button"
        onClick={() => {
          setTablesDrawerOpen(false);
          navigate(`/${tenant}/db/schema${querySuffix}`);
        }}
        className={cn(
          "flex h-7 w-full cursor-pointer items-center gap-1.5 rounded-[6px] px-2 text-left text-xs transition-colors",
          section === "schema"
            ? "bg-selected font-medium text-fg"
            : "text-fg-secondary hover:bg-hover hover:text-fg",
        )}
      >
        <Network className="h-3.5 w-3.5 text-fg-muted" />
        <span>Schema ERD</span>
      </button>
    </div>
  );

  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
      <header className="flex min-h-12 flex-wrap items-center justify-between gap-2 border-b border-line-subtle bg-surface px-3 py-2 sm:gap-3 sm:px-4">
        <div className="flex min-w-0 flex-wrap items-center gap-2">
          <Button
            variant="secondary"
            size="sm"
            className="lg:hidden"
            onClick={() => setTablesDrawerOpen(true)}
            aria-label="Open tables and views"
          >
            <PanelLeft />
            <span>Tables</span>
          </Button>
          <span className="inline-flex min-w-0 items-center gap-2 text-sm font-semibold tracking-tight sm:text-base">
            <Database className="h-4 w-4 shrink-0 text-brand-fg" />
            <span className="truncate">
              {section === "sql"
                ? "SQL Console"
                : section === "schema"
                  ? "Schema ERD"
                  : activeTable
                    ? `${app}.${activeTable.name}`
                    : "Database"}
            </span>
          </span>
          {section === "tables" && catalog && (
            <Badge variant="neutral" className="hidden font-mono sm:inline-flex">
              <Lock />
              {app} v{catalog.schema_version} · read-only
            </Badge>
          )}
          {lastAgentWrite && (
            <Badge variant="info" className="hidden sm:inline-flex">
              <Bot />
              agent:{lastAgentWrite.agent_id}
            </Badge>
          )}
        </div>

        <div className="flex flex-wrap items-center gap-1.5">
          <AppFilterDropdown
            apps={allAppSummaries}
            selected={selectedApps}
            onChange={setSelectedApps}
          />
          {section === "tables" && activeTable && (
            <>
              <Button
                variant="secondary"
                size="sm"
                className="hidden sm:inline-flex"
                onClick={() => setImportOpen(true)}
              >
                <Upload />
                Import
              </Button>
              <Button
                variant="secondary"
                size="sm"
                className="hidden sm:inline-flex"
                onClick={() =>
                  exportRowsCsv(
                    activeTable.name,
                    activeTable.columns.filter((c) => !hiddenCols.has(c.name)).map((c) => c.name),
                    rows,
                  )
                }
              >
                <Download />
                CSV
              </Button>
              <Button
                variant="secondary"
                size="sm"
                className="hidden sm:inline-flex"
                onClick={() => exportRowsJson(activeTable.name, rows)}
              >
                JSON
              </Button>
              <DropdownMenu>
                <DropdownMenuTrigger asChild>
                  <Button
                    variant="secondary"
                    size="icon-sm"
                    className="sm:hidden"
                    aria-label="More table actions"
                  >
                    <MoreHorizontal />
                  </Button>
                </DropdownMenuTrigger>
                <DropdownMenuContent align="end">
                  <DropdownMenuItem onSelect={() => setImportOpen(true)}>
                    <span className="inline-flex items-center gap-2">
                      <Upload className="h-3.5 w-3.5" />
                      Import CSV / JSON
                    </span>
                  </DropdownMenuItem>
                  <DropdownMenuItem
                    onSelect={() =>
                      exportRowsCsv(
                        activeTable.name,
                        activeTable.columns.filter((c) => !hiddenCols.has(c.name)).map((c) => c.name),
                        rows,
                      )
                    }
                  >
                    <span className="inline-flex items-center gap-2">
                      <Download className="h-3.5 w-3.5" />
                      Export CSV
                    </span>
                  </DropdownMenuItem>
                  <DropdownMenuItem onSelect={() => exportRowsJson(activeTable.name, rows)}>
                    <span className="inline-flex items-center gap-2">
                      <Download className="h-3.5 w-3.5" />
                      Export JSON
                    </span>
                  </DropdownMenuItem>
                </DropdownMenuContent>
              </DropdownMenu>
              <Button
                variant="default"
                size="sm"
                onClick={() => setDrawerState({ isNew: true, row: null })}
              >
                <Plus />
                <span>Add row</span>
              </Button>
            </>
          )}
        </div>
      </header>

      <Sheet open={tablesDrawerOpen} onOpenChange={setTablesDrawerOpen}>
        <SheetContent side="left" className="p-0 lg:hidden">
          <SheetTitle className="sr-only">Schemas, tables, and views</SheetTitle>
          {sidebarInner}
        </SheetContent>
      </Sheet>

      <div className="flex min-h-0 flex-1 flex-col overflow-hidden lg:flex-row">
        <aside className="hidden shrink-0 border-r border-line-subtle bg-surface lg:block lg:w-[216px] xl:w-[240px]">
          {sidebarInner}
        </aside>

        <section className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden bg-canvas">
          {section === "sql" ? (
            <SqlConsole
              tenant={tenant}
              apps={allAppSummaries}
              selectedApps={selectedApps}
              defaultApp={app || undefined}
              defaultTable={activeTable?.name}
            />
          ) : section === "schema" ? (
            tenantCatalogQuery.isLoading ? (
              <div className="grid flex-1 place-items-center text-xs text-fg-muted">
                Loading schemas...
              </div>
            ) : (
              <SchemaErdView
                apps={visibleCatalogApps}
                onJumpTable={(targetApp, tableName) =>
                  navigate(
                    `/${tenant}/db/${encodeURIComponent(targetApp)}/tables/${encodeURIComponent(tableName)}${querySuffix}`,
                  )
                }
              />
            )
          ) : !activeTable || !catalog ? (
            <div className="grid flex-1 place-items-center p-6 text-center text-xs text-fg-muted">
              {tenantCatalogQuery.isLoading
                ? "Introspecting schemas..."
                : "No tables found across the selected apps."}
            </div>
          ) : (
            <>
              <div className="flex items-center gap-1 overflow-x-auto border-b border-line-subtle bg-surface px-2 sm:px-4">
                {(["grid", "list", "kanban", "gallery", "calendar", "form"] as ViewType[]).map(
                  (vt) => (
                    <button
                      key={vt}
                      type="button"
                      onClick={() => setViewMode(vt)}
                      className={cn(
                        "inline-flex h-9 shrink-0 cursor-pointer items-center gap-1.5 border-b-2 px-2.5 text-xs font-medium capitalize transition-colors",
                        viewMode === vt
                          ? "border-brand text-fg"
                          : "border-transparent text-fg-secondary hover:text-fg",
                      )}
                    >
                      {viewIcon(vt)}
                      {vt}
                    </button>
                  ),
                )}
                <div className="ml-auto flex shrink-0 items-center gap-1">
                  <Button
                    variant="ghost"
                    size="sm"
                    onClick={() => setViewModal({ mode: "create", view: null })}
                  >
                    <Plus />
                    New view
                  </Button>
                  {activeView && (
                    <Button
                      variant="ghost"
                      size="sm"
                      onClick={() => setViewModal({ mode: "settings", view: activeView })}
                    >
                      <SlidersHorizontal />
                      Configure
                    </Button>
                  )}
                </div>
              </div>

              {viewMode !== "form" && (
                <div className="flex flex-wrap items-center justify-between gap-2 border-b border-line-subtle bg-canvas px-3 py-2 text-xs sm:px-4">
                  <div className="flex flex-wrap items-center gap-1.5">
                    <Button
                      variant={filterOpen || activeFilterCount > 0 ? "default" : "secondary"}
                      size="sm"
                      onClick={() => {
                        setFilterOpen((v) => !v);
                        if (!filterOpen && filterGroup.conditions.length === 0 && activeTable.columns[0]) {
                          setFilterGroup({
                            op: "and",
                            conditions: [{ column: activeTable.columns[0].name, op: "eq", value: "" }],
                          });
                        }
                      }}
                    >
                      <Filter />
                      Filter{activeFilterCount > 0 ? ` (${activeFilterCount})` : ""}
                    </Button>

                    <Popover>
                      <PopoverTrigger asChild>
                        <Button
                          variant={sortSpecs.length > 0 ? "selected" : "secondary"}
                          size="sm"
                        >
                          <ArrowUpDown />
                          Sort{sortSpecs.length > 0 ? ` (${sortSpecs.length})` : ""}
                        </Button>
                      </PopoverTrigger>
                      <PopoverContent className="w-[min(20rem,calc(100vw-1.5rem))]">
                        <div className="mb-2.5 flex items-center justify-between">
                          <span className="font-semibold text-fg">Sort order</span>
                          <Button
                            variant="ghost"
                            size="xs"
                            className="text-brand-fg"
                            onClick={() => {
                              const first = activeTable.columns[0]?.name;
                              if (first) {
                                const next: SortSpec[] = [...sortSpecs, { column: first, dir: "asc" }];
                                setSortSpecs(next);
                                void persistActiveViewPatch({ sort: next });
                              }
                            }}
                          >
                            <Plus />
                            Add sort
                          </Button>
                        </div>
                        {sortSpecs.length === 0 ? (
                          <div className="py-2 text-fg-muted">No sorts applied.</div>
                        ) : (
                          <div className="flex flex-col gap-2">
                            {sortSpecs.map((s, idx) => (
                              <div key={idx} className="flex items-center gap-1.5">
                                <Select
                                  value={s.column}
                                  onValueChange={(v) => {
                                    const next = [...sortSpecs];
                                    next[idx] = { ...s, column: v };
                                    setSortSpecs(next);
                                    void persistActiveViewPatch({ sort: next });
                                  }}
                                >
                                  <SelectTrigger uiSize="sm" className="flex-1 font-mono">
                                    <SelectValue />
                                  </SelectTrigger>
                                  <SelectContent>
                                    {activeTable.columns.map((c) => (
                                      <SelectItem key={c.name} value={c.name} className="font-mono">
                                        {c.name}
                                      </SelectItem>
                                    ))}
                                  </SelectContent>
                                </Select>
                                <Select
                                  value={s.dir}
                                  onValueChange={(v) => {
                                    const next = [...sortSpecs];
                                    next[idx] = { ...s, dir: v as "asc" | "desc" };
                                    setSortSpecs(next);
                                    void persistActiveViewPatch({ sort: next });
                                  }}
                                >
                                  <SelectTrigger uiSize="sm" className="w-20 font-mono">
                                    <SelectValue />
                                  </SelectTrigger>
                                  <SelectContent>
                                    <SelectItem value="asc">ASC</SelectItem>
                                    <SelectItem value="desc">DESC</SelectItem>
                                  </SelectContent>
                                </Select>
                                <Button
                                  variant="ghost"
                                  size="icon-sm"
                                  className="hover:text-error"
                                  onClick={() => {
                                    const next = sortSpecs.filter((_, i) => i !== idx);
                                    setSortSpecs(next);
                                    void persistActiveViewPatch({ sort: next });
                                  }}
                                >
                                  <Trash2 />
                                </Button>
                              </div>
                            ))}
                          </div>
                        )}
                      </PopoverContent>
                    </Popover>

                    <Select
                      value={groupBy || GROUP_OFF}
                      onValueChange={(v) => {
                        const next = v === GROUP_OFF ? null : v;
                        setGroupBy(next);
                        void persistActiveViewPatch({ groupBy: next });
                      }}
                    >
                      <SelectTrigger
                        uiSize="sm"
                        aria-label="Group by"
                        className={cn(
                          "w-auto min-w-[126px]",
                          groupBy && "border-brand-border bg-selected",
                        )}
                      >
                        <span className="inline-flex items-center gap-1.5 truncate">
                          <Layers className="h-3.5 w-3.5 shrink-0 text-fg-muted" />
                          <SelectValue />
                        </span>
                      </SelectTrigger>
                      <SelectContent>
                        <SelectItem value={GROUP_OFF}>Group: off</SelectItem>
                        {activeTable.columns.map((c) => (
                          <SelectItem key={c.name} value={c.name} className="font-mono">
                            Group: {c.name}
                          </SelectItem>
                        ))}
                      </SelectContent>
                    </Select>

                    <Popover>
                      <PopoverTrigger asChild>
                        <Button
                          variant={hiddenCols.size > 0 ? "selected" : "secondary"}
                          size="sm"
                        >
                          <Columns3 />
                          Fields ({activeTable.columns.length - hiddenCols.size}/
                          {activeTable.columns.length})
                        </Button>
                      </PopoverTrigger>
                      <PopoverContent className="w-60 p-2">
                        <div className="px-2 pb-1.5 text-[11px] font-semibold text-fg-muted">
                          Toggle columns
                        </div>
                        <div className="flex max-h-64 flex-col gap-0.5 overflow-y-auto">
                          {activeTable.columns.map((c) => (
                            <label
                              key={c.name}
                              className="flex cursor-pointer items-center gap-2 rounded-[5px] px-2 py-1.5 font-mono hover:bg-hover"
                            >
                              <Checkbox
                                checked={!hiddenCols.has(c.name)}
                                onCheckedChange={() => {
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
                      </PopoverContent>
                    </Popover>

                    <Select
                      value={rowHeight}
                      onValueChange={(v) => {
                        const next = v as RowHeightMode;
                        setRowHeight(next);
                        void persistActiveViewPatch({ rowHeight: next });
                      }}
                    >
                      <SelectTrigger uiSize="sm" aria-label="Row height" className="w-auto min-w-[108px]">
                        <span className="inline-flex items-center gap-1.5 truncate">
                          <Rows3 className="h-3.5 w-3.5 shrink-0 text-fg-muted" />
                          <SelectValue />
                        </span>
                      </SelectTrigger>
                      <SelectContent>
                        <SelectItem value="short">Short</SelectItem>
                        <SelectItem value="medium">Medium</SelectItem>
                        <SelectItem value="tall">Tall</SelectItem>
                        <SelectItem value="extra">Extra tall</SelectItem>
                      </SelectContent>
                    </Select>

                    {selectedKeys.size > 0 && activeTable.primary_key.length > 0 && (
                      <Button variant="destructive" size="sm" onClick={() => void handleBulkDelete()}>
                        <Trash2 />
                        Delete ({selectedKeys.size})
                      </Button>
                    )}
                  </div>

                  <div className="relative w-full sm:w-56">
                    <Search className="pointer-events-none absolute top-1/2 left-2.5 h-3.5 w-3.5 -translate-y-1/2 text-fg-muted" />
                    <Input
                      uiSize="sm"
                      type="search"
                      value={searchInput}
                      onChange={(e) => {
                        setSearchInput(e.target.value);
                        setOffset(0);
                      }}
                      placeholder="Quick search rows..."
                      className="pl-8"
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
                <footer className="flex items-center justify-between border-t border-line-subtle bg-surface px-3 py-1.5 font-mono text-[11px] text-fg-muted sm:px-4">
                  <span>
                    Showing {rows.length === 0 ? 0 : offset + 1}–{offset + rows.length} of {total}
                  </span>
                  <div className="flex items-center gap-1">
                    <Button
                      variant="secondary"
                      size="icon-xs"
                      disabled={offset === 0}
                      onClick={() => setOffset((o) => Math.max(0, o - PAGE_SIZE))}
                    >
                      <ChevronLeft />
                    </Button>
                    <Button
                      variant="secondary"
                      size="icon-xs"
                      disabled={offset + rows.length >= total}
                      onClick={() => setOffset((o) => o + PAGE_SIZE)}
                    >
                      <ChevronRight />
                    </Button>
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
              `/${tenant}/db/${encodeURIComponent(app)}/tables/${encodeURIComponent(activeTable.name)}/views/${encodeURIComponent(created.id)}`,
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
              `/${tenant}/db/${encodeURIComponent(app)}/tables/${encodeURIComponent(activeTable.name)}/views/${encodeURIComponent(dup.id)}`,
            );
          }}
          onDelete={async (view) => {
            await deleteViewApi(tenant, app, view.id);
            refreshViews();
            toast.push(`Deleted view "${view.name}"`);
            navigate(`/${tenant}/db/${encodeURIComponent(app)}/tables/${encodeURIComponent(activeTable.name)}`);
          }}
        />
      )}
    </div>
  );
}
