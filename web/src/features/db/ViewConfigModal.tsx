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
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import {
  Dialog,
  DialogContent,
  DialogDescription,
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
import { Tabs, TabsList, TabsTrigger } from "@/components/ui/tabs";
import type { TableSchema } from "@/lib/api";
import { useToast } from "@/lib/toast";
import { cn } from "@/lib/utils";
import type {
  AggregateFn,
  RowHeightMode,
  UiViewRecord,
  ViewConfig,
  ViewType,
  ViewVisibility,
} from "./types";

const NONE = "__none__";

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
  const [visibility, setVisibility] = useState<ViewVisibility>(
    isEdit ? existingView.visibility : "shared",
  );
  const [cloneId, setCloneId] = useState("");
  const [stackColumn, setStackColumn] = useState(existingView?.config.kanban?.stackColumn || catCol);
  const [aggColumn, setAggColumn] = useState(
    existingView?.config.kanban?.aggregateColumn || numericCols[0]?.name || "",
  );
  const [aggFn, setAggFn] = useState<AggregateFn>(existingView?.config.kanban?.aggregateFn || "sum");
  const [groupBy, setGroupBy] = useState(existingView?.config.groupBy || "");
  const [rowHeight, setRowHeight] = useState<RowHeightMode>(
    existingView?.config.rowHeight || "medium",
  );
  const [dateColumn, setDateColumn] = useState(
    existingView?.config.calendar?.dateColumn || dateCols[0]?.name || cols[0]?.name || "",
  );
  const [coverColumn, setCoverColumn] = useState(existingView?.config.gallery?.coverColumn || "");
  const [coverFit, setCoverFit] = useState<"cover" | "contain">(
    existingView?.config.gallery?.coverFit || "cover",
  );
  const [titleColumn, setTitleColumn] = useState(
    existingView?.config.list?.titleColumn ||
      existingView?.config.gallery?.titleColumn ||
      existingView?.config.calendar?.titleColumn ||
      cols.find((c) => !c.is_primary_key && c.pg_type === "text")?.name ||
      cols[0]?.name ||
      "",
  );
  const [subtitleColumn, setSubtitleColumn] = useState(
    existingView?.config.list?.subtitleColumn || "",
  );
  const [formHeading, setFormHeading] = useState(
    existingView?.config.form?.heading || `New ${table.name} record`,
  );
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
                badgeColumns: visibleCols
                  .filter((c) => c !== titleColumn && c !== subtitleColumn)
                  .slice(0, 3),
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
    <Dialog open onOpenChange={(open) => !open && onClose()}>
      <DialogContent className="max-w-xl">
        <DialogHeader>
          <DialogTitle>
            {isEdit ? `Configure view · ${existingView.name}` : `Create view on ${table.name}`}
          </DialogTitle>
          <DialogDescription>Persisted per tenant in brevity_control</DialogDescription>
        </DialogHeader>

        <form onSubmit={handleSubmit} className="flex min-h-0 flex-1 flex-col overflow-hidden">
          <div className="flex flex-1 flex-col gap-3.5 overflow-y-auto p-4 text-xs">
            {!isEdit && (
              <div className="flex flex-col gap-1.5">
                <Label>View type</Label>
                <div className="grid grid-cols-2 gap-2 sm:grid-cols-3">
                  {VIEW_TYPES.map((vt) => (
                    <button
                      key={vt.type}
                      type="button"
                      onClick={() => {
                        setViewType(vt.type);
                        if (!nameTouched) setName(`${table.name} ${vt.label.toLowerCase()}`);
                      }}
                      className={cn(
                        "flex cursor-pointer flex-col items-start gap-1 rounded-[6px] border p-2.5 text-left transition-colors",
                        viewType === vt.type
                          ? "border-brand bg-selected ring-1 ring-inset ring-brand-border"
                          : "border-line bg-raised hover:border-line-strong",
                      )}
                    >
                      <span className="inline-flex items-center gap-1.5 font-semibold text-fg">
                        {vt.icon}
                        {vt.label}
                      </span>
                      <span className="text-[11px] leading-[14px] text-fg-muted">{vt.desc}</span>
                    </button>
                  ))}
                </div>
              </div>
            )}

            <div className="grid grid-cols-1 gap-3 sm:grid-cols-[1fr_auto]">
              <div className="flex flex-col gap-1.5">
                <Label htmlFor="view-name">View name *</Label>
                <Input
                  id="view-name"
                  required
                  value={name}
                  onChange={(e) => {
                    setName(e.target.value);
                    setNameTouched(true);
                  }}
                />
              </div>

              <div className="flex flex-col gap-1.5">
                <Label>Visibility</Label>
                <Tabs
                  value={visibility}
                  onValueChange={(v) => setVisibility(v as ViewVisibility)}
                >
                  <TabsList className="h-8">
                    <TabsTrigger value="shared" className="h-7">
                      <Users className="h-3 w-3" />
                      Shared
                    </TabsTrigger>
                    <TabsTrigger value="personal" className="h-7">
                      <Lock className="h-3 w-3" />
                      Personal
                    </TabsTrigger>
                  </TabsList>
                </Tabs>
              </div>
            </div>

            {!isEdit && allViews.length > 0 && (
              <div className="flex flex-col gap-1.5">
                <Label>Copy filters &amp; sorts from (optional)</Label>
                <Select
                  value={cloneId || NONE}
                  onValueChange={(v) => setCloneId(v === NONE ? "" : v)}
                >
                  <SelectTrigger uiSize="default">
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    <SelectItem value={NONE}>Start blank</SelectItem>
                    {allViews.map((v) => (
                      <SelectItem key={v.id} value={v.id}>
                        {v.name} ({v.view_type})
                      </SelectItem>
                    ))}
                  </SelectContent>
                </Select>
              </div>
            )}

            <div className="flex flex-col gap-3 rounded-[6px] border border-line-subtle bg-surface p-3">
              {viewType === "kanban" && (
                <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                  <div className="flex flex-col gap-1.5">
                    <Label>Stack / group column *</Label>
                    <Select value={stackColumn} onValueChange={setStackColumn}>
                      <SelectTrigger uiSize="default" className="font-mono text-xs">
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent>
                        {cols.map((c) => (
                          <SelectItem key={c.name} value={c.name} className="font-mono">
                            {c.name} ({c.pg_type})
                          </SelectItem>
                        ))}
                      </SelectContent>
                    </Select>
                  </div>
                  <div className="flex flex-col gap-1.5">
                    <Label>Lane aggregate</Label>
                    <div className="flex gap-1.5">
                      <Select
                        value={aggColumn || NONE}
                        onValueChange={(v) => setAggColumn(v === NONE ? "" : v)}
                      >
                        <SelectTrigger uiSize="default" className="flex-1 font-mono text-xs">
                          <SelectValue />
                        </SelectTrigger>
                        <SelectContent>
                          <SelectItem value={NONE}>Count only</SelectItem>
                          {numericCols.map((c) => (
                            <SelectItem key={c.name} value={c.name} className="font-mono">
                              {c.name}
                            </SelectItem>
                          ))}
                        </SelectContent>
                      </Select>
                      {aggColumn && (
                        <Select value={aggFn} onValueChange={(v) => setAggFn(v as AggregateFn)}>
                          <SelectTrigger uiSize="default" className="w-24 font-mono text-xs">
                            <SelectValue />
                          </SelectTrigger>
                          <SelectContent>
                            <SelectItem value="sum">SUM</SelectItem>
                            <SelectItem value="avg">AVG</SelectItem>
                            <SelectItem value="min">MIN</SelectItem>
                            <SelectItem value="max">MAX</SelectItem>
                          </SelectContent>
                        </Select>
                      )}
                    </div>
                  </div>
                </div>
              )}

              {viewType === "grid" && (
                <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                  <div className="flex flex-col gap-1.5">
                    <Label>Group by column</Label>
                    <Select
                      value={groupBy || NONE}
                      onValueChange={(v) => setGroupBy(v === NONE ? "" : v)}
                    >
                      <SelectTrigger uiSize="default" className="font-mono text-xs">
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent>
                        <SelectItem value={NONE}>None</SelectItem>
                        {cols.map((c) => (
                          <SelectItem key={c.name} value={c.name} className="font-mono">
                            {c.name}
                          </SelectItem>
                        ))}
                      </SelectContent>
                    </Select>
                  </div>
                  <div className="flex flex-col gap-1.5">
                    <Label>Row height</Label>
                    <Select
                      value={rowHeight}
                      onValueChange={(v) => setRowHeight(v as RowHeightMode)}
                    >
                      <SelectTrigger uiSize="default">
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent>
                        <SelectItem value="short">Short</SelectItem>
                        <SelectItem value="medium">Medium</SelectItem>
                        <SelectItem value="tall">Tall</SelectItem>
                        <SelectItem value="extra">Extra tall</SelectItem>
                      </SelectContent>
                    </Select>
                  </div>
                </div>
              )}

              {viewType === "calendar" && (
                <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                  <div className="flex flex-col gap-1.5">
                    <Label>Date column *</Label>
                    <Select value={dateColumn} onValueChange={setDateColumn}>
                      <SelectTrigger uiSize="default" className="font-mono text-xs">
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent>
                        {(dateCols.length > 0 ? dateCols : cols).map((c) => (
                          <SelectItem key={c.name} value={c.name} className="font-mono">
                            {c.name} ({c.pg_type})
                          </SelectItem>
                        ))}
                      </SelectContent>
                    </Select>
                  </div>
                  <div className="flex flex-col gap-1.5">
                    <Label>Event title column</Label>
                    <Select value={titleColumn} onValueChange={setTitleColumn}>
                      <SelectTrigger uiSize="default" className="font-mono text-xs">
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent>
                        {cols.map((c) => (
                          <SelectItem key={c.name} value={c.name} className="font-mono">
                            {c.name}
                          </SelectItem>
                        ))}
                      </SelectContent>
                    </Select>
                  </div>
                </div>
              )}

              {viewType === "gallery" && (
                <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                  <div className="flex flex-col gap-1.5">
                    <Label>Cover image column</Label>
                    <Select
                      value={coverColumn || NONE}
                      onValueChange={(v) => setCoverColumn(v === NONE ? "" : v)}
                    >
                      <SelectTrigger uiSize="default" className="font-mono text-xs">
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent>
                        <SelectItem value={NONE}>None (initials)</SelectItem>
                        {cols.map((c) => (
                          <SelectItem key={c.name} value={c.name} className="font-mono">
                            {c.name}
                          </SelectItem>
                        ))}
                      </SelectContent>
                    </Select>
                  </div>
                  <div className="flex flex-col gap-1.5">
                    <Label>Cover fit</Label>
                    <Select
                      value={coverFit}
                      onValueChange={(v) => setCoverFit(v as "cover" | "contain")}
                    >
                      <SelectTrigger uiSize="default">
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent>
                        <SelectItem value="cover">Cover</SelectItem>
                        <SelectItem value="contain">Contain</SelectItem>
                      </SelectContent>
                    </Select>
                  </div>
                </div>
              )}

              {viewType === "list" && (
                <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                  <div className="flex flex-col gap-1.5">
                    <Label>Title column</Label>
                    <Select value={titleColumn} onValueChange={setTitleColumn}>
                      <SelectTrigger uiSize="default" className="font-mono text-xs">
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent>
                        {cols.map((c) => (
                          <SelectItem key={c.name} value={c.name} className="font-mono">
                            {c.name}
                          </SelectItem>
                        ))}
                      </SelectContent>
                    </Select>
                  </div>
                  <div className="flex flex-col gap-1.5">
                    <Label>Subtitle column</Label>
                    <Select
                      value={subtitleColumn || NONE}
                      onValueChange={(v) => setSubtitleColumn(v === NONE ? "" : v)}
                    >
                      <SelectTrigger uiSize="default" className="font-mono text-xs">
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent>
                        <SelectItem value={NONE}>None</SelectItem>
                        {cols.map((c) => (
                          <SelectItem key={c.name} value={c.name} className="font-mono">
                            {c.name}
                          </SelectItem>
                        ))}
                      </SelectContent>
                    </Select>
                  </div>
                </div>
              )}

              {viewType === "form" && (
                <div className="flex flex-col gap-1.5">
                  <Label htmlFor="view-form-heading">Form heading</Label>
                  <Input
                    id="view-form-heading"
                    value={formHeading}
                    onChange={(e) => setFormHeading(e.target.value)}
                  />
                </div>
              )}

              <div className="flex flex-col gap-1.5">
                <Label>Visible fields</Label>
                <div className="grid grid-cols-1 gap-1.5 sm:grid-cols-2">
                  {cols.map((c) => (
                    <label
                      key={c.name}
                      className="flex cursor-pointer items-center gap-2 rounded-[5px] border border-line-subtle bg-raised px-2 py-1.5 font-mono"
                    >
                      <Checkbox
                        checked={!hiddenCols.has(c.name)}
                        onCheckedChange={() => toggleCol(c.name)}
                      />
                      <span className="truncate">{c.name}</span>
                    </label>
                  ))}
                </div>
              </div>
            </div>
          </div>

          <DialogFooter className="flex-wrap justify-between">
            <div className="flex items-center gap-1.5">
              {isEdit && (
                <>
                  <Button
                    variant="secondary"
                    size="default"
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
                  >
                    <Copy />
                    Duplicate
                  </Button>
                  {canDelete && (
                    <Button
                      variant="destructive"
                      size="default"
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
                    >
                      <Trash2 />
                      Delete
                    </Button>
                  )}
                </>
              )}
            </div>
            <div className="flex items-center gap-2">
              <Button variant="secondary" size="default" onClick={onClose}>
                Cancel
              </Button>
              <Button type="submit" variant="default" size="default" disabled={busy}>
                <Check />
                {busy ? "Saving..." : isEdit ? "Save view" : "Create view"}
              </Button>
            </div>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
