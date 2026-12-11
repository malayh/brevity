import { useMemo } from "react";
import { useSearchParams } from "react-router-dom";
import { Box, ChevronsUpDown, X } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import type { AppSummaryView } from "@/lib/api";
import { cn } from "@/lib/utils";

export function useAppFilter(validSlugs: string[]) {
  const [searchParams, setSearchParams] = useSearchParams();
  const raw = searchParams.get("apps") ?? "";

  const selected = useMemo(() => {
    if (!raw.trim()) return [];
    const valid = new Set(validSlugs);
    const seen = new Set<string>();
    const out: string[] = [];
    for (const part of raw.split(",")) {
      const s = part.trim();
      if (s && !seen.has(s) && (validSlugs.length === 0 || valid.has(s))) {
        seen.add(s);
        out.push(s);
      }
    }
    return out;
  }, [raw, validSlugs]);

  const setSelected = (next: string[]) => {
    const clean = [...new Set(next.map((s) => s.trim()).filter(Boolean))];
    const updated = new URLSearchParams(searchParams);
    if (clean.length === 0 || (validSlugs.length > 0 && clean.length >= validSlugs.length)) {
      updated.delete("apps");
    } else {
      updated.set("apps", clean.join(","));
    }
    setSearchParams(updated, { replace: true });
  };

  const matches = (appSlug: string) => selected.length === 0 || selected.includes(appSlug);

  const querySuffix = selected.length > 0 ? `?apps=${encodeURIComponent(selected.join(","))}` : "";

  return { selected, setSelected, matches, querySuffix };
}

export function AppFilterDropdown({
  apps,
  selected,
  onChange,
  label = "Apps",
  className,
}: {
  apps: AppSummaryView[];
  selected: string[];
  onChange: (next: string[]) => void;
  label?: string;
  className?: string;
}) {
  if (apps.length === 0) return null;

  const isFiltered = selected.length > 0;
  const summary =
    selected.length === 0
      ? "All"
      : selected.length <= 2
        ? selected.join(", ")
        : `${selected.length} selected`;

  const toggleSlug = (slug: string) => {
    if (selected.includes(slug)) {
      onChange(selected.filter((s) => s !== slug));
    } else {
      onChange([...selected, slug]);
    }
  };

  return (
    <Popover>
      <PopoverTrigger asChild>
        <button
          type="button"
          aria-label="Filter by apps"
          className={cn(
            "inline-flex h-8 max-w-[240px] cursor-pointer items-center gap-1.5 rounded-[6px] border px-2.5 text-xs font-medium transition-colors focus-visible:outline-2 focus-visible:outline-ring",
            isFiltered
              ? "border-brand-border bg-selected text-fg"
              : "border-line bg-raised text-fg-secondary hover:border-line-strong hover:text-fg",
            className,
          )}
        >
          <Box className={cn("h-3.5 w-3.5 shrink-0", isFiltered ? "text-brand-fg" : "text-fg-muted")} />
          <span className="shrink-0 text-fg-muted">{label}:</span>
          <span className="min-w-0 truncate font-mono text-fg">{summary}</span>
          <ChevronsUpDown className="h-3 w-3 shrink-0 text-fg-muted" />
        </button>
      </PopoverTrigger>
      <PopoverContent align="end" className="w-60 p-2">
        <div className="mb-1.5 flex items-center justify-between px-1.5 py-0.5">
          <span className="text-[11px] font-semibold uppercase tracking-[0.03em] text-fg-muted">
            Filter by apps
          </span>
          {isFiltered && (
            <Button
              variant="ghost"
              size="xs"
              className="h-5 px-1.5 text-[11px]"
              onClick={() => onChange([])}
            >
              <X className="h-3 w-3" />
              Clear
            </Button>
          )}
        </div>

        <div className="flex flex-col gap-0.5">
          <label className="flex cursor-pointer items-center gap-2 rounded-[6px] px-2 py-1.5 text-xs hover:bg-hover">
            <Checkbox
              checked={selected.length === 0}
              onCheckedChange={() => onChange([])}
            />
            <span className="flex-1 font-medium text-fg">All apps</span>
            <Badge variant="neutral" className="font-mono text-[10px]">
              {apps.length}
            </Badge>
          </label>

          <div className="my-1 border-t border-line-subtle" />

          <div className="max-h-56 overflow-y-auto">
            {apps.map((a) => {
              const checked = selected.includes(a.slug);
              return (
                <label
                  key={a.id}
                  className="flex cursor-pointer items-center gap-2 rounded-[6px] px-2 py-1.5 text-xs hover:bg-hover"
                >
                  <Checkbox
                    checked={checked}
                    onCheckedChange={() => toggleSlug(a.slug)}
                  />
                  <span className="min-w-0 flex-1 truncate font-mono font-medium text-fg">
                    {a.slug}
                  </span>
                  <span className="font-mono text-[11px] text-fg-muted">v{a.schema_version}</span>
                </label>
              );
            })}
          </div>
        </div>
      </PopoverContent>
    </Popover>
  );
}
