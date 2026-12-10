import { useMemo, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { ArrowRight } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { getAppApi, type SchemaCatalog } from "@/lib/api";
import { cn } from "@/lib/utils";

const CARD_W = 290;
const COL_GAP = 140;
const ROW_GAP = 48;

export function SchemaErdView({
  tenant,
  app,
  catalog,
  onJumpTable,
}: {
  tenant: string;
  app: string;
  catalog: SchemaCatalog;
  onJumpTable: (tableName: string) => void;
}) {
  const [zoom, setZoom] = useState(100);
  const appQuery = useQuery({
    queryKey: ["app", tenant, app],
    queryFn: () => getAppApi(tenant, app),
    enabled: Boolean(tenant && app),
  });

  const positions = useMemo(() => {
    const map = new Map<string, { x: number; y: number; h: number }>();
    const colsPerRow = Math.max(2, Math.min(3, catalog.tables.length));
    const colHeights = new Array<number>(colsPerRow).fill(20);
    catalog.tables.forEach((t, idx) => {
      const col = idx % colsPerRow;
      const x = 20 + col * (CARD_W + COL_GAP);
      const y = colHeights[col];
      const h = 40 + t.columns.length * 26;
      map.set(t.name, { x, y, h });
      colHeights[col] = y + h + ROW_GAP;
    });
    return {
      map,
      width: 40 + colsPerRow * CARD_W + (colsPerRow - 1) * COL_GAP,
      height: Math.max(300, ...colHeights) + 20,
    };
  }, [catalog.tables]);

  const edges = useMemo(() => {
    const out: Array<{
      id: string;
      x1: number;
      y1: number;
      x2: number;
      y2: number;
      label: string;
    }> = [];
    for (const t of catalog.tables) {
      const srcPos = positions.map.get(t.name);
      if (!srcPos) continue;
      for (const fk of t.foreign_keys) {
        const dstPos = positions.map.get(fk.ref_table);
        if (!dstPos) continue;
        const srcColIdx = Math.max(0, t.columns.findIndex((c) => c.name === fk.columns[0]));
        const dstTable = catalog.tables.find((x) => x.name === fk.ref_table);
        const dstColIdx = Math.max(
          0,
          dstTable?.columns.findIndex((c) => c.name === fk.ref_columns[0]) ?? 0,
        );
        const srcRight = srcPos.x < dstPos.x;
        out.push({
          id: `${t.name}:${fk.name}`,
          x1: srcRight ? srcPos.x + CARD_W : srcPos.x,
          y1: srcPos.y + 46 + srcColIdx * 26,
          x2: srcRight ? dstPos.x : dstPos.x + CARD_W,
          y2: dstPos.y + 46 + dstColIdx * 26,
          label: `${fk.columns.join(",")} → ${fk.ref_table}.${fk.ref_columns.join(",")} (${fk.on_delete})`,
        });
      }
    }
    return out;
  }, [catalog.tables, positions]);

  const migrations = appQuery.data?.migrations ?? [];
  const allIndexes = catalog.tables.flatMap((t) =>
    t.indexes.map((ix) => ({ table: t.name, ...ix })),
  );

  return (
    <div className="flex flex-1 flex-col gap-5 overflow-auto p-5">
      <div className="flex items-center justify-between gap-3">
        <div>
          <h2 className="text-sm font-semibold">Entity-Relationship Diagram (read-only)</h2>
          <p className="text-xs text-fg-secondary">
            Schema changes are applied via <code className="font-mono">.brevity</code> migrations.
          </p>
        </div>
        <div className="flex items-center gap-1.5 text-xs">
          <Button variant="secondary" size="xs" onClick={() => setZoom((z) => Math.max(60, z - 15))}>
            −
          </Button>
          <span className="font-mono text-fg-muted">{zoom}%</span>
          <Button variant="secondary" size="xs" onClick={() => setZoom((z) => Math.min(130, z + 15))}>
            +
          </Button>
        </div>
      </div>

      <div
        className="overflow-auto rounded-[8px] border border-line p-3"
        style={{
          backgroundImage: "radial-gradient(var(--brv-line) 1px, transparent 1px)",
          backgroundSize: "20px 20px",
        }}
      >
        <div
          className="relative origin-top-left"
          style={{
            width: positions.width,
            height: positions.height,
            transform: `scale(${zoom / 100})`,
          }}
        >
          <svg className="pointer-events-none absolute inset-0 h-full w-full">
            {edges.map((e) => {
              const midX = (e.x1 + e.x2) / 2;
              return (
                <g key={e.id}>
                  <path
                    d={`M ${e.x1} ${e.y1} C ${midX} ${e.y1}, ${midX} ${e.y2}, ${e.x2} ${e.y2}`}
                    fill="none"
                    stroke="var(--brv-brand)"
                    strokeWidth="2"
                    strokeDasharray="4 3"
                  />
                  <circle cx={e.x1} cy={e.y1} r="4" fill="var(--brv-brand)" />
                  <circle cx={e.x2} cy={e.y2} r="4" fill="var(--brv-brand)" />
                </g>
              );
            })}
          </svg>

          {catalog.tables.map((t) => {
            const pos = positions.map.get(t.name);
            if (!pos) return null;
            const fkCols = new Set(t.foreign_keys.flatMap((f) => f.columns));
            return (
              <div
                key={t.name}
                style={{ left: pos.x, top: pos.y, width: CARD_W }}
                className="absolute overflow-hidden rounded-[8px] border border-line-strong bg-surface brv-overlay-shadow"
              >
                <div className="flex items-center justify-between border-b border-line bg-raised px-3 py-2 text-xs font-semibold">
                  <span className="truncate font-mono">{t.name}</span>
                  <Button
                    variant="ghost"
                    size="xs"
                    className="text-brand-fg"
                    onClick={() => onJumpTable(t.name)}
                  >
                    Open
                    <ArrowRight />
                  </Button>
                </div>
                {t.columns.map((c) => (
                  <div
                    key={c.name}
                    className={cn(
                      "flex h-[26px] items-center justify-between gap-2 border-b border-line-subtle px-3 font-mono text-[11.5px] last:border-b-0",
                      fkCols.has(c.name) && "bg-brand-subtle",
                    )}
                  >
                    <span className="truncate">
                      {c.is_primary_key && <b className="mr-1 text-brand-fg">PK</b>}
                      {fkCols.has(c.name) && <b className="mr-1 text-brand-fg">FK</b>}
                      {c.name}
                    </span>
                    <span className="shrink-0 text-[10px] text-fg-muted">{c.pg_type}</span>
                  </div>
                ))}
              </div>
            );
          })}
        </div>
      </div>

      <div className="grid gap-4 lg:grid-cols-2">
        <Card className="overflow-hidden">
          <div className="flex items-center justify-between border-b border-line-subtle px-4 py-2.5 text-xs font-semibold">
            <span>Applied .brevity migrations ({migrations.length})</span>
            <span className="font-mono text-[11px] text-fg-muted">{app}._brevity_migrations</span>
          </div>
          <div className="overflow-x-auto">
            <Table>
              <TableHeader>
                <TableRow className="hover:bg-transparent">
                  <TableHead>#</TableHead>
                  <TableHead>ID</TableHead>
                  <TableHead>Applied by</TableHead>
                  <TableHead>Checksum</TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {migrations.map((m) => (
                  <TableRow key={m.id} className="last:border-b-0">
                    <TableCell className="font-mono text-fg-muted">{m.ordinal}</TableCell>
                    <TableCell className="font-mono font-medium">{m.id}</TableCell>
                    <TableCell className="font-mono text-fg-secondary">{m.applied_by}</TableCell>
                    <TableCell className="font-mono text-fg-muted">{m.checksum.slice(0, 12)}</TableCell>
                  </TableRow>
                ))}
              </TableBody>
            </Table>
          </div>
        </Card>

        <Card className="overflow-hidden">
          <div className="flex items-center justify-between border-b border-line-subtle px-4 py-2.5 text-xs font-semibold">
            <span>Indexes ({allIndexes.length})</span>
            <span className="font-mono text-[11px] text-fg-muted">pg_index</span>
          </div>
          <div className="overflow-x-auto">
            <Table>
              <TableHeader>
                <TableRow className="hover:bg-transparent">
                  <TableHead>Table</TableHead>
                  <TableHead>Index</TableHead>
                  <TableHead>Unique</TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {allIndexes.map((ix) => (
                  <TableRow key={`${ix.table}:${ix.name}`} className="last:border-b-0">
                    <TableCell className="font-mono">{ix.table}</TableCell>
                    <TableCell className="font-mono text-fg-secondary" title={ix.definition}>
                      {ix.name}
                    </TableCell>
                    <TableCell className="font-mono">{ix.unique ? "yes" : "no"}</TableCell>
                  </TableRow>
                ))}
              </TableBody>
            </Table>
          </div>
        </Card>
      </div>
    </div>
  );
}
