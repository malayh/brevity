import { apiRequest, buildApiUrl } from "../../lib/api";

export interface BlobObject {
  key: string;
  size: number;
  etag: string;
  last_modified: string;
}

export interface ListBlobsResponse {
  objects: BlobObject[];
  common_prefixes: string[];
  next_cursor: string | null;
  is_truncated: boolean;
}

export interface BlobPresignResponse {
  url: string;
  path: string;
  method: string;
  expires_at: string;
}

function encodeKey(key: string): string {
  return key
    .split("/")
    .filter(Boolean)
    .map(encodeURIComponent)
    .join("/");
}

export function s3VirtualBucket(app: string, bucket: string): string {
  return `${app.replaceAll("_", "-")}--${bucket}`;
}

export async function listBlobsApi(
  tenant: string,
  app: string,
  bucket: string,
  opts: { prefix?: string; cursor?: string; limit?: number; delimiter?: string } = {},
): Promise<ListBlobsResponse> {
  const { data } = await apiRequest<ListBlobsResponse>(
    `/v1/apps/${encodeURIComponent(app)}/blobs/${encodeURIComponent(bucket)}`,
    {
      query: {
        tenant,
        prefix: opts.prefix || undefined,
        cursor: opts.cursor || undefined,
        limit: opts.limit ?? 200,
        delimiter: opts.delimiter,
      },
    },
  );
  return data;
}

export async function putBlobApi(
  tenant: string,
  app: string,
  bucket: string,
  key: string,
  file: Blob,
  contentType?: string,
) {
  const ct = contentType || (file instanceof File && file.type ? file.type : "application/octet-stream");
  await apiRequest(
    `/v1/apps/${encodeURIComponent(app)}/blobs/${encodeURIComponent(bucket)}/${encodeKey(key)}`,
    {
      method: "PUT",
      query: { tenant },
      body: file,
      headers: { "Content-Type": ct },
      rawBody: true,
    },
  );
}

export async function deleteBlobApi(tenant: string, app: string, bucket: string, key: string) {
  await apiRequest(
    `/v1/apps/${encodeURIComponent(app)}/blobs/${encodeURIComponent(bucket)}/${encodeKey(key)}`,
    {
      method: "DELETE",
      query: { tenant },
    },
  );
}

export async function presignBlobApi(
  tenant: string,
  app: string,
  bucket: string,
  key: string,
  method: "GET" | "PUT" = "GET",
  ttlSecs = 900,
): Promise<{ signedUrl: string; downloadUrl: string; expiresAt: string; method: string }> {
  const { data } = await apiRequest<BlobPresignResponse>(
    `/v1/apps/${encodeURIComponent(app)}/blobs/${encodeURIComponent(bucket)}/${encodeKey(key)}/presign`,
    {
      method: "POST",
      query: { tenant },
      body: { method, ttl_secs: ttlSecs },
    },
  );
  const signedUrl = buildApiUrl(data.path);
  const downloadUrl = `${signedUrl}&download=1`;
  return { signedUrl, downloadUrl, expiresAt: data.expires_at, method: data.method };
}

export async function readBlobTextApi(
  tenant: string,
  app: string,
  bucket: string,
  key: string,
): Promise<{ content: string; contentType: string; etag: string | null }> {
  const { data, headers } = await apiRequest<string>(
    `/v1/apps/${encodeURIComponent(app)}/blobs/${encodeURIComponent(bucket)}/${encodeKey(key)}`,
    { query: { tenant } },
  );
  const content = typeof data === "string" ? data : JSON.stringify(data, null, 2);
  return {
    content,
    contentType: headers.get("content-type") || "text/plain",
    etag: headers.get("etag"),
  };
}
