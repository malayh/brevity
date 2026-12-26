import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import {
  ChevronRight,
  FilePlus,
  FolderOpen,
  FolderPlus,
  Lock,
  Pencil,
  RefreshCw,
  Search,
  Trash2,
  Upload,
} from "lucide-react";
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
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { formatBytes, formatEpoch } from "@/lib/files";
import { useToast } from "@/lib/toast";
import { useIsDesktop } from "@/lib/useMediaQuery";
import { cn } from "@/lib/utils";
import {
  deleteMachineFsApi,
  listMachineFsApi,
  mkdirMachineFsApi,
  presignMachineFsApi,
  readMachineFsTextApi,
  renameMachineFsApi,
  writeMachineFsApi,
  type MachineDetailResponse,
  type MachineDirEntry,
} from "./api";

export function MachineFilesTab({
  tenant,
  detail,
}: {
  tenant: string;
  detail: MachineDetailResponse;
}) {
  const queryClient = useQueryClient();
  const toast = useToast();
  const isDesktop = useIsDesktop();
  const uploadRef = useRef<HTMLInputElement>(null);

  const online = detail.status === "online";
  const hasFs =
    detail.offered_capabilities.includes("machine:fs:read") && detail.fs_roots.length > 0;
  const [rootName, setRootName] = useState(detail.fs_roots[0]?.name ?? "");
  const [subDir, setSubDir] = useState("");
  const [search, setSearch] = useState("");
  const [selectedFile, setSelectedFile] = useState<MachineDirEntry | null>(null);
  const [selectedPath, setSelectedPath] = useState<string | null>(null);
  const [checkedNames, setCheckedNames] = useState<Set<string>>(new Set());
  const [expandedPreview, setExpandedPreview] = useState(false);
  const [modal, setModal] = useState<FsModalState<MachineDirEntry> | null>(null);

  useEffect(() => {
    const first = detail.fs_roots[0]?.name ?? "";
    setRootName((prev) => (detail.fs_roots.some((r) => r.name === prev) ? prev : first));
    setSubDir("");
    setSelectedFile(null);
    setSelectedPath(null);
    setCheckedNames(new Set());
  }, [detail.slug, detail.fs_roots]);

  const activeRoot = detail.fs_roots.find((r) => r.name === rootName) ?? detail.fs_roots[0];
  const isDirectRoot = detail.fs_roots.length === 1 && detail.fs_roots[0].name === "root";
  const readOnly = Boolean(activeRoot?.read_only);
  const currentPath = activeRoot
    ? isDirectRoot
      ? subDir
      : subDir
        ? `${activeRoot.name}/${subDir}`
        : activeRoot.name
    : "";

  const dirQuery = useQuery({
    queryKey: ["machine-fs", "list", tenant, detail.slug, currentPath],
    queryFn: () => listMachineFsApi(tenant, detail.slug, currentPath),
    enabled: Boolean(online && hasFs && activeRoot),
  });

  const entries = useMemo(() => {
    const q = search.trim().toLowerCase();
    return [...(dirQuery.data ?? [])]
      .filter((e) => !q || e.name.toLowerCase().includes(q))
      .sort((a, b) => {
        if (a.kind === "dir" && b.kind !== "dir") return -1;
        if (a.kind !== "dir" && b.kind === "dir") return 1;
        return a.name.localeCompare(b.name);
      });
  }, [dirQuery.data, search]);

  const refreshDir = async () => {
    await queryClient.invalidateQueries({
      queryKey: ["machine-fs", "list", tenant, detail.slug, currentPath],
    });
  };

  const joinPath = (base: string, name: string) => (base ? `${base}/${name}` : name);

  const handleUpload = async (fileList: FileList | File[]) => {
    if (readOnly || !activeRoot) return;
    const files = Array.from(fileList);
    let ok = 0;
    for (const file of files) {
      try {
        await writeMachineFsApi(tenant, detail.slug, joinPath(currentPath, file.name), file);
        ok += 1;
      } catch (err) {
        toast.push(
          err instanceof Error ? `Upload failed (${file.name}): ${err.message}` : "Upload failed",
          "error",
        );
      }
    }
    if (ok > 0) {
      toast.push(`Uploaded ${ok} file${ok === 1 ? "" : "s"}`);
      await refreshDir();
    }
  };

  const presignFile = useCallback(
    async (targetPath: string) => {
      const res = await presignMachineFsApi(tenant, detail.slug, targetPath, 900);
      return {
        signedUrl: res.url,
        downloadUrl: `${res.url}${res.url.includes("?") ? "&" : "?"}download=1`,
      };
    },
    [tenant, detail.slug],
  );

  const readTextFile = useCallback(
    async (targetPath: string) => {
      const res = await readMachineFsTextApi(tenant, detail.slug, targetPath);
      return { content: res.text, etag: res.etag || null };
    },
    [tenant, detail.slug],
  );

  const writeTextFile = useCallback(
    async (targetPath: string, content: string, ifMatch?: string | null) => {
      const res = await writeMachineFsApi(
        tenant,
        detail.slug,
        targetPath,
        content,
        ifMatch || undefined,
      );
      return { etag: res.etag || null };
    },
    [tenant, detail.slug],
  );

  if (!online) {
    return (
      <div className="grid flex-1 place-items-center p-6 text-xs text-fg-muted">
        Machine is offline. Remote filesystem requires an active connection.
      </div>
    );
  }

  if (!hasFs || !activeRoot) {
    return (
      <div className="grid flex-1 place-items-center p-6 text-xs text-fg-muted">
        No filesystem roots are exposed in <code className="mx-1 font-mono">machine.toml</code>.
      </div>
    );
  }

  const crumbs = subDir ? subDir.split("/") : [];
  const showMobilePreview = !isDesktop && Boolean(selectedFile && selectedPath);

  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
      {!showMobilePreview && (
        <div className="flex flex-wrap items-center justify-between gap-2 border-b border-line-subtle bg-canvas px-3 py-2 text-xs sm:px-4">
          <div className="flex flex-wrap items-center gap-1.5">
            {detail.fs_roots.map((r) => (
              <button
                key={r.name}
                type="button"
                onClick={() => {
                  setRootName(r.name);
                  setSubDir("");
                  setSelectedFile(null);
                  setSelectedPath(null);
                  setCheckedNames(new Set());
                }}
                className={cn(
                  "inline-flex h-7 cursor-pointer items-center gap-1.5 rounded-[6px] border px-2.5 font-mono text-xs transition-colors",
                  activeRoot.name === r.name
                    ? "border-brand-border bg-selected font-medium text-fg"
                    : "border-line bg-raised text-fg-secondary hover:text-fg",
                )}
              >
                <span>{r.name}</span>
                <span className="text-[10px] opacity-75">{r.read_only ? "RO" : "RW"}</span>
              </button>
            ))}

            <nav className="flex flex-wrap items-center gap-1 text-fg-secondary sm:ml-2" aria-label="Remote path">
              <Button
                variant="ghost"
                size="xs"
                onClick={() => setSubDir("")}
                className={crumbs.length === 0 ? "font-semibold text-fg" : ""}
              >
                {isDirectRoot ? "/" : `/${activeRoot.name}`}
              </Button>
              {crumbs.map((seg, idx) => {
                const target = crumbs.slice(0, idx + 1).join("/");
                return (
                  <span key={target} className="inline-flex items-center gap-1">
                    <ChevronRight className="h-3 w-3 text-fg-muted" />
                    <Button
                      variant="ghost"
                      size="xs"
                      onClick={() => setSubDir(target)}
                      className={idx === crumbs.length - 1 ? "font-semibold text-fg" : ""}
                    >
                      {seg}
                    </Button>
                  </span>
                );
              })}
            </nav>
          </div>

          <div className="flex flex-wrap items-center gap-1.5">
            {readOnly ? (
              <Badge variant="warn">
                <Lock />
                Read-only root
              </Badge>
            ) : (
              <>
                <Button
                  variant="secondary"
                  size="xs"
                  onClick={() => setModal({ kind: "new-folder" })}
                  aria-label="New folder"
                  title="New folder"
                >
                  <FolderPlus />
                  <span className="hidden sm:inline">New folder</span>
                </Button>
                <Button
                  variant="secondary"
                  size="xs"
                  onClick={() => setModal({ kind: "new-file" })}
                  aria-label="New file"
                  title="New file"
                >
                  <FilePlus />
                  <span className="hidden sm:inline">New file</span>
                </Button>
                <Button variant="default" size="xs" onClick={() => uploadRef.current?.click()}>
                  <Upload />
                  <span>Upload</span>
                </Button>
                <input
                  ref={uploadRef}
                  type="file"
                  multiple
                  className="hidden"
                  onChange={(e) => {
                    if (e.target.files) void handleUpload(e.target.files);
                    e.target.value = "";
                  }}
                />
              </>
            )}
            <Button
              variant="ghost"
              size="icon-xs"
              className="sm:h-6 sm:w-auto sm:px-2"
              onClick={() => void refreshDir()}
              aria-label="Refresh directory"
            >
              <RefreshCw />
              <span className="hidden sm:inline">Refresh</span>
            </Button>
          </div>
        </div>
      )}

      <div className="flex min-h-0 flex-1 flex-col overflow-hidden lg:flex-row">
        {!expandedPreview && !showMobilePreview && (
          <section className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden bg-canvas">
            <div className="flex flex-wrap items-center justify-between gap-2 border-b border-line-subtle px-3 py-2 sm:px-4">
              <div className="flex min-w-0 flex-1 items-center gap-2">
                <div className="relative min-w-0 flex-1 sm:w-56 sm:flex-none">
                  <Search className="pointer-events-none absolute top-1/2 left-2.5 h-3.5 w-3.5 -translate-y-1/2 text-fg-muted" />
                  <Input
                    uiSize="sm"
                    type="search"
                    value={search}
                    onChange={(e) => setSearch(e.target.value)}
                    placeholder="Filter files..."
                    className="pl-8"
                  />
                </div>
                <span className="shrink-0 text-xs text-fg-muted">{entries.length} items</span>
              </div>
              {!readOnly && checkedNames.size > 0 && (
                <Button
                  variant="destructive"
                  size="xs"
                  onClick={() => {
                    const list = entries.filter((e) => checkedNames.has(e.name));
                    if (list.length > 0) setModal({ kind: "delete", entries: list });
                  }}
                >
                  <Trash2 />
                  Delete ({checkedNames.size})
                </Button>
              )}
            </div>

            <div className="flex-1 overflow-auto">
              {dirQuery.isLoading ? (
                <div className="grid h-full place-items-center text-xs text-fg-muted">
                  Reading remote directory...
                </div>
              ) : entries.length === 0 ? (
                <div className="flex h-full flex-col items-center justify-center gap-2 p-6 text-xs text-fg-muted">
                  <FolderOpen className="h-5 w-5" />
                  <span>Directory is empty.</span>
                </div>
              ) : (
                <Table>
                  <TableHeader>
                    <TableRow className="hover:bg-transparent">
                      {!readOnly && <TableHead className="w-9" />}
                      <TableHead>Name</TableHead>
                      <TableHead>Size</TableHead>
                      <TableHead className="hidden sm:table-cell">Modified</TableHead>
                      {!readOnly && <TableHead className="w-20" />}
                    </TableRow>
                  </TableHeader>
                  <TableBody>
                    {entries.map((entry) => {
                      const full = joinPath(currentPath, entry.name);
                      const isSel = full === selectedPath;
                      return (
                        <TableRow
                          key={entry.name}
                          data-state={isSel ? "selected" : undefined}
                          onClick={() => {
                            if (entry.kind === "dir") {
                              setSubDir(joinPath(subDir, entry.name));
                              setCheckedNames(new Set());
                            } else {
                              setSelectedFile(entry);
                              setSelectedPath(full);
                            }
                          }}
                          className="cursor-pointer"
                        >
                          {!readOnly && (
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
                          )}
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
                          {!readOnly && (
                            <TableCell className="text-right" onClick={(e) => e.stopPropagation()}>
                              <div className="inline-flex items-center gap-0.5">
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
                          )}
                        </TableRow>
                      );
                    })}
                  </TableBody>
                </Table>
              )}
            </div>
          </section>
        )}

        {(isDesktop || showMobilePreview) && (
          <aside
            className={cn(
              "flex min-h-0 flex-col bg-surface lg:border-l lg:border-line",
              expandedPreview || showMobilePreview
                ? "w-full flex-1 lg:border-l-0"
                : "lg:w-[48%] lg:min-w-[300px]",
            )}
          >
            <FilePreviewPane
              scopeKey={`${tenant}:${detail.slug}`}
              file={selectedFile}
              path={selectedPath}
              readOnly={readOnly}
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
              writeTextFile={readOnly ? undefined : writeTextFile}
            />
          </aside>
        )}
      </div>

      {modal && !readOnly && (
        <FsActionModal
          modal={modal}
          currentDir={currentPath}
          onClose={() => setModal(null)}
          onCreateFile={async (name) => {
            const full = joinPath(currentPath, name);
            await writeMachineFsApi(tenant, detail.slug, full, "");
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
            const full = joinPath(currentPath, name);
            await mkdirMachineFsApi(tenant, detail.slug, full);
            toast.push(`Created folder ${full}`);
            await refreshDir();
          }}
          onRename={async (fromEntry, nextPath) => {
            const fromFull = joinPath(currentPath, fromEntry.name);
            await renameMachineFsApi(tenant, detail.slug, fromFull, nextPath);
            toast.push(`Moved to ${nextPath}`);
            if (selectedPath === fromFull) {
              setSelectedPath(nextPath);
              setSelectedFile({ ...fromEntry, name: nextPath.split("/").pop() || fromEntry.name });
            }
            await refreshDir();
          }}
          onDelete={async (list) => {
            for (const entry of list) {
              const full = joinPath(currentPath, entry.name);
              await deleteMachineFsApi(tenant, detail.slug, full, entry.kind === "dir");
              if (selectedPath === full) {
                setSelectedPath(null);
                setSelectedFile(null);
              }
            }
            setCheckedNames(new Set());
            toast.push(`Deleted ${list.length} item${list.length === 1 ? "" : "s"}`);
            await refreshDir();
          }}
        />
      )}
    </div>
  );
}
