import { useMemo, useRef, useState } from "react";
import { ArrowRight } from "lucide-react";
import { Badge } from "@/components/ui/badge";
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
import type { TableSchema, TenantCatalogApp } from "@/lib/api";
import { cn } from "@/lib/utils";

const CARD_W = 296;
const COL_GAP = 140;
const ROW_GAP = 48;

interface QualifiedTable {
  key: string;
  appSlug: string;
  table: TableSchema;
}

export function SchemaErdView({
  apps,
  onJumpTable,
}: {
  apps: TenantCatalogApp[];
  onJumpTable: (appSlug: string, tableName: string) => void;
}) {
  const [zoom, setZoom] = useState(100);
  const canvasWrapRef = useRef<HTMLDivElement>(null);

  const qualifiedTables = useMemo<QualifiedTable[]>(() => {
    const out: QualifiedTable[] = [];
    for (const entry of apps) {
      for (const table of entry.tables) {
        out.push({
          key: `${entry.app.slug}.${table.name}`,
          appSlug: entry.app.slug,
          table,
        });
      }
    }
    return out;
  }, [apps]);

  const positions = useMemo(() => {
    const map = new Map<string, { x: number; y: number; h: number }>();
    const colsPerRow = Math.max(2, Math.min(3, qualifiedTables.length || 2));
    const colHeights = new Array<number>(colsPerRow).fill(20);
    qualifiedTables.forEach((qt, idx) => {
      const col = idx % colsPerRow;
      const x = 20 + col * (CARD_W + COL_GAP);
      const y = colHeights[col];
      const h = 40 + qt.table.columns.length * 26;
      map.set(qt.key, { x, y, h });
      colHeights[col] = y + h + ROW_GAP;
    });
    return {
      map,
      width: 40 + colsPerRow * CARD_W + (colsPerRow - 1) * COL_GAP,
      height: Math.max(300, ...colHeights) + 20,
    };
  }, [qualifiedTables]);

  const edges = useMemo(() => {
    const byKey = new Map(qualifiedTables.map((q) => [q.key, q]));
    const out: Array<{
      id: string;
      x1: number;
      y1: number;
      x2: number;
      y2: number;
      crossSchema: boolean;
    }> = [];
    for (const qt of qualifiedTables) {
      const srcPos = positions.map.get(qt.key);
      if (!srcPos) continue;
      for (const fk of qt.table.foreign_keys) {
        const refSchema = fk.ref_schema || qt.appSlug;
        const dstKey = `${refSchema}.${fk.ref_table}`;
        const dstPos = positions.map.get(dstKey);
        if (!dstPos) continue;
        const srcColIdx = Math.max(
          0,
          qt.table.columns.findIndex((c) => c.name === fk.columns[0]),
        );
        const dstQt = byKey.get(dstKey);
        const dstColIdx = Math.max(
          0,
          dstQt?.table.columns.findIndex((c) => c.name === fk.ref_columns[0]) ?? 0,
        );
        const srcRight = srcPos.x < dstPos.x;
        out.push({
          id: `${qt.key}:${fk.name}:${dstKey}`,
          x1: srcRight ? srcPos.x + CARD_W : srcPos.x,
          y1: srcPos.y + 46 + srcColIdx * 26,
          x2: srcRight ? dstPos.x : dstPos.x + CARD_W,
          y2: dstPos.y + 46 + dstColIdx * 26,
          crossSchema: refSchema !== qt.appSlug,
        });
      }
    }
    return out;
  }, [qualifiedTables, positions]);

  const allMigrations = useMemo(
    () =>
      apps.flatMap((entry) =>
        entry.migrations.map((m) => ({
          appSlug: entry.app.slug,
          ...m,
        })),
      ),
    [apps],
  );

  const allIndexes = useMemo(
    () =>
      qualifiedTables.flatMap((qt) =>
        qt.table.indexes.map((ix) => ({
          qualified: qt.key,
          ...ix,
        })),
      ),
    [qualifiedTables],
  );

  const fitToWidth = () => {
    const wrap = canvasWrapRef.current;
    if (!wrap || positions.width <= 0) return;
    const avail = Math.max(240, wrap.clientWidth - 28);
    const next = Math.max(35, Math.min(100, Math.floor((avail / positions.width) * 100)));
    setZoom(next);
  };

  return (
    <div className="flex flex-1 flex-col gap-4 overflow-auto p-3 sm:gap-5 sm:p-5">
      <div className="flex flex-wrap items-center justify-between gap-2.5 sm:gap-3">
        <div>
          <h2 className="text-sm font-semibold">Cross-Schema Entity-Relationship Diagram (read-only)</h2>
          <p className="text-xs text-fg-secondary">
            Schema changes are applied via <code className="font-mono">.brevity</code> migrations.
          </p>
        </div>
        <div className="flex items-center gap-1.5 text-xs">
          <Button variant="secondary" size="xs" onClick={fitToWidth}>
            Fit
          </Button>
          <Button variant="secondary" size="xs" onClick={() => setZoom((z) => Math.max(35, z - 15))}>
            −
          </Button>
          <span className="font-mono text-fg-muted">{zoom}%</span>
          <Button variant="secondary" size="xs" onClick={() => setZoom((z) => Math.min(130, z + 15))}>
            +
          </Button>
        </div>
      </div>

      {qualifiedTables.length === 0 ? (
        <div className="rounded-[8px] border border-line bg-surface p-8 text-center text-xs text-fg-muted">
          No tables in the selected app schemas.
        </div>
      ) : (
        <div
          ref={canvasWrapRef}
          className="overflow-auto rounded-[8px] border border-line p-3"
          style={{
            backgroundImage: "radial-gradient(var(--brv-line) 1px, transparent 1px)",
            backgroundSize: "20px 20px",
          }}
        >
          <div
            style={{
              width: Math.ceil((positions.width * zoom) / 100),
              height: Math.ceil((positions.height * zoom) / 100),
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
                const stroke = e.crossSchema ? "var(--brv-warn)" : "var(--brv-brand)";
                return (
                  <g key={e.id}>
                    <path
                      d={`M ${e.x1} ${e.y1} C ${midX} ${e.y1}, ${midX} ${e.y2}, ${e.x2} ${e.y2}`}
                      fill="none"
                      stroke={stroke}
                      strokeWidth="2"
                      strokeDasharray={e.crossSchema ? "6 3" : "4 3"}
                    />
                    <circle cx={e.x1} cy={e.y1} r="4" fill={stroke} />
                    <circle cx={e.x2} cy={e.y2} r="4" fill={stroke} />
                  </g>
                );
              })}
            </svg>

            {qualifiedTables.map((qt) => {
              const pos = positions.map.get(qt.key);
              if (!pos) return null;
              const fkCols = new Set(qt.table.foreign_keys.flatMap((f) => f.columns));
              return (
                <div
                  key={qt.key}
                  style={{ left: pos.x, top: pos.y, width: CARD_W }}
                  className="absolute overflow-hidden rounded-[8px] border border-line-strong bg-surface brv-overlay-shadow"
                >
                  <div className="flex items-center justify-between gap-2 border-b border-line bg-raised px-3 py-2 text-xs font-semibold">
                    <div className="flex min-w-0 items-center gap-1.5">
                      <Badge variant="brand" className="shrink-0 font-mono text-[10px]">
                        {qt.appSlug}
                      </Badge>
                      <span className="truncate font-mono">{qt.table.name}</span>
                    </div>
                    <Button
                      variant="ghost"
                      size="xs"
                      className="shrink-0 text-brand-fg"
                      onClick={() => onJumpTable(qt.appSlug, qt.table.name)}
                    >
                      Open
                      <ArrowRight />
                    </Button>
                  </div>
                  {qt.table.columns.map((c) => (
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
        </div>
      )}

      <div className="grid gap-4 lg:grid-cols-2">
        <Card className="overflow-hidden">
          <div className="flex items-center justify-between border-b border-line-subtle px-4 py-2.5 text-xs font-semibold">
            <span>Applied .brevity migrations ({allMigrations.length})</span>
            <span className="font-mono text-[11px] text-fg-muted">_brevity_migrations</span>
          </div>
          <div className="overflow-x-auto">
            <Table>
              <TableHeader>
                <TableRow className="hover:bg-transparent">
                  <TableHead>App</TableHead>
                  <TableHead>#</TableHead>
                  <TableHead>ID</TableHead>
                  <TableHead>Applied by</TableHead>
                  <TableHead>Checksum</TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {allMigrations.map((m) => (
                  <TableRow key={`${m.appSlug}:${m.id}`} className="last:border-b-0">
                    <TableCell className="font-mono text-brand-fg">{m.appSlug}</TableCell>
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
                  <TableRow key={`${ix.qualified}:${ix.name}`} className="last:border-b-0">
                    <TableCell className="font-mono">{ix.qualified}</TableCell>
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
