import { useEffect, useMemo, useState, type FormEvent } from "react";
import { useQuery } from "@tanstack/react-query";
import { ChevronLeft, ChevronRight, Plus } from "lucide-react";
import type { ColumnSchema, TableSchema } from "../../lib/api";
import { useToast } from "../../lib/toast";
import { presignBlobApi } from "../blobs/api";
import { distinctValuesApi, insertRowsApi, patchRowByPkApi } from "./api";
import { parseSurfaceRef } from "./CrossSurfaceModal";
import { coerceColumnValue } from "./RecordDrawer";
import type { ViewConfig } from "./types";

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
    table.columns.find((c) => c.name !== titleCol && !c.is_primary_key && !c.pg_type.startsWith("vector"))?.name ||
    "";
  const badgeCols =
    config.list?.badgeColumns && config.list.badgeColumns.length > 0
      ? config.list.badgeColumns
      : table.columns
          .filter((c) => c.name !== titleCol && c.name !== subCol && !c.is_primary_key && !c.pg_type.startsWith("vector"))
          .slice(0, 3)
          .map((c) => c.name);

  if (rows.length === 0) {
    return <div className="grid flex-1 place-items-center text-xs text-fg-muted">No rows to display.</div>;
  }

  return (
    <div className="flex flex-1 flex-col gap-2 overflow-y-auto p-4">
      {rows.map((row, idx) => (
        <button
          key={rowKey(table, row, idx)}
          type="button"
          onClick={() => onOpenDrawer(row)}
          className="flex items-center justify-between gap-3 rounded-lg border border-line-subtle bg-surface px-4 py-3 text-left transition-colors hover:border-line-strong hover:bg-raised cursor-pointer"
        >
          <div className="min-w-0 flex-1">
            <div className="truncate text-sm font-semibold text-fg">
              {String(row[titleCol] ?? "(untitled)")}
            </div>
            {subCol && (
              <div className="truncate font-mono text-xs text-fg-secondary">
                {subCol}: {String(row[subCol] ?? "—")}
              </div>
            )}
          </div>
          <div className="flex shrink-0 flex-wrap items-center gap-1.5">
            {badgeCols.map((col) => {
              const v = row[col];
              if (v === null || v === undefined || v === "") return null;
              return (
                <span
                  key={col}
                  className="inline-flex rounded bg-raised px-2 py-0.5 font-mono text-[11px] text-fg-secondary ring-1 ring-inset ring-line"
                >
                  {typeof v === "object" ? JSON.stringify(v) : String(v)}
                </span>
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
    table.columns.find((c) => (c.enum_values?.length ?? 0) > 0 || (c.check_values?.length ?? 0) > 0)?.name ||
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
    enabled: Boolean(stackCol && !stackSchema?.enum_values?.length && !stackSchema?.check_values?.length),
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
      .filter((c) => c.name !== titleCol && c.name !== stackCol && !c.is_primary_key && !c.pg_type.startsWith("vector"))
      .slice(0, 3)
      .map((c) => c.name);
  const aggCol = config.kanban?.aggregateColumn || table.columns.find((c) => /int|numeric|real|double/i.test(c.pg_type))?.name;

  const handleDrop = async (targetLane: string) => {
    setDragOverLane(null);
    if (!draggedKey || !canEdit || !stackSchema) return;
    const foundIdx = rows.findIndex((r, idx) => rowKey(table, r, idx) === draggedKey);
    if (foundIdx < 0) return;
    const row = rows[foundIdx];
    const currentLane = row[stackCol] === null || row[stackCol] === undefined ? "" : String(row[stackCol]);
    if (currentLane === targetLane) return;

    setOptimistic((prev) => ({ ...prev, [draggedKey]: targetLane }));
    try {
      const nextVal = targetLane === "" && stackSchema.nullable ? null : coerceColumnValue(targetLane, stackSchema);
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
        <select
          value={stackCol}
          onChange={(e) => setStackCol(e.target.value)}
          className="h-6 rounded border border-line bg-raised px-2 font-mono text-xs"
        >
          {table.columns.map((c) => (
            <option key={c.name} value={c.name}>
              {c.name}
            </option>
          ))}
        </select>
        {!canEdit && <span className="text-[var(--brv-warn)]">Read-only (table has no primary key)</span>}
      </div>

      <div className="flex min-h-0 flex-1 items-start gap-3 overflow-x-auto p-4">
        {lanes.map((lane) => {
          const laneRows = rows.filter((r, idx) => {
            const k = rowKey(table, r, idx);
            const eff = optimistic[k] !== undefined ? optimistic[k] : r[stackCol] === null || r[stackCol] === undefined ? "" : String(r[stackCol]);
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
              className={`flex max-h-full w-72 shrink-0 flex-col rounded-lg border bg-surface ${
                dragOverLane === lane ? "border-brand ring-2 ring-brand-subtle" : "border-line-subtle"
              }`}
            >
              <div className="flex items-center justify-between border-b border-line-subtle px-3 py-2 text-xs">
                <div className="flex items-center gap-1.5">
                  <span className="rounded bg-brand-subtle px-1.5 py-0.5 font-mono text-[11px] font-medium text-brand-fg ring-1 ring-inset ring-brand-border">
                    {lane || "(empty)"}
                  </span>
                  <span className="font-mono text-[11px] text-fg-muted">{laneRows.length}</span>
                </div>
                {aggCol && laneSum !== null && (
                  <span className="font-mono text-[11px] text-fg-secondary">
                    {laneSum.toLocaleString()}
                  </span>
                )}
              </div>

              <div className="flex min-h-16 flex-1 flex-col gap-2 overflow-y-auto p-2">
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
                      className={`flex flex-col gap-1.5 rounded-md border border-line-subtle bg-raised p-2.5 text-xs hover:border-line-strong ${
                        canEdit ? "cursor-grab" : "cursor-pointer"
                      } ${draggedKey === k ? "opacity-45" : ""}`}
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
                <button
                  type="button"
                  onClick={() => onAddCardInLane(stackCol, lane)}
                  className="inline-flex h-7 w-full items-center gap-1 rounded-md px-2 text-xs text-fg-secondary hover:bg-hover hover:text-fg cursor-pointer"
                >
                  <Plus className="h-3.5 w-3.5" />
                  Add card
                </button>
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
      .filter((c) => c.name !== titleCol && c.name !== coverCol && !c.is_primary_key && !c.pg_type.startsWith("vector"))
      .slice(0, 3)
      .map((c) => c.name);

  if (rows.length === 0) {
    return <div className="grid flex-1 place-items-center text-xs text-fg-muted">No rows to display.</div>;
  }

  return (
    <div className="grid flex-1 grid-cols-1 content-start gap-4 overflow-y-auto p-4 sm:grid-cols-2 lg:grid-cols-3 xl:grid-cols-4">
      {rows.map((row, idx) => {
        const title = String(row[titleCol] ?? "(untitled)");
        const coverVal = coverCol ? row[coverCol] : null;
        return (
          <article
            key={rowKey(table, row, idx)}
            onClick={() => onOpenDrawer(row)}
            className="flex cursor-pointer flex-col overflow-hidden rounded-lg border border-line-subtle bg-surface transition-colors hover:border-brand-border"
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
          </article>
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
    <div className="flex h-32 items-center justify-center border-b border-line-subtle bg-raised">
      {imgUrl ? (
        <img
          src={imgUrl}
          alt=""
          className={`h-full w-full ${fit === "contain" ? "object-contain" : "object-cover"}`}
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
  const dateCols = table.columns.filter((c) => /date|timestamp/i.test(c.pg_type));
  const defaultDateCol = config.calendar?.dateColumn || dateCols[0]?.name || table.columns[0]?.name || "";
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

  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-auto p-4">
      <div className="mb-3 flex flex-wrap items-center justify-between gap-2 text-xs">
        <div className="flex items-center gap-2">
          <button
            type="button"
            onClick={() => setCursor(new Date(year, month - 1, 1))}
            className="inline-flex h-7 w-7 items-center justify-center rounded border border-line bg-raised cursor-pointer"
          >
            <ChevronLeft className="h-3.5 w-3.5" />
          </button>
          <span className="min-w-36 text-center text-sm font-semibold">{monthLabel}</span>
          <button
            type="button"
            onClick={() => setCursor(new Date(year, month + 1, 1))}
            className="inline-flex h-7 w-7 items-center justify-center rounded border border-line bg-raised cursor-pointer"
          >
            <ChevronRight className="h-3.5 w-3.5" />
          </button>
        </div>

        <label className="flex items-center gap-1.5">
          <span className="text-fg-muted">Date column:</span>
          <select
            value={dateCol}
            onChange={(e) => setDateCol(e.target.value)}
            className="h-7 rounded border border-line bg-raised px-2 font-mono text-xs"
          >
            {(dateCols.length > 0 ? dateCols : table.columns).map((c) => (
              <option key={c.name} value={c.name}>
                {c.name}
              </option>
            ))}
          </select>
        </label>
      </div>

      <div className="grid min-w-[700px] grid-cols-7 overflow-hidden rounded-lg border-t border-l border-line bg-surface text-xs">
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
            return <div key={`pad-${idx}`} className="min-h-24 border-r border-b border-line-subtle opacity-30" />;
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
              <span className="font-mono text-[11px] text-fg-muted">{day}</span>
              {items.map(({ row, idx: rowIdx }) => (
                <button
                  key={rowKey(table, row, rowIdx)}
                  type="button"
                  draggable={canEdit}
                  onDragStart={() => setDraggedIdx(rowIdx)}
                  onClick={() => onOpenDrawer(row)}
                  className="truncate rounded bg-brand-subtle px-1.5 py-0.5 text-left text-[11px] text-fg ring-1 ring-inset ring-brand-border hover:brightness-110 cursor-pointer"
                >
                  {String(row[titleCol] ?? "(untitled)")}
                </button>
              ))}
            </div>
          );
        })}
      </div>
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
    <div className="flex flex-1 items-start justify-center overflow-y-auto p-6">
      <form
        onSubmit={handleSubmit}
        className="flex w-full max-w-xl flex-col gap-4 rounded-xl border border-line bg-surface p-6 text-xs shadow-xl"
      >
        <div>
          <h2 className="text-base font-semibold">{config.form?.heading || `New ${table.name} record`}</h2>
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
          <button
            type="button"
            onClick={() => setValues({})}
            className="h-8 rounded-md border border-line bg-raised px-3 text-xs cursor-pointer"
          >
            Reset
          </button>
          <button
            type="submit"
            disabled={submitting}
            className="inline-flex h-8 items-center gap-1.5 rounded-md bg-brand px-4 text-xs font-medium text-fg-on-brand hover:bg-brand-hover disabled:opacity-50 cursor-pointer"
          >
            <Plus className="h-3.5 w-3.5" />
            {submitting ? "Submitting..." : "Submit record"}
          </button>
        </div>
      </form>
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
    <label className="flex flex-col gap-1 font-medium">
      <span className="flex items-center justify-between">
        <span className="font-mono">
          {col.name}
          {required && <span className="ml-1 text-[var(--brv-error)]">*</span>}
        </span>
        <span className="font-mono text-[10px] font-normal text-fg-muted">{col.pg_type}</span>
      </span>
      {presets && presets.length > 0 ? (
        <select
          required={required}
          value={value}
          onChange={(e) => onChange(e.target.value)}
          className="h-8 rounded-md border border-line bg-raised px-2 font-mono font-normal"
        >
          <option value="">Select {col.name}...</option>
          {presets.map((p) => (
            <option key={p} value={p}>
              {p}
            </option>
          ))}
        </select>
      ) : /^bool/i.test(col.pg_type) ? (
        <select
          value={value}
          onChange={(e) => onChange(e.target.value)}
          className="h-8 rounded-md border border-line bg-raised px-2 font-mono font-normal"
        >
          <option value="">Default / NULL</option>
          <option value="true">true</option>
          <option value="false">false</option>
        </select>
      ) : /json/i.test(col.pg_type) ? (
        <textarea
          required={required}
          value={value}
          onChange={(e) => onChange(e.target.value)}
          placeholder='{"key": "value"}'
          className="min-h-20 rounded-md border border-line bg-editor p-2 font-mono font-normal"
        />
      ) : (
        <input
          required={required}
          type={col.pg_type === "date" ? "date" : "text"}
          value={value}
          onChange={(e) => onChange(e.target.value)}
          placeholder={col.has_default ? "Optional (has default)" : ""}
          className="h-8 rounded-md border border-line bg-raised px-2.5 font-mono font-normal outline-none focus:border-brand-border"
        />
      )}
    </label>
  );
}
