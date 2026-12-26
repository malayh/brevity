import { useEffect, useState } from "react";
import { Link } from "react-router-dom";
import { Archive, Download, ExternalLink, FileCode, Lock } from "lucide-react";
import { MarkdownPreview, isMarkdownPath } from "@/components/MarkdownPreview";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { classifyFile } from "@/lib/files";
import { presignBlobApi, readBlobTextApi } from "@/features/blobs/api";
import { presignFsFile, readFsTextFile } from "@/features/files/api";

export function parseSurfaceRef(
  val: unknown,
): { surface: "fs" | "blob"; bucket?: string; path: string; raw: string } | null {
  if (typeof val !== "string") return null;
  const trimmed = val.trim();
  if (trimmed.startsWith("fs://")) {
    const path = trimmed.slice(5).replace(/^\/+/, "");
    return path ? { surface: "fs", path, raw: trimmed } : null;
  }
  if (trimmed.startsWith("blob://")) {
    const rest = trimmed.slice(7).replace(/^\/+/, "");
    const slash = rest.indexOf("/");
    if (slash > 0 && slash < rest.length - 1) {
      return {
        surface: "blob",
        bucket: rest.slice(0, slash),
        path: rest.slice(slash + 1),
        raw: trimmed,
      };
    }
  }
  return null;
}

export function CrossSurfaceModal({
  tenant,
  app,
  refStr,
  onClose,
}: {
  tenant: string;
  app: string;
  refStr: string;
  onClose: () => void;
}) {
  const parsed = parseSurfaceRef(refStr);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [text, setText] = useState<string | null>(null);
  const [signedUrl, setSignedUrl] = useState<string | null>(null);
  const [downloadUrl, setDownloadUrl] = useState<string | null>(null);

  const kind = parsed ? classifyFile(parsed.path) : "binary";

  useEffect(() => {
    if (!parsed) return;
    let cancelled = false;
    setLoading(true);
    setError(null);
    (async () => {
      try {
        if (parsed.surface === "fs") {
          const urls = await presignFsFile(tenant, app, parsed.path, 900);
          if (!cancelled) {
            setSignedUrl(urls.signedUrl);
            setDownloadUrl(urls.downloadUrl);
          }
          if (kind === "text") {
            const res = await readFsTextFile(tenant, app, parsed.path);
            if (!cancelled) setText(res.content);
          }
        } else if (parsed.bucket) {
          const urls = await presignBlobApi(tenant, app, parsed.bucket, parsed.path, "GET", 900);
          if (!cancelled) {
            setSignedUrl(urls.signedUrl);
            setDownloadUrl(urls.downloadUrl);
          }
          if (kind === "text") {
            const res = await readBlobTextApi(tenant, app, parsed.bucket, parsed.path);
            if (!cancelled) setText(res.content);
          }
        }
      } catch (err) {
        if (!cancelled) setError(err instanceof Error ? err.message : "Unable to load resource");
      } finally {
        if (!cancelled) setLoading(false);
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [tenant, app, refStr, kind]);

  if (!parsed) return null;

  const targetHref =
    parsed.surface === "fs"
      ? `/${tenant}/${app}/files/${parsed.path.split("/").slice(0, -1).join("/")}`
      : `/${tenant}/${app}/blobs/${encodeURIComponent(parsed.bucket || "")}`;

  return (
    <Dialog open onOpenChange={(open) => !open && onClose()}>
      <DialogContent className="max-w-2xl">
        <DialogHeader>
          <DialogTitle className="flex min-w-0 items-center gap-2 font-mono text-xs">
            {parsed.surface === "blob" ? (
              <Archive className="h-4 w-4 shrink-0 text-brand-fg" />
            ) : (
              <FileCode className="h-4 w-4 shrink-0 text-brand-fg" />
            )}
            <span className="truncate">{refStr}</span>
          </DialogTitle>
        </DialogHeader>

        <div className="flex flex-1 flex-col gap-3 overflow-auto p-4 text-xs">
          {parsed.surface === "blob" && (
            <div className="flex items-center gap-1.5 rounded-[6px] border border-[var(--brv-info-border)] bg-[var(--brv-info-subtle)] px-2.5 py-1.5 text-info">
              <Lock className="h-3.5 w-3.5" />
              <span>Read-only blob preview</span>
            </div>
          )}

          {loading ? (
            <div className="py-10 text-center text-fg-muted">Loading preview...</div>
          ) : error ? (
            <div className="rounded-[6px] border border-[var(--brv-error-border)] bg-[var(--brv-error-subtle)] p-3 text-error">
              {error}
            </div>
          ) : kind === "text" && text !== null ? (
            isMarkdownPath(parsed.path) ? (
              <div className="max-h-96 overflow-auto rounded-[6px] border border-line-subtle bg-canvas p-5">
                <MarkdownPreview content={text} />
              </div>
            ) : (
              <pre className="max-h-96 overflow-auto rounded-[6px] border border-line-subtle bg-editor p-3 font-mono text-xs whitespace-pre-wrap">
                {text}
              </pre>
            )
          ) : kind === "image" && signedUrl ? (
            <img
              src={signedUrl}
              alt={parsed.path}
              className="max-h-96 rounded-[6px] border border-line object-contain"
            />
          ) : kind === "video" && signedUrl ? (
            <video controls src={signedUrl} className="max-h-96 w-full rounded-[6px] bg-black" />
          ) : kind === "pdf" && signedUrl ? (
            <iframe
              title={parsed.path}
              src={signedUrl}
              className="h-96 w-full rounded-[6px] border border-line bg-white"
            />
          ) : (
            <div className="py-6 text-center text-fg-secondary">
              Binary resource — use Download below to inspect locally.
            </div>
          )}
        </div>

        <DialogFooter className="flex-wrap justify-between">
          <Button variant="secondary" size="default" asChild>
            <Link to={targetHref} onClick={onClose}>
              <ExternalLink />
              Open in {parsed.surface === "fs" ? "Files" : "Blobs"}
            </Link>
          </Button>
          <div className="flex items-center gap-2">
            {downloadUrl && (
              <Button variant="secondary" size="default" asChild>
                <a href={downloadUrl} download>
                  <Download />
                  Download
                </a>
              </Button>
            )}
            <Button variant="default" size="default" onClick={onClose}>
              Done
            </Button>
          </div>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
