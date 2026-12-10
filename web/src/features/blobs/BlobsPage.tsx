import { lazy, Suspense, useEffect, useMemo, useRef, useState } from "react";
import { useNavigate, useParams } from "react-router-dom";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import {
  Archive,
  ChevronRight,
  Copy,
  Download,
  FileArchive,
  FileCode,
  FileText,
  Film,
  Folder,
  Image as ImageIcon,
  Link2,
  Lock,
  Music,
  RefreshCw,
  Search,
  Trash2,
  Upload,
  X,
} from "lucide-react";
import { getAppApi } from "../../lib/api";
import {
  classifyFile,
  formatBytes,
  MAX_TEXT_PREVIEW_BYTES,
  monacoLanguage,
} from "../../lib/files";
import { useToast } from "../../lib/toast";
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
  import("../../components/MonacoCodeEditor").then((m) => ({ default: m.MonacoCodeEditor })),
);

export function BlobsPage() {
  const { tenant = "", app = "", bucket: routeBucket, "*": splat = "" } = useParams();
  const navigate = useNavigate();
  const queryClient = useQueryClient();
  const toast = useToast();
  const uploadInputRef = useRef<HTMLInputElement>(null);

  const appQuery = useQuery({
    queryKey: ["app", tenant, app],
    queryFn: () => getAppApi(tenant, app),
    enabled: Boolean(tenant && app),
  });

  const buckets = appQuery.data?.buckets ?? [];
  const activeBucket = routeBucket || buckets[0]?.name || "";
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

  const listQuery = useQuery({
    queryKey: ["blobs", "list", tenant, app, activeBucket, cleanPrefix],
    queryFn: () =>
      listBlobsApi(tenant, app, activeBucket, {
        prefix: cleanPrefix || undefined,
        delimiter: "/",
        limit: 200,
      }),
    enabled: Boolean(tenant && app && activeBucket),
  });

  useEffect(() => {
    setExtraObjects([]);
    setExtraPrefixes([]);
    setCheckedKeys(new Set());
    setNextCursor(listQuery.data?.next_cursor ?? null);
  }, [listQuery.data, activeBucket, cleanPrefix]);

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

  const navigateBucketPrefix = (bucketName: string, nextPrefix = "") => {
    const clean = nextPrefix.replace(/^\/+|\/+$/g, "");
    setSelectedObj(null);
    navigate(
      clean
        ? `/${tenant}/${app}/blobs/${encodeURIComponent(bucketName)}/${clean}`
        : `/${tenant}/${app}/blobs/${encodeURIComponent(bucketName)}`,
    );
  };

  const refreshList = async () => {
    await queryClient.invalidateQueries({
      queryKey: ["blobs", "list", tenant, app, activeBucket, cleanPrefix],
    });
  };

  const handleLoadMore = async () => {
    if (!nextCursor || loadingMore) return;
    setLoadingMore(true);
    try {
      const page = await listBlobsApi(tenant, app, activeBucket, {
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
    if (!activeBucket) return;
    const files = Array.from(fileList);
    if (files.length === 0) return;
    let ok = 0;
    for (const file of files) {
      const key = `${cleanPrefix}${file.name}`;
      try {
        await putBlobApi(tenant, app, activeBucket, key, file);
        ok += 1;
      } catch (err) {
        toast.push(err instanceof Error ? `Upload failed (${file.name}): ${err.message}` : "Upload failed", "error");
      }
    }
    if (ok > 0) {
      toast.push(`Uploaded ${ok} object${ok === 1 ? "" : "s"}`);
      await refreshList();
    }
  };

  const handleDeleteKeys = async (keys: string[]) => {
    if (!activeBucket || keys.length === 0) return;
    for (const k of keys) {
      await deleteBlobApi(tenant, app, activeBucket, k);
      if (selectedObj?.key === k) setSelectedObj(null);
    }
    setCheckedKeys(new Set());
    toast.push(`Deleted ${keys.length} object${keys.length === 1 ? "" : "s"}`);
    await refreshList();
  };

  const crumbs = cleanPrefix ? cleanPrefix.replace(/\/$/, "").split("/") : [];

  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
      <header className="flex flex-wrap items-center justify-between gap-2 border-b border-line-subtle bg-surface px-4 py-2">
        <div className="flex min-w-0 flex-wrap items-center gap-2">
          <span className="inline-flex items-center gap-1.5 text-sm font-semibold">
            <Archive className="h-4 w-4 text-brand-fg" />
            Blob Storage
          </span>
          {activeBucket && (
            <nav className="flex flex-wrap items-center gap-1 text-xs text-fg-secondary" aria-label="Prefix">
              <button
                type="button"
                onClick={() => navigateBucketPrefix(activeBucket, "")}
                className="rounded px-1.5 py-0.5 hover:bg-hover hover:text-fg cursor-pointer"
              >
                {activeBucket}
              </button>
              {crumbs.map((seg, idx) => {
                const target = `${crumbs.slice(0, idx + 1).join("/")}/`;
                return (
                  <span key={target} className="inline-flex items-center gap-1">
                    <ChevronRight className="h-3 w-3 text-fg-muted" />
                    <button
                      type="button"
                      onClick={() => navigateBucketPrefix(activeBucket, target)}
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
          )}
          <span className="inline-flex h-5 items-center gap-1 rounded bg-[var(--brv-info)]/15 px-2 text-[11px] font-medium text-[var(--brv-info)] ring-1 ring-inset ring-[var(--brv-info)]/35">
            <Lock className="h-3 w-3" />
            Read-only preview
          </span>
        </div>

        <div className="flex flex-wrap items-center gap-1.5">
          {activeBucket && (
            <button
              type="button"
              onClick={() => {
                const uri = `s3://${s3VirtualBucket(app, activeBucket)}/${cleanPrefix}`;
                void navigator.clipboard?.writeText(uri);
                toast.push(`Copied ${uri}`);
              }}
              className="inline-flex h-7 items-center gap-1.5 rounded-md border border-line bg-raised px-2.5 text-xs font-medium hover:border-line-strong cursor-pointer"
            >
              <Copy className="h-3.5 w-3.5" />
              Copy S3 URI
            </button>
          )}
          <button
            type="button"
            disabled={!activeBucket}
            onClick={() => uploadInputRef.current?.click()}
            className="inline-flex h-7 items-center gap-1.5 rounded-md bg-brand px-2.5 text-xs font-medium text-fg-on-brand hover:bg-brand-hover disabled:opacity-50 cursor-pointer"
          >
            <Upload className="h-3.5 w-3.5" />
            Upload object
          </button>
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

      <div className="flex flex-wrap items-center justify-between gap-2 border-b border-line-subtle bg-canvas px-4 py-1.5">
        <div className="flex items-center gap-2">
          <div className="flex h-7 w-60 items-center gap-1.5 rounded-md border border-line bg-raised px-2 focus-within:border-brand-border">
            <Search className="h-3.5 w-3.5 text-fg-muted" />
            <input
              type="search"
              value={search}
              onChange={(e) => setSearch(e.target.value)}
              placeholder="Filter keys in view..."
              className="w-full bg-transparent text-xs outline-none placeholder:text-fg-muted"
            />
          </div>
          <span className="text-xs text-fg-muted">
            {allPrefixes.length} prefixes · {allObjects.length} objects
          </span>
          {checkedKeys.size > 0 && (
            <button
              type="button"
              onClick={() => void handleDeleteKeys([...checkedKeys])}
              className="inline-flex h-7 items-center gap-1 rounded-md bg-[var(--brv-error)] px-2.5 text-xs font-medium text-white cursor-pointer"
            >
              <Trash2 className="h-3.5 w-3.5" />
              Delete ({checkedKeys.size})
            </button>
          )}
        </div>
        <button
          type="button"
          onClick={() => void refreshList()}
          className="inline-flex h-7 items-center gap-1 rounded-md px-2 text-xs text-fg-secondary hover:bg-hover hover:text-fg cursor-pointer"
        >
          <RefreshCw className="h-3.5 w-3.5" />
          Refresh
        </button>
      </div>

      <div className="flex min-h-0 flex-1 flex-col overflow-hidden lg:flex-row">
        <aside className="max-h-36 shrink-0 overflow-y-auto border-b border-line-subtle bg-surface p-2 lg:max-h-none lg:w-52 lg:border-r lg:border-b-0">
          <div className="px-2 py-1 text-[10px] font-semibold uppercase tracking-wider text-fg-muted">
            App buckets
          </div>
          {buckets.length === 0 ? (
            <div className="px-2 py-3 text-xs text-fg-muted">No buckets declared in manifest.</div>
          ) : (
            buckets.map((b) => {
              const isAct = b.name === activeBucket;
              return (
                <button
                  key={b.name}
                  type="button"
                  onClick={() => navigateBucketPrefix(b.name, "")}
                  className={`flex h-8 w-full items-center justify-between gap-1.5 rounded-md px-2 text-left text-xs cursor-pointer ${
                    isAct
                      ? "bg-selected font-medium text-fg"
                      : "text-fg-secondary hover:bg-hover hover:text-fg"
                  }`}
                >
                  <span className="flex min-w-0 items-center gap-1.5">
                    <Archive className={`h-3.5 w-3.5 shrink-0 ${isAct ? "text-brand-fg" : "text-fg-muted"}`} />
                    <span className="truncate">{b.name}</span>
                  </span>
                  {b.public_read && (
                    <span className="rounded bg-[var(--brv-warn)]/15 px-1.5 py-0.5 text-[10px] text-[var(--brv-warn)]">
                      pub
                    </span>
                  )}
                </button>
              );
            })
          )}
          {activeBucket && (
            <div className="mt-3 rounded-md border border-line-subtle bg-raised p-2.5 text-[11px]">
              <div className="font-semibold text-fg">S3 virtual bucket</div>
              <div className="mt-0.5 break-all font-mono text-fg-secondary">
                {s3VirtualBucket(app, activeBucket)}
              </div>
            </div>
          )}
        </aside>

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
          className={`flex min-h-0 min-w-0 flex-1 flex-col overflow-auto bg-canvas ${
            dragOver ? "ring-2 ring-inset ring-brand" : ""
          }`}
        >
          {listQuery.isLoading ? (
            <div className="grid flex-1 place-items-center text-xs text-fg-muted">Loading objects...</div>
          ) : allPrefixes.length === 0 && allObjects.length === 0 ? (
            <div className="flex flex-1 flex-col items-center justify-center gap-2 p-8 text-center">
              <Archive className="h-8 w-8 text-fg-muted" />
              <div className="text-sm font-semibold">No objects under this prefix</div>
              <p className="max-w-xs text-xs text-fg-secondary">
                Drop files here or click Upload object to store blobs in {activeBucket}.
              </p>
            </div>
          ) : (
            <>
              <table className="w-full border-collapse text-xs">
                <thead>
                  <tr className="sticky top-0 z-10 border-b border-line bg-surface text-left text-[11px] uppercase tracking-wide text-fg-muted">
                    <th className="w-8 px-3 py-2"></th>
                    <th className="px-3 py-2">Key</th>
                    <th className="px-3 py-2">Size</th>
                    <th className="px-3 py-2">Last modified</th>
                    <th className="w-24 px-3 py-2"></th>
                  </tr>
                </thead>
                <tbody>
                  {allPrefixes.map((p) => (
                    <tr
                      key={p}
                      onClick={() => navigateBucketPrefix(activeBucket, p)}
                      className="cursor-pointer border-b border-line-subtle hover:bg-hover"
                    >
                      <td className="px-3 py-2"></td>
                      <td className="px-3 py-2">
                        <div className="flex items-center gap-2 font-mono font-medium">
                          <Folder className="h-4 w-4 shrink-0 text-brand-fg" />
                          <span>{p.slice(cleanPrefix.length)}</span>
                        </div>
                      </td>
                      <td className="px-3 py-2 text-fg-muted">—</td>
                      <td className="px-3 py-2 text-fg-muted">prefix</td>
                      <td className="px-3 py-2"></td>
                    </tr>
                  ))}
                  {allObjects.map((obj) => {
                    const isSel = selectedObj?.key === obj.key;
                    const display = obj.key.startsWith(cleanPrefix) ? obj.key.slice(cleanPrefix.length) : obj.key;
                    return (
                      <tr
                        key={obj.key}
                        onClick={() => setSelectedObj(obj)}
                        className={`cursor-pointer border-b border-line-subtle ${
                          isSel ? "bg-selected" : "hover:bg-hover"
                        }`}
                      >
                        <td className="px-3 py-2" onClick={(e) => e.stopPropagation()}>
                          <input
                            type="checkbox"
                            checked={checkedKeys.has(obj.key)}
                            onChange={(e) => {
                              const next = new Set(checkedKeys);
                              if (e.target.checked) next.add(obj.key);
                              else next.delete(obj.key);
                              setCheckedKeys(next);
                            }}
                          />
                        </td>
                        <td className="px-3 py-2">
                          <div className="flex items-center gap-2 font-mono">
                            <BlobIcon name={obj.key} />
                            <span className="truncate">{display}</span>
                          </div>
                        </td>
                        <td className="px-3 py-2 font-mono text-fg-secondary">{formatBytes(obj.size)}</td>
                        <td className="px-3 py-2 text-fg-secondary">{obj.last_modified}</td>
                        <td className="px-3 py-2 text-right" onClick={(e) => e.stopPropagation()}>
                          <div className="inline-flex items-center gap-0.5">
                            <button
                              type="button"
                              title="Generate presigned URL"
                              onClick={() => setPresignKey(obj.key)}
                              className="inline-flex h-6 w-6 items-center justify-center rounded text-fg-muted hover:bg-hover hover:text-fg cursor-pointer"
                            >
                              <Link2 className="h-3.5 w-3.5" />
                            </button>
                            <button
                              type="button"
                              title="Delete object"
                              onClick={() => void handleDeleteKeys([obj.key])}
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
              {nextCursor && (
                <div className="flex justify-center p-3">
                  <button
                    type="button"
                    disabled={loadingMore}
                    onClick={() => void handleLoadMore()}
                    className="h-8 rounded-md border border-line bg-raised px-4 text-xs font-medium hover:border-line-strong disabled:opacity-50 cursor-pointer"
                  >
                    {loadingMore ? "Loading..." : "Load more objects"}
                  </button>
                </div>
              )}
            </>
          )}
        </section>

        <aside className="flex h-1/2 min-h-0 flex-col border-t border-line bg-surface lg:h-auto lg:w-[46%] lg:min-w-[360px] lg:border-t-0 lg:border-l">
          <BlobPreviewPane
            tenant={tenant}
            app={app}
            bucket={activeBucket}
            obj={selectedObj}
            onPresign={(k) => setPresignKey(k)}
          />
        </aside>
      </div>

      {presignKey && activeBucket && (
        <PresignModal
          tenant={tenant}
          app={app}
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
  onPresign,
}: {
  tenant: string;
  app: string;
  bucket: string;
  obj: BlobObject | null;
  onPresign: (key: string) => void;
}) {
  const toast = useToast();
  const [signed, setSigned] = useState<{ signedUrl: string; downloadUrl: string } | null>(null);
  const [textContent, setTextContent] = useState("");
  const [loading, setLoading] = useState(false);
  const [zoom, setZoom] = useState(100);

  const kind = obj ? classifyFile(obj.key) : "binary";
  const tooLarge = kind === "text" && (obj?.size ?? 0) > MAX_TEXT_PREVIEW_BYTES;
  const effectiveKind = tooLarge ? "binary" : kind;

  useEffect(() => {
    setSigned(null);
    setTextContent("");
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
      <div className="flex flex-1 flex-col items-center justify-center gap-2 p-6 text-center text-xs text-fg-muted">
        <Archive className="h-7 w-7" />
        <div className="font-semibold text-fg">No blob selected</div>
        <p className="max-w-xs">Select an object to preview media or text read-only, download, or generate a presigned link.</p>
      </div>
    );
  }

  const s3Uri = `s3://${s3VirtualBucket(app, bucket)}/${obj.key}`;

  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
      <div className="flex flex-wrap items-center justify-between gap-2 border-b border-line-subtle bg-surface px-3 py-2">
        <span className="min-w-0 truncate font-mono text-xs font-semibold">{obj.key}</span>
        <div className="flex items-center gap-1.5">
          <button
            type="button"
            onClick={() => onPresign(obj.key)}
            className="inline-flex h-7 items-center gap-1 rounded-md border border-line bg-raised px-2 text-xs hover:border-line-strong cursor-pointer"
          >
            <Link2 className="h-3.5 w-3.5" />
            Presign
          </button>
          {signed && (
            <a
              href={signed.downloadUrl}
              download={obj.key.split("/").pop() || "download"}
              className="inline-flex h-7 items-center gap-1 rounded-md bg-brand px-2.5 text-xs font-medium text-fg-on-brand hover:bg-brand-hover"
            >
              <Download className="h-3.5 w-3.5" />
              Download
            </a>
          )}
        </div>
      </div>

      {loading ? (
        <div className="grid flex-1 place-items-center text-xs text-fg-muted">Loading blob preview...</div>
      ) : effectiveKind === "text" ? (
        <div className="flex min-h-0 flex-1 flex-col">
          <div className="flex items-center gap-2 border-b border-[var(--brv-info)]/35 bg-[var(--brv-info)]/12 px-3 py-1.5 text-xs font-medium text-[var(--brv-info)]">
            <Lock className="h-3.5 w-3.5 shrink-0" />
            <span>Blobs are immutable — preview is read-only. Upload a new object to replace.</span>
          </div>
          <div className="min-h-0 flex-1">
            <Suspense fallback={<div className="p-4 text-xs text-fg-muted">Loading read-only viewer...</div>}>
              <LazyMonaco value={textContent} language={monacoLanguage(obj.key)} readOnly />
            </Suspense>
          </div>
          <div className="flex items-center justify-between border-t border-line-subtle bg-surface px-3 py-1 font-mono text-[11px] text-fg-muted">
            <span>READ-ONLY · {monacoLanguage(obj.key).toUpperCase()}</span>
            <span>ETag {obj.etag} · {formatBytes(obj.size)}</span>
          </div>
        </div>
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
            alt={obj.key}
            style={{ transform: `scale(${zoom / 100})` }}
            className="max-h-[65%] max-w-full rounded-md border border-line object-contain transition-transform"
          />
          <BlobMeta s3Uri={s3Uri} obj={obj} />
        </div>
      ) : effectiveKind === "video" && signed ? (
        <div className="flex flex-1 flex-col items-center justify-center gap-4 overflow-auto p-5">
          <video
            key={signed.signedUrl}
            controls
            src={signed.signedUrl}
            className="max-h-[65%] w-full max-w-xl rounded-lg border border-line bg-black"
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
    <div className="w-full max-w-md rounded-lg border border-line bg-canvas p-4 text-xs">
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
        <a
          href={downloadUrl}
          download={obj.key.split("/").pop() || "download"}
          className="mt-4 inline-flex h-8 w-full items-center justify-center gap-1.5 rounded-md bg-brand px-3 text-xs font-medium text-fg-on-brand hover:bg-brand-hover"
        >
          <Download className="h-3.5 w-3.5" />
          Download ({formatBytes(obj.size)})
        </a>
      )}
    </div>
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
    <div className="fixed inset-0 z-50 grid place-items-center bg-black/60 p-4" onClick={onClose}>
      <div
        className="w-full max-w-lg overflow-hidden rounded-lg border border-line bg-overlay shadow-2xl"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="flex items-center justify-between border-b border-line-subtle px-4 py-3">
          <b className="text-sm">Generate presigned URL</b>
          <button type="button" onClick={onClose} className="text-fg-muted hover:text-fg cursor-pointer">
            <X className="h-4 w-4" />
          </button>
        </div>
        <div className="flex flex-col gap-3 p-4 text-xs">
          <div className="break-all font-mono text-fg-secondary">
            {bucket}/{objectKey}
          </div>
          <div className="grid grid-cols-2 gap-3">
            <label className="flex flex-col gap-1 font-medium">
              Method
              <select
                value={method}
                onChange={(e) => setMethod(e.target.value as "GET" | "PUT")}
                className="h-8 rounded-md border border-line bg-raised px-2 font-normal"
              >
                <option value="GET">GET (download)</option>
                <option value="PUT">PUT (replace)</option>
              </select>
            </label>
            <label className="flex flex-col gap-1 font-medium">
              Expires in
              <select
                value={ttl}
                onChange={(e) => setTtl(Number(e.target.value))}
                className="h-8 rounded-md border border-line bg-raised px-2 font-normal"
              >
                <option value={900}>15 minutes</option>
                <option value={3600}>1 hour</option>
                <option value={86400}>24 hours</option>
              </select>
            </label>
          </div>
          <label className="flex flex-col gap-1 font-medium">
            Signed URL {expiresAt ? `(expires ${expiresAt})` : ""}
            <textarea
              readOnly
              value={busy ? "Generating..." : url}
              className="min-h-20 rounded-md border border-line bg-raised p-2 font-mono text-[11px] font-normal outline-none"
            />
          </label>
        </div>
        <div className="flex justify-end gap-2 border-t border-line-subtle px-4 py-3">
          <button type="button" onClick={onClose} className="h-8 rounded-md border border-line bg-raised px-3 text-xs cursor-pointer">
            Close
          </button>
          <button
            type="button"
            disabled={!url || busy}
            onClick={() => {
              void navigator.clipboard?.writeText(url);
              toast.push("Copied presigned URL");
              onClose();
            }}
            className="inline-flex h-8 items-center gap-1.5 rounded-md bg-brand px-3 text-xs font-medium text-fg-on-brand hover:bg-brand-hover disabled:opacity-50 cursor-pointer"
          >
            <Copy className="h-3.5 w-3.5" />
            Copy link
          </button>
        </div>
      </div>
    </div>
  );
}
