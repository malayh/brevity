import { lazy, Suspense, useEffect, useMemo, useRef, useState } from "react";
import { useNavigate, useParams } from "react-router-dom";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import {
  AlertTriangle,
  Bot,
  ChevronDown,
  ChevronRight,
  Copy,
  Download,
  Eye,
  FileArchive,
  FileCode,
  FilePlus,
  FileText,
  Film,
  Folder,
  FolderOpen,
  FolderPlus,
  FolderTree,
  Image as ImageIcon,
  Maximize2,
  Minimize2,
  Music,
  Pencil,
  RefreshCw,
  Save,
  Search,
  Trash2,
  Upload,
  WrapText,
  X,
} from "lucide-react";
import { ApiError, listAuditApi } from "../../lib/api";
import {
  classifyFile,
  formatBytes,
  formatEpoch,
  MAX_TEXT_PREVIEW_BYTES,
  monacoLanguage,
} from "../../lib/files";
import { useToast } from "../../lib/toast";
import {
  deleteFsPath,
  listFsDir,
  mkdirFsPath,
  presignFsFile,
  readFsTextFile,
  renameFsPath,
  writeFsFile,
  type FsDirEntry,
} from "./api";

const LazyMonaco = lazy(() =>
  import("../../components/MonacoCodeEditor").then((m) => ({ default: m.MonacoCodeEditor })),
);
const LazyDiff = lazy(() =>
  import("../../components/MonacoCodeEditor").then((m) => ({ default: m.MonacoDiffViewer })),
);

type SortKey = "name" | "size" | "mtime_sec";

export function FilesPage() {
  const { tenant = "", app = "", "*": splat = "" } = useParams();
  const navigate = useNavigate();
  const queryClient = useQueryClient();
  const toast = useToast();
  const uploadInputRef = useRef<HTMLInputElement>(null);

  const currentDir = splat.replace(/^\/+|\/+$/g, "");
  const [selectedFile, setSelectedFile] = useState<FsDirEntry | null>(null);
  const [selectedPath, setSelectedPath] = useState<string | null>(null);
  const [search, setSearch] = useState("");
  const [sortBy, setSortBy] = useState<SortKey>("name");
  const [sortAsc, setSortAsc] = useState(true);
  const [checkedNames, setCheckedNames] = useState<Set<string>>(new Set());
  const [expandedDirs, setExpandedDirs] = useState<Set<string>>(new Set([""]));
  const [treeCache, setTreeCache] = useState<Record<string, FsDirEntry[]>>({});
  const [expandedPreview, setExpandedPreview] = useState(false);
  const [dragOver, setDragOver] = useState(false);

  const [modal, setModal] = useState<
    | null
    | { kind: "new-file" }
    | { kind: "new-folder" }
    | { kind: "rename"; entry: FsDirEntry }
    | { kind: "delete"; entries: FsDirEntry[] }
  >(null);

  const dirQuery = useQuery({
    queryKey: ["fs", "list", tenant, app, currentDir],
    queryFn: () => listFsDir(tenant, app, currentDir),
    enabled: Boolean(tenant && app),
  });

  const auditQuery = useQuery({
    queryKey: ["audit", tenant, 20],
    queryFn: () => listAuditApi(tenant, 20),
    enabled: Boolean(tenant),
  });

  const lastAgentWrite = useMemo(() => {
    const rows = auditQuery.data ?? [];
    return rows.find(
      (r) =>
        r.agent_id &&
        r.app_slug === app &&
        (r.surface === "fs_http" || r.surface === "fs_grpc") &&
        r.action !== "read",
    );
  }, [auditQuery.data, app]);

  useEffect(() => {
    if (dirQuery.data) {
      setTreeCache((prev) => ({ ...prev, [currentDir]: dirQuery.data }));
    }
  }, [dirQuery.data, currentDir]);

  useEffect(() => {
    setCheckedNames(new Set());
  }, [currentDir, tenant, app]);

  const joinPath = (dir: string, name: string) => (dir ? `${dir}/${name}` : name);

  const navigateDir = (dir: string) => {
    const clean = dir.replace(/^\/+|\/+$/g, "");
    navigate(clean ? `/${tenant}/${app}/files/${clean}` : `/${tenant}/${app}/files`);
  };

  const refreshDir = async (dir = currentDir) => {
    await queryClient.invalidateQueries({ queryKey: ["fs", "list", tenant, app, dir] });
    const fresh = await listFsDir(tenant, app, dir);
    setTreeCache((prev) => ({ ...prev, [dir]: fresh }));
  };

  const toggleTreeDir = async (dir: string) => {
    const next = new Set(expandedDirs);
    if (next.has(dir)) {
      next.delete(dir);
    } else {
      next.add(dir);
      if (!treeCache[dir]) {
        try {
          const items = await listFsDir(tenant, app, dir);
          setTreeCache((prev) => ({ ...prev, [dir]: items }));
        } catch {
          return;
        }
      }
    }
    setExpandedDirs(next);
  };

  const sortedEntries = useMemo(() => {
    const q = search.trim().toLowerCase();
    const list = (dirQuery.data ?? []).filter((e) => !q || e.name.toLowerCase().includes(q));
    return [...list].sort((a, b) => {
      if (a.kind === "dir" && b.kind !== "dir") return -1;
      if (a.kind !== "dir" && b.kind === "dir") return 1;
      const cmp =
        sortBy === "name"
          ? a.name.localeCompare(b.name)
          : sortBy === "size"
            ? a.size - b.size
            : a.mtime_sec - b.mtime_sec;
      return sortAsc ? cmp : -cmp;
    });
  }, [dirQuery.data, search, sortBy, sortAsc]);

  const toggleSort = (key: SortKey) => {
    if (sortBy === key) setSortAsc(!sortAsc);
    else {
      setSortBy(key);
      setSortAsc(key === "name");
    }
  };

  const handleUploadFiles = async (fileList: FileList | File[]) => {
    const files = Array.from(fileList);
    if (files.length === 0) return;
    let uploaded = 0;
    for (const file of files) {
      const target = joinPath(currentDir, file.name);
      try {
        await writeFsFile(tenant, app, target, file);
        uploaded += 1;
      } catch (err) {
        toast.push(
          err instanceof Error ? `Upload failed (${file.name}): ${err.message}` : "Upload failed",
          "error",
        );
      }
    }
    if (uploaded > 0) {
      toast.push(`Uploaded ${uploaded} file${uploaded === 1 ? "" : "s"}`);
      await refreshDir();
    }
  };

  const crumbs = currentDir ? currentDir.split("/") : [];

  const renderTreeNodes = (dir: string, depth: number): React.ReactNode => {
    const children = (treeCache[dir] ?? []).filter((e) => e.kind === "dir");
    return children.map((child) => {
      const full = joinPath(dir, child.name);
      const isExp = expandedDirs.has(full);
      const isActive = full === currentDir;
      return (
        <div key={full}>
          <div
            className={`flex h-7 items-center gap-1 rounded-md pr-2 text-xs ${
              isActive ? "bg-selected font-medium text-fg" : "text-fg-secondary hover:bg-hover hover:text-fg"
            }`}
            style={{ paddingLeft: `${8 + depth * 12}px` }}
          >
            <button
              type="button"
              onClick={() => toggleTreeDir(full)}
              className="inline-flex h-5 w-5 shrink-0 items-center justify-center rounded hover:bg-hover cursor-pointer"
              aria-label={`Toggle ${child.name}`}
            >
              {isExp ? <ChevronDown className="h-3 w-3" /> : <ChevronRight className="h-3 w-3" />}
            </button>
            <button
              type="button"
              onClick={() => {
                navigateDir(full);
                if (!expandedDirs.has(full)) void toggleTreeDir(full);
              }}
              className="flex min-w-0 flex-1 items-center gap-1.5 text-left cursor-pointer"
            >
              {isActive ? (
                <FolderOpen className="h-3.5 w-3.5 shrink-0 text-brand-fg" />
              ) : (
                <Folder className="h-3.5 w-3.5 shrink-0 text-fg-muted" />
              )}
              <span className="truncate">{child.name}</span>
            </button>
          </div>
          {isExp && renderTreeNodes(full, depth + 1)}
        </div>
      );
    });
  };

  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
      <header className="flex flex-wrap items-center justify-between gap-2 border-b border-line-subtle bg-surface px-4 py-2">
        <div className="flex min-w-0 flex-wrap items-center gap-2">
          <span className="inline-flex items-center gap-1.5 text-sm font-semibold">
            <FolderTree className="h-4 w-4 text-brand-fg" />
            Files
          </span>
          <nav className="flex flex-wrap items-center gap-1 text-xs text-fg-secondary" aria-label="Breadcrumb">
            <button
              type="button"
              onClick={() => navigateDir("")}
              className="rounded px-1.5 py-0.5 hover:bg-hover hover:text-fg cursor-pointer"
            >
              /{app}
            </button>
            {crumbs.map((seg, idx) => {
              const target = crumbs.slice(0, idx + 1).join("/");
              return (
                <span key={target} className="inline-flex items-center gap-1">
                  <ChevronRight className="h-3 w-3 text-fg-muted" />
                  <button
                    type="button"
                    onClick={() => navigateDir(target)}
                    className={`rounded px-1.5 py-0.5 hover:bg-hover hover:text-fg cursor-pointer ${
                      idx === crumbs.length - 1 ? "font-semibold text-fg" : ""
                    }`}
                  >
                    {seg}
                  </button>
                </span>
              );
            })}
          </nav>
          {lastAgentWrite && (
            <span className="inline-flex h-5 items-center gap-1 rounded bg-[var(--brv-info)]/15 px-2 text-[11px] font-medium text-[var(--brv-info)] ring-1 ring-inset ring-[var(--brv-info)]/35">
              <Bot className="h-3 w-3" />
              agent:{lastAgentWrite.agent_id}
            </span>
          )}
        </div>

        <div className="flex flex-wrap items-center gap-1.5">
          <button
            type="button"
            onClick={() => setModal({ kind: "new-folder" })}
            className="inline-flex h-7 items-center gap-1.5 rounded-md border border-line bg-raised px-2.5 text-xs font-medium hover:border-line-strong cursor-pointer"
          >
            <FolderPlus className="h-3.5 w-3.5" />
            New folder
          </button>
          <button
            type="button"
            onClick={() => setModal({ kind: "new-file" })}
            className="inline-flex h-7 items-center gap-1.5 rounded-md border border-line bg-raised px-2.5 text-xs font-medium hover:border-line-strong cursor-pointer"
          >
            <FilePlus className="h-3.5 w-3.5" />
            New file
          </button>
          <button
            type="button"
            onClick={() => uploadInputRef.current?.click()}
            className="inline-flex h-7 items-center gap-1.5 rounded-md bg-brand px-2.5 text-xs font-medium text-fg-on-brand hover:bg-brand-hover cursor-pointer"
          >
            <Upload className="h-3.5 w-3.5" />
            Upload
          </button>
          <input
            ref={uploadInputRef}
            type="file"
            multiple
            className="hidden"
            onChange={(e) => {
              if (e.target.files) void handleUploadFiles(e.target.files);
              e.target.value = "";
            }}
          />
        </div>
      </header>

      <div className="flex flex-wrap items-center justify-between gap-2 border-b border-line-subtle bg-canvas px-4 py-1.5">
        <div className="flex items-center gap-2">
          <div className="flex h-7 w-60 items-center gap-1.5 rounded-md border border-line bg-raised px-2 focus-within:border-brand-border">
            <Search className="h-3.5 w-3.5 text-fg-muted" />
            <input
              type="search"
              value={search}
              onChange={(e) => setSearch(e.target.value)}
              placeholder="Filter files in folder..."
              className="w-full bg-transparent text-xs outline-none placeholder:text-fg-muted"
            />
          </div>
          <span className="text-xs text-fg-muted">{sortedEntries.length} items</span>
          {checkedNames.size > 0 && (
            <button
              type="button"
              onClick={() => {
                const entries = sortedEntries.filter((e) => checkedNames.has(e.name));
                if (entries.length > 0) setModal({ kind: "delete", entries });
              }}
              className="inline-flex h-7 items-center gap-1 rounded-md bg-[var(--brv-error)] px-2.5 text-xs font-medium text-white cursor-pointer"
            >
              <Trash2 className="h-3.5 w-3.5" />
              Delete ({checkedNames.size})
            </button>
          )}
        </div>
        <button
          type="button"
          onClick={() => void refreshDir()}
          className="inline-flex h-7 items-center gap-1 rounded-md px-2 text-xs text-fg-secondary hover:bg-hover hover:text-fg cursor-pointer"
        >
          <RefreshCw className="h-3.5 w-3.5" />
          Refresh
        </button>
      </div>

      <div className="flex min-h-0 flex-1 flex-col overflow-hidden lg:flex-row">
        {!expandedPreview && (
          <aside className="max-h-36 shrink-0 overflow-y-auto border-b border-line-subtle bg-surface p-2 lg:max-h-none lg:w-52 lg:border-r lg:border-b-0">
            <div className="px-2 py-1 text-[10px] font-semibold uppercase tracking-wider text-fg-muted">
              Directories
            </div>
            <button
              type="button"
              onClick={() => navigateDir("")}
              className={`flex h-7 w-full items-center gap-1.5 rounded-md px-2 text-left text-xs cursor-pointer ${
                currentDir === ""
                  ? "bg-selected font-medium text-fg"
                  : "text-fg-secondary hover:bg-hover hover:text-fg"
              }`}
            >
              <FolderOpen className="h-3.5 w-3.5 text-brand-fg" />
              <span>/ ({app})</span>
            </button>
            {renderTreeNodes("", 1)}
          </aside>
        )}

        {!expandedPreview && (
          <section
            onDragOver={(e) => {
              e.preventDefault();
              setDragOver(true);
            }}
            onDragLeave={() => setDragOver(false)}
            onDrop={(e) => {
              e.preventDefault();
              setDragOver(false);
              if (e.dataTransfer.files.length > 0) void handleUploadFiles(e.dataTransfer.files);
            }}
            className={`flex min-h-0 min-w-0 flex-1 flex-col overflow-auto bg-canvas ${
              dragOver ? "ring-2 ring-inset ring-brand" : ""
            }`}
          >
            {dirQuery.isLoading ? (
              <div className="grid flex-1 place-items-center text-xs text-fg-muted">Loading files...</div>
            ) : sortedEntries.length === 0 ? (
              <div className="flex flex-1 flex-col items-center justify-center gap-2 p-8 text-center">
                <FolderOpen className="h-8 w-8 text-fg-muted" />
                <div className="text-sm font-semibold">This folder is empty</div>
                <p className="max-w-xs text-xs text-fg-secondary">
                  Drop files here, upload from disk, or create a text file to edit in Monaco.
                </p>
              </div>
            ) : (
              <table className="w-full border-collapse text-xs">
                <thead>
                  <tr className="sticky top-0 z-10 border-b border-line bg-surface text-left text-[11px] uppercase tracking-wide text-fg-muted">
                    <th className="w-8 px-3 py-2"></th>
                    <th className="px-3 py-2">
                      <button type="button" onClick={() => toggleSort("name")} className="cursor-pointer hover:text-fg">
                        Name {sortBy === "name" ? (sortAsc ? "↑" : "↓") : ""}
                      </button>
                    </th>
                    <th className="px-3 py-2">
                      <button type="button" onClick={() => toggleSort("size")} className="cursor-pointer hover:text-fg">
                        Size {sortBy === "size" ? (sortAsc ? "↑" : "↓") : ""}
                      </button>
                    </th>
                    <th className="px-3 py-2">
                      <button type="button" onClick={() => toggleSort("mtime_sec")} className="cursor-pointer hover:text-fg">
                        Modified {sortBy === "mtime_sec" ? (sortAsc ? "↑" : "↓") : ""}
                      </button>
                    </th>
                    <th className="w-24 px-3 py-2"></th>
                  </tr>
                </thead>
                <tbody>
                  {sortedEntries.map((entry) => {
                    const full = joinPath(currentDir, entry.name);
                    const isSel = full === selectedPath;
                    return (
                      <tr
                        key={entry.name}
                        onClick={() => {
                          if (entry.kind === "dir") {
                            navigateDir(full);
                          } else {
                            setSelectedFile(entry);
                            setSelectedPath(full);
                          }
                        }}
                        className={`cursor-pointer border-b border-line-subtle ${
                          isSel ? "bg-selected" : "hover:bg-hover"
                        }`}
                      >
                        <td className="px-3 py-2" onClick={(e) => e.stopPropagation()}>
                          <input
                            type="checkbox"
                            checked={checkedNames.has(entry.name)}
                            onChange={(e) => {
                              const next = new Set(checkedNames);
                              if (e.target.checked) next.add(entry.name);
                              else next.delete(entry.name);
                              setCheckedNames(next);
                            }}
                          />
                        </td>
                        <td className="px-3 py-2">
                          <div className="flex items-center gap-2">
                            <EntryIcon entry={entry} />
                            <span className="font-mono font-medium">
                              {entry.name}
                              {entry.kind === "dir" ? "/" : ""}
                            </span>
                          </div>
                        </td>
                        <td className="px-3 py-2 font-mono text-fg-secondary">
                          {entry.kind === "dir" ? "—" : formatBytes(entry.size)}
                        </td>
                        <td className="px-3 py-2 text-fg-secondary">{formatEpoch(entry.mtime_sec)}</td>
                        <td className="px-3 py-2 text-right" onClick={(e) => e.stopPropagation()}>
                          <div className="inline-flex items-center gap-0.5">
                            <button
                              type="button"
                              title="Copy path"
                              onClick={() => {
                                void navigator.clipboard?.writeText(`fs://${full}`);
                                toast.push(`Copied fs://${full}`);
                              }}
                              className="inline-flex h-6 w-6 items-center justify-center rounded text-fg-muted hover:bg-hover hover:text-fg cursor-pointer"
                            >
                              <Copy className="h-3.5 w-3.5" />
                            </button>
                            <button
                              type="button"
                              title="Rename or move"
                              onClick={() => setModal({ kind: "rename", entry })}
                              className="inline-flex h-6 w-6 items-center justify-center rounded text-fg-muted hover:bg-hover hover:text-fg cursor-pointer"
                            >
                              <Pencil className="h-3.5 w-3.5" />
                            </button>
                            <button
                              type="button"
                              title="Delete"
                              onClick={() => setModal({ kind: "delete", entries: [entry] })}
                              className="inline-flex h-6 w-6 items-center justify-center rounded text-fg-muted hover:bg-hover hover:text-[var(--brv-error)] cursor-pointer"
                            >
                              <Trash2 className="h-3.5 w-3.5" />
                            </button>
                          </div>
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            )}
          </section>
        )}

        <aside
          className={`flex min-h-0 flex-col border-t border-line bg-surface lg:border-t-0 lg:border-l ${
            expandedPreview ? "w-full flex-1 border-l-0" : "h-1/2 lg:h-auto lg:w-[46%] lg:min-w-[360px]"
          }`}
        >
          <FsPreviewPane
            tenant={tenant}
            app={app}
            file={selectedFile}
            path={selectedPath}
            expanded={expandedPreview}
            onToggleExpand={() => setExpandedPreview((v) => !v)}
            onSaved={() => void refreshDir()}
          />
        </aside>
      </div>

      {modal && (
        <FsActionModal
          modal={modal}
          currentDir={currentDir}
          onClose={() => setModal(null)}
          onCreateFile={async (name) => {
            const full = joinPath(currentDir, name);
            await writeFsFile(tenant, app, full, "");
            toast.push(`Created ${full}`);
            await refreshDir();
            setSelectedPath(full);
            setSelectedFile({ name, kind: "file", size: 0, mode: 0o644, mtime_sec: Math.floor(Date.now() / 1000) });
          }}
          onCreateFolder={async (name) => {
            const full = joinPath(currentDir, name);
            await mkdirFsPath(tenant, app, full);
            toast.push(`Created folder ${full}`);
            await refreshDir();
          }}
          onRename={async (fromEntry, nextPath) => {
            const fromFull = joinPath(currentDir, fromEntry.name);
            await renameFsPath(tenant, app, fromFull, nextPath);
            toast.push(`Moved to ${nextPath}`);
            if (selectedPath === fromFull) {
              setSelectedPath(nextPath);
              setSelectedFile({ ...fromEntry, name: nextPath.split("/").pop() || fromEntry.name });
            }
            await refreshDir();
          }}
          onDelete={async (entries) => {
            for (const entry of entries) {
              const full = joinPath(currentDir, entry.name);
              await deleteFsPath(tenant, app, full, entry.kind === "dir");
              if (selectedPath === full) {
                setSelectedPath(null);
                setSelectedFile(null);
              }
            }
            setCheckedNames(new Set());
            toast.push(`Deleted ${entries.length} item${entries.length === 1 ? "" : "s"}`);
            await refreshDir();
          }}
        />
      )}
    </div>
  );
}

function EntryIcon({ entry }: { entry: FsDirEntry }) {
  if (entry.kind === "dir") return <Folder className="h-4 w-4 shrink-0 text-brand-fg" />;
  const kind = classifyFile(entry.name);
  if (kind === "image") return <ImageIcon className="h-4 w-4 shrink-0 text-fg-muted" />;
  if (kind === "video") return <Film className="h-4 w-4 shrink-0 text-fg-muted" />;
  if (kind === "audio") return <Music className="h-4 w-4 shrink-0 text-fg-muted" />;
  if (kind === "text") return <FileCode className="h-4 w-4 shrink-0 text-fg-muted" />;
  if (kind === "pdf") return <FileText className="h-4 w-4 shrink-0 text-fg-muted" />;
  return <FileArchive className="h-4 w-4 shrink-0 text-fg-muted" />;
}

function FsPreviewPane({
  tenant,
  app,
  file,
  path,
  expanded,
  onToggleExpand,
  onSaved,
}: {
  tenant: string;
  app: string;
  file: FsDirEntry | null;
  path: string | null;
  expanded: boolean;
  onToggleExpand: () => void;
  onSaved: () => void;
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
  const dirty = effectiveKind === "text" && content !== savedContent;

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
        const urls = await presignFsFile(tenant, app, path, 3600);
        if (!cancelled) setSigned(urls);
        if (effectiveKind === "text") {
          const res = await readFsTextFile(tenant, app, path);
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
  }, [tenant, app, path, effectiveKind]);

  const handleSave = async (forceOverwrite = false) => {
    if (!path || saving) return;
    setSaving(true);
    try {
      const res = await writeFsFile(
        tenant,
        app,
        path,
        content,
        forceOverwrite ? undefined : etag,
      );
      setEtag(res.etag);
      setSavedContent(content);
      setConflict(null);
      toast.push(`Saved ${path.split("/").pop()}`);
      onSaved();
    } catch (err) {
      if (err instanceof ApiError && err.status === 412) {
        try {
          const latest = await readFsTextFile(tenant, app, path);
          setConflict({ remoteContent: latest.content, remoteEtag: latest.etag });
          toast.push("File changed on server since you opened it (412)", "warn");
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
      <div className="flex flex-1 flex-col items-center justify-center gap-2 p-6 text-center text-xs text-fg-muted">
        <FileCode className="h-7 w-7" />
        <div className="font-semibold text-fg">No file selected</div>
        <p className="max-w-xs">Select a file to preview media, edit text in Monaco, or download binaries.</p>
      </div>
    );
  }

  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
      <div className="flex flex-wrap items-center justify-between gap-2 border-b border-line-subtle bg-surface px-3 py-2">
        <div className="flex min-w-0 items-center gap-2">
          <span className="truncate font-mono text-xs font-semibold">{path}</span>
          {effectiveKind === "text" &&
            (dirty ? (
              <span className="rounded bg-[var(--brv-warn)]/15 px-1.5 py-0.5 text-[10px] font-medium text-[var(--brv-warn)]">
                Unsaved
              </span>
            ) : (
              <span className="rounded bg-[var(--brv-ok)]/15 px-1.5 py-0.5 text-[10px] font-medium text-[var(--brv-ok)]">
                Saved
              </span>
            ))}
        </div>

        <div className="flex items-center gap-1">
          {effectiveKind === "text" && (
            <>
              <button
                type="button"
                title="Toggle word wrap"
                onClick={() => setWordWrap((v) => !v)}
                className={`inline-flex h-7 w-7 items-center justify-center rounded-md text-xs cursor-pointer ${
                  wordWrap ? "bg-selected text-brand-fg" : "text-fg-secondary hover:bg-hover"
                }`}
              >
                <WrapText className="h-3.5 w-3.5" />
              </button>
              <button
                type="button"
                onClick={() => setMinimap((v) => !v)}
                className={`inline-flex h-7 items-center rounded-md px-2 text-[11px] cursor-pointer ${
                  minimap ? "bg-selected text-brand-fg" : "text-fg-secondary hover:bg-hover"
                }`}
              >
                Map
              </button>
              {path.toLowerCase().endsWith(".md") && (
                <button
                  type="button"
                  onClick={() => setMdPreview((v) => !v)}
                  className="inline-flex h-7 items-center gap-1 rounded-md px-2 text-xs text-fg-secondary hover:bg-hover cursor-pointer"
                >
                  <Eye className="h-3.5 w-3.5" />
                  {mdPreview ? "Code" : "Preview"}
                </button>
              )}
              <button
                type="button"
                disabled={saving}
                onClick={() => void handleSave(false)}
                className="inline-flex h-7 items-center gap-1 rounded-md bg-brand px-2.5 text-xs font-medium text-fg-on-brand hover:bg-brand-hover disabled:opacity-50 cursor-pointer"
              >
                <Save className="h-3.5 w-3.5" />
                {saving ? "Saving..." : "Save"}
              </button>
            </>
          )}
          {signed && (
            <a
              href={signed.downloadUrl}
              download={file.name}
              className="inline-flex h-7 items-center gap-1 rounded-md border border-line bg-raised px-2 text-xs hover:border-line-strong"
            >
              <Download className="h-3.5 w-3.5" />
              Download
            </a>
          )}
          <button
            type="button"
            onClick={onToggleExpand}
            title={expanded ? "Restore split" : "Expand pane"}
            className="inline-flex h-7 w-7 items-center justify-center rounded-md text-fg-secondary hover:bg-hover hover:text-fg cursor-pointer"
          >
            {expanded ? <Minimize2 className="h-3.5 w-3.5" /> : <Maximize2 className="h-3.5 w-3.5" />}
          </button>
        </div>
      </div>

      {loading ? (
        <div className="grid flex-1 place-items-center text-xs text-fg-muted">Loading preview...</div>
      ) : conflict ? (
        <div className="flex min-h-0 flex-1 flex-col">
          <div className="flex flex-wrap items-center justify-between gap-2 border-b border-[var(--brv-warn)]/40 bg-[var(--brv-warn)]/15 px-3 py-2 text-xs">
            <div className="flex items-center gap-1.5 text-[var(--brv-warn)]">
              <AlertTriangle className="h-4 w-4 shrink-0" />
              <span>
                <b>412 Conflict:</b> File modified concurrently. Left = server latest, Right = your draft.
              </span>
            </div>
            <div className="flex items-center gap-1.5">
              <button
                type="button"
                onClick={() => {
                  setContent(conflict.remoteContent);
                  setSavedContent(conflict.remoteContent);
                  setEtag(conflict.remoteEtag);
                  setConflict(null);
                  toast.push("Reloaded latest version");
                }}
                className="inline-flex h-7 items-center gap-1 rounded-md border border-line bg-raised px-2.5 text-xs font-medium cursor-pointer"
              >
                <RefreshCw className="h-3.5 w-3.5" />
                Reload latest
              </button>
              <button
                type="button"
                onClick={() => void handleSave(true)}
                className="inline-flex h-7 items-center gap-1 rounded-md bg-brand px-2.5 text-xs font-medium text-fg-on-brand cursor-pointer"
              >
                Overwrite with mine
              </button>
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
          <div className="flex-1 overflow-auto p-5">
            <pre className="whitespace-pre-wrap font-sans text-sm leading-relaxed text-fg">{content}</pre>
          </div>
        ) : (
          <div className="flex min-h-0 flex-1 flex-col">
            <div className="min-h-0 flex-1">
              <Suspense fallback={<div className="p-4 text-xs text-fg-muted">Loading Monaco editor...</div>}>
                <LazyMonaco
                  value={content}
                  language={monacoLanguage(file.name)}
                  wordWrap={wordWrap}
                  minimap={minimap}
                  onChange={setContent}
                  onSave={() => void handleSave(false)}
                />
              </Suspense>
            </div>
            <div className="flex items-center justify-between border-t border-line-subtle bg-surface px-3 py-1 font-mono text-[11px] text-fg-muted">
              <span>{monacoLanguage(file.name).toUpperCase()} · UTF-8</span>
              <span>{etag ? `ETag ${etag.slice(0, 18)}` : "FS editable"}</span>
            </div>
          </div>
        )
      ) : effectiveKind === "image" && signed ? (
        <div className="flex flex-1 flex-col items-center justify-center gap-4 overflow-auto p-5">
          <div className="flex items-center gap-2">
            <button
              type="button"
              onClick={() => setZoom((z) => Math.max(50, z - 25))}
              className="rounded border border-line bg-raised px-2 py-0.5 text-xs cursor-pointer"
            >
              −
            </button>
            <span className="font-mono text-xs text-fg-muted">{zoom}%</span>
            <button
              type="button"
              onClick={() => setZoom((z) => Math.min(200, z + 25))}
              className="rounded border border-line bg-raised px-2 py-0.5 text-xs cursor-pointer"
            >
              +
            </button>
          </div>
          <img
            src={signed.signedUrl}
            alt={file.name}
            style={{ transform: `scale(${zoom / 100})` }}
            className="max-h-[65%] max-w-full rounded-md border border-line object-contain transition-transform"
          />
          <FileMetaCard path={path} file={file} />
        </div>
      ) : effectiveKind === "video" && signed ? (
        <div className="flex flex-1 flex-col items-center justify-center gap-4 overflow-auto p-5">
          <video
            key={signed.signedUrl}
            controls
            src={signed.signedUrl}
            className="max-h-[65%] w-full max-w-xl rounded-lg border border-line bg-black"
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
  file: FsDirEntry;
  note?: string;
  downloadUrl?: string;
}) {
  return (
    <div className="w-full max-w-md rounded-lg border border-line bg-canvas p-4 text-xs">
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
        <a
          href={downloadUrl}
          download={file.name}
          className="mt-4 inline-flex h-8 w-full items-center justify-center gap-1.5 rounded-md bg-brand px-3 text-xs font-medium text-fg-on-brand hover:bg-brand-hover"
        >
          <Download className="h-3.5 w-3.5" />
          Download ({formatBytes(file.size)})
        </a>
      )}
    </div>
  );
}

function FsActionModal({
  modal,
  currentDir,
  onClose,
  onCreateFile,
  onCreateFolder,
  onRename,
  onDelete,
}: {
  modal:
    | { kind: "new-file" }
    | { kind: "new-folder" }
    | { kind: "rename"; entry: FsDirEntry }
    | { kind: "delete"; entries: FsDirEntry[] };
  currentDir: string;
  onClose: () => void;
  onCreateFile: (name: string) => Promise<void>;
  onCreateFolder: (name: string) => Promise<void>;
  onRename: (entry: FsDirEntry, to: string) => Promise<void>;
  onDelete: (entries: FsDirEntry[]) => Promise<void>;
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
    <div className="fixed inset-0 z-50 grid place-items-center bg-black/60 p-4" onClick={onClose}>
      <div
        className="w-full max-w-md overflow-hidden rounded-lg border border-line bg-overlay shadow-2xl"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="flex items-center justify-between border-b border-line-subtle px-4 py-3">
          <b className="text-sm">
            {modal.kind === "new-file" && "Create new text file"}
            {modal.kind === "new-folder" && "Create new folder"}
            {modal.kind === "rename" && `Rename / move ${modal.entry.name}`}
            {modal.kind === "delete" && `Delete ${modal.entries.length} item${modal.entries.length === 1 ? "" : "s"}?`}
          </b>
          <button type="button" onClick={onClose} className="text-fg-muted hover:text-fg cursor-pointer">
            <X className="h-4 w-4" />
          </button>
        </div>

        {modal.kind === "delete" ? (
          <>
            <div className="p-4 text-xs text-fg-secondary">
              {modal.entries.some((e) => e.kind === "dir")
                ? "Selected directories and all files inside them will be deleted permanently."
                : "Selected files will be deleted permanently."}
            </div>
            <div className="flex justify-end gap-2 border-t border-line-subtle px-4 py-3">
              <button type="button" onClick={onClose} className="h-8 rounded-md border border-line bg-raised px-3 text-xs cursor-pointer">
                Cancel
              </button>
              <button
                type="button"
                disabled={busy}
                onClick={() => void run(() => onDelete(modal.entries))}
                className="h-8 rounded-md bg-[var(--brv-error)] px-3 text-xs font-medium text-white disabled:opacity-50 cursor-pointer"
              >
                {busy ? "Deleting..." : "Delete"}
              </button>
            </div>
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
            <div className="p-4">
              <label className="mb-1.5 block text-xs font-medium">
                {modal.kind === "rename" ? "New relative path" : `Name inside /${currentDir || ""}`}
              </label>
              <input
                autoFocus
                required
                value={value}
                onChange={(e) => setValue(e.target.value)}
                placeholder={modal.kind === "new-folder" ? "reports/q1" : "notes.md"}
                className="h-8 w-full rounded-md border border-line bg-raised px-2.5 font-mono text-xs outline-none focus:border-brand-border"
              />
            </div>
            <div className="flex justify-end gap-2 border-t border-line-subtle px-4 py-3">
              <button type="button" onClick={onClose} className="h-8 rounded-md border border-line bg-raised px-3 text-xs cursor-pointer">
                Cancel
              </button>
              <button
                type="submit"
                disabled={busy}
                className="h-8 rounded-md bg-brand px-3 text-xs font-medium text-fg-on-brand hover:bg-brand-hover disabled:opacity-50 cursor-pointer"
              >
                {busy ? "Working..." : "Confirm"}
              </button>
            </div>
          </form>
        )}
      </div>
    </div>
  );
}
