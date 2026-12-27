import { Badge } from "@/components/ui/badge";
import { cn } from "@/lib/utils";
import type { DiffResponse } from "./api";

export function CodeDiffView({ diff }: { diff: DiffResponse }) {
  const lines = diff.patch ? diff.patch.split("\n") : [];

  return (
    <div className="flex flex-col gap-3">
      {diff.files.length > 0 && (
        <div className="rounded-[6px] border border-line bg-surface">
          <div className="border-b border-line-subtle px-3 py-1.5 text-[11px] font-semibold uppercase tracking-wide text-fg-muted">
            Changed files ({diff.files.length})
          </div>
          <div className="divide-y divide-line-subtle">
            {diff.files.map((file) => (
              <div
                key={file.path}
                className="flex flex-wrap items-center justify-between gap-2 px-3 py-1.5 font-mono text-xs"
              >
                <div className="flex min-w-0 items-center gap-2">
                  <Badge
                    variant={
                      file.status === "A"
                        ? "ok"
                        : file.status === "D"
                          ? "error"
                          : "neutral"
                    }
                    className="w-5 justify-center px-1 text-[10px]"
                  >
                    {file.status}
                  </Badge>
                  <span className="truncate text-fg">{file.path}</span>
                </div>
                <div className="flex shrink-0 items-center gap-2 text-[11px]">
                  {file.additions !== null && (
                    <span className="text-ok">+{file.additions}</span>
                  )}
                  {file.deletions !== null && (
                    <span className="text-error">-{file.deletions}</span>
                  )}
                </div>
              </div>
            ))}
          </div>
        </div>
      )}

      {diff.truncated && (
        <div className="rounded-[6px] border border-warning/40 bg-warning/10 px-3 py-2 text-xs text-fg">
          Diff output exceeded 1 MB and was truncated.
        </div>
      )}

      {lines.length === 0 ? (
        <div className="rounded-[6px] border border-line bg-surface px-4 py-6 text-center text-xs text-fg-muted">
          No diff changes between these revisions.
        </div>
      ) : (
        <div className="overflow-x-auto rounded-[6px] border border-line bg-surface font-mono text-[11.5px] leading-[18px]">
          <pre className="min-w-max py-2">
            {lines.map((line, idx) => {
              const cls = line.startsWith("+++") || line.startsWith("---")
                ? "bg-raised px-3 text-fg-secondary font-semibold"
                : line.startsWith("@@")
                  ? "bg-brand-subtle px-3 text-brand-fg"
                  : line.startsWith("+")
                    ? "bg-ok/10 px-3 text-ok"
                    : line.startsWith("-")
                      ? "bg-error/10 px-3 text-error"
                      : line.startsWith("diff --git")
                        ? "mt-1 border-t border-line-subtle bg-raised px-3 py-1 font-semibold text-fg"
                        : "px-3 text-fg-secondary";
              return (
                <div key={idx} className={cn("whitespace-pre", cls)}>
                  {line || " "}
                </div>
              );
            })}
          </pre>
        </div>
      )}
    </div>
  );
}
