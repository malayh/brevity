import { useEffect, useState } from "react";
import { Link } from "react-router-dom";
import { Archive, Download, ExternalLink, FileCode, Lock, X } from "lucide-react";
import { classifyFile } from "../../lib/files";
import { presignBlobApi, readBlobTextApi } from "../blobs/api";
import { presignFsFile, readFsTextFile } from "../files/api";

export function parseSurfaceRef(val: unknown): { surface: "fs" | "blob"; bucket?: string; path: string; raw: string } | null {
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
    <div className="fixed inset-0 z-50 grid place-items-center bg-black/60 p-4" onClick={onClose}>
      <div
        className="flex max-h-[85vh] w-full max-w-2xl flex-col overflow-hidden rounded-lg border border-line bg-overlay shadow-2xl"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="flex items-center justify-between gap-2 border-b border-line-subtle px-4 py-3">
          <div className="flex min-w-0 items-center gap-2">
            {parsed.surface === "blob" ? (
              <Archive className="h-4 w-4 shrink-0 text-brand-fg" />
            ) : (
              <FileCode className="h-4 w-4 shrink-0 text-brand-fg" />
            )}
            <span className="truncate font-mono text-xs font-semibold">{refStr}</span>
          </div>
          <button type="button" onClick={onClose} className="text-fg-muted hover:text-fg cursor-pointer">
            <X className="h-4 w-4" />
          </button>
        </div>

        <div className="flex flex-1 flex-col gap-3 overflow-auto p-4 text-xs">
          {parsed.surface === "blob" && (
            <div className="flex items-center gap-1.5 rounded border border-[var(--brv-info)]/35 bg-[var(--brv-info)]/12 px-2.5 py-1.5 text-[var(--brv-info)]">
              <Lock className="h-3.5 w-3.5" />
              <span>Read-only blob preview</span>
            </div>
          )}

          {loading ? (
            <div className="py-10 text-center text-fg-muted">Loading preview...</div>
          ) : error ? (
            <div className="rounded border border-[var(--brv-error)]/40 bg-[var(--brv-error)]/12 p-3 text-[var(--brv-error)]">
              {error}
            </div>
          ) : kind === "text" && text !== null ? (
            <pre className="max-h-96 overflow-auto rounded-md border border-line-subtle bg-editor p-3 font-mono text-xs whitespace-pre-wrap">
              {text}
            </pre>
          ) : kind === "image" && signedUrl ? (
            <img src={signedUrl} alt={parsed.path} className="max-h-96 rounded-md border border-line object-contain" />
          ) : kind === "video" && signedUrl ? (
            <video controls src={signedUrl} className="max-h-96 w-full rounded-md bg-black" />
          ) : kind === "pdf" && signedUrl ? (
            <iframe title={parsed.path} src={signedUrl} className="h-96 w-full rounded-md border border-line bg-white" />
          ) : (
            <div className="py-6 text-center text-fg-secondary">
              Binary resource — use Download below to inspect locally.
            </div>
          )}
        </div>

        <div className="flex items-center justify-between border-t border-line-subtle px-4 py-3">
          <Link
            to={targetHref}
            onClick={onClose}
            className="inline-flex h-8 items-center gap-1.5 rounded-md border border-line bg-raised px-3 text-xs hover:border-line-strong"
          >
            <ExternalLink className="h-3.5 w-3.5" />
            Open in {parsed.surface === "fs" ? "Files" : "Blobs"}
          </Link>
          <div className="flex items-center gap-2">
            {downloadUrl && (
              <a
                href={downloadUrl}
                download
                className="inline-flex h-8 items-center gap-1.5 rounded-md border border-line bg-raised px-3 text-xs hover:border-line-strong"
              >
                <Download className="h-3.5 w-3.5" />
                Download
              </a>
            )}
            <button
              type="button"
              onClick={onClose}
              className="h-8 rounded-md bg-brand px-3 text-xs font-medium text-fg-on-brand cursor-pointer"
            >
              Done
            </button>
          </div>
        </div>
      </div>
    </div>
  );
}
