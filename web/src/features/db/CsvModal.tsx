import { useState } from "react";
import Papa from "papaparse";
import { Upload, X } from "lucide-react";
import type { TableSchema } from "../../lib/api";
import { useToast } from "../../lib/toast";
import { insertRowsApi } from "./api";

export function exportRowsCsv(tableName: string, columns: string[], rows: Record<string, unknown>[]) {
  const normalized = rows.map((r) => {
    const out: Record<string, unknown> = {};
    for (const c of columns) {
      const v = r[c];
      out[c] = v !== null && typeof v === "object" ? JSON.stringify(v) : v ?? "";
    }
    return out;
  });
  const csv = Papa.unparse(normalized, { columns });
  triggerDownload(csv, `${tableName}.csv`, "text/csv;charset=utf-8;");
}

export function exportRowsJson(tableName: string, rows: Record<string, unknown>[]) {
  triggerDownload(JSON.stringify(rows, null, 2), `${tableName}.json`, "application/json");
}

function triggerDownload(content: string, filename: string, mime: string) {
  const blob = new Blob([content], { type: mime });
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = filename;
  a.click();
  URL.revokeObjectURL(url);
}

export function ImportModal({
  tenant,
  app,
  table,
  onClose,
  onImported,
}: {
  tenant: string;
  app: string;
  table: TableSchema;
  onClose: () => void;
  onImported: () => void;
}) {
  const toast = useToast();
  const [sourceCols, setSourceCols] = useState<string[]>([]);
  const [parsedRows, setParsedRows] = useState<Record<string, unknown>[]>([]);
  const [mapping, setMapping] = useState<Record<string, string>>({});
  const [busy, setBusy] = useState(false);

  const tableColNames = table.columns.filter((c) => !c.is_generated).map((c) => c.name);

  const handleFile = async (file: File) => {
    const text = await file.text();
    let rows: Record<string, unknown>[] = [];
    if (file.name.toLowerCase().endsWith(".json")) {
      const parsed = JSON.parse(text);
      rows = Array.isArray(parsed) ? parsed : [parsed];
    } else {
      const res = Papa.parse<Record<string, unknown>>(text, { header: true, skipEmptyLines: true });
      rows = res.data;
    }
    if (rows.length === 0) {
      toast.push("File contains no rows", "warn");
      return;
    }
    const keys = Object.keys(rows[0]);
    const initialMap: Record<string, string> = {};
    for (const k of keys) {
      const match = tableColNames.find((c) => c.toLowerCase() === k.toLowerCase());
      initialMap[k] = match || "";
    }
    setSourceCols(keys);
    setParsedRows(rows);
    setMapping(initialMap);
  };

  const handleImport = async () => {
    const mapped = parsedRows.map((row) => {
      const rec: Record<string, unknown> = {};
      for (const [src, dst] of Object.entries(mapping)) {
        if (!dst) continue;
        const val = row[src];
        if (val === "" || val === undefined) continue;
        const col = table.columns.find((c) => c.name === dst);
        if (col && /json/i.test(col.pg_type) && typeof val === "string") {
          try {
            rec[dst] = JSON.parse(val);
            continue;
          } catch {
            rec[dst] = val;
            continue;
          }
        }
        rec[dst] = val;
      }
      return rec;
    });

    setBusy(true);
    try {
      await insertRowsApi(tenant, app, table.name, mapped);
      toast.push(`Imported ${mapped.length} rows into ${table.name}`);
      onImported();
      onClose();
    } catch (err) {
      toast.push(err instanceof Error ? err.message : "Import failed", "error");
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="fixed inset-0 z-50 grid place-items-center bg-black/60 p-4" onClick={onClose}>
      <div
        className="flex max-h-[85vh] w-full max-w-xl flex-col overflow-hidden rounded-lg border border-line bg-overlay shadow-2xl"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="flex items-center justify-between border-b border-line-subtle px-4 py-3">
          <b className="text-sm">Import CSV / JSON into {table.name}</b>
          <button type="button" onClick={onClose} className="text-fg-muted hover:text-fg cursor-pointer">
            <X className="h-4 w-4" />
          </button>
        </div>

        <div className="flex flex-1 flex-col gap-3 overflow-y-auto p-4 text-xs">
          <label className="flex cursor-pointer flex-col items-center gap-1.5 rounded-md border border-dashed border-line-strong bg-raised p-5 text-center hover:border-brand-border">
            <Upload className="h-5 w-5 text-brand-fg" />
            <span className="font-medium">Choose a .csv or .json file</span>
            <input
              type="file"
              accept=".csv,.json"
              className="hidden"
              onChange={(e) => {
                const f = e.target.files?.[0];
                if (f) void handleFile(f);
              }}
            />
          </label>

          {sourceCols.length > 0 && (
            <>
              <div className="font-medium">
                Map columns ({parsedRows.length} rows ready)
              </div>
              <div className="flex flex-col gap-1.5">
                {sourceCols.map((src) => (
                  <div key={src} className="grid grid-cols-[1fr_24px_1fr] items-center gap-2">
                    <span className="truncate rounded border border-line-subtle bg-raised px-2 py-1 font-mono">
                      {src}
                    </span>
                    <span className="text-center text-fg-muted">→</span>
                    <select
                      value={mapping[src] || ""}
                      onChange={(e) => setMapping((prev) => ({ ...prev, [src]: e.target.value }))}
                      className="h-7 rounded border border-line bg-raised px-2 font-mono"
                    >
                      <option value="">Skip column</option>
                      {tableColNames.map((c) => (
                        <option key={c} value={c}>
                          {c}
                        </option>
                      ))}
                    </select>
                  </div>
                ))}
              </div>
            </>
          )}
        </div>

        <div className="flex justify-end gap-2 border-t border-line-subtle px-4 py-3">
          <button type="button" onClick={onClose} className="h-8 rounded-md border border-line bg-raised px-3 text-xs cursor-pointer">
            Cancel
          </button>
          <button
            type="button"
            disabled={parsedRows.length === 0 || busy}
            onClick={() => void handleImport()}
            className="h-8 rounded-md bg-brand px-3 text-xs font-medium text-fg-on-brand hover:bg-brand-hover disabled:opacity-50 cursor-pointer"
          >
            {busy ? "Importing..." : `Import ${parsedRows.length} rows`}
          </button>
        </div>
      </div>
    </div>
  );
}
