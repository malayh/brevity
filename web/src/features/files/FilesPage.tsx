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
} from "lucide-react";
import { AppFilterDropdown, useAppFilter } from "@/components/AppFilterDropdown";
import { MarkdownPreview, isMarkdownPath } from "@/components/MarkdownPreview";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { Checkbox } from "@/components/ui/checkbox";
import {
  Dialog,
  DialogContent,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { ApiError, getTenantCatalogApi, listAuditApi } from "@/lib/api";
import {
  classifyFile,
  formatBytes,
  formatEpoch,
  MAX_TEXT_PREVIEW_BYTES,
  monacoLanguage,
} from "@/lib/files";
import { useToast } from "@/lib/toast";
import { cn } from "@/lib/utils";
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
  import("@/components/MonacoCodeEditor").then((m) => ({ default: m.MonacoCodeEditor })),
);
const LazyDiff = lazy(() =>
  import("@/components/MonacoCodeEditor").then((m) => ({ default: m.MonacoDiffViewer })),
);

type SortKey = "name" | "size" | "mtime_sec";

export function FilesPage() {
  const { tenant = "", app: routeApp = "", "*": splat = "" } = useParams();
  const navigate = useNavigate();
  const queryClient = useQueryClient();
  const toast = useToast();
  const uploadInputRef = useRef<HTMLInputElement>(null);

  const catalogQuery = useQuery({
    queryKey: ["tenant", "catalog", tenant],
    queryFn: () => getTenantCatalogApi(tenant),
    enabled: Boolean(tenant),
    staleTime: 30_000,
  });

  const allAppSummaries = useMemo(
    () => (catalogQuery.data?.apps ?? []).map((a) => a.app),
    [catalogQuery.data],
  );
  const allAppSlugs = useMemo(() => allAppSummaries.map((a) => a.slug), [allAppSummaries]);
  const { selected: selectedApps, setSelected: setSelectedApps, matches: appMatches, querySuffix } =
    useAppFilter(allAppSlugs);

  const visibleApps = useMemo(
    () => allAppSummaries.filter((a) => appMatches(a.slug)),
    [allAppSummaries, appMatches],
  );

  const app = routeApp;
  const currentDir = app ? splat.replace(/^\/+|\/+$/g, "") : "";
  const [selectedFile, setSelectedFile] = useState<FsDirEntry | null>(null);
  const [selectedPath, setSelectedPath] = useState<string | null>(null);
  const [search, setSearch] = useState("");
  const [sortBy, setSortBy] = useState<SortKey>("name");
  const [sortAsc, setSortAsc] = useState(true);
  const [checkedNames, setCheckedNames] = useState<Set<string>>(new Set());
  const [expandedNodes, setExpandedNodes] = useState<Set<string>>(new Set());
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
        (!app || r.app_slug === app) &&
        (r.surface === "fs_http" || r.surface === "fs_grpc") &&
        r.action !== "read",
    );
  }, [auditQuery.data, app]);

  const treeKey = (targetApp: string, relDir: string) => `${targetApp}:${relDir}`;

  useEffect(() => {
    if (app && dirQuery.data) {
      const k = treeKey(app, currentDir);
      setTreeCache((prev) => ({ ...prev, [k]: dirQuery.data }));
      setExpandedNodes((prev) => {
        const next = new Set(prev);
        next.add(treeKey(app, ""));
        if (currentDir) next.add(k);
        return next;
      });
    }
  }, [dirQuery.data, app, currentDir]);

  useEffect(() => {
    setCheckedNames(new Set());
  }, [currentDir, tenant, app]);

  useEffect(() => {
    setSelectedFile(null);
    setSelectedPath(null);
  }, [tenant, app]);

  const joinPath = (dir: string, name: string) => (dir ? `${dir}/${name}` : name);

  const navigateRoot = () => {
    navigate(`/${tenant}/files${querySuffix}`);
  };

  const navigateDir = (targetApp: string, dir = "") => {
    const clean = dir.replace(/^\/+|\/+$/g, "");
    const base = clean ? `/${tenant}/files/${targetApp}/${clean}` : `/${tenant}/files/${targetApp}`;
    navigate(`${base}${querySuffix}`);
  };

  const refreshDir = async (targetApp = app, dir = currentDir) => {
    if (!targetApp) {
      await queryClient.invalidateQueries({ queryKey: ["tenant", "catalog", tenant] });
      return;
    }
    await queryClient.invalidateQueries({ queryKey: ["fs", "list", tenant, targetApp, dir] });
    const fresh = await listFsDir(tenant, targetApp, dir);
    setTreeCache((prev) => ({ ...prev, [treeKey(targetApp, dir)]: fresh }));
  };

  const toggleTreeDir = async (targetApp: string, dir: string) => {
    const k = treeKey(targetApp, dir);
    const next = new Set(expandedNodes);
    if (next.has(k)) {
      next.delete(k);
    } else {
      next.add(k);
      if (!treeCache[k]) {
        try {
          const items = await listFsDir(tenant, targetApp, dir);
          setTreeCache((prev) => ({ ...prev, [k]: items }));
        } catch {
          return;
        }
      }
    }
    setExpandedNodes(next);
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

  const filteredRootApps = useMemo(() => {
    const q = search.trim().toLowerCase();
    return visibleApps.filter((a) => !q || a.slug.toLowerCase().includes(q));
  }, [visibleApps, search]);

  const toggleSort = (key: SortKey) => {
    if (sortBy === key) setSortAsc(!sortAsc);
    else {
      setSortBy(key);
      setSortAsc(key === "name");
    }
  };

  const handleUploadFiles = async (fileList: FileList | File[]) => {
    if (!app) return;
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

  const renderTreeNodes = (targetApp: string, dir: string, depth: number): React.ReactNode => {
    const children = (treeCache[treeKey(targetApp, dir)] ?? []).filter((e) => e.kind === "dir");
    return children.map((child) => {
      const full = joinPath(dir, child.name);
      const nodeKey = treeKey(targetApp, full);
      const isExp = expandedNodes.has(nodeKey);
      const isActive = targetApp === app && full === currentDir;
      return (
        <div key={nodeKey}>
          <div
            className={cn(
              "flex h-7 items-center gap-1 rounded-[6px] pr-2 text-xs transition-colors",
              isActive ? "bg-selected font-medium text-fg" : "text-fg-secondary hover:bg-hover hover:text-fg",
            )}
            style={{ paddingLeft: `${8 + depth * 12}px` }}
          >
            <button
              type="button"
              onClick={() => void toggleTreeDir(targetApp, full)}
              className="inline-flex h-5 w-5 shrink-0 cursor-pointer items-center justify-center rounded hover:bg-hover"
              aria-label={`Toggle ${child.name}`}
            >
              {isExp ? <ChevronDown className="h-3 w-3" /> : <ChevronRight className="h-3 w-3" />}
            </button>
            <button
              type="button"
              onClick={() => {
                navigateDir(targetApp, full);
                if (!expandedNodes.has(nodeKey)) void toggleTreeDir(targetApp, full);
              }}
              className="flex min-w-0 flex-1 cursor-pointer items-center gap-1.5 text-left"
            >
              {isActive ? (
                <FolderOpen className="h-3.5 w-3.5 shrink-0 text-brand-fg" />
              ) : (
                <Folder className="h-3.5 w-3.5 shrink-0 text-fg-muted" />
              )}
              <span className="truncate">{child.name}</span>
            </button>
          </div>
          {isExp && renderTreeNodes(targetApp, full, depth + 1)}
        </div>
      );
    });
  };

  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
      <header className="flex min-h-12 flex-wrap items-center justify-between gap-3 border-b border-line-subtle bg-surface px-4 py-2">
        <div className="flex min-w-0 flex-wrap items-center gap-2.5">
          <span className="inline-flex items-center gap-2 text-base font-semibold tracking-tight">
            <FolderTree className="h-4 w-4 text-brand-fg" />
            Files
          </span>
          <nav className="flex flex-wrap items-center gap-1 text-xs text-fg-secondary" aria-label="Breadcrumb">
            <Button
              variant="ghost"
              size="xs"
              onClick={navigateRoot}
              className={!app ? "font-semibold text-fg" : ""}
            >
              /{tenant}
            </Button>
            {app && (
              <span className="inline-flex items-center gap-1">
                <ChevronRight className="h-3 w-3 text-fg-muted" />
                <Button
                  variant="ghost"
                  size="xs"
                  onClick={() => navigateDir(app, "")}
                  className={crumbs.length === 0 ? "font-semibold text-fg" : ""}
                >
                  {app}
                </Button>
              </span>
            )}
            {crumbs.map((seg, idx) => {
              const target = crumbs.slice(0, idx + 1).join("/");
              return (
                <span key={target} className="inline-flex items-center gap-1">
                  <ChevronRight className="h-3 w-3 text-fg-muted" />
                  <Button
                    variant="ghost"
                    size="xs"
                    onClick={() => navigateDir(app, target)}
                    className={idx === crumbs.length - 1 ? "font-semibold text-fg" : ""}
                  >
                    {seg}
                  </Button>
                </span>
              );
            })}
          </nav>
          {lastAgentWrite && (
            <Badge variant="info">
              <Bot />
              agent:{lastAgentWrite.agent_id}
            </Badge>
          )}
        </div>

        <div className="flex flex-wrap items-center gap-1.5">
          <AppFilterDropdown
            apps={allAppSummaries}
            selected={selectedApps}
            onChange={setSelectedApps}
          />
          <Button
            variant="secondary"
            size="sm"
            disabled={!app}
            title={!app ? "Open an app folder first" : undefined}
            onClick={() => setModal({ kind: "new-folder" })}
          >
            <FolderPlus />
            New folder
          </Button>
          <Button
            variant="secondary"
            size="sm"
            disabled={!app}
            title={!app ? "Open an app folder first" : undefined}
            onClick={() => setModal({ kind: "new-file" })}
          >
            <FilePlus />
            New file
          </Button>
          <Button
            variant="default"
            size="sm"
            disabled={!app}
            title={!app ? "Open an app folder first" : undefined}
            onClick={() => uploadInputRef.current?.click()}
          >
            <Upload />
            Upload
          </Button>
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

      <div className="flex flex-wrap items-center justify-between gap-2 border-b border-line-subtle bg-canvas px-4 py-2">
        <div className="flex items-center gap-2">
          <div className="relative w-60">
            <Search className="pointer-events-none absolute top-1/2 left-2.5 h-3.5 w-3.5 -translate-y-1/2 text-fg-muted" />
            <Input
              uiSize="sm"
              type="search"
              value={search}
              onChange={(e) => setSearch(e.target.value)}
              placeholder={app ? "Filter files in folder..." : "Filter app directories..."}
              className="pl-8"
            />
          </div>
          <span className="text-xs text-fg-muted">
            {app ? `${sortedEntries.length} items` : `${filteredRootApps.length} apps`}
          </span>
          {app && checkedNames.size > 0 && (
            <Button
              variant="destructive"
              size="sm"
              onClick={() => {
                const entries = sortedEntries.filter((e) => checkedNames.has(e.name));
                if (entries.length > 0) setModal({ kind: "delete", entries });
              }}
            >
              <Trash2 />
              Delete ({checkedNames.size})
            </Button>
          )}
        </div>
        <Button variant="ghost" size="sm" onClick={() => void refreshDir()}>
          <RefreshCw />
          Refresh
        </Button>
      </div>

      <div className="flex min-h-0 flex-1 flex-col overflow-hidden min-[960px]:flex-row">
        {!expandedPreview && (
          <aside className="max-h-36 shrink-0 overflow-y-auto border-b border-line-subtle bg-surface px-2 py-2.5 min-[960px]:max-h-none min-[960px]:w-[196px] min-[960px]:border-r min-[960px]:border-b-0 xl:w-[224px]">
            <div className="px-2 py-1 text-[11px] font-semibold uppercase tracking-[0.03em] text-fg-muted">
              Directories
            </div>
            <button
              type="button"
              onClick={navigateRoot}
              className={cn(
                "flex h-7 w-full cursor-pointer items-center gap-1.5 rounded-[6px] px-2 text-left text-xs transition-colors",
                !app
                  ? "bg-selected font-medium text-fg"
                  : "text-fg-secondary hover:bg-hover hover:text-fg",
              )}
            >
              <FolderOpen className="h-3.5 w-3.5 text-brand-fg" />
              <span className="truncate">/{tenant}</span>
            </button>
            {visibleApps.map((a) => {
              const rootKey = treeKey(a.slug, "");
              const isExp = expandedNodes.has(rootKey);
              const isActive = app === a.slug && currentDir === "";
              return (
                <div key={a.id}>
                  <div
                    className={cn(
                      "flex h-7 items-center gap-1 rounded-[6px] pr-2 text-xs transition-colors",
                      isActive
                        ? "bg-selected font-medium text-fg"
                        : "text-fg-secondary hover:bg-hover hover:text-fg",
                    )}
                    style={{ paddingLeft: "14px" }}
                  >
                    <button
                      type="button"
                      onClick={() => void toggleTreeDir(a.slug, "")}
                      className="inline-flex h-5 w-5 shrink-0 cursor-pointer items-center justify-center rounded hover:bg-hover"
                      aria-label={`Toggle ${a.slug}`}
                    >
                      {isExp ? (
                        <ChevronDown className="h-3 w-3" />
                      ) : (
                        <ChevronRight className="h-3 w-3" />
                      )}
                    </button>
                    <button
                      type="button"
                      onClick={() => {
                        navigateDir(a.slug, "");
                        if (!expandedNodes.has(rootKey)) void toggleTreeDir(a.slug, "");
                      }}
                      className="flex min-w-0 flex-1 cursor-pointer items-center gap-1.5 text-left"
                    >
                      {isActive ? (
                        <FolderOpen className="h-3.5 w-3.5 shrink-0 text-brand-fg" />
                      ) : (
                        <Folder className="h-3.5 w-3.5 shrink-0 text-fg-muted" />
                      )}
                      <span className="truncate font-mono">{a.slug}/</span>
                    </button>
                  </div>
                  {isExp && renderTreeNodes(a.slug, "", 2)}
                </div>
              );
            })}
          </aside>
        )}

        {!expandedPreview && (
          <section
            onDragOver={(e) => {
              if (!app) return;
              e.preventDefault();
              setDragOver(true);
            }}
            onDragLeave={() => setDragOver(false)}
            onDrop={(e) => {
              if (!app) return;
              e.preventDefault();
              setDragOver(false);
              if (e.dataTransfer.files.length > 0) void handleUploadFiles(e.dataTransfer.files);
            }}
            className={cn(
              "flex min-h-0 min-w-0 flex-1 flex-col overflow-auto bg-canvas",
              dragOver && "ring-2 ring-inset ring-brand",
            )}
          >
            {!app ? (
              catalogQuery.isLoading ? (
                <div className="grid flex-1 place-items-center text-xs text-fg-muted">
                  Loading app directories...
                </div>
              ) : filteredRootApps.length === 0 ? (
                <div className="flex flex-1 flex-col items-center justify-center gap-2.5 p-8 text-center">
                  <div className="grid h-10 w-10 place-items-center rounded-[10px] border border-line bg-raised text-fg-muted">
                    <FolderOpen className="h-5 w-5" />
                  </div>
                  <div className="text-sm font-semibold">No app directories in {tenant}</div>
                  <p className="max-w-xs text-xs text-fg-secondary">
                    Apply a <code className="font-mono">.brevity</code> manifest via CLI to create an app filesystem.
                  </p>
                </div>
              ) : (
                <Table>
                  <TableHeader>
                    <TableRow className="hover:bg-transparent">
                      <TableHead>App directory</TableHead>
                      <TableHead>Description</TableHead>
                      <TableHead>Schema</TableHead>
                    </TableRow>
                  </TableHeader>
                  <TableBody>
                    {filteredRootApps.map((a) => (
                      <TableRow
                        key={a.id}
                        onClick={() => navigateDir(a.slug, "")}
                        className="cursor-pointer"
                      >
                        <TableCell>
                          <div className="flex items-center gap-2">
                            <Folder className="h-4 w-4 shrink-0 text-brand-fg" />
                            <span className="font-mono font-medium">{a.slug}/</span>
                          </div>
                        </TableCell>
                        <TableCell className="text-fg-secondary">
                          {a.description || "App filesystem scope"}
                        </TableCell>
                        <TableCell className="font-mono text-fg-muted">v{a.schema_version}</TableCell>
                      </TableRow>
                    ))}
                  </TableBody>
                </Table>
              )
            ) : dirQuery.isLoading ? (
              <div className="grid flex-1 place-items-center text-xs text-fg-muted">Loading files...</div>
            ) : sortedEntries.length === 0 ? (
              <div className="flex flex-1 flex-col items-center justify-center gap-2.5 p-8 text-center">
                <div className="grid h-10 w-10 place-items-center rounded-[10px] border border-line bg-raised text-fg-muted">
                  <FolderOpen className="h-5 w-5" />
                </div>
                <div className="text-sm font-semibold">This folder is empty</div>
                <p className="max-w-xs text-xs text-fg-secondary">
                  Drop files here, upload from disk, or create a text file to edit in Monaco.
                </p>
              </div>
            ) : (
              <Table>
                <TableHeader>
                  <TableRow className="hover:bg-transparent">
                    <TableHead className="w-9" />
                    <TableHead>
                      <button
                        type="button"
                        onClick={() => toggleSort("name")}
                        className="cursor-pointer hover:text-fg"
                      >
                        Name {sortBy === "name" ? (sortAsc ? "↑" : "↓") : ""}
                      </button>
                    </TableHead>
                    <TableHead>
                      <button
                        type="button"
                        onClick={() => toggleSort("size")}
                        className="cursor-pointer hover:text-fg"
                      >
                        Size {sortBy === "size" ? (sortAsc ? "↑" : "↓") : ""}
                      </button>
                    </TableHead>
                    <TableHead>
                      <button
                        type="button"
                        onClick={() => toggleSort("mtime_sec")}
                        className="cursor-pointer hover:text-fg"
                      >
                        Modified {sortBy === "mtime_sec" ? (sortAsc ? "↑" : "↓") : ""}
                      </button>
                    </TableHead>
                    <TableHead className="w-24" />
                  </TableRow>
                </TableHeader>
                <TableBody>
                  {sortedEntries.map((entry) => {
                    const full = joinPath(currentDir, entry.name);
                    const isSel = full === selectedPath;
                    return (
                      <TableRow
                        key={entry.name}
                        data-state={isSel ? "selected" : undefined}
                        onClick={() => {
                          if (entry.kind === "dir") {
                            navigateDir(app, full);
                          } else {
                            setSelectedFile(entry);
                            setSelectedPath(full);
                          }
                        }}
                        className="cursor-pointer"
                      >
                        <TableCell onClick={(e) => e.stopPropagation()}>
                          <Checkbox
                            checked={checkedNames.has(entry.name)}
                            onCheckedChange={(checked) => {
                              const next = new Set(checkedNames);
                              if (checked === true) next.add(entry.name);
                              else next.delete(entry.name);
                              setCheckedNames(next);
                            }}
                          />
                        </TableCell>
                        <TableCell>
                          <div className="flex items-center gap-2">
                            <EntryIcon entry={entry} />
                            <span className="font-mono font-medium">
                              {entry.name}
                              {entry.kind === "dir" ? "/" : ""}
                            </span>
                          </div>
                        </TableCell>
                        <TableCell className="font-mono text-fg-secondary">
                          {entry.kind === "dir" ? "—" : formatBytes(entry.size)}
                        </TableCell>
                        <TableCell className="text-fg-secondary">{formatEpoch(entry.mtime_sec)}</TableCell>
                        <TableCell className="text-right" onClick={(e) => e.stopPropagation()}>
                          <div className="inline-flex items-center gap-0.5">
                            <Button
                              variant="ghost"
                              size="icon-xs"
                              title="Copy path"
                              onClick={() => {
                                void navigator.clipboard?.writeText(`fs://${full}`);
                                toast.push(`Copied fs://${full}`);
                              }}
                            >
                              <Copy />
                            </Button>
                            <Button
                              variant="ghost"
                              size="icon-xs"
                              title="Rename or move"
                              onClick={() => setModal({ kind: "rename", entry })}
                            >
                              <Pencil />
                            </Button>
                            <Button
                              variant="ghost"
                              size="icon-xs"
                              title="Delete"
                              className="hover:text-error"
                              onClick={() => setModal({ kind: "delete", entries: [entry] })}
                            >
                              <Trash2 />
                            </Button>
                          </div>
                        </TableCell>
                      </TableRow>
                    );
                  })}
                </TableBody>
              </Table>
            )}
          </section>
        )}

        <aside
          className={cn(
            "flex min-h-0 flex-col border-t border-line bg-surface min-[960px]:border-t-0 min-[960px]:border-l",
            expandedPreview
              ? "w-full flex-1 min-[960px]:border-l-0"
              : "h-1/2 min-[960px]:h-auto min-[960px]:w-[46%] min-[960px]:min-w-[300px] xl:w-[44%] xl:min-w-[340px]",
          )}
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
            setSelectedFile({
              name,
              kind: "file",
              size: 0,
              mode: 0o644,
              mtime_sec: Math.floor(Date.now() / 1000),
            });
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
      <div className="flex flex-1 flex-col items-center justify-center gap-2.5 p-6 text-center text-xs text-fg-muted">
        <div className="grid h-10 w-10 place-items-center rounded-[10px] border border-line bg-raised text-fg-muted">
          <FileCode className="h-5 w-5" />
        </div>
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
              <Badge variant="warn">Unsaved</Badge>
            ) : (
              <Badge variant="ok">Saved</Badge>
            ))}
        </div>

        <div className="flex items-center gap-1">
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
              <Button
                variant="default"
                size="sm"
                disabled={saving}
                onClick={() => void handleSave(false)}
              >
                <Save />
                {saving ? "Saving..." : "Save"}
              </Button>
            </>
          )}
          {signed && (
            <Button variant="secondary" size="sm" asChild>
              <a href={signed.downloadUrl} download={file.name}>
                <Download />
                Download
              </a>
            </Button>
          )}
          <Button
            variant="ghost"
            size="icon-sm"
            onClick={onToggleExpand}
            title={expanded ? "Restore split" : "Expand pane"}
          >
            {expanded ? <Minimize2 /> : <Maximize2 />}
          </Button>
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
  file: FsDirEntry;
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
