import { useMemo, useRef, useState } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import { Archive, ChevronDown, ChevronRight, FileCode, Maximize2 } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import type { ColumnSchema, TableSchema } from "@/lib/api";
import { cn } from "@/lib/utils";
import { coerceColumnValue, formatCellForInput } from "./RecordDrawer";
import { parseSurfaceRef } from "./CrossSurfaceModal";
import type { AggregateFn, GroupBucket, RowHeightMode } from "./types";

const NONE = "__none__";

const ROW_HEIGHTS: Record<RowHeightMode, number> = {
  short: 32,
  medium: 38,
  tall: 52,
  extra: 72,
};

const AGG_FNS: AggregateFn[] = [
  "count",
  "count_empty",
  "count_filled",
  "count_unique",
  "sum",
  "avg",
  "min",
  "max",
];

type DisplayRow =
  | { kind: "group"; groupKey: string; label: string; count: number; aggs: Record<string, unknown> }
  | { kind: "data"; row: Record<string, unknown>; rowKey: string };

export function GridView({
  table,
  rows,
  groups,
  groupBy,
  hiddenColumns,
  rowHeight,
  aggregations,
  aggregateResults,
  selectedKeys,
  onToggleSelect,
  onInlinePatch,
  onOpenDrawer,
  onOpenSurfaceRef,
  onChangeAggregation,
}: {
  table: TableSchema;
  rows: Record<string, unknown>[];
  groups: GroupBucket[] | null;
  groupBy: string | null;
  hiddenColumns: Set<string>;
  rowHeight: RowHeightMode;
  aggregations: Record<string, AggregateFn>;
  aggregateResults: Record<string, unknown>;
  selectedKeys: Set<string>;
  onToggleSelect: (rowKey: string) => void;
  onInlinePatch: (row: Record<string, unknown>, col: ColumnSchema, nextVal: unknown) => Promise<void>;
  onOpenDrawer: (row: Record<string, unknown>) => void;
  onOpenSurfaceRef: (ref: string) => void;
  onChangeAggregation: (colName: string, fn: AggregateFn | "") => void;
}) {
  const scrollRef = useRef<HTMLDivElement>(null);
  const [editing, setEditing] = useState<{ rowKey: string; col: string; value: string } | null>(null);
  const [collapsedGroups, setCollapsedGroups] = useState<Set<string>>(new Set());
  const [colWidths, setColWidths] = useState<Record<string, number>>({});
  const canEdit = table.primary_key.length > 0;

  const visibleCols = useMemo(
    () => table.columns.filter((c) => !hiddenColumns.has(c.name)),
    [table.columns, hiddenColumns],
  );

  const widthOf = (col: ColumnSchema) => {
    if (colWidths[col.name]) return colWidths[col.name];
    if (/uuid|timestamp/i.test(col.pg_type)) return 185;
    if (/json|text/i.test(col.pg_type)) return 200;
    return 140;
  };

  const startResize = (col: ColumnSchema, startX: number) => {
    const startW = widthOf(col);
    const onMove = (e: MouseEvent) => {
      const next = Math.max(80, Math.min(520, startW + (e.clientX - startX)));
      setColWidths((prev) => ({ ...prev, [col.name]: next }));
    };
    const onUp = () => {
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", onUp);
    };
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", onUp);
  };

  const rowKeyOf = (r: Record<string, unknown>, idx: number) =>
    table.primary_key.length > 0
      ? table.primary_key.map((k) => String(r[k] ?? "")).join("::")
      : String(idx);

  const displayRows = useMemo<DisplayRow[]>(() => {
    if (!groupBy) {
      return rows.map((row, idx) => ({ kind: "data", row, rowKey: rowKeyOf(row, idx) }));
    }
    const groupedMap = new Map<string, Record<string, unknown>[]>();
    for (const r of rows) {
      const k = r[groupBy] === null || r[groupBy] === undefined ? "(empty)" : String(r[groupBy]);
      const bucket = groupedMap.get(k) ?? [];
      bucket.push(r);
      groupedMap.set(k, bucket);
    }
    const out: DisplayRow[] = [];
    for (const [label, items] of groupedMap.entries()) {
      const serverGroup = groups?.find(
        (g) => (g.value === null || g.value === undefined ? "(empty)" : String(g.value)) === label,
      );
      out.push({
        kind: "group",
        groupKey: label,
        label,
        count: serverGroup?.count ?? items.length,
        aggs: serverGroup?.aggregates ?? {},
      });
      if (!collapsedGroups.has(label)) {
        items.forEach((row, idx) => {
          out.push({ kind: "data", row, rowKey: rowKeyOf(row, idx) });
        });
      }
    }
    return out;
  }, [rows, groupBy, groups, collapsedGroups]);

  const commitEdit = async (row: Record<string, unknown>, col: ColumnSchema, raw: string) => {
    setEditing(null);
    const orig = formatCellForInput(row[col.name], col);
    if (raw === orig) return;
    const coerced = coerceColumnValue(raw, col);
    await onInlinePatch(row, col, coerced);
  };

  const rowH = ROW_HEIGHTS[rowHeight];
  const virtualizer = useVirtualizer({
    count: displayRows.length,
    getScrollElement: () => scrollRef.current,
    estimateSize: () => rowH,
    overscan: 12,
  });

  const vItems = virtualizer.getVirtualItems();
  const totalSize = virtualizer.getTotalSize();
  const padTop = vItems.length > 0 ? vItems[0].start : 0;
  const padBottom = vItems.length > 0 ? totalSize - vItems[vItems.length - 1].end : 0;
  const totalCols = visibleCols.length + 2;
  const totalWidth = 72 + visibleCols.reduce((sum, c) => sum + widthOf(c), 0);

  const renderCell = (row: Record<string, unknown>, rowKey: string, col: ColumnSchema) => {
    const val = row[col.name];
    const currentEdit = editing && editing.rowKey === rowKey && editing.col === col.name ? editing : null;
    const presets = col.enum_values ?? col.check_values;
    const surfaceRef = parseSurfaceRef(val);

    if (col.pg_type.startsWith("vector")) {
      return (
        <Badge variant="purple" className="font-mono">
          {val ? col.pg_type : "NULL"}
        </Badge>
      );
    }

    if (/^bool/i.test(col.pg_type)) {
      return (
        <Checkbox
          disabled={!canEdit || col.is_generated}
          checked={Boolean(val)}
          onCheckedChange={(checked) => void onInlinePatch(row, col, checked === true)}
        />
      );
    }

    if (currentEdit) {
      if (presets && presets.length > 0) {
        return (
          <Select
            defaultOpen
            value={currentEdit.value || NONE}
            onValueChange={(v) => void commitEdit(row, col, v === NONE ? "" : v)}
            onOpenChange={(open) => {
              if (!open) setEditing(null);
            }}
          >
            <SelectTrigger uiSize="xs" className="border-brand bg-canvas font-mono">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {col.nullable && <SelectItem value={NONE}>NULL</SelectItem>}
              {presets.map((opt) => (
                <SelectItem key={opt} value={opt} className="font-mono">
                  {opt}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        );
      }
      return (
        <input
          autoFocus
          value={currentEdit.value}
          onChange={(e) =>
            setEditing({ rowKey: currentEdit.rowKey, col: currentEdit.col, value: e.target.value })
          }
          onBlur={() => void commitEdit(row, col, currentEdit.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter") void commitEdit(row, col, currentEdit.value);
            if (e.key === "Escape") setEditing(null);
          }}
          className="h-6 w-full rounded-[4px] border border-brand bg-canvas px-1.5 font-mono text-xs outline-none"
        />
      );
    }

    if (surfaceRef) {
      return (
        <button
          type="button"
          onClick={(e) => {
            e.stopPropagation();
            onOpenSurfaceRef(surfaceRef.raw);
          }}
          className="inline-flex max-w-full cursor-pointer items-center gap-1 rounded-[6px] bg-brand-subtle px-2 py-0.5 font-mono text-[11px] text-brand-fg ring-1 ring-inset ring-brand-border hover:brightness-110"
        >
          {surfaceRef.surface === "blob" ? (
            <Archive className="h-3 w-3 shrink-0" />
          ) : (
            <FileCode className="h-3 w-3 shrink-0" />
          )}
          <span className="truncate">{surfaceRef.path.split("/").pop()}</span>
        </button>
      );
    }

    if (presets && presets.length > 0 && val !== null && val !== undefined) {
      return (
        <Badge
          variant="brand"
          onDoubleClick={() =>
            canEdit &&
            !col.is_generated &&
            setEditing({ rowKey, col: col.name, value: formatCellForInput(val, col) })
          }
          className="cursor-pointer font-mono"
        >
          {String(val)}
        </Badge>
      );
    }

    const rendered =
      val === null || val === undefined
        ? "NULL"
        : typeof val === "object"
          ? JSON.stringify(val)
          : String(val);

    return (
      <div
        onDoubleClick={() => {
          if (!canEdit || col.is_generated) return;
          if (/json/i.test(col.pg_type)) {
            onOpenDrawer(row);
            return;
          }
          setEditing({ rowKey, col: col.name, value: formatCellForInput(val, col) });
        }}
        title={rendered}
        className={cn(
          "truncate font-mono text-xs",
          val === null || val === undefined ? "italic text-fg-muted" : "text-fg",
          canEdit && !col.is_generated && "cursor-text",
        )}
      >
        {rendered}
      </div>
    );
  };

  return (
    <div ref={scrollRef} className="min-h-0 flex-1 overflow-auto bg-canvas">
      <table className="border-collapse text-xs" style={{ width: Math.max(totalWidth, 640) }}>
        <thead>
          <tr className="sticky top-0 z-10 border-b border-line bg-surface">
            <th className="w-9 border-r border-line-subtle px-2 py-2" />
            <th className="sticky left-0 z-20 w-9 border-r border-line-subtle bg-surface px-2 py-2" />
            {visibleCols.map((col) => (
              <th
                key={col.name}
                style={{ width: widthOf(col) }}
                className="relative select-none border-r border-line-subtle px-2.5 py-2 text-left"
              >
                <div className="flex items-center gap-1.5">
                  <span className="truncate font-mono text-[11px] font-semibold text-fg">
                    {col.name}
                  </span>
                  <span className="truncate font-mono text-[10px] font-normal text-fg-muted">
                    {col.is_primary_key ? "PK" : col.pg_type}
                  </span>
                </div>
                <div
                  onMouseDown={(e) => startResize(col, e.clientX)}
                  className="absolute top-0 right-0 h-full w-1 cursor-col-resize hover:bg-brand"
                />
              </th>
            ))}
          </tr>
        </thead>

        <tbody>
          {padTop > 0 && (
            <tr>
              <td colSpan={totalCols} style={{ height: padTop }} />
            </tr>
          )}
          {vItems.map((vRow) => {
            const item = displayRows[vRow.index];
            if (item.kind === "group") {
              const collapsed = collapsedGroups.has(item.groupKey);
              return (
                <tr
                  key={`g-${item.groupKey}`}
                  style={{ height: rowH }}
                  className="border-b border-line-subtle bg-raised font-medium"
                >
                  <td colSpan={totalCols} className="px-3 py-1.5">
                    <button
                      type="button"
                      onClick={() => {
                        const next = new Set(collapsedGroups);
                        if (next.has(item.groupKey)) next.delete(item.groupKey);
                        else next.add(item.groupKey);
                        setCollapsedGroups(next);
                      }}
                      className="inline-flex cursor-pointer items-center gap-2"
                    >
                      {collapsed ? (
                        <ChevronRight className="h-3.5 w-3.5 text-fg-muted" />
                      ) : (
                        <ChevronDown className="h-3.5 w-3.5 text-fg-muted" />
                      )}
                      <Badge variant="brand" className="font-mono">
                        {item.label}
                      </Badge>
                      <span className="font-mono text-[11px] text-fg-muted">{item.count} rows</span>
                      {Object.entries(item.aggs).map(([k, v]) => (
                        <span key={k} className="font-mono text-[11px] text-fg-secondary">
                          · {k} = {String(v ?? "—")}
                        </span>
                      ))}
                    </button>
                  </td>
                </tr>
              );
            }

            return (
              <tr
                key={item.rowKey}
                style={{ height: rowH }}
                className={cn(
                  "border-b border-line-subtle",
                  selectedKeys.has(item.rowKey) ? "bg-selected" : "hover:bg-hover",
                )}
              >
                <td className="w-9 border-r border-line-subtle px-2.5 py-1 align-middle">
                  <Checkbox
                    checked={selectedKeys.has(item.rowKey)}
                    onCheckedChange={() => onToggleSelect(item.rowKey)}
                  />
                </td>
                <td className="sticky left-0 z-[5] w-9 border-r border-line-subtle bg-surface px-1.5 py-1 align-middle">
                  <Button
                    variant="ghost"
                    size="icon-xs"
                    onClick={() => onOpenDrawer(item.row)}
                    title="Open record drawer"
                  >
                    <Maximize2 />
                  </Button>
                </td>
                {visibleCols.map((col) => {
                  const w = widthOf(col);
                  return (
                    <td
                      key={col.name}
                      style={{ width: w, maxWidth: w }}
                      className="border-r border-line-subtle px-2.5 py-1 align-middle"
                    >
                      {renderCell(item.row, item.rowKey, col)}
                    </td>
                  );
                })}
              </tr>
            );
          })}
          {padBottom > 0 && (
            <tr>
              <td colSpan={totalCols} style={{ height: padBottom }} />
            </tr>
          )}
        </tbody>

        <tfoot>
          <tr className="sticky bottom-0 z-10 border-t border-line bg-surface">
            <td className="border-r border-line-subtle px-2 py-1.5" colSpan={2}>
              <span className="font-mono text-[10px] text-fg-muted">AGG</span>
            </td>
            {visibleCols.map((col) => {
              const fn = aggregations[col.name] || "";
              const aggVal = fn ? aggregateResults[`${col.name}:${fn}`] : undefined;
              return (
                <td key={col.name} className="border-r border-line-subtle px-2 py-1">
                  <div className="flex items-center justify-between gap-1.5">
                    <Select
                      value={fn || NONE}
                      onValueChange={(v) =>
                        onChangeAggregation(col.name, v === NONE ? "" : (v as AggregateFn))
                      }
                    >
                      <SelectTrigger
                        uiSize="xs"
                        aria-label={`Aggregate ${col.name}`}
                        className="w-auto min-w-[72px] border-transparent bg-transparent px-1.5 font-mono text-[10px] text-fg-muted hover:border-line hover:bg-hover"
                      >
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent>
                        <SelectItem value={NONE}>None</SelectItem>
                        {AGG_FNS.map((f) => (
                          <SelectItem key={f} value={f} className="font-mono">
                            {f}
                          </SelectItem>
                        ))}
                      </SelectContent>
                    </Select>
                    {fn && (
                      <span className="truncate font-mono text-[11px] font-semibold text-fg">
                        {aggVal === null || aggVal === undefined ? "—" : String(aggVal)}
                      </span>
                    )}
                  </div>
                </td>
              );
            })}
          </tr>
        </tfoot>
      </table>
    </div>
  );
}
