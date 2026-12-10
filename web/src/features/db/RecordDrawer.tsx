import { useEffect, useMemo, useState, type FormEvent } from "react";
import { useQuery } from "@tanstack/react-query";
import { Archive, FileCode, Link as LinkIcon, Save, Trash2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import {
  Sheet,
  SheetContent,
  SheetDescription,
  SheetFooter,
  SheetHeader,
  SheetTitle,
} from "@/components/ui/sheet";
import { Textarea } from "@/components/ui/textarea";
import type { ColumnSchema, ForeignKeySchema, SchemaCatalog, TableSchema } from "@/lib/api";
import { useToast } from "@/lib/toast";
import { deleteRowByPkApi, insertRowsApi, patchRowByPkApi, queryTableApi } from "./api";
import { parseSurfaceRef } from "./CrossSurfaceModal";

const NONE = "__none__";

export function coerceColumnValue(raw: string, col: ColumnSchema): unknown {
  if (raw === "") {
    return col.nullable ? null : "";
  }
  if (/^bool/i.test(col.pg_type)) {
    return raw === "true";
  }
  if (/int|smallint|bigint|numeric|real|double|decimal/i.test(col.pg_type)) {
    const n = Number(raw);
    return Number.isNaN(n) ? raw : n;
  }
  if (/json/i.test(col.pg_type)) {
    return JSON.parse(raw);
  }
  if (col.pg_type.endsWith("[]")) {
    return raw
      .split(",")
      .map((s) => s.trim())
      .filter(Boolean);
  }
  return raw;
}

export function formatCellForInput(val: unknown, col: ColumnSchema): string {
  if (val === null || val === undefined) return "";
  if (/json/i.test(col.pg_type) && typeof val === "object") {
    return JSON.stringify(val, null, 2);
  }
  if (Array.isArray(val)) return val.join(", ");
  return String(val);
}

export function RecordDrawer({
  tenant,
  app,
  catalog,
  table,
  row,
  isNew,
  onClose,
  onChanged,
  onOpenSurfaceRef,
}: {
  tenant: string;
  app: string;
  catalog: SchemaCatalog;
  table: TableSchema;
  row: Record<string, unknown> | null;
  isNew: boolean;
  onClose: () => void;
  onChanged: () => void;
  onOpenSurfaceRef: (ref: string) => void;
}) {
  const toast = useToast();
  const canEdit = isNew || table.primary_key.length > 0;
  const [draft, setDraft] = useState<Record<string, string>>({});
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    const init: Record<string, string> = {};
    for (const col of table.columns) {
      init[col.name] = row ? formatCellForInput(row[col.name], col) : "";
    }
    setDraft(init);
  }, [row, table]);

  const fkByColumn = useMemo(() => {
    const map = new Map<string, ForeignKeySchema>();
    for (const fk of table.foreign_keys) {
      if (fk.columns.length === 1) map.set(fk.columns[0], fk);
    }
    return map;
  }, [table.foreign_keys]);

  const inboundFks = useMemo(() => {
    if (isNew || !row || table.primary_key.length !== 1) return [];
    const pkCol = table.primary_key[0];
    const pkVal = row[pkCol];
    if (pkVal === null || pkVal === undefined) return [];
    const out: Array<{ childTable: TableSchema; fkCol: string; pkVal: unknown }> = [];
    for (const t of catalog.tables) {
      for (const fk of t.foreign_keys) {
        if (fk.ref_table === table.name && fk.columns.length === 1 && fk.ref_columns[0] === pkCol) {
          out.push({ childTable: t, fkCol: fk.columns[0], pkVal });
        }
      }
    }
    return out;
  }, [catalog.tables, table, row, isNew]);

  const handleSubmit = async (e: FormEvent) => {
    e.preventDefault();
    if (!canEdit) return;
    setSaving(true);
    try {
      const payload: Record<string, unknown> = {};
      for (const col of table.columns) {
        if (col.is_generated || col.pg_type.startsWith("vector")) continue;
        const valStr = draft[col.name] ?? "";
        if (isNew) {
          if (valStr === "" && (col.has_default || col.nullable)) continue;
          payload[col.name] = coerceColumnValue(valStr, col);
        } else if (row) {
          const origStr = formatCellForInput(row[col.name], col);
          if (valStr !== origStr) {
            payload[col.name] = coerceColumnValue(valStr, col);
          }
        }
      }

      if (isNew) {
        await insertRowsApi(tenant, app, table.name, payload);
        toast.push(`Inserted row into ${table.name}`);
      } else if (row) {
        if (Object.keys(payload).length === 0) {
          onClose();
          return;
        }
        const pkMap: Record<string, unknown> = {};
        for (const pk of table.primary_key) pkMap[pk] = row[pk];
        await patchRowByPkApi(tenant, app, table.name, pkMap, payload);
        toast.push(`Updated ${table.name} record`);
      }
      onChanged();
      onClose();
    } catch (err) {
      toast.push(err instanceof Error ? err.message : "Save failed", "error");
    } finally {
      setSaving(false);
    }
  };

  const handleDelete = async () => {
    if (isNew || !row || table.primary_key.length === 0) return;
    setSaving(true);
    try {
      const pkMap: Record<string, unknown> = {};
      for (const pk of table.primary_key) pkMap[pk] = row[pk];
      await deleteRowByPkApi(tenant, app, table.name, pkMap);
      toast.push("Deleted record");
      onChanged();
      onClose();
    } catch (err) {
      toast.push(err instanceof Error ? err.message : "Delete failed", "error");
    } finally {
      setSaving(false);
    }
  };

  return (
    <Sheet open onOpenChange={(open) => !open && onClose()}>
      <SheetContent side="right">
        <SheetHeader>
          <SheetTitle>{isNew ? `New ${table.name} row` : `${table.name} record`}</SheetTitle>
          {!canEdit && (
            <SheetDescription className="text-warn">
              Read-only: table has no primary key
            </SheetDescription>
          )}
        </SheetHeader>

        <form onSubmit={handleSubmit} className="flex min-h-0 flex-1 flex-col overflow-hidden">
          <div className="flex flex-1 flex-col gap-3.5 overflow-y-auto p-4 text-xs">
            {table.columns.map((col) => {
              const val = draft[col.name] ?? "";
              const fk = fkByColumn.get(col.name);
              const presets = col.enum_values ?? col.check_values;
              const surfaceRef = parseSurfaceRef(val);
              const readOnly = !canEdit || col.is_generated || col.pg_type.startsWith("vector");

              return (
                <div key={col.name} className="flex flex-col gap-1.5">
                  <div className="flex items-center justify-between gap-2">
                    <Label className="font-mono">
                      {col.name}
                      {!col.nullable && !col.has_default && !col.is_generated && (
                        <span className="ml-1 text-error">*</span>
                      )}
                    </Label>
                    <span className="font-mono text-[10px] text-fg-muted">
                      {col.is_primary_key ? "PK · " : ""}
                      {fk ? `FK → ${fk.ref_table} · ` : ""}
                      {col.pg_type}
                    </span>
                  </div>

                  {col.pg_type.startsWith("vector") ? (
                    <div className="flex items-center justify-between rounded-[6px] border border-line-subtle bg-raised px-2.5 py-1.5 font-mono text-[11px] text-fg-muted">
                      <span>{val ? `${col.pg_type} (set)` : "NULL"}</span>
                    </div>
                  ) : fk ? (
                    <FkPicker
                      tenant={tenant}
                      app={app}
                      fk={fk}
                      value={val}
                      disabled={readOnly}
                      onChange={(next) => setDraft((p) => ({ ...p, [col.name]: next }))}
                    />
                  ) : presets && presets.length > 0 ? (
                    <Select
                      disabled={readOnly}
                      value={val || NONE}
                      onValueChange={(v) => setDraft((p) => ({ ...p, [col.name]: v === NONE ? "" : v }))}
                    >
                      <SelectTrigger uiSize="default" className="font-mono">
                        <SelectValue placeholder={col.nullable ? "NULL" : "Select..."} />
                      </SelectTrigger>
                      <SelectContent>
                        {(col.nullable || val === "") && (
                          <SelectItem value={NONE}>{col.nullable ? "NULL" : "Select..."}</SelectItem>
                        )}
                        {presets.map((opt) => (
                          <SelectItem key={opt} value={opt} className="font-mono">
                            {opt}
                          </SelectItem>
                        ))}
                      </SelectContent>
                    </Select>
                  ) : /^bool/i.test(col.pg_type) ? (
                    <Select
                      disabled={readOnly}
                      value={val || NONE}
                      onValueChange={(v) => setDraft((p) => ({ ...p, [col.name]: v === NONE ? "" : v }))}
                    >
                      <SelectTrigger uiSize="default" className="font-mono">
                        <SelectValue placeholder="NULL" />
                      </SelectTrigger>
                      <SelectContent>
                        {col.nullable && <SelectItem value={NONE}>NULL</SelectItem>}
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
                      disabled={readOnly}
                      value={val}
                      onChange={(e) => setDraft((p) => ({ ...p, [col.name]: e.target.value }))}
                      placeholder='{"key": "value"}'
                      className="min-h-24 bg-editor font-mono text-[11.5px]"
                    />
                  ) : (
                    <Input
                      disabled={readOnly}
                      type={col.pg_type === "date" ? "date" : "text"}
                      value={val}
                      onChange={(e) => setDraft((p) => ({ ...p, [col.name]: e.target.value }))}
                      placeholder={col.has_default ? "Default generated" : col.nullable ? "NULL" : ""}
                      className="font-mono text-xs"
                    />
                  )}

                  {surfaceRef && (
                    <button
                      type="button"
                      onClick={() => onOpenSurfaceRef(surfaceRef.raw)}
                      className="inline-flex w-fit cursor-pointer items-center gap-1 rounded-[6px] bg-brand-subtle px-2 py-0.5 font-mono text-[11px] text-brand-fg ring-1 ring-inset ring-brand-border hover:brightness-110"
                    >
                      {surfaceRef.surface === "blob" ? (
                        <Archive className="h-3 w-3" />
                      ) : (
                        <FileCode className="h-3 w-3" />
                      )}
                      Preview {surfaceRef.raw}
                    </button>
                  )}
                </div>
              );
            })}

            {inboundFks.length > 0 && (
              <div className="mt-2 flex flex-col gap-2 border-t border-line-subtle pt-3">
                <div className="flex items-center gap-1.5 font-semibold text-fg">
                  <LinkIcon className="h-3.5 w-3.5 text-brand-fg" />
                  <span>Linked child records</span>
                </div>
                {inboundFks.map((item) => (
                  <InboundFkSection
                    key={`${item.childTable.name}:${item.fkCol}`}
                    tenant={tenant}
                    app={app}
                    childTable={item.childTable}
                    fkCol={item.fkCol}
                    pkVal={item.pkVal}
                  />
                ))}
              </div>
            )}
          </div>

          <SheetFooter>
            <div>
              {!isNew && canEdit && (
                <Button
                  variant="destructive"
                  size="default"
                  disabled={saving}
                  onClick={() => void handleDelete()}
                >
                  <Trash2 />
                  Delete
                </Button>
              )}
            </div>
            <div className="flex items-center gap-2">
              <Button variant="secondary" size="default" onClick={onClose}>
                Close
              </Button>
              {canEdit && (
                <Button type="submit" variant="default" size="default" disabled={saving}>
                  <Save />
                  {saving ? "Saving..." : isNew ? "Create row" : "Save record"}
                </Button>
              )}
            </div>
          </SheetFooter>
        </form>
      </SheetContent>
    </Sheet>
  );
}

function FkPicker({
  tenant,
  app,
  fk,
  value,
  disabled,
  onChange,
}: {
  tenant: string;
  app: string;
  fk: ForeignKeySchema;
  value: string;
  disabled: boolean;
  onChange: (next: string) => void;
}) {
  const refCol = fk.ref_columns[0] || "id";
  const refQuery = useQuery({
    queryKey: ["db", "fk-options", tenant, app, fk.ref_table],
    queryFn: () => queryTableApi(tenant, app, fk.ref_table, { limit: 100 }),
    enabled: Boolean(tenant && app && fk.ref_table),
  });
  const rows = refQuery.data?.rows ?? [];

  const labelFor = (r: Record<string, unknown>) => {
    const id = String(r[refCol] ?? "");
    const candidate = Object.entries(r).find(
      ([k, v]) => k !== refCol && typeof v === "string" && v.length > 0 && v.length < 60,
    );
    return candidate ? `${String(candidate[1])} (${id.slice(0, 8)})` : id;
  };

  return (
    <Select
      disabled={disabled}
      value={value || NONE}
      onValueChange={(v) => onChange(v === NONE ? "" : v)}
    >
      <SelectTrigger uiSize="default" className="font-mono text-xs">
        <SelectValue placeholder={`Select ${fk.ref_table}...`} />
      </SelectTrigger>
      <SelectContent>
        <SelectItem value={NONE}>Select {fk.ref_table}...</SelectItem>
        {value && !rows.some((r) => String(r[refCol] ?? "") === value) && (
          <SelectItem value={value} className="font-mono">
            {value}
          </SelectItem>
        )}
        {rows.map((r) => {
          const key = String(r[refCol] ?? "");
          return (
            <SelectItem key={key} value={key} className="font-mono">
              {labelFor(r)}
            </SelectItem>
          );
        })}
      </SelectContent>
    </Select>
  );
}

function InboundFkSection({
  tenant,
  app,
  childTable,
  fkCol,
  pkVal,
}: {
  tenant: string;
  app: string;
  childTable: TableSchema;
  fkCol: string;
  pkVal: unknown;
}) {
  const q = useQuery({
    queryKey: ["db", "inbound-fk", tenant, app, childTable.name, fkCol, String(pkVal)],
    queryFn: () =>
      queryTableApi(tenant, app, childTable.name, {
        filter: { op: "and", conditions: [{ column: fkCol, op: "eq", value: pkVal }] },
        limit: 20,
        include_total: true,
      }),
  });
  const rows = q.data?.rows ?? [];
  const previewCols = childTable.columns
    .filter((c) => c.name !== fkCol && !c.is_primary_key && !c.pg_type.startsWith("vector"))
    .slice(0, 3);

  return (
    <div className="rounded-[6px] border border-line-subtle bg-raised p-2.5">
      <div className="mb-1.5 flex items-center justify-between font-mono text-[11px]">
        <span className="font-semibold">{childTable.name}</span>
        <span className="text-fg-muted">{q.data?.total ?? rows.length} rows</span>
      </div>
      {rows.length === 0 ? (
        <div className="text-[11px] text-fg-muted">No related rows</div>
      ) : (
        <div className="flex flex-col gap-1">
          {rows.map((r, idx) => (
            <div
              key={idx}
              className="flex items-center justify-between gap-2 rounded bg-surface px-2 py-1 text-[11px]"
            >
              {previewCols.map((c) => (
                <span key={c.name} className="truncate font-mono">
                  {String(r[c.name] ?? "—")}
                </span>
              ))}
            </div>
          ))}
        </div>
      )}
    </div>
  );
}
