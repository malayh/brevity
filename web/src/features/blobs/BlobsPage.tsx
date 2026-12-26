import { lazy, Suspense, useEffect, useMemo, useRef, useState } from "react";
import { useNavigate, useParams } from "react-router-dom";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import {
  Archive,
  ArrowLeft,
  ChevronRight,
  Copy,
  Download,
  Eye,
  FileArchive,
  FileCode,
  FileText,
  Film,
  Folder,
  Image as ImageIcon,
  Link2,
  Lock,
  Maximize2,
  Minimize2,
  Music,
  PanelLeft,
  RefreshCw,
  Search,
  Trash2,
  Upload,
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
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Sheet, SheetContent, SheetTitle } from "@/components/ui/sheet";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { Textarea } from "@/components/ui/textarea";
import { getTenantCatalogApi } from "@/lib/api";
import {
  classifyFile,
  formatBytes,
  MAX_TEXT_PREVIEW_BYTES,
  monacoLanguage,
} from "@/lib/files";
import { useToast } from "@/lib/toast";
import { useIsDesktop } from "@/lib/useMediaQuery";
import { cn } from "@/lib/utils";
import {
  deleteBlobApi,
  listBlobsApi,
  presignBlobApi,
  putBlobApi,
  readBlobTextApi,
  s3VirtualBucket,
  type BlobObject,
} from "./api";

const LazyMonaco = lazy(() =>
  import("@/components/MonacoCodeEditor").then((m) => ({ default: m.MonacoCodeEditor })),
);

export function BlobsPage() {
  const { tenant = "", app: routeApp = "", bucket: routeBucket, "*": splat = "" } = useParams();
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

  const allCatalogApps = catalogQuery.data?.apps ?? [];
  const allAppSummaries = useMemo(() => allCatalogApps.map((a) => a.app), [allCatalogApps]);
  const allAppSlugs = useMemo(() => allAppSummaries.map((a) => a.slug), [allAppSummaries]);
  const { selected: selectedApps, setSelected: setSelectedApps, matches: appMatches, querySuffix } =
    useAppFilter(allAppSlugs);

  const visibleGroups = useMemo(
    () => allCatalogApps.filter((entry) => appMatches(entry.app.slug)),
    [allCatalogApps, appMatches],
  );

  const resolvedTarget = useMemo(() => {
    if (routeApp && routeBucket) {
      return { app: routeApp, bucket: routeBucket };
    }
    if (routeApp) {
      const matchApp = allCatalogApps.find((e) => e.app.slug === routeApp);
      if (matchApp && matchApp.buckets[0]) {
        return { app: routeApp, bucket: matchApp.buckets[0].name };
      }
    }
    for (const g of visibleGroups) {
      if (g.buckets[0]) return { app: g.app.slug, bucket: g.buckets[0].name };
    }
    return { app: routeApp, bucket: "" };
  }, [routeApp, routeBucket, allCatalogApps, visibleGroups]);

  const activeApp = resolvedTarget.app;
  const activeBucket = resolvedTarget.bucket;
  const cleanPrefix = splat ? `${splat.replace(/^\/+|\/+$/g, "")}/` : "";

  const [selectedObj, setSelectedObj] = useState<BlobObject | null>(null);
  const [search, setSearch] = useState("");
  const [checkedKeys, setCheckedKeys] = useState<Set<string>>(new Set());
  const [dragOver, setDragOver] = useState(false);
  const [extraObjects, setExtraObjects] = useState<BlobObject[]>([]);
  const [extraPrefixes, setExtraPrefixes] = useState<string[]>([]);
  const [nextCursor, setNextCursor] = useState<string | null>(null);
  const [loadingMore, setLoadingMore] = useState(false);
  const [presignKey, setPresignKey] = useState<string | null>(null);
  const [bucketsDrawerOpen, setBucketsDrawerOpen] = useState(false);
  const [expandedPreview, setExpandedPreview] = useState(false);

  const listQuery = useQuery({
    queryKey: ["blobs", "list", tenant, activeApp, activeBucket, cleanPrefix],
    queryFn: () =>
      listBlobsApi(tenant, activeApp, activeBucket, {
        prefix: cleanPrefix || undefined,
        delimiter: "/",
        limit: 200,
      }),
    enabled: Boolean(tenant && activeApp && activeBucket),
  });

  useEffect(() => {
    setExtraObjects([]);
    setExtraPrefixes([]);
    setCheckedKeys(new Set());
    setNextCursor(listQuery.data?.next_cursor ?? null);
  }, [listQuery.data, activeApp, activeBucket, cleanPrefix]);

  const allPrefixes = useMemo(() => {
    const set = new Set([...(listQuery.data?.common_prefixes ?? []), ...extraPrefixes]);
    const q = search.trim().toLowerCase();
    return [...set].filter((p) => !q || p.toLowerCase().includes(q)).sort();
  }, [listQuery.data, extraPrefixes, search]);

  const allObjects = useMemo(() => {
    const map = new Map<string, BlobObject>();
    for (const o of [...(listQuery.data?.objects ?? []), ...extraObjects]) {
      if (o.key !== cleanPrefix) map.set(o.key, o);
    }
    const q = search.trim().toLowerCase();
    return [...map.values()].filter((o) => !q || o.key.toLowerCase().includes(q));
  }, [listQuery.data, extraObjects, cleanPrefix, search]);

  const navigateBucketPrefix = (targetApp: string, bucketName: string, nextPrefix = "") => {
    setBucketsDrawerOpen(false);
    const clean = nextPrefix.replace(/^\/+|\/+$/g, "");
    setSelectedObj(null);
    const base = clean
      ? `/${tenant}/blobs/${encodeURIComponent(targetApp)}/${encodeURIComponent(bucketName)}/${clean}`
      : `/${tenant}/blobs/${encodeURIComponent(targetApp)}/${encodeURIComponent(bucketName)}`;
    navigate(`${base}${querySuffix}`);
  };

  const refreshList = async () => {
    await queryClient.invalidateQueries({
      queryKey: ["blobs", "list", tenant, activeApp, activeBucket, cleanPrefix],
    });
  };

  const handleLoadMore = async () => {
    if (!nextCursor || loadingMore || !activeApp || !activeBucket) return;
    setLoadingMore(true);
    try {
      const page = await listBlobsApi(tenant, activeApp, activeBucket, {
        prefix: cleanPrefix || undefined,
        delimiter: "/",
        cursor: nextCursor,
        limit: 200,
      });
      setExtraObjects((prev) => [...prev, ...page.objects]);
      setExtraPrefixes((prev) => [...prev, ...page.common_prefixes]);
      setNextCursor(page.next_cursor);
    } catch (err) {
      toast.push(err instanceof Error ? err.message : "Failed to load more", "error");
    } finally {
      setLoadingMore(false);
    }
  };

  const handleUpload = async (fileList: FileList | File[]) => {
    if (!activeApp || !activeBucket) return;
    const files = Array.from(fileList);
    if (files.length === 0) return;
    let ok = 0;
    for (const file of files) {
      const key = `${cleanPrefix}${file.name}`;
      try {
        await putBlobApi(tenant, activeApp, activeBucket, key, file);
        ok += 1;
      } catch (err) {
        toast.push(
          err instanceof Error ? `Upload failed (${file.name}): ${err.message}` : "Upload failed",
          "error",
        );
      }
    }
    if (ok > 0) {
      toast.push(`Uploaded ${ok} object${ok === 1 ? "" : "s"}`);
      await refreshList();
    }
  };

  const handleDeleteKeys = async (keys: string[]) => {
    if (!activeApp || !activeBucket || keys.length === 0) return;
    for (const k of keys) {
      await deleteBlobApi(tenant, activeApp, activeBucket, k);
      if (selectedObj?.key === k) setSelectedObj(null);
    }
    setCheckedKeys(new Set());
    toast.push(`Deleted ${keys.length} object${keys.length === 1 ? "" : "s"}`);
    await refreshList();
  };

  const crumbs = cleanPrefix ? cleanPrefix.replace(/\/$/, "").split("/") : [];
  const showMobilePreview = !isDesktop && Boolean(selectedObj);

  const bucketsInner = (
    <div className="h-full overflow-y-auto bg-surface px-2 py-2.5">
      <div className="px-2 py-1 text-[11px] font-semibold uppercase tracking-[0.03em] text-fg-muted">
        Buckets by app
      </div>
      {visibleGroups.every((g) => g.buckets.length === 0) ? (
        <div className="px-2 py-3 text-xs text-fg-muted">No buckets declared in tenant apps.</div>
      ) : (
        <div className="mt-1 flex flex-col gap-3">
          {visibleGroups
            .filter((g) => g.buckets.length > 0)
            .map((g) => (
              <div key={g.app.id} className="flex flex-col gap-0.5">
                <div className="px-2 py-0.5 font-mono text-[11px] font-semibold uppercase tracking-[0.03em] text-fg-muted">
                  {g.app.slug}
                </div>
                {g.buckets.map((b) => {
                  const isAct = g.app.slug === activeApp && b.name === activeBucket;
                  return (
                    <button
                      key={`${g.app.slug}:${b.name}`}
                      type="button"
                      onClick={() => navigateBucketPrefix(g.app.slug, b.name, "")}
                      className={cn(
                        "flex h-7 w-full cursor-pointer items-center justify-between gap-1.5 rounded-[6px] px-2 text-left text-xs transition-colors",
                        isAct
                          ? "bg-selected font-medium text-fg"
                          : "text-fg-secondary hover:bg-hover hover:text-fg",
                      )}
                    >
                      <span className="flex min-w-0 items-center gap-1.5">
                        <Archive
                          className={cn("h-3.5 w-3.5 shrink-0", isAct ? "text-brand-fg" : "text-fg-muted")}
                        />
                        <span className="truncate font-mono">{b.name}</span>
                      </span>
                      {b.public_read && <Badge variant="warn">pub</Badge>}
                    </button>
                  );
                })}
              </div>
            ))}
        </div>
      )}
      {activeApp && activeBucket && (
        <div className="mt-3 rounded-[6px] border border-line-subtle bg-raised p-2.5 text-[11px]">
          <div className="font-semibold text-fg">S3 virtual bucket</div>
          <div className="mt-0.5 break-all font-mono text-fg-secondary">
            {s3VirtualBucket(activeApp, activeBucket)}
          </div>
        </div>
      )}
    </div>
  );

  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
      <header className="flex min-h-12 flex-wrap items-center justify-between gap-2 border-b border-line-subtle bg-surface px-3 py-2 sm:gap-3 sm:px-4">
        <div className="flex min-w-0 flex-wrap items-center gap-2">
          <span className="inline-flex items-center gap-2 text-base font-semibold tracking-tight">
            <Archive className="h-4 w-4 text-brand-fg" />
            <span className="sm:hidden">Blobs</span>
            <span className="hidden sm:inline">Blob Storage</span>
          </span>
          {activeApp && activeBucket && (
            <nav className="flex flex-wrap items-center gap-1 text-xs text-fg-secondary" aria-label="Prefix">
              <Badge variant="neutral" className="font-mono">
                {activeApp}
              </Badge>
              <ChevronRight className="h-3 w-3 text-fg-muted" />
              <Button
                variant="ghost"
                size="xs"
                onClick={() => navigateBucketPrefix(activeApp, activeBucket, "")}
              >
                {activeBucket}
              </Button>
              {crumbs.map((seg, idx) => {
                const target = `${crumbs.slice(0, idx + 1).join("/")}/`;
                return (
                  <span key={target} className="inline-flex items-center gap-1">
                    <ChevronRight className="h-3 w-3 text-fg-muted" />
                    <Button
                      variant="ghost"
                      size="xs"
                      onClick={() => navigateBucketPrefix(activeApp, activeBucket, target)}
                      className={idx === crumbs.length - 1 ? "font-semibold text-fg" : ""}
                    >
                      {seg}
                    </Button>
                  </span>
                );
              })}
            </nav>
          )}
          <Badge variant="info" className="hidden sm:inline-flex">
            <Lock />
            Read-only preview
          </Badge>
        </div>

        <div className="flex flex-wrap items-center gap-1.5">
          <AppFilterDropdown
            apps={allAppSummaries}
            selected={selectedApps}
            onChange={setSelectedApps}
          />
          {activeApp && activeBucket && (
            <Button
              variant="secondary"
              size="sm"
              title="Copy S3 URI"
              aria-label="Copy S3 URI"
              onClick={() => {
                const uri = `s3://${s3VirtualBucket(activeApp, activeBucket)}/${cleanPrefix}`;
                void navigator.clipboard?.writeText(uri);
                toast.push(`Copied ${uri}`);
              }}
            >
              <Copy />
              <span className="hidden sm:inline">Copy S3 URI</span>
            </Button>
          )}
          <Button
            variant="default"
            size="sm"
            disabled={!activeApp || !activeBucket}
            onClick={() => uploadInputRef.current?.click()}
          >
            <Upload />
            <span className="hidden sm:inline">Upload object</span>
            <span className="sm:hidden">Upload</span>
          </Button>
          <input
            ref={uploadInputRef}
            type="file"
            multiple
            className="hidden"
            onChange={(e) => {
              if (e.target.files) void handleUpload(e.target.files);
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
              onClick={() => setBucketsDrawerOpen(true)}
            >
              <PanelLeft />
              Buckets
            </Button>
            <div className="relative min-w-[140px] flex-1 sm:w-60 sm:flex-none">
              <Search className="pointer-events-none absolute top-1/2 left-2.5 h-3.5 w-3.5 -translate-y-1/2 text-fg-muted" />
              <Input
                uiSize="sm"
                type="search"
                value={search}
                onChange={(e) => setSearch(e.target.value)}
                placeholder="Filter keys in view..."
                className="pl-8"
              />
            </div>
            <span className="text-xs text-fg-muted">
              {allPrefixes.length} prefixes · {allObjects.length} objects
            </span>
            {checkedKeys.size > 0 && (
              <Button variant="destructive" size="sm" onClick={() => void handleDeleteKeys([...checkedKeys])}>
                <Trash2 />
                Delete ({checkedKeys.size})
              </Button>
            )}
          </div>
          <Button
            variant="ghost"
            size="icon-sm"
            className="sm:h-7 sm:w-auto sm:px-2.5"
            onClick={() => void refreshList()}
            aria-label="Refresh blobs"
          >
            <RefreshCw />
            <span className="hidden sm:inline">Refresh</span>
          </Button>
        </div>
      )}

      <Sheet open={bucketsDrawerOpen} onOpenChange={setBucketsDrawerOpen}>
        <SheetContent side="left" className="p-0 lg:hidden">
          <SheetTitle className="sr-only">Buckets</SheetTitle>
          {bucketsInner}
        </SheetContent>
      </Sheet>

      <div className="flex min-h-0 flex-1 flex-col overflow-hidden lg:flex-row">
        {!expandedPreview && (
          <aside className="hidden shrink-0 border-r border-line-subtle bg-surface lg:block lg:w-[210px] xl:w-[236px]">
            {bucketsInner}
          </aside>
        )}

        {!expandedPreview && !showMobilePreview && (
          <section
            onDragOver={(e) => {
              e.preventDefault();
              setDragOver(true);
            }}
            onDragLeave={() => setDragOver(false)}
            onDrop={(e) => {
              e.preventDefault();
              setDragOver(false);
              if (e.dataTransfer.files.length > 0) void handleUpload(e.dataTransfer.files);
            }}
            className={cn(
              "flex min-h-0 min-w-0 flex-1 flex-col overflow-auto bg-canvas",
              dragOver && "ring-2 ring-inset ring-brand",
            )}
          >
            {listQuery.isLoading ? (
              <div className="grid flex-1 place-items-center text-xs text-fg-muted">Loading objects...</div>
            ) : allPrefixes.length === 0 && allObjects.length === 0 ? (
              <div className="flex flex-1 flex-col items-center justify-center gap-2.5 p-8 text-center">
                <div className="grid h-10 w-10 place-items-center rounded-[10px] border border-line bg-raised text-fg-muted">
                  <Archive className="h-5 w-5" />
                </div>
                <div className="text-sm font-semibold">No objects under this prefix</div>
                <p className="max-w-xs text-xs text-fg-secondary">
                  Drop files here or click Upload object to store blobs in {activeBucket}.
                </p>
              </div>
            ) : (
              <>
                <Table>
                  <TableHeader>
                    <TableRow className="hover:bg-transparent">
                      <TableHead className="w-9" />
                      <TableHead>Key</TableHead>
                      <TableHead>Size</TableHead>
                      <TableHead className="hidden sm:table-cell">Last modified</TableHead>
                      <TableHead className="w-20 sm:w-24" />
                    </TableRow>
                  </TableHeader>
                  <TableBody>
                    {allPrefixes.map((p) => (
                      <TableRow
                        key={p}
                        onClick={() => navigateBucketPrefix(activeApp, activeBucket, p)}
                        className="cursor-pointer"
                      >
                        <TableCell />
                        <TableCell className="max-w-[180px] sm:max-w-none">
                          <div className="flex min-w-0 items-center gap-2 font-mono font-medium">
                            <Folder className="h-4 w-4 shrink-0 text-brand-fg" />
                            <span className="truncate">{p.slice(cleanPrefix.length)}</span>
                          </div>
                        </TableCell>
                        <TableCell className="text-fg-muted">—</TableCell>
                        <TableCell className="hidden text-fg-muted sm:table-cell">prefix</TableCell>
                        <TableCell />
                      </TableRow>
                    ))}
                    {allObjects.map((obj) => {
                      const isSel = selectedObj?.key === obj.key;
                      const display = obj.key.startsWith(cleanPrefix) ? obj.key.slice(cleanPrefix.length) : obj.key;
                      return (
                        <TableRow
                          key={obj.key}
                          data-state={isSel ? "selected" : undefined}
                          onClick={() => setSelectedObj(obj)}
                          className="cursor-pointer"
                        >
                          <TableCell onClick={(e) => e.stopPropagation()}>
                            <Checkbox
                              checked={checkedKeys.has(obj.key)}
                              onCheckedChange={(checked) => {
                                const next = new Set(checkedKeys);
                                if (checked === true) next.add(obj.key);
                                else next.delete(obj.key);
                                setCheckedKeys(next);
                              }}
                            />
                          </TableCell>
                          <TableCell className="max-w-[180px] sm:max-w-none">
                            <div className="flex min-w-0 items-center gap-2 font-mono">
                              <BlobIcon name={obj.key} />
                              <span className="truncate">{display}</span>
                            </div>
                          </TableCell>
                          <TableCell className="whitespace-nowrap font-mono text-fg-secondary">
                            {formatBytes(obj.size)}
                          </TableCell>
                          <TableCell className="hidden text-fg-secondary sm:table-cell">
                            {obj.last_modified}
                          </TableCell>
                          <TableCell className="text-right" onClick={(e) => e.stopPropagation()}>
                            <div className="inline-flex items-center gap-0.5">
                              <Button
                                variant="ghost"
                                size="icon-xs"
                                title="Generate presigned URL"
                                onClick={() => setPresignKey(obj.key)}
                              >
                                <Link2 />
                              </Button>
                              <Button
                                variant="ghost"
                                size="icon-xs"
                                title="Delete object"
                                className="hover:text-error"
                                onClick={() => void handleDeleteKeys([obj.key])}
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
                {nextCursor && (
                  <div className="flex justify-center p-3">
                    <Button
                      variant="secondary"
                      size="default"
                      disabled={loadingMore}
                      onClick={() => void handleLoadMore()}
                    >
                      {loadingMore ? "Loading..." : "Load more objects"}
                    </Button>
                  </div>
                )}
              </>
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
            <BlobPreviewPane
              tenant={tenant}
              app={activeApp}
              bucket={activeBucket}
              obj={selectedObj}
              expanded={expandedPreview}
              onToggleExpand={() => setExpandedPreview((v) => !v)}
              onBack={showMobilePreview ? () => setSelectedObj(null) : undefined}
              onPresign={(k) => setPresignKey(k)}
            />
          </aside>
        )}
      </div>

      {presignKey && activeApp && activeBucket && (
        <PresignModal
          tenant={tenant}
          app={activeApp}
          bucket={activeBucket}
          objectKey={presignKey}
          onClose={() => setPresignKey(null)}
        />
      )}
    </div>
  );
}

function BlobIcon({ name }: { name: string }) {
  const kind = classifyFile(name);
  if (kind === "image") return <ImageIcon className="h-4 w-4 shrink-0 text-fg-muted" />;
  if (kind === "video") return <Film className="h-4 w-4 shrink-0 text-fg-muted" />;
  if (kind === "audio") return <Music className="h-4 w-4 shrink-0 text-fg-muted" />;
  if (kind === "text") return <FileCode className="h-4 w-4 shrink-0 text-fg-muted" />;
  if (kind === "pdf") return <FileText className="h-4 w-4 shrink-0 text-fg-muted" />;
  return <FileArchive className="h-4 w-4 shrink-0 text-fg-muted" />;
}

function BlobPreviewPane({
  tenant,
  app,
  bucket,
  obj,
  expanded,
  onToggleExpand,
  onBack,
  onPresign,
}: {
  tenant: string;
  app: string;
  bucket: string;
  obj: BlobObject | null;
  expanded: boolean;
  onToggleExpand: () => void;
  onBack?: () => void;
  onPresign: (key: string) => void;
}) {
  const toast = useToast();
  const [signed, setSigned] = useState<{ signedUrl: string; downloadUrl: string } | null>(null);
  const [textContent, setTextContent] = useState("");
  const [loading, setLoading] = useState(false);
  const [mdPreview, setMdPreview] = useState(false);
  const [zoom, setZoom] = useState(100);

  const kind = obj ? classifyFile(obj.key) : "binary";
  const tooLarge = kind === "text" && (obj?.size ?? 0) > MAX_TEXT_PREVIEW_BYTES;
  const effectiveKind = tooLarge ? "binary" : kind;
  const isMd = obj ? isMarkdownPath(obj.key) : false;

  useEffect(() => {
    setSigned(null);
    setTextContent("");
    setMdPreview(Boolean(obj && isMarkdownPath(obj.key)));
    setZoom(100);
    if (!obj || !bucket) return;

    let cancelled = false;
    setLoading(true);
    (async () => {
      try {
        const urls = await presignBlobApi(tenant, app, bucket, obj.key, "GET", 3600);
        if (!cancelled) setSigned(urls);
        if (effectiveKind === "text") {
          const res = await readBlobTextApi(tenant, app, bucket, obj.key);
          if (!cancelled) setTextContent(res.content);
        }
      } catch (err) {
        if (!cancelled) toast.push(err instanceof Error ? err.message : "Failed to load blob", "error");
      } finally {
        if (!cancelled) setLoading(false);
      }
    })();

    return () => {
      cancelled = true;
    };
  }, [tenant, app, bucket, obj?.key, effectiveKind]);

  if (!obj) {
    return (
      <div className="flex flex-1 flex-col items-center justify-center gap-2.5 p-6 text-center text-xs text-fg-muted">
        <div className="grid h-10 w-10 place-items-center rounded-[10px] border border-line bg-raised text-fg-muted">
          <Archive className="h-5 w-5" />
        </div>
        <div className="font-semibold text-fg">No blob selected</div>
        <p className="max-w-xs">Select an object to preview media or text read-only, download, or generate a presigned link.</p>
      </div>
    );
  }

  const s3Uri = `s3://${s3VirtualBucket(app, bucket)}/${obj.key}`;

  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
      <div className="flex flex-wrap items-center justify-between gap-2 border-b border-line-subtle bg-surface px-3 py-2">
        <div className="flex min-w-0 items-center gap-1.5">
          {onBack && (
            <Button
              variant="ghost"
              size="icon-xs"
              onClick={onBack}
              aria-label="Back to blobs"
              title="Back to blobs"
            >
              <ArrowLeft />
            </Button>
          )}
          <span className="min-w-0 truncate font-mono text-xs font-semibold">{obj.key}</span>
        </div>
        <div className="flex flex-wrap items-center gap-1.5">
          {effectiveKind === "text" && isMd && (
            <Button
              variant={mdPreview ? "selected" : "secondary"}
              size="sm"
              onClick={() => setMdPreview((v) => !v)}
            >
              <Eye />
              {mdPreview ? "Source" : "Preview"}
            </Button>
          )}
          <Button variant="secondary" size="sm" onClick={() => onPresign(obj.key)}>
            <Link2 />
            Presign
          </Button>
          {signed && (
            <Button variant="default" size="sm" asChild>
              <a href={signed.downloadUrl} download={obj.key.split("/").pop() || "download"}>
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
        <div className="grid flex-1 place-items-center text-xs text-fg-muted">Loading blob preview...</div>
      ) : effectiveKind === "text" ? (
        <div className="flex min-h-0 flex-1 flex-col">
          <div className="flex items-center gap-2 border-b border-[var(--brv-info-border)] bg-[var(--brv-info-subtle)] px-3 py-1.5 text-xs font-medium text-info">
            <Lock className="h-3.5 w-3.5 shrink-0" />
            <span>Blobs are immutable — preview is read-only. Upload a new object to replace.</span>
          </div>
          {mdPreview && isMd ? (
            <div className="min-h-0 flex-1 overflow-auto bg-canvas p-6">
              <MarkdownPreview content={textContent} />
            </div>
          ) : (
            <div className="min-h-0 flex-1">
              <Suspense fallback={<div className="p-4 text-xs text-fg-muted">Loading read-only viewer...</div>}>
                <LazyMonaco value={textContent} language={monacoLanguage(obj.key)} readOnly />
              </Suspense>
            </div>
          )}
          <div className="flex items-center justify-between border-t border-line-subtle bg-surface px-3 py-1 font-mono text-[11px] text-fg-muted">
            <span>READ-ONLY · {monacoLanguage(obj.key).toUpperCase()}</span>
            <span>ETag {obj.etag} · {formatBytes(obj.size)}</span>
          </div>
        </div>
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
            alt={obj.key}
            style={{ transform: `scale(${zoom / 100})` }}
            className="max-h-[65%] max-w-full rounded-[6px] border border-line object-contain transition-transform"
          />
          <BlobMeta s3Uri={s3Uri} obj={obj} />
        </div>
      ) : effectiveKind === "video" && signed ? (
        <div className="flex flex-1 flex-col items-center justify-center gap-4 overflow-auto p-5">
          <video
            key={signed.signedUrl}
            controls
            src={signed.signedUrl}
            className="max-h-[65%] w-full max-w-xl rounded-[8px] border border-line bg-black"
          />
          <BlobMeta s3Uri={s3Uri} obj={obj} />
        </div>
      ) : effectiveKind === "audio" && signed ? (
        <div className="flex flex-1 flex-col items-center justify-center gap-4 p-5">
          <audio key={signed.signedUrl} controls src={signed.signedUrl} className="w-full max-w-md" />
          <BlobMeta s3Uri={s3Uri} obj={obj} />
        </div>
      ) : effectiveKind === "pdf" && signed ? (
        <iframe title={obj.key} src={signed.signedUrl} className="h-full w-full flex-1 border-0 bg-white" />
      ) : (
        <div className="flex flex-1 flex-col items-center justify-center p-6">
          <BlobMeta
            s3Uri={s3Uri}
            obj={obj}
            note={
              tooLarge
                ? "Object exceeds the 2 MB inline text preview limit. Download to inspect locally."
                : "Inline preview is not supported for this binary object."
            }
            downloadUrl={signed?.downloadUrl}
          />
        </div>
      )}
    </div>
  );
}

function BlobMeta({
  s3Uri,
  obj,
  note,
  downloadUrl,
}: {
  s3Uri: string;
  obj: BlobObject;
  note?: string;
  downloadUrl?: string;
}) {
  return (
    <Card className="w-full max-w-md bg-canvas p-4 text-xs">
      {note && <p className="mb-3 text-fg-secondary">{note}</p>}
      <dl className="grid grid-cols-[92px_1fr] gap-x-2 gap-y-1.5">
        <dt className="text-fg-muted">S3 URI</dt>
        <dd className="break-all font-mono">{s3Uri}</dd>
        <dt className="text-fg-muted">Size</dt>
        <dd className="font-mono">{formatBytes(obj.size)}</dd>
        <dt className="text-fg-muted">ETag</dt>
        <dd className="break-all font-mono">{obj.etag}</dd>
        <dt className="text-fg-muted">Modified</dt>
        <dd>{obj.last_modified}</dd>
      </dl>
      {downloadUrl && (
        <Button variant="default" size="default" asChild className="mt-4 w-full">
          <a href={downloadUrl} download={obj.key.split("/").pop() || "download"}>
            <Download />
            Download ({formatBytes(obj.size)})
          </a>
        </Button>
      )}
    </Card>
  );
}

function PresignModal({
  tenant,
  app,
  bucket,
  objectKey,
  onClose,
}: {
  tenant: string;
  app: string;
  bucket: string;
  objectKey: string;
  onClose: () => void;
}) {
  const toast = useToast();
  const [method, setMethod] = useState<"GET" | "PUT">("GET");
  const [ttl, setTtl] = useState(900);
  const [url, setUrl] = useState("");
  const [expiresAt, setExpiresAt] = useState("");
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let cancelled = false;
    setBusy(true);
    presignBlobApi(tenant, app, bucket, objectKey, method, ttl)
      .then((res) => {
        if (!cancelled) {
          setUrl(res.signedUrl);
          setExpiresAt(res.expiresAt);
        }
      })
      .catch((err) => {
        if (!cancelled) toast.push(err instanceof Error ? err.message : "Presign failed", "error");
      })
      .finally(() => {
        if (!cancelled) setBusy(false);
      });
    return () => {
      cancelled = true;
    };
  }, [tenant, app, bucket, objectKey, method, ttl]);

  return (
    <Dialog open onOpenChange={(open) => !open && onClose()}>
      <DialogContent className="max-w-lg">
        <DialogHeader>
          <DialogTitle>Generate presigned URL</DialogTitle>
        </DialogHeader>
        <div className="flex flex-col gap-3 p-4 text-xs">
          <div className="break-all font-mono text-fg-secondary">
            {bucket}/{objectKey}
          </div>
          <div className="grid grid-cols-2 gap-3">
            <div className="flex flex-col gap-1.5">
              <Label>Method</Label>
              <Select value={method} onValueChange={(v) => setMethod(v as "GET" | "PUT")}>
                <SelectTrigger uiSize="default">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="GET">GET (download)</SelectItem>
                  <SelectItem value="PUT">PUT (replace)</SelectItem>
                </SelectContent>
              </Select>
            </div>
            <div className="flex flex-col gap-1.5">
              <Label>Expires in</Label>
              <Select value={String(ttl)} onValueChange={(v) => setTtl(Number(v))}>
                <SelectTrigger uiSize="default">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="900">15 minutes</SelectItem>
                  <SelectItem value="3600">1 hour</SelectItem>
                  <SelectItem value="86400">24 hours</SelectItem>
                </SelectContent>
              </Select>
            </div>
          </div>
          <div className="flex flex-col gap-1.5">
            <Label>Signed URL {expiresAt ? `(expires ${expiresAt})` : ""}</Label>
            <Textarea
              readOnly
              value={busy ? "Generating..." : url}
              className="min-h-20 font-mono text-[11px]"
            />
          </div>
        </div>
        <DialogFooter>
          <Button variant="secondary" size="default" onClick={onClose}>
            Close
          </Button>
          <Button
            variant="default"
            size="default"
            disabled={!url || busy}
            onClick={() => {
              void navigator.clipboard?.writeText(url);
              toast.push("Copied presigned URL");
              onClose();
            }}
          >
            <Copy />
            Copy link
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
