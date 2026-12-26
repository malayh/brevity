import { useState } from "react";
import Papa from "papaparse";
import { Upload } from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import type { TableSchema } from "@/lib/api";
import { useToast } from "@/lib/toast";
import { insertRowsApi } from "./api";

const SKIP = "__skip__";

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
    <Dialog open onOpenChange={(open) => !open && onClose()}>
      <DialogContent className="max-w-xl">
        <DialogHeader>
          <DialogTitle>Import CSV / JSON into {table.name}</DialogTitle>
        </DialogHeader>

        <div className="flex flex-1 flex-col gap-3 overflow-y-auto p-4 text-xs">
          <label className="flex cursor-pointer flex-col items-center gap-1.5 rounded-[6px] border border-dashed border-line-strong bg-raised p-5 text-center hover:border-brand-border">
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
              <div className="font-medium">Map columns ({parsedRows.length} rows ready)</div>
              <div className="flex flex-col gap-1.5">
                {sourceCols.map((src) => (
                  <div key={src} className="grid grid-cols-1 items-center gap-1.5 sm:grid-cols-[1fr_24px_1fr] sm:gap-2">
                    <span className="truncate rounded-[6px] border border-line-subtle bg-raised px-2 py-1 font-mono">
                      {src}
                    </span>
                    <span className="hidden text-center text-fg-muted sm:inline">→</span>
                    <Select
                      value={mapping[src] || SKIP}
                      onValueChange={(v) =>
                        setMapping((prev) => ({ ...prev, [src]: v === SKIP ? "" : v }))
                      }
                    >
                      <SelectTrigger uiSize="sm" className="font-mono">
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent>
                        <SelectItem value={SKIP}>Skip column</SelectItem>
                        {tableColNames.map((c) => (
                          <SelectItem key={c} value={c} className="font-mono">
                            {c}
                          </SelectItem>
                        ))}
                      </SelectContent>
                    </Select>
                  </div>
                ))}
              </div>
            </>
          )}
        </div>

        <DialogFooter>
          <Button variant="secondary" size="default" onClick={onClose}>
            Cancel
          </Button>
          <Button
            variant="default"
            size="default"
            disabled={parsedRows.length === 0 || busy}
            onClick={() => void handleImport()}
          >
            {busy ? "Importing..." : `Import ${parsedRows.length} rows`}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
