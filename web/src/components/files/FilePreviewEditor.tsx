import { lazy, Suspense, useEffect, useState } from "react";
import {
  AlertTriangle,
  ArrowLeft,
  Download,
  Eye,
  FileArchive,
  FileCode,
  FileText,
  Film,
  Folder,
  Image as ImageIcon,
  Lock,
  Maximize2,
  Minimize2,
  Music,
  RefreshCw,
  Save,
  WrapText,
} from "lucide-react";
import { MarkdownPreview, isMarkdownPath } from "@/components/MarkdownPreview";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import {
  Dialog,
  DialogContent,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { ApiError } from "@/lib/api";
import {
  classifyFile,
  formatBytes,
  formatEpoch,
  MAX_TEXT_PREVIEW_BYTES,
  monacoLanguage,
} from "@/lib/files";
import { useToast } from "@/lib/toast";

const LazyMonaco = lazy(() =>
  import("@/components/MonacoCodeEditor").then((m) => ({ default: m.MonacoCodeEditor })),
);
const LazyDiff = lazy(() =>
  import("@/components/MonacoCodeEditor").then((m) => ({ default: m.MonacoDiffViewer })),
);

export interface FileEntryLike {
  name: string;
  kind: "file" | "dir" | "symlink";
  size: number;
  mode: number;
  mtime_sec: number;
}

export function FileEntryIcon({ entry }: { entry: FileEntryLike }) {
  if (entry.kind === "dir") return <Folder className="h-4 w-4 shrink-0 text-brand-fg" />;
  const kind = classifyFile(entry.name);
  if (kind === "image") return <ImageIcon className="h-4 w-4 shrink-0 text-fg-muted" />;
  if (kind === "video") return <Film className="h-4 w-4 shrink-0 text-fg-muted" />;
  if (kind === "audio") return <Music className="h-4 w-4 shrink-0 text-fg-muted" />;
  if (kind === "text") return <FileCode className="h-4 w-4 shrink-0 text-fg-muted" />;
  if (kind === "pdf") return <FileText className="h-4 w-4 shrink-0 text-fg-muted" />;
  return <FileArchive className="h-4 w-4 shrink-0 text-fg-muted" />;
}

export function FilePreviewPane({
  scopeKey,
  file,
  path,
  readOnly = false,
  expanded,
  onToggleExpand,
  onBack,
  onSaved,
  presignFile,
  readTextFile,
  writeTextFile,
}: {
  scopeKey: string;
  file: FileEntryLike | null;
  path: string | null;
  readOnly?: boolean;
  expanded: boolean;
  onToggleExpand: () => void;
  onBack?: () => void;
  onSaved: () => void;
  presignFile: (targetPath: string) => Promise<{ signedUrl: string; downloadUrl: string }>;
  readTextFile: (targetPath: string) => Promise<{ content: string; etag: string | null }>;
  writeTextFile?: (
    targetPath: string,
    content: string,
    ifMatch?: string | null,
  ) => Promise<{ etag: string | null }>;
}) {
  const toast = useToast();
  const [content, setContent] = useState("");
  const [savedContent, setSavedContent] = useState("");
  const [etag, setEtag] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [saving, setSaving] = useState(false);
  const [wordWrap, setWordWrap] = useState(false);
  const [minimap, setMinimap] = useState(false);
  const [mdPreview, setMdPreview] = useState(false);
  const [zoom, setZoom] = useState(100);
  const [signed, setSigned] = useState<{ signedUrl: string; downloadUrl: string } | null>(null);
  const [conflict, setConflict] = useState<{ remoteContent: string; remoteEtag: string | null } | null>(null);

  const kind = file ? classifyFile(file.name) : "binary";
  const tooLargeForEditor = kind === "text" && (file?.size ?? 0) > MAX_TEXT_PREVIEW_BYTES;
  const effectiveKind = tooLargeForEditor ? "binary" : kind;
  const canEdit = !readOnly && Boolean(writeTextFile);
  const dirty = canEdit && effectiveKind === "text" && content !== savedContent;

  useEffect(() => {
    setConflict(null);
    setMdPreview(false);
    setZoom(100);
    setSigned(null);
    if (!file || !path) return;

    let cancelled = false;
    setLoading(true);
    (async () => {
      try {
        const urls = await presignFile(path);
        if (!cancelled) setSigned(urls);
        if (effectiveKind === "text") {
          const res = await readTextFile(path);
          if (!cancelled) {
            setContent(res.content);
            setSavedContent(res.content);
            setEtag(res.etag);
          }
        }
      } catch (err) {
        if (!cancelled) {
          toast.push(err instanceof Error ? err.message : "Failed to load file", "error");
        }
      } finally {
        if (!cancelled) setLoading(false);
      }
    })();

    return () => {
      cancelled = true;
    };
  }, [scopeKey, path, effectiveKind]);

  const handleSave = async (forceOverwrite = false) => {
    if (!path || saving || !canEdit || !writeTextFile) return;
    setSaving(true);
    try {
      const res = await writeTextFile(path, content, forceOverwrite ? undefined : etag);
      setEtag(res.etag);
      setSavedContent(content);
      setConflict(null);
      toast.push(`Saved ${path.split("/").pop()}`);
      onSaved();
    } catch (err) {
      if (err instanceof ApiError && err.status === 412) {
        try {
          const latest = await readTextFile(path);
          setConflict({ remoteContent: latest.content, remoteEtag: latest.etag });
          toast.push("File changed concurrently since you opened it (412)", "warn");
        } catch {
          toast.push("Save conflict (412). Reload file to see latest changes.", "warn");
        }
      } else {
        toast.push(err instanceof Error ? err.message : "Save failed", "error");
      }
    } finally {
      setSaving(false);
    }
  };

  if (!file || !path) {
    return (
      <div className="flex flex-1 flex-col items-center justify-center gap-2.5 p-6 text-center text-xs text-fg-muted">
        <div className="grid h-10 w-10 place-items-center rounded-[10px] border border-line bg-raised text-fg-muted">
          <FileCode className="h-5 w-5" />
        </div>
        <div className="font-semibold text-fg">No file selected</div>
        <p className="max-w-xs">
          Select a file to preview media, {readOnly ? "inspect" : "edit"} text in Monaco, or download binaries.
        </p>
      </div>
    );
  }

  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
      <div className="flex flex-wrap items-center justify-between gap-2 border-b border-line-subtle bg-surface px-3 py-2">
        <div className="flex min-w-0 items-center gap-1.5 sm:gap-2">
          {onBack && (
            <Button
              variant="ghost"
              size="icon-xs"
              onClick={onBack}
              aria-label="Back to files"
              title="Back to files"
            >
              <ArrowLeft />
            </Button>
          )}
          <span className="truncate font-mono text-xs font-semibold">{path}</span>
          {readOnly ? (
            <Badge variant="neutral">
              <Lock />
              Read-only
            </Badge>
          ) : (
            effectiveKind === "text" &&
            (dirty ? <Badge variant="warn">Unsaved</Badge> : <Badge variant="ok">Saved</Badge>)
          )}
        </div>

        <div className="flex flex-wrap items-center gap-1">
          {effectiveKind === "text" && (
            <>
              <Button
                variant={wordWrap ? "selected" : "ghost"}
                size="icon-sm"
                title="Toggle word wrap"
                onClick={() => setWordWrap((v) => !v)}
              >
                <WrapText />
              </Button>
              <Button
                variant={minimap ? "selected" : "ghost"}
                size="xs"
                className="hidden sm:inline-flex"
                onClick={() => setMinimap((v) => !v)}
              >
                Map
              </Button>
              {isMarkdownPath(path) && (
                <Button
                  variant={mdPreview ? "selected" : "secondary"}
                  size="sm"
                  onClick={() => setMdPreview((v) => !v)}
                >
                  <Eye />
                  {mdPreview ? "Code" : "Preview"}
                </Button>
              )}
              {canEdit && (
                <Button
                  variant="default"
                  size="sm"
                  disabled={saving}
                  onClick={() => void handleSave(false)}
                >
                  <Save />
                  {saving ? "Saving..." : "Save"}
                </Button>
              )}
            </>
          )}
          {signed && (
            <Button variant="secondary" size="sm" asChild>
              <a href={signed.downloadUrl} download={file.name}>
                <Download />
                <span className="hidden sm:inline">Download</span>
              </a>
            </Button>
          )}
          {!onBack && (
            <Button
              variant="ghost"
              size="icon-sm"
              onClick={onToggleExpand}
              title={expanded ? "Restore split" : "Expand pane"}
            >
              {expanded ? <Minimize2 /> : <Maximize2 />}
            </Button>
          )}
        </div>
      </div>

      {loading ? (
        <div className="grid flex-1 place-items-center text-xs text-fg-muted">Loading preview...</div>
      ) : conflict ? (
        <div className="flex min-h-0 flex-1 flex-col">
          <div className="flex flex-wrap items-center justify-between gap-2 border-b border-[var(--brv-warn-border)] bg-[var(--brv-warn-subtle)] px-3 py-2 text-xs">
            <div className="flex items-center gap-1.5 text-warn">
              <AlertTriangle className="h-4 w-4 shrink-0" />
              <span>
                <b>412 Conflict:</b> File modified concurrently. Left = server latest, Right = your draft.
              </span>
            </div>
            <div className="flex items-center gap-1.5">
              <Button
                variant="secondary"
                size="sm"
                onClick={() => {
                  setContent(conflict.remoteContent);
                  setSavedContent(conflict.remoteContent);
                  setEtag(conflict.remoteEtag);
                  setConflict(null);
                  toast.push("Reloaded latest version");
                }}
              >
                <RefreshCw />
                Reload latest
              </Button>
              <Button variant="default" size="sm" onClick={() => void handleSave(true)}>
                Overwrite with mine
              </Button>
            </div>
          </div>
          <div className="min-h-0 flex-1">
            <Suspense fallback={<div className="p-4 text-xs text-fg-muted">Loading diff editor...</div>}>
              <LazyDiff
                original={conflict.remoteContent}
                modified={content}
                language={monacoLanguage(file.name)}
              />
            </Suspense>
          </div>
        </div>
      ) : effectiveKind === "text" ? (
        mdPreview ? (
          <div className="flex-1 overflow-auto bg-canvas p-6">
            <MarkdownPreview content={content} />
          </div>
        ) : (
          <div className="flex min-h-0 flex-1 flex-col">
            <div className="min-h-0 flex-1">
              <Suspense fallback={<div className="p-4 text-xs text-fg-muted">Loading Monaco editor...</div>}>
                <LazyMonaco
                  value={content}
                  language={monacoLanguage(file.name)}
                  readOnly={!canEdit}
                  wordWrap={wordWrap}
                  minimap={minimap}
                  onChange={canEdit ? setContent : undefined}
                  onSave={canEdit ? () => void handleSave(false) : undefined}
                />
              </Suspense>
            </div>
            <div className="flex items-center justify-between border-t border-line-subtle bg-surface px-3 py-1 font-mono text-[11px] text-fg-muted">
              <span>{monacoLanguage(file.name).toUpperCase()} · UTF-8</span>
              <span>{etag ? `ETag ${etag.slice(0, 18)}` : readOnly ? "Read-only" : "FS editable"}</span>
            </div>
          </div>
        )
      ) : effectiveKind === "image" && signed ? (
        <div className="flex flex-1 flex-col items-center justify-center gap-4 overflow-auto p-5">
          <div className="flex items-center gap-2">
            <Button variant="secondary" size="xs" onClick={() => setZoom((z) => Math.max(50, z - 25))}>
              −
            </Button>
            <span className="font-mono text-xs text-fg-muted">{zoom}%</span>
            <Button variant="secondary" size="xs" onClick={() => setZoom((z) => Math.min(200, z + 25))}>
              +
            </Button>
          </div>
          <img
            src={signed.signedUrl}
            alt={file.name}
            style={{ transform: `scale(${zoom / 100})` }}
            className="max-h-[65%] max-w-full rounded-[6px] border border-line object-contain transition-transform"
          />
          <FileMetaCard path={path} file={file} />
        </div>
      ) : effectiveKind === "video" && signed ? (
        <div className="flex flex-1 flex-col items-center justify-center gap-4 overflow-auto p-5">
          <video
            key={signed.signedUrl}
            controls
            src={signed.signedUrl}
            className="max-h-[65%] w-full max-w-xl rounded-[8px] border border-line bg-black"
          />
          <FileMetaCard path={path} file={file} />
        </div>
      ) : effectiveKind === "audio" && signed ? (
        <div className="flex flex-1 flex-col items-center justify-center gap-4 p-5">
          <audio key={signed.signedUrl} controls src={signed.signedUrl} className="w-full max-w-md" />
          <FileMetaCard path={path} file={file} />
        </div>
      ) : effectiveKind === "pdf" && signed ? (
        <iframe title={file.name} src={signed.signedUrl} className="h-full w-full flex-1 border-0 bg-white" />
      ) : (
        <div className="flex flex-1 flex-col items-center justify-center gap-4 p-6">
          <FileMetaCard
            path={path}
            file={file}
            note={
              tooLargeForEditor
                ? "File exceeds the 2 MB inline editor limit. Download to inspect locally."
                : "Inline preview is not supported for this file type."
            }
            downloadUrl={signed?.downloadUrl}
          />
        </div>
      )}
    </div>
  );
}

function FileMetaCard({
  path,
  file,
  note,
  downloadUrl,
}: {
  path: string;
  file: FileEntryLike;
  note?: string;
  downloadUrl?: string;
}) {
  return (
    <Card className="w-full max-w-md bg-canvas p-4 text-xs">
      {note && <p className="mb-3 text-fg-secondary">{note}</p>}
      <dl className="grid grid-cols-[90px_1fr] gap-x-2 gap-y-1.5">
        <dt className="text-fg-muted">Path</dt>
        <dd className="break-all font-mono">{path}</dd>
        <dt className="text-fg-muted">Size</dt>
        <dd className="font-mono">{formatBytes(file.size)}</dd>
        <dt className="text-fg-muted">Mode</dt>
        <dd className="font-mono">{`0${(file.mode & 0o777).toString(8)}`}</dd>
        <dt className="text-fg-muted">Modified</dt>
        <dd>{formatEpoch(file.mtime_sec)}</dd>
      </dl>
      {downloadUrl && (
        <Button variant="default" size="default" asChild className="mt-4 w-full">
          <a href={downloadUrl} download={file.name}>
            <Download />
            Download ({formatBytes(file.size)})
          </a>
        </Button>
      )}
    </Card>
  );
}

export type FsModalState<T extends FileEntryLike> =
  | { kind: "new-file" }
  | { kind: "new-folder" }
  | { kind: "rename"; entry: T }
  | { kind: "delete"; entries: T[] };

export function FsActionModal<T extends FileEntryLike>({
  modal,
  currentDir,
  onClose,
  onCreateFile,
  onCreateFolder,
  onRename,
  onDelete,
}: {
  modal: FsModalState<T>;
  currentDir: string;
  onClose: () => void;
  onCreateFile: (name: string) => Promise<void>;
  onCreateFolder: (name: string) => Promise<void>;
  onRename: (entry: T, to: string) => Promise<void>;
  onDelete: (entries: T[]) => Promise<void>;
}) {
  const toast = useToast();
  const initial =
    modal.kind === "rename"
      ? currentDir
        ? `${currentDir}/${modal.entry.name}`
        : modal.entry.name
      : "";
  const [value, setValue] = useState(initial);
  const [busy, setBusy] = useState(false);

  const run = async (fn: () => Promise<void>) => {
    setBusy(true);
    try {
      await fn();
      onClose();
    } catch (err) {
      toast.push(err instanceof Error ? err.message : "Operation failed", "error");
    } finally {
      setBusy(false);
    }
  };

  return (
    <Dialog open onOpenChange={(open) => !open && onClose()}>
      <DialogContent className="max-w-md">
        <DialogHeader>
          <DialogTitle>
            {modal.kind === "new-file" && "Create new text file"}
            {modal.kind === "new-folder" && "Create new folder"}
            {modal.kind === "rename" && `Rename / move ${modal.entry.name}`}
            {modal.kind === "delete" &&
              `Delete ${modal.entries.length} item${modal.entries.length === 1 ? "" : "s"}?`}
          </DialogTitle>
        </DialogHeader>

        {modal.kind === "delete" ? (
          <>
            <div className="p-4 text-xs text-fg-secondary">
              {modal.entries.some((e) => e.kind === "dir")
                ? "Selected directories and all files inside them will be deleted permanently."
                : "Selected files will be deleted permanently."}
            </div>
            <DialogFooter>
              <Button variant="secondary" size="default" onClick={onClose}>
                Cancel
              </Button>
              <Button
                variant="destructive"
                size="default"
                disabled={busy}
                onClick={() => void run(() => onDelete(modal.entries))}
              >
                {busy ? "Deleting..." : "Delete"}
              </Button>
            </DialogFooter>
          </>
        ) : (
          <form
            onSubmit={(e) => {
              e.preventDefault();
              const trimmed = value.trim().replace(/^\/+/, "");
              if (!trimmed) return;
              if (modal.kind === "new-file") void run(() => onCreateFile(trimmed));
              else if (modal.kind === "new-folder") void run(() => onCreateFolder(trimmed));
              else void run(() => onRename(modal.entry, trimmed));
            }}
          >
            <div className="flex flex-col gap-2 p-4">
              <Label htmlFor="fs-modal-path">
                {modal.kind === "rename" ? "New relative path" : `Name inside /${currentDir || ""}`}
              </Label>
              <Input
                id="fs-modal-path"
                autoFocus
                required
                value={value}
                onChange={(e) => setValue(e.target.value)}
                placeholder={modal.kind === "new-folder" ? "reports/q1" : "notes.md"}
                className="font-mono"
              />
            </div>
            <DialogFooter>
              <Button variant="secondary" size="default" onClick={onClose}>
                Cancel
              </Button>
              <Button type="submit" variant="default" size="default" disabled={busy}>
                {busy ? "Working..." : "Confirm"}
              </Button>
            </DialogFooter>
          </form>
        )}
      </DialogContent>
    </Dialog>
  );
}
