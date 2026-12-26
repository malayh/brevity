import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useNavigate, useParams } from "react-router-dom";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import {
  Bot,
  ChevronDown,
  ChevronRight,
  Copy,
  FilePlus,
  Folder,
  FolderOpen,
  FolderPlus,
  FolderTree,
  PanelLeft,
  Pencil,
  RefreshCw,
  Search,
  Trash2,
  Upload,
} from "lucide-react";
import { AppFilterDropdown, useAppFilter } from "@/components/AppFilterDropdown";
import {
  FileEntryIcon,
  FilePreviewPane,
  FsActionModal,
  type FsModalState,
} from "@/components/files/FilePreviewEditor";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Sheet, SheetContent, SheetTitle } from "@/components/ui/sheet";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { getTenantCatalogApi, listAuditApi } from "@/lib/api";
import { formatBytes, formatEpoch } from "@/lib/files";
import { useToast } from "@/lib/toast";
import { useIsDesktop } from "@/lib/useMediaQuery";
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

type SortKey = "name" | "size" | "mtime_sec";

export function FilesPage() {
  const { tenant = "", app: routeApp = "", "*": splat = "" } = useParams();
  const navigate = useNavigate();
  const queryClient = useQueryClient();
  const toast = useToast();
  const isDesktop = useIsDesktop();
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
  const [treeDrawerOpen, setTreeDrawerOpen] = useState(false);
  const [dragOver, setDragOver] = useState(false);

  const [modal, setModal] = useState<FsModalState<FsDirEntry> | null>(null);

  const presignFile = useCallback(
    (targetPath: string) => presignFsFile(tenant, app, targetPath, 3600),
    [tenant, app],
  );
  const readTextFile = useCallback(
    (targetPath: string) => readFsTextFile(tenant, app, targetPath),
    [tenant, app],
  );
  const writeTextFile = useCallback(
    (targetPath: string, content: string, ifMatch?: string | null) =>
      writeFsFile(tenant, app, targetPath, content, ifMatch),
    [tenant, app],
  );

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
    setTreeDrawerOpen(false);
    navigate(`/${tenant}/files${querySuffix}`);
  };

  const navigateDir = (targetApp: string, dir = "") => {
    setTreeDrawerOpen(false);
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

  const showMobilePreview = !isDesktop && Boolean(selectedFile && selectedPath);

  const treeInner = (
    <div className="h-full overflow-y-auto bg-surface px-2 py-2.5">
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
    </div>
  );

  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
      <header className="flex min-h-12 flex-wrap items-center justify-between gap-2 border-b border-line-subtle bg-surface px-3 py-2 sm:gap-3 sm:px-4">
        <div className="flex min-w-0 flex-wrap items-center gap-2">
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
            <Badge variant="info" className="hidden sm:inline-flex">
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
            title={!app ? "Open an app folder first" : "New folder"}
            aria-label="New folder"
            onClick={() => setModal({ kind: "new-folder" })}
          >
            <FolderPlus />
            <span className="hidden sm:inline">New folder</span>
          </Button>
          <Button
            variant="secondary"
            size="sm"
            disabled={!app}
            title={!app ? "Open an app folder first" : "New file"}
            aria-label="New file"
            onClick={() => setModal({ kind: "new-file" })}
          >
            <FilePlus />
            <span className="hidden sm:inline">New file</span>
          </Button>
          <Button
            variant="default"
            size="sm"
            disabled={!app}
            title={!app ? "Open an app folder first" : "Upload"}
            onClick={() => uploadInputRef.current?.click()}
          >
            <Upload />
            <span>Upload</span>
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

      {!showMobilePreview && (
        <div className="flex flex-wrap items-center justify-between gap-2 border-b border-line-subtle bg-canvas px-3 py-2 sm:px-4">
          <div className="flex min-w-0 flex-1 flex-wrap items-center gap-2">
            <Button
              variant="secondary"
              size="sm"
              className="lg:hidden"
              onClick={() => setTreeDrawerOpen(true)}
            >
              <PanelLeft />
              Directories
            </Button>
            <div className="relative min-w-[140px] flex-1 sm:w-60 sm:flex-none">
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
          <Button
            variant="ghost"
            size="icon-sm"
            className="sm:h-7 sm:w-auto sm:px-2.5"
            onClick={() => void refreshDir()}
            aria-label="Refresh files"
          >
            <RefreshCw />
            <span className="hidden sm:inline">Refresh</span>
          </Button>
        </div>
      )}

      <Sheet open={treeDrawerOpen} onOpenChange={setTreeDrawerOpen}>
        <SheetContent side="left" className="p-0 lg:hidden">
          <SheetTitle className="sr-only">Directories</SheetTitle>
          {treeInner}
        </SheetContent>
      </Sheet>

      <div className="flex min-h-0 flex-1 flex-col overflow-hidden lg:flex-row">
        {!expandedPreview && (
          <aside className="hidden shrink-0 border-r border-line-subtle bg-surface lg:block lg:w-[196px] xl:w-[224px]">
            {treeInner}
          </aside>
        )}

        {!expandedPreview && !showMobilePreview && (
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
                      <TableHead className="hidden sm:table-cell">Description</TableHead>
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
                        <TableCell className="hidden text-fg-secondary sm:table-cell">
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
                    <TableHead className="hidden sm:table-cell">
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
                        <TableCell className="max-w-[180px] sm:max-w-none">
                          <div className="flex min-w-0 items-center gap-2">
                            <FileEntryIcon entry={entry} />
                            <span className="truncate font-mono font-medium">
                              {entry.name}
                              {entry.kind === "dir" ? "/" : ""}
                            </span>
                          </div>
                        </TableCell>
                        <TableCell className="whitespace-nowrap font-mono text-fg-secondary">
                          {entry.kind === "dir" ? "—" : formatBytes(entry.size)}
                        </TableCell>
                        <TableCell className="hidden text-fg-secondary sm:table-cell">
                          {formatEpoch(entry.mtime_sec)}
                        </TableCell>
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

        {(isDesktop || showMobilePreview) && (
          <aside
            className={cn(
              "flex min-h-0 flex-col bg-surface lg:border-l lg:border-line",
              expandedPreview || showMobilePreview
                ? "w-full flex-1 lg:border-l-0"
                : "lg:w-[46%] lg:min-w-[300px] xl:w-[44%] xl:min-w-[340px]",
            )}
          >
            <FilePreviewPane
              scopeKey={`${tenant}:${app}`}
              file={selectedFile}
              path={selectedPath}
              expanded={expandedPreview}
              onToggleExpand={() => setExpandedPreview((v) => !v)}
              onBack={
                showMobilePreview
                  ? () => {
                      setSelectedFile(null);
                      setSelectedPath(null);
                    }
                  : undefined
              }
              onSaved={() => void refreshDir()}
              presignFile={presignFile}
              readTextFile={readTextFile}
              writeTextFile={writeTextFile}
            />
          </aside>
        )}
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
