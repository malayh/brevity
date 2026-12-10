import { useState, type FormEvent } from "react";
import {
  Calendar,
  Check,
  ClipboardList,
  Copy,
  Kanban,
  LayoutGrid,
  List,
  Lock,
  Table2,
  Trash2,
  Users,
  X,
} from "lucide-react";
import type { TableSchema } from "../../lib/api";
import { useToast } from "../../lib/toast";
import type { AggregateFn, RowHeightMode, UiViewRecord, ViewConfig, ViewType, ViewVisibility } from "./types";

const VIEW_TYPES: Array<{ type: ViewType; label: string; desc: string; icon: React.ReactNode }> = [
  { type: "grid", label: "Grid", desc: "Spreadsheet cells, grouping & totals", icon: <Table2 className="h-3.5 w-3.5 text-brand-fg" /> },
  { type: "kanban", label: "Kanban", desc: "Draggable cards grouped by column", icon: <Kanban className="h-3.5 w-3.5 text-brand-fg" /> },
  { type: "list", label: "List", desc: "Compact rows with status chips", icon: <List className="h-3.5 w-3.5 text-brand-fg" /> },
  { type: "gallery", label: "Gallery", desc: "Visual cards with media covers", icon: <LayoutGrid className="h-3.5 w-3.5 text-brand-fg" /> },
  { type: "calendar", label: "Calendar", desc: "Month & week view by date column", icon: <Calendar className="h-3.5 w-3.5 text-brand-fg" /> },
  { type: "form", label: "Form", desc: "Structured intake form for inserts", icon: <ClipboardList className="h-3.5 w-3.5 text-brand-fg" /> },
];

export function ViewConfigModal({
  mode,
  table,
  existingView,
  allViews,
  canDelete,
  onClose,
  onCreate,
  onUpdate,
  onDuplicate,
  onDelete,
}: {
  mode: "create" | "settings";
  table: TableSchema;
  existingView: UiViewRecord | null;
  allViews: UiViewRecord[];
  canDelete: boolean;
  onClose: () => void;
  onCreate: (payload: {
    name: string;
    view_type: ViewType;
    visibility: ViewVisibility;
    config: ViewConfig;
  }) => Promise<void>;
  onUpdate: (
    id: string,
    payload: { name: string; visibility: ViewVisibility; config: ViewConfig },
  ) => Promise<void>;
  onDuplicate: (view: UiViewRecord) => Promise<void>;
  onDelete: (view: UiViewRecord) => Promise<void>;
}) {
  const toast = useToast();
  const isEdit = mode === "settings" && existingView !== null;
  const cols = table.columns;
  const numericCols = cols.filter((c) => /int|numeric|real|double|decimal/i.test(c.pg_type));
  const dateCols = cols.filter((c) => /date|timestamp/i.test(c.pg_type));
  const catCol =
    cols.find((c) => (c.enum_values?.length ?? 0) > 0 || (c.check_values?.length ?? 0) > 0)?.name ||
    cols.find((c) => c.pg_type === "text" && !c.is_primary_key)?.name ||
    cols[0]?.name ||
    "";

  const [viewType, setViewType] = useState<ViewType>(isEdit ? existingView.view_type : "kanban");
  const [name, setName] = useState(isEdit ? existingView.name : `${table.name} kanban`);
  const [nameTouched, setNameTouched] = useState(isEdit);
  const [visibility, setVisibility] = useState<ViewVisibility>(isEdit ? existingView.visibility : "shared");
  const [cloneId, setCloneId] = useState("");
  const [stackColumn, setStackColumn] = useState(existingView?.config.kanban?.stackColumn || catCol);
  const [aggColumn, setAggColumn] = useState(existingView?.config.kanban?.aggregateColumn || numericCols[0]?.name || "");
  const [aggFn, setAggFn] = useState<AggregateFn>(existingView?.config.kanban?.aggregateFn || "sum");
  const [groupBy, setGroupBy] = useState(existingView?.config.groupBy || "");
  const [rowHeight, setRowHeight] = useState<RowHeightMode>(existingView?.config.rowHeight || "medium");
  const [dateColumn, setDateColumn] = useState(existingView?.config.calendar?.dateColumn || dateCols[0]?.name || cols[0]?.name || "");
  const [coverColumn, setCoverColumn] = useState(existingView?.config.gallery?.coverColumn || "");
  const [coverFit, setCoverFit] = useState<"cover" | "contain">(existingView?.config.gallery?.coverFit || "cover");
  const [titleColumn, setTitleColumn] = useState(
    existingView?.config.list?.titleColumn ||
      existingView?.config.gallery?.titleColumn ||
      existingView?.config.calendar?.titleColumn ||
      cols.find((c) => !c.is_primary_key && c.pg_type === "text")?.name ||
      cols[0]?.name ||
      "",
  );
  const [subtitleColumn, setSubtitleColumn] = useState(existingView?.config.list?.subtitleColumn || "");
  const [formHeading, setFormHeading] = useState(existingView?.config.form?.heading || `New ${table.name} record`);
  const [hiddenCols, setHiddenCols] = useState<Set<string>>(
    new Set(existingView?.config.hiddenColumns ?? []),
  );
  const [busy, setBusy] = useState(false);

  const toggleCol = (colName: string) => {
    const next = new Set(hiddenCols);
    if (next.has(colName)) next.delete(colName);
    else next.add(colName);
    setHiddenCols(next);
  };

  const handleSubmit = async (e: FormEvent) => {
    e.preventDefault();
    const trimmed = name.trim();
    if (!trimmed) return;
    setBusy(true);
    try {
      const cloned = cloneId ? allViews.find((v) => v.id === cloneId)?.config : undefined;
      const baseConfig: ViewConfig = isEdit
        ? { ...existingView.config }
        : cloned
          ? { filter: cloned.filter, sort: cloned.sort }
          : {};

      const visibleCols = cols.filter((c) => !hiddenCols.has(c.name)).map((c) => c.name);
      const nextConfig: ViewConfig = {
        ...baseConfig,
        hiddenColumns: [...hiddenCols],
        rowHeight,
        groupBy: viewType === "grid" ? groupBy || null : baseConfig.groupBy ?? null,
        kanban:
          viewType === "kanban"
            ? {
                ...(baseConfig.kanban ?? {}),
                stackColumn,
                cardFields: visibleCols.slice(0, 5),
                aggregateColumn: aggColumn || undefined,
                aggregateFn: aggColumn ? aggFn : undefined,
              }
            : baseConfig.kanban,
        gallery:
          viewType === "gallery"
            ? {
                ...(baseConfig.gallery ?? {}),
                coverColumn: coverColumn || undefined,
                coverFit,
                titleColumn,
                cardFields: visibleCols.slice(0, 4),
              }
            : baseConfig.gallery,
        calendar:
          viewType === "calendar"
            ? {
                ...(baseConfig.calendar ?? {}),
                dateColumn,
                titleColumn,
                defaultMode: "month",
              }
            : baseConfig.calendar,
        list:
          viewType === "list"
            ? {
                ...(baseConfig.list ?? {}),
                titleColumn,
                subtitleColumn: subtitleColumn || undefined,
                badgeColumns: visibleCols.filter((c) => c !== titleColumn && c !== subtitleColumn).slice(0, 3),
              }
            : baseConfig.list,
        form:
          viewType === "form"
            ? {
                ...(baseConfig.form ?? {}),
                heading: formHeading,
                fields: cols.map((c) => ({
                  column: c.name,
                  hidden: hiddenCols.has(c.name),
                  required: !c.nullable && !c.has_default && !c.is_generated,
                })),
              }
            : baseConfig.form,
      };

      if (isEdit) {
        await onUpdate(existingView.id, { name: trimmed, visibility, config: nextConfig });
      } else {
        await onCreate({ name: trimmed, view_type: viewType, visibility, config: nextConfig });
      }
      onClose();
    } catch (err) {
      toast.push(err instanceof Error ? err.message : "Failed to save view", "error");
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="fixed inset-0 z-50 grid place-items-center bg-black/60 p-4" onClick={onClose}>
      <div
        className="flex max-h-[90vh] w-full max-w-xl flex-col overflow-hidden rounded-lg border border-line bg-overlay shadow-2xl"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="flex items-center justify-between border-b border-line-subtle px-4 py-3">
          <div>
            <b className="text-sm">
              {isEdit ? `Configure view · ${existingView.name}` : `Create view on ${table.name}`}
            </b>
            <div className="text-[11px] text-fg-muted">Persisted per tenant in brevity_control</div>
          </div>
          <button type="button" onClick={onClose} className="text-fg-muted hover:text-fg cursor-pointer">
            <X className="h-4 w-4" />
          </button>
        </div>

        <form onSubmit={handleSubmit} className="flex min-h-0 flex-1 flex-col overflow-hidden">
          <div className="flex flex-1 flex-col gap-3.5 overflow-y-auto p-4 text-xs">
            {!isEdit && (
              <div className="flex flex-col gap-1.5">
                <label className="font-medium">View type</label>
                <div className="grid grid-cols-2 gap-2 sm:grid-cols-3">
                  {VIEW_TYPES.map((vt) => (
                    <button
                      key={vt.type}
                      type="button"
                      onClick={() => {
                        setViewType(vt.type);
                        if (!nameTouched) setName(`${table.name} ${vt.label.toLowerCase()}`);
                      }}
                      className={`flex flex-col items-start gap-1 rounded-md border p-2.5 text-left cursor-pointer ${
                        viewType === vt.type
                          ? "border-brand bg-selected ring-1 ring-inset ring-brand-border"
                          : "border-line bg-raised hover:border-line-strong"
                      }`}
                    >
                      <span className="inline-flex items-center gap-1.5 font-semibold text-fg">
                        {vt.icon}
                        {vt.label}
                      </span>
                      <span className="text-[11px] leading-tight text-fg-muted">{vt.desc}</span>
                    </button>
                  ))}
                </div>
              </div>
            )}

            <div className="grid grid-cols-1 gap-3 sm:grid-cols-[1fr_auto]">
              <label className="flex flex-col gap-1 font-medium">
                View name *
                <input
                  required
                  value={name}
                  onChange={(e) => {
                    setName(e.target.value);
                    setNameTouched(true);
                  }}
                  className="h-8 rounded-md border border-line bg-raised px-2.5 font-normal outline-none focus:border-brand-border"
                />
              </label>

              <div className="flex flex-col gap-1 font-medium">
                <span>Visibility</span>
                <div className="inline-flex h-8 gap-0.5 rounded-md border border-line-subtle bg-raised p-0.5">
                  <button
                    type="button"
                    onClick={() => setVisibility("shared")}
                    className={`inline-flex items-center gap-1 rounded px-2.5 text-xs font-medium cursor-pointer ${
                      visibility === "shared" ? "bg-overlay text-fg shadow-xs" : "text-fg-secondary"
                    }`}
                  >
                    <Users className="h-3 w-3" />
                    Shared
                  </button>
                  <button
                    type="button"
                    onClick={() => setVisibility("personal")}
                    className={`inline-flex items-center gap-1 rounded px-2.5 text-xs font-medium cursor-pointer ${
                      visibility === "personal" ? "bg-overlay text-fg shadow-xs" : "text-fg-secondary"
                    }`}
                  >
                    <Lock className="h-3 w-3" />
                    Personal
                  </button>
                </div>
              </div>
            </div>

            {!isEdit && allViews.length > 0 && (
              <label className="flex flex-col gap-1 font-medium">
                Copy filters &amp; sorts from (optional)
                <select
                  value={cloneId}
                  onChange={(e) => setCloneId(e.target.value)}
                  className="h-8 rounded-md border border-line bg-raised px-2 font-normal"
                >
                  <option value="">Start blank</option>
                  {allViews.map((v) => (
                    <option key={v.id} value={v.id}>
                      {v.name} ({v.view_type})
                    </option>
                  ))}
                </select>
              </label>
            )}

            <div className="flex flex-col gap-3 rounded-md border border-line-subtle bg-surface p-3">
              {viewType === "kanban" && (
                <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                  <label className="flex flex-col gap-1 font-medium">
                    Stack / group column *
                    <select
                      value={stackColumn}
                      onChange={(e) => setStackColumn(e.target.value)}
                      className="h-8 rounded-md border border-line bg-raised px-2 font-mono font-normal"
                    >
                      {cols.map((c) => (
                        <option key={c.name} value={c.name}>
                          {c.name} ({c.pg_type})
                        </option>
                      ))}
                    </select>
                  </label>
                  <label className="flex flex-col gap-1 font-medium">
                    Lane aggregate
                    <div className="flex gap-1.5">
                      <select
                        value={aggColumn}
                        onChange={(e) => setAggColumn(e.target.value)}
                        className="h-8 flex-1 rounded-md border border-line bg-raised px-2 font-mono font-normal"
                      >
                        <option value="">Count only</option>
                        {numericCols.map((c) => (
                          <option key={c.name} value={c.name}>
                            {c.name}
                          </option>
                        ))}
                      </select>
                      {aggColumn && (
                        <select
                          value={aggFn}
                          onChange={(e) => setAggFn(e.target.value as AggregateFn)}
                          className="h-8 w-20 rounded-md border border-line bg-raised px-1.5 font-mono font-normal"
                        >
                          <option value="sum">SUM</option>
                          <option value="avg">AVG</option>
                          <option value="min">MIN</option>
                          <option value="max">MAX</option>
                        </select>
                      )}
                    </div>
                  </label>
                </div>
              )}

              {viewType === "grid" && (
                <div className="grid grid-cols-2 gap-3">
                  <label className="flex flex-col gap-1 font-medium">
                    Group by column
                    <select
                      value={groupBy}
                      onChange={(e) => setGroupBy(e.target.value)}
                      className="h-8 rounded-md border border-line bg-raised px-2 font-mono font-normal"
                    >
                      <option value="">None</option>
                      {cols.map((c) => (
                        <option key={c.name} value={c.name}>
                          {c.name}
                        </option>
                      ))}
                    </select>
                  </label>
                  <label className="flex flex-col gap-1 font-medium">
                    Row height
                    <select
                      value={rowHeight}
                      onChange={(e) => setRowHeight(e.target.value as RowHeightMode)}
                      className="h-8 rounded-md border border-line bg-raised px-2 font-normal"
                    >
                      <option value="short">Short</option>
                      <option value="medium">Medium</option>
                      <option value="tall">Tall</option>
                      <option value="extra">Extra tall</option>
                    </select>
                  </label>
                </div>
              )}

              {viewType === "calendar" && (
                <div className="grid grid-cols-2 gap-3">
                  <label className="flex flex-col gap-1 font-medium">
                    Date column *
                    <select
                      value={dateColumn}
                      onChange={(e) => setDateColumn(e.target.value)}
                      className="h-8 rounded-md border border-line bg-raised px-2 font-mono font-normal"
                    >
                      {(dateCols.length > 0 ? dateCols : cols).map((c) => (
                        <option key={c.name} value={c.name}>
                          {c.name} ({c.pg_type})
                        </option>
                      ))}
                    </select>
                  </label>
                  <label className="flex flex-col gap-1 font-medium">
                    Event title column
                    <select
                      value={titleColumn}
                      onChange={(e) => setTitleColumn(e.target.value)}
                      className="h-8 rounded-md border border-line bg-raised px-2 font-mono font-normal"
                    >
                      {cols.map((c) => (
                        <option key={c.name} value={c.name}>
                          {c.name}
                        </option>
                      ))}
                    </select>
                  </label>
                </div>
              )}

              {viewType === "gallery" && (
                <div className="grid grid-cols-2 gap-3">
                  <label className="flex flex-col gap-1 font-medium">
                    Cover image column
                    <select
                      value={coverColumn}
                      onChange={(e) => setCoverColumn(e.target.value)}
                      className="h-8 rounded-md border border-line bg-raised px-2 font-mono font-normal"
                    >
                      <option value="">None (initials)</option>
                      {cols.map((c) => (
                        <option key={c.name} value={c.name}>
                          {c.name}
                        </option>
                      ))}
                    </select>
                  </label>
                  <label className="flex flex-col gap-1 font-medium">
                    Cover fit
                    <select
                      value={coverFit}
                      onChange={(e) => setCoverFit(e.target.value as "cover" | "contain")}
                      className="h-8 rounded-md border border-line bg-raised px-2 font-normal"
                    >
                      <option value="cover">Cover</option>
                      <option value="contain">Contain</option>
                    </select>
                  </label>
                </div>
              )}

              {viewType === "list" && (
                <div className="grid grid-cols-2 gap-3">
                  <label className="flex flex-col gap-1 font-medium">
                    Title column
                    <select
                      value={titleColumn}
                      onChange={(e) => setTitleColumn(e.target.value)}
                      className="h-8 rounded-md border border-line bg-raised px-2 font-mono font-normal"
                    >
                      {cols.map((c) => (
                        <option key={c.name} value={c.name}>
                          {c.name}
                        </option>
                      ))}
                    </select>
                  </label>
                  <label className="flex flex-col gap-1 font-medium">
                    Subtitle column
                    <select
                      value={subtitleColumn}
                      onChange={(e) => setSubtitleColumn(e.target.value)}
                      className="h-8 rounded-md border border-line bg-raised px-2 font-mono font-normal"
                    >
                      <option value="">None</option>
                      {cols.map((c) => (
                        <option key={c.name} value={c.name}>
                          {c.name}
                        </option>
                      ))}
                    </select>
                  </label>
                </div>
              )}

              {viewType === "form" && (
                <label className="flex flex-col gap-1 font-medium">
                  Form heading
                  <input
                    value={formHeading}
                    onChange={(e) => setFormHeading(e.target.value)}
                    className="h-8 rounded-md border border-line bg-raised px-2.5 font-normal"
                  />
                </label>
              )}

              <div className="flex flex-col gap-1.5">
                <span className="font-medium">Visible fields</span>
                <div className="grid grid-cols-2 gap-1.5">
                  {cols.map((c) => (
                    <label
                      key={c.name}
                      className="flex items-center gap-2 rounded border border-line-subtle bg-raised px-2 py-1 font-mono cursor-pointer"
                    >
                      <input
                        type="checkbox"
                        checked={!hiddenCols.has(c.name)}
                        onChange={() => toggleCol(c.name)}
                      />
                      <span className="truncate">{c.name}</span>
                    </label>
                  ))}
                </div>
              </div>
            </div>
          </div>

          <div className="flex flex-wrap items-center justify-between gap-2 border-t border-line-subtle px-4 py-3">
            <div className="flex items-center gap-1.5">
              {isEdit && (
                <>
                  <button
                    type="button"
                    disabled={busy}
                    onClick={async () => {
                      setBusy(true);
                      try {
                        await onDuplicate(existingView);
                        onClose();
                      } finally {
                        setBusy(false);
                      }
                    }}
                    className="inline-flex h-8 items-center gap-1 rounded-md border border-line bg-raised px-2.5 text-xs cursor-pointer"
                  >
                    <Copy className="h-3.5 w-3.5" />
                    Duplicate
                  </button>
                  {canDelete && (
                    <button
                      type="button"
                      disabled={busy}
                      onClick={async () => {
                        setBusy(true);
                        try {
                          await onDelete(existingView);
                          onClose();
                        } finally {
                          setBusy(false);
                        }
                      }}
                      className="inline-flex h-8 items-center gap-1 rounded-md bg-[var(--brv-error)] px-2.5 text-xs font-medium text-white cursor-pointer"
                    >
                      <Trash2 className="h-3.5 w-3.5" />
                      Delete
                    </button>
                  )}
                </>
              )}
            </div>
            <div className="flex items-center gap-2">
              <button
                type="button"
                onClick={onClose}
                className="h-8 rounded-md border border-line bg-raised px-3 text-xs cursor-pointer"
              >
                Cancel
              </button>
              <button
                type="submit"
                disabled={busy}
                className="inline-flex h-8 items-center gap-1.5 rounded-md bg-brand px-3 text-xs font-medium text-fg-on-brand hover:bg-brand-hover disabled:opacity-50 cursor-pointer"
              >
                <Check className="h-3.5 w-3.5" />
                {busy ? "Saving..." : isEdit ? "Save view" : "Create view"}
              </button>
            </div>
          </div>
        </form>
      </div>
    </div>
  );
}
