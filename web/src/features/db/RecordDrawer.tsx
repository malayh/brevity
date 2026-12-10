import { useEffect, useMemo, useState, type FormEvent } from "react";
import { useQuery } from "@tanstack/react-query";
import { Archive, FileCode, Link as LinkIcon, Save, Trash2, X } from "lucide-react";
import type { ColumnSchema, ForeignKeySchema, SchemaCatalog, TableSchema } from "../../lib/api";
import { useToast } from "../../lib/toast";
import { deleteRowByPkApi, insertRowsApi, patchRowByPkApi, queryTableApi } from "./api";
import { parseSurfaceRef } from "./CrossSurfaceModal";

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
    <div className="fixed inset-0 z-40 flex justify-end bg-black/55" onClick={onClose}>
      <aside
        className="flex h-full w-full max-w-lg flex-col border-l border-line bg-surface shadow-2xl"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="flex items-center justify-between border-b border-line-subtle px-4 py-3">
          <div className="min-w-0">
            <b className="text-sm">{isNew ? `New ${table.name} row` : `${table.name} record`}</b>
            {!canEdit && (
              <div className="text-[11px] text-[var(--brv-warn)]">
                Read-only: table has no primary key
              </div>
            )}
          </div>
          <button type="button" onClick={onClose} className="text-fg-muted hover:text-fg cursor-pointer">
            <X className="h-4 w-4" />
          </button>
        </div>

        <form onSubmit={handleSubmit} className="flex min-h-0 flex-1 flex-col overflow-hidden">
          <div className="flex flex-1 flex-col gap-3 overflow-y-auto p-4 text-xs">
            {table.columns.map((col) => {
              const val = draft[col.name] ?? "";
              const fk = fkByColumn.get(col.name);
              const presets = col.enum_values ?? col.check_values;
              const surfaceRef = parseSurfaceRef(val);
              const readOnly = !canEdit || col.is_generated || col.pg_type.startsWith("vector");

              return (
                <div key={col.name} className="flex flex-col gap-1">
                  <div className="flex items-center justify-between">
                    <label className="font-medium">
                      <span className="font-mono">{col.name}</span>
                      {!col.nullable && !col.has_default && !col.is_generated && (
                        <span className="ml-1 text-[var(--brv-error)]">*</span>
                      )}
                    </label>
                    <span className="font-mono text-[10px] text-fg-muted">
                      {col.is_primary_key ? "PK · " : ""}
                      {fk ? `FK → ${fk.ref_table} · ` : ""}
                      {col.pg_type}
                    </span>
                  </div>

                  {col.pg_type.startsWith("vector") ? (
                    <div className="flex items-center justify-between rounded-md border border-line-subtle bg-raised px-2.5 py-1.5 font-mono text-[11px] text-fg-muted">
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
                    <select
                      disabled={readOnly}
                      value={val}
                      onChange={(e) => setDraft((p) => ({ ...p, [col.name]: e.target.value }))}
                      className="h-8 rounded-md border border-line bg-raised px-2 font-mono outline-none focus:border-brand-border disabled:opacity-60"
                    >
                      {col.nullable && <option value="">NULL</option>}
                      {!col.nullable && val === "" && <option value="">Select...</option>}
                      {presets.map((opt) => (
                        <option key={opt} value={opt}>
                          {opt}
                        </option>
                      ))}
                    </select>
                  ) : /^bool/i.test(col.pg_type) ? (
                    <select
                      disabled={readOnly}
                      value={val}
                      onChange={(e) => setDraft((p) => ({ ...p, [col.name]: e.target.value }))}
                      className="h-8 rounded-md border border-line bg-raised px-2 font-mono disabled:opacity-60"
                    >
                      {col.nullable && <option value="">NULL</option>}
                      <option value="true">true</option>
                      <option value="false">false</option>
                    </select>
                  ) : /json/i.test(col.pg_type) ? (
                    <textarea
                      disabled={readOnly}
                      value={val}
                      onChange={(e) => setDraft((p) => ({ ...p, [col.name]: e.target.value }))}
                      placeholder='{"key": "value"}'
                      className="min-h-24 rounded-md border border-line bg-editor p-2 font-mono text-[11.5px] outline-none focus:border-brand-border disabled:opacity-60"
                    />
                  ) : (
                    <input
                      disabled={readOnly}
                      type={col.pg_type === "date" ? "date" : "text"}
                      value={val}
                      onChange={(e) => setDraft((p) => ({ ...p, [col.name]: e.target.value }))}
                      placeholder={col.has_default ? "Default generated" : col.nullable ? "NULL" : ""}
                      className="h-8 rounded-md border border-line bg-raised px-2.5 font-mono outline-none focus:border-brand-border disabled:opacity-60"
                    />
                  )}

                  {surfaceRef && (
                    <button
                      type="button"
                      onClick={() => onOpenSurfaceRef(surfaceRef.raw)}
                      className="inline-flex w-fit items-center gap-1 rounded bg-brand-subtle px-2 py-0.5 font-mono text-[11px] text-brand-fg ring-1 ring-inset ring-brand-border hover:brightness-110 cursor-pointer"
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

          <div className="flex items-center justify-between border-t border-line-subtle px-4 py-3">
            <div>
              {!isNew && canEdit && (
                <button
                  type="button"
                  disabled={saving}
                  onClick={() => void handleDelete()}
                  className="inline-flex h-8 items-center gap-1 rounded-md bg-[var(--brv-error)] px-3 text-xs font-medium text-white disabled:opacity-50 cursor-pointer"
                >
                  <Trash2 className="h-3.5 w-3.5" />
                  Delete
                </button>
              )}
            </div>
            <div className="flex items-center gap-2">
              <button
                type="button"
                onClick={onClose}
                className="h-8 rounded-md border border-line bg-raised px-3 text-xs cursor-pointer"
              >
                Close
              </button>
              {canEdit && (
                <button
                  type="submit"
                  disabled={saving}
                  className="inline-flex h-8 items-center gap-1.5 rounded-md bg-brand px-3 text-xs font-medium text-fg-on-brand hover:bg-brand-hover disabled:opacity-50 cursor-pointer"
                >
                  <Save className="h-3.5 w-3.5" />
                  {saving ? "Saving..." : isNew ? "Create row" : "Save record"}
                </button>
              )}
            </div>
          </div>
        </form>
      </aside>
    </div>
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
    <select
      disabled={disabled}
      value={value}
      onChange={(e) => onChange(e.target.value)}
      className="h-8 rounded-md border border-line bg-raised px-2 font-mono text-xs outline-none focus:border-brand-border disabled:opacity-60"
    >
      <option value="">Select {fk.ref_table}...</option>
      {value && !rows.some((r) => String(r[refCol] ?? "") === value) && (
        <option value={value}>{value}</option>
      )}
      {rows.map((r) => {
        const key = String(r[refCol] ?? "");
        return (
          <option key={key} value={key}>
            {labelFor(r)}
          </option>
        );
      })}
    </select>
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
    <div className="rounded-md border border-line-subtle bg-raised p-2.5">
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
