import { lazy, Suspense, useEffect, useMemo, useState } from "react";
import { useNavigate, useParams } from "react-router-dom";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import {
  AlertTriangle,
  ArrowLeft,
  ChevronRight,
  Copy,
  FileCode2,
  FilePlus,
  Folder,
  GitBranch,
  GitCommitHorizontal,
  GitMerge,
  PanelLeft,
  Pencil,
  Plus,
  RefreshCw,
  Terminal,
} from "lucide-react";
import { AppFilterDropdown, useAppFilter } from "@/components/AppFilterDropdown";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Sheet, SheetContent, SheetTitle } from "@/components/ui/sheet";
import { Tabs, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { ApiError, getApiBaseUrl, getTenantCatalogApi } from "@/lib/api";
import { formatBytes, monacoLanguage } from "@/lib/files";
import { useToast } from "@/lib/toast";
import { useIsDesktop } from "@/lib/useMediaQuery";
import { cn } from "@/lib/utils";
import {
  createBranchApi,
  getBlobApi,
  getDiffApi,
  getTreeApi,
  listCommitsApi,
  listRefsApi,
  mergeBranchApi,
  putFileApi,
  type CommitInfo,
} from "./api";
import { CodeDiffView } from "./CodeDiffView";

type CodeTab = "files" | "commits" | "merge";

const LazyMonacoCodeEditor = lazy(() =>
  import("@/components/MonacoCodeEditor").then((m) => ({ default: m.MonacoCodeEditor })),
);

interface RepoEntry {
  app: string;
  name: string;
  defaultBranch: string;
}

function formatIsoShort(iso: string): string {
  if (!iso) return "";
  const ms = Date.parse(iso);
  if (Number.isNaN(ms)) return iso.slice(0, 16);
  const diff = Math.floor((Date.now() - ms) / 1000);
  if (diff >= 0 && diff < 60) return "just now";
  if (diff >= 60 && diff < 3600) return `${Math.floor(diff / 60)}m ago`;
  if (diff >= 3600 && diff < 86400) return `${Math.floor(diff / 3600)}h ago`;
  return iso.slice(0, 16).replace("T", " ");
}

export function CodePage() {
  const { tenant = "", app: routeApp = "", repo: routeRepo = "" } = useParams();
  const navigate = useNavigate();
  const queryClient = useQueryClient();
  const toast = useToast();
  const isDesktop = useIsDesktop();

  const [railOpen, setRailOpen] = useState(false);
  const [activeTab, setActiveTab] = useState<CodeTab>("files");
  const [selectedBranch, setSelectedBranch] = useState<string>("");
  const [currentPath, setCurrentPath] = useState<string>("");
  const [selectedFile, setSelectedFile] = useState<string | null>(null);
  const [isEditing, setIsEditing] = useState(false);
  const [isCreatingFile, setIsCreatingFile] = useState(false);
  const [newFilePath, setNewFilePath] = useState("");
  const [editorDraft, setEditorDraft] = useState("");
  const [commitMessage, setCommitMessage] = useState("");
  const [commitConflict, setCommitConflict] = useState<string | null>(null);
  const [committing, setCommitting] = useState(false);

  const [newBranchOpen, setNewBranchOpen] = useState(false);
  const [newBranchName, setNewBranchName] = useState("");
  const [creatingBranch, setCreatingBranch] = useState(false);

  const [selectedCommitSha, setSelectedCommitSha] = useState<string | null>(null);
  const [commitCursor, setCommitCursor] = useState<string | undefined>(undefined);
  const [loadedCommits, setLoadedCommits] = useState<CommitInfo[]>([]);

  const [sourceBranch, setSourceBranch] = useState<string>("");
  const [targetBranch, setTargetBranch] = useState<string>("");
  const [mergeMessage, setMergeMessage] = useState("");
  const [deleteSource, setDeleteSource] = useState(false);
  const [merging, setMerging] = useState(false);
  const [mergeConflicts, setMergeConflicts] = useState<string[]>([]);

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
  const { selected: selectedApps, setSelected: setSelectedApps, matches: appMatches } =
    useAppFilter(allAppSlugs);

  const reposByApp = useMemo(() => {
    const groups: { app: string; repos: RepoEntry[] }[] = [];
    for (const item of catalogQuery.data?.apps ?? []) {
      if (!appMatches(item.app.slug)) continue;
      if (!item.repos || item.repos.length === 0) continue;
      groups.push({
        app: item.app.slug,
        repos: item.repos.map((r) => ({
          app: item.app.slug,
          name: r.name,
          defaultBranch: r.default_branch,
        })),
      });
    }
    return groups;
  }, [catalogQuery.data, appMatches]);

  const flatRepos = useMemo(() => reposByApp.flatMap((g) => g.repos), [reposByApp]);

  const activeRepo = useMemo<RepoEntry | null>(() => {
    if (routeApp && routeRepo) {
      const found = flatRepos.find((r) => r.app === routeApp && r.name === routeRepo);
      if (found) return found;
      return { app: routeApp, name: routeRepo, defaultBranch: "main" };
    }
    if (isDesktop && flatRepos.length > 0) {
      return flatRepos[0];
    }
    return null;
  }, [routeApp, routeRepo, flatRepos, isDesktop]);

  useEffect(() => {
    setSelectedBranch("");
    setCurrentPath("");
    setSelectedFile(null);
    setIsEditing(false);
    setIsCreatingFile(false);
    setCommitConflict(null);
    setSelectedCommitSha(null);
    setCommitCursor(undefined);
    setLoadedCommits([]);
    setMergeConflicts([]);
    setSourceBranch("");
    setTargetBranch("");
  }, [activeRepo?.app, activeRepo?.name]);

  const refsQuery = useQuery({
    queryKey: ["code", "refs", tenant, activeRepo?.app, activeRepo?.name],
    queryFn: () => listRefsApi(tenant, activeRepo!.app, activeRepo!.name),
    enabled: Boolean(tenant && activeRepo),
  });

  const effectiveBranch =
    selectedBranch ||
    refsQuery.data?.branches.find((b) => b.is_default)?.name ||
    refsQuery.data?.branches[0]?.name ||
    refsQuery.data?.default_branch ||
    activeRepo?.defaultBranch ||
    "main";

  const currentBranchHeadSha = useMemo(() => {
    return refsQuery.data?.branches.find((b) => b.name === effectiveBranch)?.sha ?? null;
  }, [refsQuery.data, effectiveBranch]);

  useEffect(() => {
    const branches = refsQuery.data?.branches ?? [];
    if (branches.length === 0) return;
    if (selectedBranch && !branches.some((b) => b.name === selectedBranch)) {
      setSelectedBranch("");
      setSelectedFile(null);
      setIsEditing(false);
    }
    if (!targetBranch || !branches.some((b) => b.name === targetBranch)) {
      const def = refsQuery.data?.default_branch || branches[0].name;
      setTargetBranch(branches.some((b) => b.name === def) ? def : branches[0].name);
    }
    if (!sourceBranch || !branches.some((b) => b.name === sourceBranch)) {
      const alt = branches.find((b) => b.name !== (refsQuery.data?.default_branch || branches[0].name));
      setSourceBranch(alt ? alt.name : branches[0].name);
    }
  }, [refsQuery.data, selectedBranch, sourceBranch, targetBranch]);

  const treeQuery = useQuery({
    queryKey: ["code", "tree", tenant, activeRepo?.app, activeRepo?.name, effectiveBranch, currentPath],
    queryFn: () => getTreeApi(tenant, activeRepo!.app, activeRepo!.name, effectiveBranch, currentPath),
    enabled: Boolean(tenant && activeRepo && activeTab === "files" && !selectedFile && !isCreatingFile),
  });

  const blobQuery = useQuery({
    queryKey: ["code", "blob", tenant, activeRepo?.app, activeRepo?.name, effectiveBranch, selectedFile],
    queryFn: () => getBlobApi(tenant, activeRepo!.app, activeRepo!.name, effectiveBranch, selectedFile!),
    enabled: Boolean(tenant && activeRepo && activeTab === "files" && selectedFile && !isCreatingFile),
  });

  useEffect(() => {
    if (blobQuery.data && !isEditing) {
      setEditorDraft(blobQuery.data.content ?? "");
    }
  }, [blobQuery.data, isEditing]);

  const commitsQuery = useQuery({
    queryKey: ["code", "commits", tenant, activeRepo?.app, activeRepo?.name, effectiveBranch, commitCursor],
    queryFn: () => listCommitsApi(tenant, activeRepo!.app, activeRepo!.name, effectiveBranch, 40, commitCursor),
    enabled: Boolean(tenant && activeRepo && activeTab === "commits"),
  });

  useEffect(() => {
    if (!commitsQuery.data) return;
    if (!commitCursor) {
      setLoadedCommits(commitsQuery.data.commits);
    } else {
      setLoadedCommits((prev) => {
        const seen = new Set(prev.map((c) => c.sha));
        return [...prev, ...commitsQuery.data!.commits.filter((c) => !seen.has(c.sha))];
      });
    }
  }, [commitsQuery.data, commitCursor]);

  const commitDiffQuery = useQuery({
    queryKey: ["code", "diff", "commit", tenant, activeRepo?.app, activeRepo?.name, selectedCommitSha],
    queryFn: () => getDiffApi(tenant, activeRepo!.app, activeRepo!.name, { commit: selectedCommitSha! }),
    enabled: Boolean(tenant && activeRepo && activeTab === "commits" && selectedCommitSha),
  });

  const compareDiffQuery = useQuery({
    queryKey: ["code", "diff", "compare", tenant, activeRepo?.app, activeRepo?.name, targetBranch, sourceBranch],
    queryFn: () =>
      getDiffApi(tenant, activeRepo!.app, activeRepo!.name, {
        base: targetBranch,
        head: sourceBranch,
      }),
    enabled: Boolean(
      tenant &&
        activeRepo &&
        activeTab === "merge" &&
        sourceBranch &&
        targetBranch &&
        sourceBranch !== targetBranch,
    ),
  });

  const invalidateRepo = () => {
    if (!activeRepo) return;
    queryClient.invalidateQueries({
      queryKey: ["code", "refs", tenant, activeRepo.app, activeRepo.name],
    });
    queryClient.invalidateQueries({
      queryKey: ["code", "tree", tenant, activeRepo.app, activeRepo.name],
    });
    queryClient.invalidateQueries({
      queryKey: ["code", "blob", tenant, activeRepo.app, activeRepo.name],
    });
    queryClient.invalidateQueries({
      queryKey: ["code", "commits", tenant, activeRepo.app, activeRepo.name],
    });
    queryClient.invalidateQueries({
      queryKey: ["code", "diff"],
    });
  };

  const selectRepo = (entry: RepoEntry) => {
    setRailOpen(false);
    navigate(`/${tenant}/code/${entry.app}/${entry.name}`);
  };

  const handleCopy = async (text: string, label: string) => {
    try {
      await navigator.clipboard.writeText(text);
      toast.push(`${label} copied`, "ok");
    } catch {
      toast.push("Copy failed", "error");
    }
  };

  const startNewFile = (initialDir = "") => {
    setIsCreatingFile(true);
    setSelectedFile(null);
    setIsEditing(true);
    setNewFilePath(initialDir ? `${initialDir}/README.md` : "README.md");
    setEditorDraft("");
    setCommitMessage("");
    setCommitConflict(null);
  };

  const handleCommitFile = async () => {
    if (!activeRepo) return;
    const targetPath = (isCreatingFile ? newFilePath : selectedFile || "").trim().replace(/^\/+|\/+$/g, "");
    if (!targetPath) {
      toast.push("Enter a relative file path", "error");
      return;
    }
    const msg = commitMessage.trim() || (isCreatingFile ? `Add ${targetPath}` : `Update ${targetPath}`);
    setCommitting(true);
    setCommitConflict(null);
    try {
      const res = await putFileApi(tenant, activeRepo.app, activeRepo.name, {
        branch: effectiveBranch,
        path: targetPath,
        content: editorDraft,
        message: msg,
        expected_head_sha: currentBranchHeadSha,
      });
      toast.push(`Committed ${res.commit_sha.slice(0, 7)} (${targetPath})`, "ok");
      setIsCreatingFile(false);
      setIsEditing(false);
      setSelectedFile(targetPath);
      setCommitMessage("");
      const parentParts = targetPath.split("/");
      parentParts.pop();
      setCurrentPath(parentParts.join("/"));
      invalidateRepo();
    } catch (err) {
      if (err instanceof ApiError && err.status === 409) {
        setCommitConflict("Branch HEAD changed while editing. Reload the latest version before committing.");
      } else {
        toast.push(
          `Commit failed: ${err instanceof Error ? err.message : "Unknown error"}`,
          "error",
        );
      }
    } finally {
      setCommitting(false);
    }
  };

  const handleCreateBranch = async () => {
    if (!activeRepo || !newBranchName.trim()) return;
    setCreatingBranch(true);
    try {
      const res = await createBranchApi(tenant, activeRepo.app, activeRepo.name, {
        name: newBranchName.trim(),
        from_ref: effectiveBranch,
      });
      toast.push(`Created branch ${res.name}`, "ok");
      setNewBranchOpen(false);
      setNewBranchName("");
      setSelectedBranch(res.name);
      setCurrentPath("");
      setSelectedFile(null);
      setIsEditing(false);
      setCommitCursor(undefined);
      invalidateRepo();
    } catch (err) {
      toast.push(
        `Create branch failed: ${err instanceof Error ? err.message : "Unknown error"}`,
        "error",
      );
    } finally {
      setCreatingBranch(false);
    }
  };

  const handleMerge = async () => {
    if (!activeRepo || !sourceBranch || !targetBranch || sourceBranch === targetBranch) return;
    setMerging(true);
    setMergeConflicts([]);
    try {
      const targetSha = refsQuery.data?.branches.find((b) => b.name === targetBranch)?.sha;
      const res = await mergeBranchApi(tenant, activeRepo.app, activeRepo.name, {
        source_branch: sourceBranch,
        target_branch: targetBranch,
        message: mergeMessage.trim() || undefined,
        expected_target_sha: targetSha,
        delete_source: deleteSource,
      });
      toast.push(
        `${res.fast_forward ? "Fast-forward merge complete" : "Merge commit created"}: ${sourceBranch} -> ${targetBranch} (${res.commit_sha.slice(0, 7)})`,
        "ok",
      );
      setMergeMessage("");
      setDeleteSource(false);
      if (res.deleted_source) {
        queryClient.removeQueries({ queryKey: ["code", "diff"] });
        if (selectedBranch === sourceBranch) {
          setSelectedBranch(targetBranch);
          setSelectedFile(null);
          setIsEditing(false);
          setCurrentPath("");
        }
        setSourceBranch(targetBranch);
      }
      invalidateRepo();
    } catch (err) {
      if (err instanceof ApiError && err.status === 409) {
        const list = Array.isArray(err.body?.conflicts)
          ? err.body.conflicts.filter((x): x is string => typeof x === "string")
          : [];
        setMergeConflicts(list);
        toast.push(
          `Merge conflict: ${list.length > 0 ? `${list.length} conflicting file(s)` : err.message}`,
          "error",
        );
      } else {
        toast.push(
          `Merge failed: ${err instanceof Error ? err.message : "Unknown error"}`,
          "error",
        );
      }
    } finally {
      setMerging(false);
    }
  };

  const cloneUrl = activeRepo
    ? `${getApiBaseUrl()}/v1/git/${tenant}/${activeRepo.app}/${activeRepo.name}.git`
    : "";
  const cloneCliCmd = activeRepo
    ? `brevity repo clone ${activeRepo.app} ${activeRepo.name}`
    : "";

  const breadcrumbs = currentPath ? currentPath.split("/") : [];

  const repoRailContent = (
    <div className="flex h-full flex-col bg-surface">
      <div className="flex items-center justify-between gap-2 border-b border-line-subtle px-3 py-2.5 pr-11 lg:pr-3">
        <span className="text-xs font-semibold text-fg">Repositories</span>
        <AppFilterDropdown
          apps={allAppSummaries}
          selected={selectedApps}
          onChange={setSelectedApps}
        />
      </div>
      <div className="flex-1 overflow-y-auto p-2">
        {catalogQuery.isLoading ? (
          <div className="px-2 py-4 text-xs text-fg-muted">Loading repos...</div>
        ) : reposByApp.length === 0 ? (
          <div className="px-2 py-4 text-xs text-fg-muted">
            No repos declared yet. Add <code className="font-mono">[[repos]]</code> to a{" "}
            <code className="font-mono">.brevity</code> manifest and run{" "}
            <code className="font-mono">brevity apply</code>.
          </div>
        ) : (
          <div className="flex flex-col gap-3">
            {reposByApp.map((group) => (
              <div key={group.app} className="flex flex-col gap-0.5">
                <div className="px-2 py-1 font-mono text-[11px] font-semibold uppercase tracking-wide text-fg-muted">
                  {group.app}
                </div>
                {group.repos.map((entry) => {
                  const isActive =
                    activeRepo?.app === entry.app && activeRepo?.name === entry.name;
                  return (
                    <button
                      key={`${entry.app}/${entry.name}`}
                      type="button"
                      onClick={() => selectRepo(entry)}
                      className={cn(
                        "flex h-8 w-full cursor-pointer items-center gap-2 rounded-[6px] px-2 text-left text-xs transition-colors",
                        isActive
                          ? "bg-selected font-medium text-fg ring-1 ring-inset ring-brand-border"
                          : "text-fg-secondary hover:bg-hover hover:text-fg",
                      )}
                    >
                      <GitBranch className="h-3.5 w-3.5 shrink-0 text-fg-muted" />
                      <span className="truncate font-mono">{entry.name}</span>
                    </button>
                  );
                })}
              </div>
            ))}
          </div>
        )}
      </div>
    </div>
  );

  return (
    <div className="flex h-full min-h-0 flex-1 overflow-hidden">
      {isDesktop && (
        <aside className="w-[240px] shrink-0 border-r border-line-subtle">{repoRailContent}</aside>
      )}

      <Sheet open={railOpen} onOpenChange={setRailOpen}>
        <SheetContent side="left" className="w-[min(300px,85vw)] p-0">
          <SheetTitle className="sr-only">Repositories</SheetTitle>
          {repoRailContent}
        </SheetContent>
      </Sheet>

      <main className="flex min-w-0 flex-1 flex-col overflow-hidden bg-canvas">
        {!activeRepo ? (
          <div className="flex flex-1 flex-col overflow-y-auto p-4 sm:p-6">
            <div className="mx-auto flex w-full max-w-2xl flex-col gap-4">
              <div className="flex items-center justify-between gap-2">
                <div>
                  <h1 className="text-base font-semibold text-fg">Code Repositories</h1>
                  <p className="text-xs text-fg-secondary">
                    Select a repository to browse files, inspect commits, edit in Monaco, or merge branches.
                  </p>
                </div>
                {!isDesktop && (
                  <Button variant="secondary" size="sm" onClick={() => setRailOpen(true)}>
                    <PanelLeft className="h-3.5 w-3.5" />
                    Repos
                  </Button>
                )}
              </div>
              {flatRepos.length === 0 ? (
                <div className="rounded-[8px] border border-line bg-surface p-5 text-xs text-fg-secondary">
                  No repositories exist in this tenant yet. Declare <code className="font-mono">[[repos]]</code>{" "}
                  in a <code className="font-mono">.brevity</code> manifest and run{" "}
                  <code className="font-mono">brevity apply</code>.
                </div>
              ) : (
                <div className="divide-y divide-line-subtle rounded-[8px] border border-line bg-surface">
                  {flatRepos.map((entry) => (
                    <button
                      key={`${entry.app}/${entry.name}`}
                      type="button"
                      onClick={() => selectRepo(entry)}
                      className="flex w-full cursor-pointer items-center justify-between gap-3 px-4 py-3 text-left text-xs hover:bg-hover"
                    >
                      <div className="flex min-w-0 items-center gap-2">
                        <GitBranch className="h-4 w-4 shrink-0 text-brand-fg" />
                        <span className="truncate font-mono font-medium text-fg">
                          {entry.app}/{entry.name}
                        </span>
                      </div>
                      <Badge variant="neutral" className="font-mono text-[10px]">
                        {entry.defaultBranch}
                      </Badge>
                    </button>
                  ))}
                </div>
              )}
            </div>
          </div>
        ) : (
          <>
            <header className="flex flex-wrap items-center justify-between gap-2 border-b border-line-subtle bg-surface px-3 py-2 sm:px-4">
              <div className="flex min-w-0 flex-wrap items-center gap-2">
                {!isDesktop && (
                  <Button
                    variant="secondary"
                    size="sm"
                    onClick={() => setRailOpen(true)}
                    aria-label="Open repositories drawer"
                  >
                    <PanelLeft className="h-3.5 w-3.5" />
                    Repos
                  </Button>
                )}
                <div className="flex items-center gap-1.5 font-mono text-xs font-semibold text-fg">
                  <span className="text-fg-muted">{activeRepo.app}</span>
                  <span className="text-fg-muted">/</span>
                  <span>{activeRepo.name}</span>
                </div>

                {!refsQuery.data?.is_empty && (refsQuery.data?.branches.length ?? 0) > 0 && (
                  <div className="flex items-center gap-1">
                    <Select
                      value={effectiveBranch}
                      onValueChange={(next) => {
                        setSelectedBranch(next);
                        setCurrentPath("");
                        setSelectedFile(null);
                        setIsEditing(false);
                        setIsCreatingFile(false);
                        setSelectedCommitSha(null);
                        setCommitCursor(undefined);
                        setLoadedCommits([]);
                      }}
                    >
                      <SelectTrigger className="w-36 font-mono sm:w-44" uiSize="sm" aria-label="Select branch">
                        <GitBranch className="h-3 w-3 shrink-0 text-fg-muted" />
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent>
                        {(refsQuery.data?.branches ?? []).map((b) => (
                          <SelectItem key={b.name} value={b.name} className="font-mono">
                            {b.name}
                          </SelectItem>
                        ))}
                      </SelectContent>
                    </Select>
                    <Button
                      variant="ghost"
                      size="icon-sm"
                      title="New branch"
                      aria-label="New branch"
                      onClick={() => {
                        setNewBranchName("");
                        setNewBranchOpen(true);
                      }}
                    >
                      <Plus className="h-3.5 w-3.5" />
                    </Button>
                  </div>
                )}
              </div>

              <div className="flex flex-wrap items-center gap-2">
                <Tabs
                  value={activeTab}
                  onValueChange={(v) => setActiveTab(v as CodeTab)}
                >
                  <TabsList>
                    <TabsTrigger value="files">
                      <FileCode2 className="h-3.5 w-3.5" />
                      Files
                    </TabsTrigger>
                    <TabsTrigger value="commits">
                      <GitCommitHorizontal className="h-3.5 w-3.5" />
                      Commits
                    </TabsTrigger>
                    <TabsTrigger value="merge">
                      <GitMerge className="h-3.5 w-3.5" />
                      Compare &amp; Merge
                    </TabsTrigger>
                  </TabsList>
                </Tabs>

                <Popover>
                  <PopoverTrigger asChild>
                    <Button variant="secondary" size="sm">
                      <Terminal className="h-3.5 w-3.5" />
                      Clone
                    </Button>
                  </PopoverTrigger>
                  <PopoverContent align="end" className="w-80">
                    <div className="flex flex-col gap-2.5">
                      <div>
                        <div className="mb-1 text-[11px] font-semibold text-fg">Brevity CLI</div>
                        <div className="flex items-center gap-1">
                          <Input readOnly value={cloneCliCmd} className="h-7 font-mono text-[11px]" />
                          <Button
                            variant="secondary"
                            size="icon-sm"
                            onClick={() => handleCopy(cloneCliCmd, "CLI command")}
                            aria-label="Copy CLI clone command"
                          >
                            <Copy className="h-3.5 w-3.5" />
                          </Button>
                        </div>
                      </div>
                      <div>
                        <div className="mb-1 text-[11px] font-semibold text-fg">HTTPS Smart HTTP</div>
                        <div className="flex items-center gap-1">
                          <Input readOnly value={cloneUrl} className="h-7 font-mono text-[11px]" />
                          <Button
                            variant="secondary"
                            size="icon-sm"
                            onClick={() => handleCopy(cloneUrl, "Clone URL")}
                            aria-label="Copy HTTPS clone URL"
                          >
                            <Copy className="h-3.5 w-3.5" />
                          </Button>
                        </div>
                      </div>
                    </div>
                  </PopoverContent>
                </Popover>

                <Button
                  variant="ghost"
                  size="icon-sm"
                  onClick={invalidateRepo}
                  aria-label="Refresh repository"
                >
                  <RefreshCw className="h-3.5 w-3.5" />
                </Button>
              </div>
            </header>

            {activeTab === "files" && (
              <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
                {refsQuery.data?.is_empty && !isCreatingFile ? (
                  <div className="flex-1 overflow-y-auto p-4 sm:p-6">
                    <div className="mx-auto flex max-w-2xl flex-col gap-4 rounded-[8px] border border-line bg-surface p-5">
                      <div>
                        <h2 className="text-sm font-semibold text-fg">This repository is empty</h2>
                        <p className="mt-1 text-xs text-fg-secondary">
                          Create the first file in the browser or push an existing Git repo with Brevity CLI.
                        </p>
                      </div>
                      <div className="flex flex-wrap gap-2">
                        <Button variant="default" size="sm" onClick={() => startNewFile("")}>
                          <FilePlus className="h-3.5 w-3.5" />
                          Create first file
                        </Button>
                        <Button
                          variant="secondary"
                          size="sm"
                          onClick={() => handleCopy(cloneCliCmd, "CLI command")}
                        >
                          <Copy className="h-3.5 w-3.5" />
                          Copy clone command
                        </Button>
                      </div>
                      <pre className="overflow-x-auto rounded-[6px] border border-line bg-canvas p-3 font-mono text-[11.5px] text-fg-secondary">
{`${cloneCliCmd}
cd ${activeRepo.name}
echo "# ${activeRepo.name}" > README.md
git add README.md
git commit -m "initial commit"
git push -u origin ${effectiveBranch}`}
                      </pre>
                    </div>
                  </div>
                ) : selectedFile || isCreatingFile ? (
                  <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
                    <div className="flex flex-wrap items-center justify-between gap-2 border-b border-line-subtle bg-surface px-3 py-2">
                      <div className="flex min-w-0 flex-1 items-center gap-2">
                        <Button
                          variant="ghost"
                          size="sm"
                          onClick={() => {
                            setSelectedFile(null);
                            setIsCreatingFile(false);
                            setIsEditing(false);
                            setCommitConflict(null);
                          }}
                        >
                          <ArrowLeft className="h-3.5 w-3.5" />
                          Back
                        </Button>
                        {isCreatingFile ? (
                          <Input
                            value={newFilePath}
                            onChange={(e) => setNewFilePath(e.target.value)}
                            placeholder="path/to/file.md"
                            className="h-7 max-w-xs font-mono text-xs"
                            aria-label="New file path"
                          />
                        ) : (
                          <span className="truncate font-mono text-xs font-medium text-fg">
                            {selectedFile}
                          </span>
                        )}
                        {!isCreatingFile && blobQuery.data && (
                          <span className="hidden font-mono text-[11px] text-fg-muted sm:inline">
                            {formatBytes(blobQuery.data.size)}
                          </span>
                        )}
                      </div>

                      <div className="flex items-center gap-2">
                        {!isCreatingFile && !isEditing && blobQuery.data && !blobQuery.data.is_binary && !blobQuery.data.truncated && (
                          <Button
                            variant="secondary"
                            size="sm"
                            onClick={() => {
                              setEditorDraft(blobQuery.data?.content ?? "");
                              setCommitMessage("");
                              setCommitConflict(null);
                              setIsEditing(true);
                            }}
                          >
                            <Pencil className="h-3.5 w-3.5" />
                            Edit
                          </Button>
                        )}
                        {isEditing && !isCreatingFile && (
                          <Button
                            variant="ghost"
                            size="sm"
                            onClick={() => {
                              setIsEditing(false);
                              setCommitConflict(null);
                              setEditorDraft(blobQuery.data?.content ?? "");
                            }}
                          >
                            Cancel
                          </Button>
                        )}
                      </div>
                    </div>

                    {commitConflict && (
                      <div className="flex flex-wrap items-center justify-between gap-2 border-b border-error/40 bg-error/10 px-3 py-2 text-xs text-fg">
                        <div className="flex items-center gap-2">
                          <AlertTriangle className="h-4 w-4 shrink-0 text-error" />
                          <span>{commitConflict}</span>
                        </div>
                        <Button
                          variant="secondary"
                          size="xs"
                          onClick={() => {
                            setCommitConflict(null);
                            invalidateRepo();
                            setIsEditing(false);
                          }}
                        >
                          Reload latest
                        </Button>
                      </div>
                    )}

                    {isEditing && (
                      <div className="flex flex-wrap items-center gap-2 border-b border-line-subtle bg-raised px-3 py-2">
                        <Input
                          value={commitMessage}
                          onChange={(e) => setCommitMessage(e.target.value)}
                          placeholder={
                            isCreatingFile
                              ? `Add ${newFilePath || "file"}`
                              : `Update ${selectedFile}`
                          }
                          className="h-7 min-w-[200px] flex-1 text-xs"
                          aria-label="Commit message"
                        />
                        <Button
                          variant="default"
                          size="sm"
                          disabled={committing}
                          onClick={handleCommitFile}
                        >
                          {committing ? "Committing..." : `Commit to ${effectiveBranch}`}
                        </Button>
                      </div>
                    )}

                    <div className="min-h-0 flex-1 overflow-hidden">
                      {!isCreatingFile && blobQuery.isLoading ? (
                        <div className="p-4 text-xs text-fg-muted">Loading file...</div>
                      ) : !isCreatingFile && blobQuery.data?.is_binary ? (
                        <div className="p-6 text-xs text-fg-muted">
                          Binary file ({formatBytes(blobQuery.data.size)}). Clone the repository to inspect or edit binary files.
                        </div>
                      ) : !isCreatingFile && blobQuery.data?.truncated ? (
                        <div className="p-6 text-xs text-fg-muted">
                          File exceeds the 2 MB inline preview cap ({formatBytes(blobQuery.data.size)}).
                        </div>
                      ) : (
                        <Suspense fallback={<div className="p-4 text-xs text-fg-muted">Loading editor...</div>}>
                          <LazyMonacoCodeEditor
                            value={isEditing ? editorDraft : blobQuery.data?.content ?? ""}
                            language={monacoLanguage(isCreatingFile ? newFilePath : selectedFile || "")}
                            readOnly={!isEditing}
                            onChange={isEditing ? setEditorDraft : undefined}
                            onSave={isEditing ? handleCommitFile : undefined}
                          />
                        </Suspense>
                      )}
                    </div>
                  </div>
                ) : (
                  <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
                    <div className="flex flex-wrap items-center justify-between gap-2 border-b border-line-subtle bg-surface px-3 py-2 text-xs">
                      <div className="flex flex-wrap items-center gap-1 font-mono">
                        <button
                          type="button"
                          onClick={() => setCurrentPath("")}
                          className="cursor-pointer rounded px-1.5 py-0.5 text-fg hover:bg-hover"
                        >
                          {activeRepo.name}
                        </button>
                        {breadcrumbs.map((seg, idx) => {
                          const target = breadcrumbs.slice(0, idx + 1).join("/");
                          return (
                            <span key={target} className="inline-flex items-center gap-1">
                              <ChevronRight className="h-3 w-3 text-fg-muted" />
                              <button
                                type="button"
                                onClick={() => setCurrentPath(target)}
                                className="cursor-pointer rounded px-1.5 py-0.5 text-fg hover:bg-hover"
                              >
                                {seg}
                              </button>
                            </span>
                          );
                        })}
                      </div>
                      <Button
                        variant="secondary"
                        size="sm"
                        onClick={() => startNewFile(currentPath)}
                      >
                        <FilePlus className="h-3.5 w-3.5" />
                        New file
                      </Button>
                    </div>

                    <div className="flex-1 overflow-y-auto p-3 sm:p-4">
                      {treeQuery.isLoading ? (
                        <div className="text-xs text-fg-muted">Loading files...</div>
                      ) : (treeQuery.data?.entries.length ?? 0) === 0 ? (
                        <div className="rounded-[6px] border border-line bg-surface px-4 py-6 text-center text-xs text-fg-muted">
                          Empty directory.
                        </div>
                      ) : (
                        <div className="divide-y divide-line-subtle rounded-[6px] border border-line bg-surface">
                          {currentPath && (
                            <button
                              type="button"
                              onClick={() => {
                                const parts = currentPath.split("/");
                                parts.pop();
                                setCurrentPath(parts.join("/"));
                              }}
                              className="flex w-full cursor-pointer items-center gap-2 px-3 py-2 text-left font-mono text-xs text-fg-secondary hover:bg-hover"
                            >
                              <Folder className="h-3.5 w-3.5 text-fg-muted" />
                              <span>..</span>
                            </button>
                          )}
                          {(treeQuery.data?.entries ?? []).map((entry) => (
                            <button
                              key={entry.path}
                              type="button"
                              onClick={() => {
                                if (entry.kind === "dir") {
                                  setCurrentPath(entry.path);
                                } else {
                                  setSelectedFile(entry.path);
                                  setIsEditing(false);
                                  setIsCreatingFile(false);
                                }
                              }}
                              className="flex w-full cursor-pointer items-center justify-between gap-2 px-3 py-2 text-left text-xs hover:bg-hover"
                            >
                              <div className="flex min-w-0 items-center gap-2 font-mono">
                                {entry.kind === "dir" ? (
                                  <Folder className="h-3.5 w-3.5 shrink-0 text-brand-fg" />
                                ) : (
                                  <FileCode2 className="h-3.5 w-3.5 shrink-0 text-fg-muted" />
                                )}
                                <span className="truncate text-fg">{entry.name}</span>
                              </div>
                              <span className="shrink-0 font-mono text-[11px] text-fg-muted">
                                {entry.size !== null ? formatBytes(entry.size) : ""}
                              </span>
                            </button>
                          ))}
                        </div>
                      )}
                    </div>
                  </div>
                )}
              </div>
            )}

            {activeTab === "commits" && (
              <div className="flex min-h-0 flex-1 flex-col overflow-y-auto p-3 sm:p-4">
                {selectedCommitSha ? (
                  <div className="flex flex-col gap-3">
                    <div className="flex items-center gap-2">
                      <Button
                        variant="ghost"
                        size="sm"
                        onClick={() => setSelectedCommitSha(null)}
                      >
                        <ArrowLeft className="h-3.5 w-3.5" />
                        All commits
                      </Button>
                      <Badge variant="neutral" className="font-mono text-[11px]">
                        {selectedCommitSha.slice(0, 7)}
                      </Badge>
                    </div>
                    {commitDiffQuery.isLoading ? (
                      <div className="text-xs text-fg-muted">Loading commit diff...</div>
                    ) : commitDiffQuery.data ? (
                      <CodeDiffView diff={commitDiffQuery.data} />
                    ) : null}
                  </div>
                ) : loadedCommits.length === 0 && !commitsQuery.isLoading ? (
                  <div className="rounded-[6px] border border-line bg-surface px-4 py-6 text-center text-xs text-fg-muted">
                    No commits on {effectiveBranch} yet.
                  </div>
                ) : (
                  <div className="flex flex-col gap-3">
                    <div className="divide-y divide-line-subtle rounded-[6px] border border-line bg-surface">
                      {loadedCommits.map((c) => (
                        <button
                          key={c.sha}
                          type="button"
                          onClick={() => setSelectedCommitSha(c.sha)}
                          className="flex w-full cursor-pointer flex-wrap items-center justify-between gap-2 px-3 py-2.5 text-left text-xs hover:bg-hover"
                        >
                          <div className="min-w-0 flex-1">
                            <div className="truncate font-medium text-fg">{c.subject}</div>
                            <div className="mt-0.5 text-[11px] text-fg-muted">
                              {c.author_name} ({c.author_email}) · {formatIsoShort(c.committed_at)}
                            </div>
                          </div>
                          <Badge variant="neutral" className="shrink-0 font-mono text-[11px]">
                            {c.short_sha}
                          </Badge>
                        </button>
                      ))}
                    </div>
                    {commitsQuery.data?.next_cursor && (
                      <div>
                        <Button
                          variant="secondary"
                          size="sm"
                          onClick={() => setCommitCursor(commitsQuery.data?.next_cursor || undefined)}
                        >
                          Load more commits
                        </Button>
                      </div>
                    )}
                  </div>
                )}
              </div>
            )}

            {activeTab === "merge" && (
              <div className="flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto p-3 sm:p-4">
                {(refsQuery.data?.branches.length ?? 0) < 2 ? (
                  <div className="rounded-[6px] border border-line bg-surface p-5 text-xs text-fg-secondary">
                    Create at least two branches to compare and merge changes.
                  </div>
                ) : (
                  <>
                    <div className="flex flex-col gap-3 rounded-[8px] border border-line bg-surface p-3.5">
                      <div className="flex flex-wrap items-end gap-3">
                        <div className="flex min-w-[160px] flex-1 flex-col gap-1">
                          <span className="text-[11px] font-medium text-fg-secondary">Source branch</span>
                          <Select value={sourceBranch} onValueChange={(v) => { setSourceBranch(v); setMergeConflicts([]); }}>
                            <SelectTrigger className="font-mono" aria-label="Source branch">
                              <SelectValue />
                            </SelectTrigger>
                            <SelectContent>
                              {(refsQuery.data?.branches ?? []).map((b) => (
                                <SelectItem key={b.name} value={b.name} className="font-mono">
                                  {b.name}
                                </SelectItem>
                              ))}
                            </SelectContent>
                          </Select>
                        </div>

                        <div className="flex min-w-[160px] flex-1 flex-col gap-1">
                          <span className="text-[11px] font-medium text-fg-secondary">Target branch</span>
                          <Select value={targetBranch} onValueChange={(v) => { setTargetBranch(v); setMergeConflicts([]); }}>
                            <SelectTrigger className="font-mono" aria-label="Target branch">
                              <SelectValue />
                            </SelectTrigger>
                            <SelectContent>
                              {(refsQuery.data?.branches ?? []).map((b) => (
                                <SelectItem key={b.name} value={b.name} className="font-mono">
                                  {b.name}
                                </SelectItem>
                              ))}
                            </SelectContent>
                          </Select>
                        </div>
                      </div>

                      <div className="flex flex-wrap items-center gap-3">
                        <Input
                          value={mergeMessage}
                          onChange={(e) => setMergeMessage(e.target.value)}
                          placeholder={`Merge branch '${sourceBranch}' into '${targetBranch}'`}
                          className="h-8 min-w-[200px] flex-1 text-xs"
                          aria-label="Merge commit message"
                        />
                        {sourceBranch !== refsQuery.data?.default_branch && (
                          <label className="inline-flex cursor-pointer items-center gap-1.5 text-xs text-fg-secondary">
                            <Checkbox
                              checked={deleteSource}
                              onCheckedChange={(v) => setDeleteSource(Boolean(v))}
                            />
                            Delete source branch
                          </label>
                        )}
                        <Button
                          variant="default"
                          size="sm"
                          disabled={merging || !sourceBranch || !targetBranch || sourceBranch === targetBranch}
                          onClick={handleMerge}
                        >
                          <GitMerge className="h-3.5 w-3.5" />
                          {merging ? "Merging..." : "Merge"}
                        </Button>
                      </div>

                      {mergeConflicts.length > 0 && (
                        <div className="rounded-[6px] border border-error/40 bg-error/10 p-3 text-xs">
                          <div className="flex items-center gap-2 font-semibold text-error">
                            <AlertTriangle className="h-4 w-4 shrink-0" />
                            <span>Merge conflict in {mergeConflicts.length} file(s)</span>
                          </div>
                          <ul className="mt-1.5 list-disc pl-5 font-mono text-fg">
                            {mergeConflicts.map((p) => (
                              <li key={p}>{p}</li>
                            ))}
                          </ul>
                        </div>
                      )}
                    </div>

                    {sourceBranch === targetBranch ? (
                      <div className="rounded-[6px] border border-line bg-surface px-4 py-6 text-center text-xs text-fg-muted">
                        Choose two different branches to preview the diff.
                      </div>
                    ) : compareDiffQuery.isLoading ? (
                      <div className="text-xs text-fg-muted">Comparing branches...</div>
                    ) : compareDiffQuery.data ? (
                      <CodeDiffView diff={compareDiffQuery.data} />
                    ) : null}
                  </>
                )}
              </div>
            )}
          </>
        )}
      </main>

      <Dialog open={newBranchOpen} onOpenChange={setNewBranchOpen}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>Create branch</DialogTitle>
            <DialogDescription>
              Branch from <code className="font-mono">{effectiveBranch}</code>.
            </DialogDescription>
          </DialogHeader>
          <div className="p-4">
            <Input
              value={newBranchName}
              onChange={(e) => setNewBranchName(e.target.value)}
              placeholder="agent/my-change"
              className="font-mono text-xs"
              aria-label="Branch name"
              onKeyDown={(e) => {
                if (e.key === "Enter") handleCreateBranch();
              }}
            />
          </div>
          <DialogFooter>
            <Button variant="ghost" size="sm" onClick={() => setNewBranchOpen(false)}>
              Cancel
            </Button>
            <Button
              variant="default"
              size="sm"
              disabled={creatingBranch || !newBranchName.trim()}
              onClick={handleCreateBranch}
            >
              {creatingBranch ? "Creating..." : "Create branch"}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  );
}
