import { apiRequest, buildApiUrl } from "../../lib/api";

export interface FsDirEntry {
  name: string;
  kind: "file" | "dir" | "symlink";
  size: number;
  mode: number;
  mtime_sec: number;
}

export interface FsWriteResponse {
  path: string;
  size: number;
  etag: string;
  mtime_sec: number;
}

export interface FsPresignResponse {
  url: string;
  path: string;
  method: string;
  expires_at: string;
}

function encodeFsPath(relPath: string): string {
  return relPath
    .split("/")
    .filter(Boolean)
    .map(encodeURIComponent)
    .join("/");
}

export async function listFsDir(tenant: string, app: string, path: string): Promise<FsDirEntry[]> {
  const { data } = await apiRequest<FsDirEntry[]>(`/v1/apps/${encodeURIComponent(app)}/fs/list`, {
    query: { tenant, path: path || undefined },
  });
  return data;
}

export async function readFsTextFile(
  tenant: string,
  app: string,
  path: string,
): Promise<{ content: string; etag: string | null; contentType: string }> {
  const { data, headers } = await apiRequest<string>(
    `/v1/apps/${encodeURIComponent(app)}/fs/file/${encodeFsPath(path)}`,
    { query: { tenant } },
  );
  const content = typeof data === "string" ? data : JSON.stringify(data, null, 2);
  return {
    content,
    etag: headers.get("etag"),
    contentType: headers.get("content-type") || "text/plain",
  };
}

export async function writeFsFile(
  tenant: string,
  app: string,
  path: string,
  body: BodyInit,
  ifMatch?: string | null,
): Promise<FsWriteResponse> {
  const headers: Record<string, string> = {};
  if (ifMatch) headers["If-Match"] = ifMatch;
  const { data } = await apiRequest<FsWriteResponse>(
    `/v1/apps/${encodeURIComponent(app)}/fs/file/${encodeFsPath(path)}`,
    {
      method: "PUT",
      query: { tenant },
      body,
      headers,
      rawBody: true,
    },
  );
  return data;
}

export async function mkdirFsPath(tenant: string, app: string, path: string) {
  await apiRequest(`/v1/apps/${encodeURIComponent(app)}/fs/mkdir/${encodeFsPath(path)}`, {
    method: "POST",
    query: { tenant },
  });
}

export async function renameFsPath(tenant: string, app: string, from: string, to: string) {
  await apiRequest(`/v1/apps/${encodeURIComponent(app)}/fs/rename`, {
    method: "POST",
    query: { tenant },
    body: { from, to },
  });
}

export async function deleteFsPath(tenant: string, app: string, path: string, recursive: boolean) {
  await apiRequest(`/v1/apps/${encodeURIComponent(app)}/fs/file/${encodeFsPath(path)}`, {
    method: "DELETE",
    query: { tenant, recursive: recursive ? "true" : undefined },
  });
}

export async function presignFsFile(
  tenant: string,
  app: string,
  path: string,
  ttlSecs = 3600,
): Promise<{ signedUrl: string; downloadUrl: string; expiresAt: string }> {
  const { data } = await apiRequest<FsPresignResponse>(
    `/v1/apps/${encodeURIComponent(app)}/fs/presign/${encodeFsPath(path)}`,
    {
      method: "POST",
      query: { tenant },
      body: { method: "GET", ttl_secs: ttlSecs },
    },
  );
  const signedUrl = buildApiUrl(data.path);
  const downloadUrl = `${signedUrl}&download=1`;
  return { signedUrl, downloadUrl, expiresAt: data.expires_at };
}
