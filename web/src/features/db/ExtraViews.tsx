import { useEffect, useMemo, useState, type FormEvent } from "react";
import { useQuery } from "@tanstack/react-query";
import { ChevronLeft, ChevronRight, Plus } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Tabs, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { Textarea } from "@/components/ui/textarea";
import type { ColumnSchema, TableSchema } from "@/lib/api";
import { useToast } from "@/lib/toast";
import { useMediaQuery } from "@/lib/useMediaQuery";
import { cn } from "@/lib/utils";
import { presignBlobApi } from "@/features/blobs/api";
import { distinctValuesApi, insertRowsApi, patchRowByPkApi } from "./api";
import { parseSurfaceRef } from "./CrossSurfaceModal";
import { coerceColumnValue } from "./RecordDrawer";
import type { ViewConfig } from "./types";

const NONE = "__none__";

function rowPkMap(table: TableSchema, row: Record<string, unknown>): Record<string, unknown> {
  const map: Record<string, unknown> = {};
  for (const pk of table.primary_key) map[pk] = row[pk];
  return map;
}

function rowKey(table: TableSchema, row: Record<string, unknown>, idx: number): string {
  return table.primary_key.length > 0
    ? table.primary_key.map((k) => String(row[k] ?? "")).join("::")
    : String(idx);
}

function pickTitleCol(table: TableSchema, config?: ViewConfig): string {
  return (
    config?.list?.titleColumn ||
    config?.gallery?.titleColumn ||
    config?.calendar?.titleColumn ||
    table.columns.find((c) => !c.is_primary_key && /text|char/i.test(c.pg_type))?.name ||
    table.columns[0]?.name ||
    ""
  );
}

export function ListView({
  table,
  rows,
  config,
  onOpenDrawer,
}: {
  table: TableSchema;
  rows: Record<string, unknown>[];
  config: ViewConfig;
  onOpenDrawer: (row: Record<string, unknown>) => void;
}) {
  const titleCol = pickTitleCol(table, config);
  const subCol =
    config.list?.subtitleColumn ||
    table.columns.find((c) => c.name !== titleCol && !c.is_primary_key && !c.pg_type.startsWith("vector"))
      ?.name ||
    "";
  const badgeCols =
    config.list?.badgeColumns && config.list.badgeColumns.length > 0
      ? config.list.badgeColumns
      : table.columns
          .filter(
            (c) =>
              c.name !== titleCol &&
              c.name !== subCol &&
              !c.is_primary_key &&
              !c.pg_type.startsWith("vector"),
          )
          .slice(0, 3)
          .map((c) => c.name);

  if (rows.length === 0) {
    return (
      <div className="grid flex-1 place-items-center text-xs text-fg-muted">
        No rows to display.
      </div>
    );
  }

  return (
    <div className="flex flex-1 flex-col gap-1.5 overflow-y-auto px-3 py-3 sm:px-4">
      {rows.map((row, idx) => (
        <button
          key={rowKey(table, row, idx)}
          type="button"
          onClick={() => onOpenDrawer(row)}
          className="flex cursor-pointer flex-col items-start justify-between gap-2 rounded-[8px] border border-line-subtle bg-surface px-3.5 py-2.5 text-left transition-colors hover:border-line-strong hover:bg-raised sm:flex-row sm:items-center sm:gap-3"
        >
          <div className="w-full min-w-0 flex-1">
            <div className="truncate text-[13px] font-semibold text-fg">
              {String(row[titleCol] ?? "(untitled)")}
            </div>
            {subCol && (
              <div className="truncate font-mono text-xs text-fg-secondary">
                {subCol}: {String(row[subCol] ?? "—")}
              </div>
            )}
          </div>
          <div className="flex max-w-full shrink-0 flex-wrap items-center gap-1.5">
            {badgeCols.map((col) => {
              const v = row[col];
              if (v === null || v === undefined || v === "") return null;
              return (
                <Badge key={col} variant="neutral" className="font-mono">
                  {typeof v === "object" ? JSON.stringify(v) : String(v)}
                </Badge>
              );
            })}
          </div>
        </button>
      ))}
    </div>
  );
}

export function KanbanView({
  tenant,
  app,
  table,
  rows,
  config,
  onOpenDrawer,
  onChanged,
  onAddCardInLane,
}: {
  tenant: string;
  app: string;
  table: TableSchema;
  rows: Record<string, unknown>[];
  config: ViewConfig;
  onOpenDrawer: (row: Record<string, unknown>) => void;
  onChanged: () => void;
  onAddCardInLane: (colName: string, laneValue: string) => void;
}) {
  const toast = useToast();
  const canEdit = table.primary_key.length > 0;
  const defaultStack =
    config.kanban?.stackColumn ||
    table.columns.find((c) => (c.enum_values?.length ?? 0) > 0 || (c.check_values?.length ?? 0) > 0)
      ?.name ||
    table.columns.find((c) => !c.is_primary_key && c.pg_type === "text")?.name ||
    table.columns[0]?.name ||
    "";

  const [stackCol, setStackCol] = useState(defaultStack);
  const [optimistic, setOptimistic] = useState<Record<string, string>>({});
  const [draggedKey, setDraggedKey] = useState<string | null>(null);
  const [dragOverLane, setDragOverLane] = useState<string | null>(null);

  useEffect(() => {
    setStackCol(defaultStack);
    setOptimistic({});
  }, [defaultStack, table.name]);

  const stackSchema = table.columns.find((c) => c.name === stackCol);
  const distinctQuery = useQuery({
    queryKey: ["db", "distinct", tenant, app, table.name, stackCol],
    queryFn: () => distinctValuesApi(tenant, app, table.name, stackCol),
    enabled: Boolean(
      stackCol && !stackSchema?.enum_values?.length && !stackSchema?.check_values?.length,
    ),
  });

  const lanes = useMemo(() => {
    const preset = stackSchema?.enum_values ?? stackSchema?.check_values;
    const set = new Set<string>(preset ?? []);
    for (const d of distinctQuery.data ?? []) {
      set.add(d.value === null || d.value === undefined ? "" : String(d.value));
    }
    for (const r of rows) {
      const val = r[stackCol];
      set.add(val === null || val === undefined ? "" : String(val));
    }
    if (config.kanban?.laneOrder?.length) {
      const ordered = config.kanban.laneOrder.filter((l) => set.has(l));
      const rest = [...set].filter((l) => !ordered.includes(l));
      return [...ordered, ...rest];
    }
    return [...set];
  }, [stackSchema, distinctQuery.data, rows, stackCol, config.kanban?.laneOrder]);

  const titleCol = pickTitleCol(table, config);
  const cardFields =
    config.kanban?.cardFields?.filter((f) => f !== titleCol && f !== stackCol) ??
    table.columns
      .filter(
        (c) =>
          c.name !== titleCol &&
          c.name !== stackCol &&
          !c.is_primary_key &&
          !c.pg_type.startsWith("vector"),
      )
      .slice(0, 3)
      .map((c) => c.name);
  const aggCol =
    config.kanban?.aggregateColumn ||
    table.columns.find((c) => /int|numeric|real|double/i.test(c.pg_type))?.name;

  const handleDrop = async (targetLane: string) => {
    setDragOverLane(null);
    if (!draggedKey || !canEdit || !stackSchema) return;
    const foundIdx = rows.findIndex((r, idx) => rowKey(table, r, idx) === draggedKey);
    if (foundIdx < 0) return;
    const row = rows[foundIdx];
    const currentLane =
      row[stackCol] === null || row[stackCol] === undefined ? "" : String(row[stackCol]);
    if (currentLane === targetLane) return;

    setOptimistic((prev) => ({ ...prev, [draggedKey]: targetLane }));
    try {
      const nextVal =
        targetLane === "" && stackSchema.nullable
          ? null
          : coerceColumnValue(targetLane, stackSchema);
      await patchRowByPkApi(tenant, app, table.name, rowPkMap(table, row), { [stackCol]: nextVal });
      toast.push(`Moved card to ${targetLane || "(empty)"}`);
      onChanged();
    } catch (err) {
      setOptimistic((prev) => {
        const copy = { ...prev };
        delete copy[draggedKey];
        return copy;
      });
      toast.push(err instanceof Error ? err.message : "Failed to move card", "error");
    } finally {
      setDraggedKey(null);
    }
  };

  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
      <div className="flex items-center gap-2 border-b border-line-subtle bg-surface px-4 py-1.5 text-xs">
        <span className="text-fg-muted">Stack by:</span>
        <Select value={stackCol} onValueChange={setStackCol}>
          <SelectTrigger uiSize="xs" className="w-40 font-mono">
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            {table.columns.map((c) => (
              <SelectItem key={c.name} value={c.name} className="font-mono">
                {c.name}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
        {!canEdit && <span className="text-warn">Read-only (table has no primary key)</span>}
      </div>

      <div className="flex min-h-0 flex-1 snap-x snap-mandatory items-start gap-3 overflow-x-auto px-3 py-3.5 sm:px-4">
        {lanes.map((lane) => {
          const laneRows = rows.filter((r, idx) => {
            const k = rowKey(table, r, idx);
            const eff =
              optimistic[k] !== undefined
                ? optimistic[k]
                : r[stackCol] === null || r[stackCol] === undefined
                  ? ""
                  : String(r[stackCol]);
            return eff === lane;
          });
          const laneSum = aggCol
            ? laneRows.reduce((sum, r) => sum + (Number(r[aggCol]) || 0), 0)
            : null;

          return (
            <div
              key={lane || "_empty"}
              onDragOver={(e) => {
                if (!canEdit) return;
                e.preventDefault();
                setDragOverLane(lane);
              }}
              onDragLeave={() => setDragOverLane((cur) => (cur === lane ? null : cur))}
              onDrop={(e) => {
                e.preventDefault();
                void handleDrop(lane);
              }}
              className={cn(
                "flex max-h-full w-[min(280px,85vw)] shrink-0 snap-start flex-col rounded-[8px] border bg-surface",
                dragOverLane === lane
                  ? "border-brand ring-2 ring-brand-subtle"
                  : "border-line-subtle",
              )}
            >
              <div className="flex items-center justify-between border-b border-line-subtle px-2.5 py-2 text-xs">
                <div className="flex items-center gap-1.5">
                  <Badge variant="brand" className="font-mono">
                    {lane || "(empty)"}
                  </Badge>
                  <span className="font-mono text-[11px] text-fg-muted">{laneRows.length}</span>
                </div>
                {aggCol && laneSum !== null && (
                  <span className="font-mono text-[11px] text-fg-secondary tabular-nums">
                    {laneSum.toLocaleString()}
                  </span>
                )}
              </div>

              <div className="flex min-h-[60px] flex-1 flex-col gap-2 overflow-y-auto p-2">
                {laneRows.map((row, idx) => {
                  const k = rowKey(table, row, idx);
                  return (
                    <div
                      key={k}
                      draggable={canEdit}
                      onDragStart={() => setDraggedKey(k)}
                      onDragEnd={() => {
                        setDraggedKey(null);
                        setDragOverLane(null);
                      }}
                      onClick={() => onOpenDrawer(row)}
                      className={cn(
                        "flex flex-col gap-1.5 rounded-[6px] border border-line-subtle bg-raised p-2.5 text-xs transition-colors hover:border-line-strong",
                        canEdit ? "cursor-grab" : "cursor-pointer",
                        draggedKey === k && "opacity-45",
                      )}
                    >
                      <div className="font-semibold text-fg">
                        {String(row[titleCol] ?? "(untitled)")}
                      </div>
                      {cardFields.map((f) => {
                        const v = row[f];
                        if (v === null || v === undefined || v === "") return null;
                        return (
                          <div key={f} className="flex items-center justify-between gap-2 text-[11px]">
                            <span className="font-mono text-fg-muted">{f}</span>
                            <span className="truncate font-mono text-fg-secondary">
                              {typeof v === "object" ? JSON.stringify(v) : String(v)}
                            </span>
                          </div>
                        );
                      })}
                    </div>
                  );
                })}
              </div>

              <div className="p-2 pt-0">
                <Button
                  variant="ghost"
                  size="sm"
                  className="w-full justify-start"
                  onClick={() => onAddCardInLane(stackCol, lane)}
                >
                  <Plus />
                  Add card
                </Button>
              </div>
            </div>
          );
        })}
      </div>
    </div>
  );
}

export function GalleryView({
  tenant,
  app,
  table,
  rows,
  config,
  onOpenDrawer,
}: {
  tenant: string;
  app: string;
  table: TableSchema;
  rows: Record<string, unknown>[];
  config: ViewConfig;
  onOpenDrawer: (row: Record<string, unknown>) => void;
}) {
  const titleCol = pickTitleCol(table, config);
  const coverCol = config.gallery?.coverColumn || "";
  const coverFit = config.gallery?.coverFit || "cover";
  const fields =
    config.gallery?.cardFields?.filter((f) => f !== titleCol && f !== coverCol) ??
    table.columns
      .filter(
        (c) =>
          c.name !== titleCol &&
          c.name !== coverCol &&
          !c.is_primary_key &&
          !c.pg_type.startsWith("vector"),
      )
      .slice(0, 3)
      .map((c) => c.name);

  if (rows.length === 0) {
    return (
      <div className="grid flex-1 place-items-center text-xs text-fg-muted">
        No rows to display.
      </div>
    );
  }

  return (
    <div className="grid flex-1 grid-cols-1 content-start gap-3.5 overflow-y-auto p-4 sm:grid-cols-2 lg:grid-cols-3 xl:grid-cols-4">
      {rows.map((row, idx) => {
        const title = String(row[titleCol] ?? "(untitled)");
        const coverVal = coverCol ? row[coverCol] : null;
        return (
          <Card
            key={rowKey(table, row, idx)}
            onClick={() => onOpenDrawer(row)}
            className="flex cursor-pointer flex-col overflow-hidden border-line-subtle transition-colors hover:border-brand-border"
          >
            <GalleryCover
              tenant={tenant}
              app={app}
              value={coverVal}
              fit={coverFit}
              fallbackLabel={title.slice(0, 2).toUpperCase()}
            />
            <div className="flex flex-col gap-1.5 p-3 text-xs">
              <div className="truncate text-sm font-semibold text-fg">{title}</div>
              {fields.map((f) => (
                <div key={f} className="flex items-center justify-between gap-2 text-[11px]">
                  <span className="font-mono text-fg-muted">{f}</span>
                  <span className="truncate font-mono text-fg-secondary">
                    {row[f] === null || row[f] === undefined ? "—" : String(row[f])}
                  </span>
                </div>
              ))}
            </div>
          </Card>
        );
      })}
    </div>
  );
}

function GalleryCover({
  tenant,
  app,
  value,
  fit,
  fallbackLabel,
}: {
  tenant: string;
  app: string;
  value: unknown;
  fit: "cover" | "contain";
  fallbackLabel: string;
}) {
  const [imgUrl, setImgUrl] = useState<string | null>(null);

  useEffect(() => {
    setImgUrl(null);
    if (typeof value !== "string" || !value.trim()) return;
    const ref = parseSurfaceRef(value);
    if (ref?.surface === "blob" && ref.bucket) {
      presignBlobApi(tenant, app, ref.bucket, ref.path, "GET", 900)
        .then((res) => setImgUrl(res.signedUrl))
        .catch(() => setImgUrl(null));
    } else if (/^https?:\/\//i.test(value)) {
      setImgUrl(value);
    }
  }, [tenant, app, value]);

  return (
    <div className="flex h-28 items-center justify-center border-b border-line-subtle bg-raised">
      {imgUrl ? (
        <img
          src={imgUrl}
          alt=""
          className={cn("h-full w-full", fit === "contain" ? "object-contain" : "object-cover")}
        />
      ) : (
        <span className="inline-grid h-11 w-11 place-items-center rounded-full bg-brand-subtle text-sm font-semibold text-brand-fg ring-1 ring-inset ring-brand-border">
          {fallbackLabel}
        </span>
      )}
    </div>
  );
}

export function CalendarView({
  tenant,
  app,
  table,
  rows,
  config,
  onOpenDrawer,
  onChanged,
}: {
  tenant: string;
  app: string;
  table: TableSchema;
  rows: Record<string, unknown>[];
  config: ViewConfig;
  onOpenDrawer: (row: Record<string, unknown>) => void;
  onChanged: () => void;
}) {
  const toast = useToast();
  const isMd = useMediaQuery("(min-width: 768px)");
  const [calModeOverride, setCalModeOverride] = useState<"agenda" | "month" | null>(null);
  const calMode = calModeOverride ?? (isMd ? "month" : "agenda");
  const dateCols = table.columns.filter((c) => /date|timestamp/i.test(c.pg_type));
  const defaultDateCol =
    config.calendar?.dateColumn || dateCols[0]?.name || table.columns[0]?.name || "";
  const [dateCol, setDateCol] = useState(defaultDateCol);
  const [cursor, setCursor] = useState(() => {
    const firstValid = rows
      .map((r) => String(r[defaultDateCol] ?? "").slice(0, 10))
      .find((s) => /^\d{4}-\d{2}-\d{2}$/.test(s));
    if (firstValid) {
      const [y, m] = firstValid.split("-").map(Number);
      return new Date(y, m - 1, 1);
    }
    const now = new Date();
    return new Date(now.getFullYear(), now.getMonth(), 1);
  });
  const [draggedIdx, setDraggedIdx] = useState<number | null>(null);

  const titleCol = pickTitleCol(table, config);
  const year = cursor.getFullYear();
  const month = cursor.getMonth();
  const firstDow = new Date(year, month, 1).getDay();
  const daysInMonth = new Date(year, month + 1, 0).getDate();
  const canEdit = table.primary_key.length > 0;

  const eventsByDay = useMemo(() => {
    const map = new Map<string, Array<{ row: Record<string, unknown>; idx: number }>>();
    rows.forEach((row, idx) => {
      const raw = String(row[dateCol] ?? "").slice(0, 10);
      if (!/^\d{4}-\d{2}-\d{2}$/.test(raw)) return;
      const list = map.get(raw) ?? [];
      list.push({ row, idx });
      map.set(raw, list);
    });
    return map;
  }, [rows, dateCol]);

  const handleDropDay = async (isoDay: string) => {
    if (draggedIdx === null || !canEdit) return;
    const row = rows[draggedIdx];
    setDraggedIdx(null);
    if (!row) return;
    try {
      await patchRowByPkApi(tenant, app, table.name, rowPkMap(table, row), { [dateCol]: isoDay });
      toast.push(`Rescheduled to ${isoDay}`);
      onChanged();
    } catch (err) {
      toast.push(err instanceof Error ? err.message : "Reschedule failed", "error");
    }
  };

  const monthLabel = cursor.toLocaleDateString("en-US", { month: "long", year: "numeric" });
  const cells: Array<number | null> = [];
  for (let i = 0; i < firstDow; i++) cells.push(null);
  for (let d = 1; d <= daysInMonth; d++) cells.push(d);

  const monthPrefix = `${year}-${String(month + 1).padStart(2, "0")}-`;
  const agendaDays = useMemo(() => {
    const out: Array<{ iso: string; day: number; items: Array<{ row: Record<string, unknown>; idx: number }> }> = [];
    for (let d = 1; d <= daysInMonth; d++) {
      const iso = `${monthPrefix}${String(d).padStart(2, "0")}`;
      const items = eventsByDay.get(iso);
      if (items && items.length > 0) out.push({ iso, day: d, items });
    }
    return out;
  }, [daysInMonth, monthPrefix, eventsByDay]);

  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-auto p-3 sm:p-4">
      <div className="mb-3 flex flex-wrap items-center justify-between gap-2 text-xs">
        <div className="flex items-center gap-2">
          <Button
            variant="secondary"
            size="icon-sm"
            onClick={() => setCursor(new Date(year, month - 1, 1))}
          >
            <ChevronLeft />
          </Button>
          <span className="min-w-32 text-center text-sm font-semibold sm:min-w-36">{monthLabel}</span>
          <Button
            variant="secondary"
            size="icon-sm"
            onClick={() => setCursor(new Date(year, month + 1, 1))}
          >
            <ChevronRight />
          </Button>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <Tabs
            value={calMode}
            onValueChange={(v) => setCalModeOverride(v === "month" ? "month" : "agenda")}
          >
            <TabsList>
              <TabsTrigger value="agenda">Agenda</TabsTrigger>
              <TabsTrigger value="month">Month</TabsTrigger>
            </TabsList>
          </Tabs>
          <div className="flex items-center gap-1.5">
            <span className="hidden text-fg-muted sm:inline">Date column:</span>
            <Select value={dateCol} onValueChange={setDateCol}>
              <SelectTrigger uiSize="sm" className="w-36 font-mono sm:w-40">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                {(dateCols.length > 0 ? dateCols : table.columns).map((c) => (
                  <SelectItem key={c.name} value={c.name} className="font-mono">
                    {c.name}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          </div>
        </div>
      </div>

      {calMode === "agenda" ? (
        agendaDays.length === 0 ? (
          <div className="grid flex-1 place-items-center rounded-[8px] border border-line bg-surface p-6 text-center text-xs text-fg-muted">
            No dated records in {monthLabel}.
          </div>
        ) : (
          <div className="flex flex-col gap-2.5">
            {agendaDays.map(({ iso, day, items }) => {
              const label = new Date(year, month, day).toLocaleDateString("en-US", {
                weekday: "short",
                month: "short",
                day: "numeric",
              });
              return (
                <Card key={iso} className="overflow-hidden">
                  <div className="flex items-center justify-between border-b border-line-subtle bg-raised px-3 py-1.5 text-xs">
                    <span className="font-semibold text-fg">{label}</span>
                    <span className="font-mono text-[11px] text-fg-muted">{items.length}</span>
                  </div>
                  <div className="flex flex-col gap-1.5 p-2">
                    {items.map(({ row, idx: rowIdx }) => (
                      <button
                        key={rowKey(table, row, rowIdx)}
                        type="button"
                        onClick={() => onOpenDrawer(row)}
                        className="flex w-full cursor-pointer items-center justify-between gap-2 rounded-[6px] border border-brand-border bg-brand-subtle px-2.5 py-2 text-left text-xs text-fg hover:brightness-110"
                      >
                        <span className="truncate font-medium">
                          {String(row[titleCol] ?? "(untitled)")}
                        </span>
                        <span className="shrink-0 font-mono text-[10px] text-fg-secondary">{iso}</span>
                      </button>
                    ))}
                  </div>
                </Card>
              );
            })}
          </div>
        )
      ) : (
        <div className="overflow-x-auto">
          <div className="grid min-w-[700px] grid-cols-7 overflow-hidden rounded-[8px] border-t border-l border-line bg-surface text-xs">
            {["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"].map((dow) => (
              <div
                key={dow}
                className="border-r border-b border-line bg-raised px-2 py-1.5 text-[11px] font-semibold text-fg-muted"
              >
                {dow}
              </div>
            ))}
            {cells.map((day, idx) => {
              if (day === null) {
                return (
                  <div key={`pad-${idx}`} className="min-h-24 border-r border-b border-line-subtle opacity-30" />
                );
              }
              const iso = `${year}-${String(month + 1).padStart(2, "0")}-${String(day).padStart(2, "0")}`;
              const items = eventsByDay.get(iso) ?? [];
              return (
                <div
                  key={iso}
                  onDragOver={(e) => canEdit && e.preventDefault()}
                  onDrop={(e) => {
                    e.preventDefault();
                    void handleDropDay(iso);
                  }}
                  className="flex min-h-24 flex-col gap-1 border-r border-b border-line-subtle p-1.5"
                >
                  <span className="font-mono text-[11px] text-fg-muted tabular-nums">{day}</span>
                  {items.map(({ row, idx: rowIdx }) => (
                    <button
                      key={rowKey(table, row, rowIdx)}
                      type="button"
                      draggable={canEdit}
                      onDragStart={() => setDraggedIdx(rowIdx)}
                      onClick={() => onOpenDrawer(row)}
                      className="cursor-pointer truncate rounded-[4px] bg-brand-subtle px-1.5 py-0.5 text-left text-[11px] text-fg ring-1 ring-inset ring-brand-border hover:brightness-110"
                    >
                      {String(row[titleCol] ?? "(untitled)")}
                    </button>
                  ))}
                </div>
              );
            })}
          </div>
        </div>
      )}
    </div>
  );
}

export function FormView({
  tenant,
  app,
  table,
  config,
  onSubmitted,
}: {
  tenant: string;
  app: string;
  table: TableSchema;
  config: ViewConfig;
  onSubmitted: () => void;
}) {
  const toast = useToast();
  const hiddenSet = new Set(
    config.form?.fields?.filter((f) => f.hidden).map((f) => f.column) ?? config.hiddenColumns ?? [],
  );
  const editableCols = table.columns.filter(
    (c) => !c.is_generated && !c.pg_type.startsWith("vector") && !hiddenSet.has(c.name),
  );
  const [values, setValues] = useState<Record<string, string>>({});
  const [submitting, setSubmitting] = useState(false);

  const handleSubmit = async (e: FormEvent) => {
    e.preventDefault();
    setSubmitting(true);
    try {
      const payload: Record<string, unknown> = {};
      for (const col of editableCols) {
        const raw = values[col.name] ?? "";
        if (raw === "" && (col.has_default || col.nullable)) continue;
        payload[col.name] = coerceColumnValue(raw, col);
      }
      await insertRowsApi(tenant, app, table.name, payload);
      toast.push(`Inserted row into ${table.name}`);
      setValues({});
      onSubmitted();
    } catch (err) {
      toast.push(err instanceof Error ? err.message : "Form submission failed", "error");
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <div className="flex flex-1 items-start justify-center overflow-y-auto p-3 sm:p-6">
      <Card className="w-full max-w-[560px] p-5">
        <form onSubmit={handleSubmit} className="flex flex-col gap-3.5 text-xs">
          <div>
            <h2 className="text-base font-semibold">
              {config.form?.heading || `New ${table.name} record`}
            </h2>
            <p className="mt-1 text-fg-secondary">
              {config.form?.description || `Submits a new row into ${app}.${table.name}.`}
            </p>
          </div>

          {editableCols.map((col) => (
            <FormFieldInput
              key={col.name}
              col={col}
              value={values[col.name] ?? ""}
              onChange={(v) => setValues((prev) => ({ ...prev, [col.name]: v }))}
            />
          ))}

          <div className="flex justify-end gap-2 pt-2">
            <Button variant="secondary" size="default" onClick={() => setValues({})}>
              Reset
            </Button>
            <Button type="submit" variant="default" size="default" disabled={submitting}>
              <Plus />
              {submitting ? "Submitting..." : "Submit record"}
            </Button>
          </div>
        </form>
      </Card>
    </div>
  );
}

function FormFieldInput({
  col,
  value,
  onChange,
}: {
  col: ColumnSchema;
  value: string;
  onChange: (v: string) => void;
}) {
  const required = !col.nullable && !col.has_default;
  const presets = col.enum_values ?? col.check_values;

  return (
    <div className="flex flex-col gap-1.5">
      <div className="flex items-center justify-between">
        <Label className="font-mono">
          {col.name}
          {required && <span className="ml-1 text-error">*</span>}
        </Label>
        <span className="font-mono text-[10px] text-fg-muted">{col.pg_type}</span>
      </div>
      {presets && presets.length > 0 ? (
        <Select
          value={value || NONE}
          onValueChange={(v) => onChange(v === NONE ? "" : v)}
        >
          <SelectTrigger uiSize="default" className="font-mono text-xs">
            <SelectValue placeholder={`Select ${col.name}...`} />
          </SelectTrigger>
          <SelectContent>
            <SelectItem value={NONE}>Select {col.name}...</SelectItem>
            {presets.map((p) => (
              <SelectItem key={p} value={p} className="font-mono">
                {p}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
      ) : /^bool/i.test(col.pg_type) ? (
        <Select
          value={value || NONE}
          onValueChange={(v) => onChange(v === NONE ? "" : v)}
        >
          <SelectTrigger uiSize="default" className="font-mono text-xs">
            <SelectValue placeholder="Default / NULL" />
          </SelectTrigger>
          <SelectContent>
            <SelectItem value={NONE}>Default / NULL</SelectItem>
            <SelectItem value="true" className="font-mono">
              true
            </SelectItem>
            <SelectItem value="false" className="font-mono">
              false
            </SelectItem>
          </SelectContent>
        </Select>
      ) : /json/i.test(col.pg_type) ? (
        <Textarea
          required={required}
          value={value}
          onChange={(e) => onChange(e.target.value)}
          placeholder='{"key": "value"}'
          className="min-h-20 bg-editor font-mono"
        />
      ) : (
        <Input
          required={required}
          type={col.pg_type === "date" ? "date" : "text"}
          value={value}
          onChange={(e) => onChange(e.target.value)}
          placeholder={col.has_default ? "Optional (has default)" : ""}
          className="font-mono text-xs"
        />
      )}
    </div>
  );
}
