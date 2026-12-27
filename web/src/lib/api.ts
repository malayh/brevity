declare global {
  interface Window {
    __BREVITY_CONFIG__?: {
      apiBaseUrl?: string;
      grpcUrl?: string;
    };
  }
}

export class ApiError extends Error {
  status: number;
  code: string;
  body: Record<string, unknown> | null;

  constructor(status: number, message: string, code = "api_error", body: Record<string, unknown> | null = null) {
    super(message);
    this.status = status;
    this.code = code;
    this.body = body;
  }
}

const TOKEN_KEY = "brv_token";

let unauthorizedHandler: (() => void) | null = null;

export function setUnauthorizedHandler(fn: () => void) {
  unauthorizedHandler = fn;
}

export function getApiBaseUrl(): string {
  const fromWindow = window.__BREVITY_CONFIG__?.apiBaseUrl;
  const fromEnv = import.meta.env.VITE_API_URL as string | undefined;
  return (fromWindow || fromEnv || "http://localhost:8080").replace(/\/+$/, "");
}

export function getGrpcBaseUrl(): string {
  const fromWindow = window.__BREVITY_CONFIG__?.grpcUrl;
  if (fromWindow && fromWindow.trim()) {
    return fromWindow.trim().replace(/\/+$/, "");
  }
  const api = getApiBaseUrl();
  try {
    const parsed = new URL(api);
    const host = parsed.hostname;
    if (host === "127.0.0.1" || host === "localhost" || host === "::1" || !host.includes(".")) {
      return `http://${host}:50051`;
    }
    const grpcHost = host.startsWith("api.")
      ? `grpc.${host.slice(4)}`
      : host.startsWith("grpc.")
        ? host
        : `grpc.${host}`;
    return `${parsed.protocol}//${grpcHost}${parsed.port ? `:${parsed.port}` : ""}`;
  } catch {
    return "http://127.0.0.1:50051";
  }
}

export function getStoredToken(): string | null {
  try {
    return localStorage.getItem(TOKEN_KEY);
  } catch {
    return null;
  }
}

export function setStoredToken(token: string | null) {
  try {
    if (token) localStorage.setItem(TOKEN_KEY, token);
    else localStorage.removeItem(TOKEN_KEY);
  } catch {
    return;
  }
}

export function buildApiUrl(path: string, query?: Record<string, string | number | boolean | undefined | null>): string {
  const base = getApiBaseUrl();
  const url = new URL(`${base}${path.startsWith("/") ? path : `/${path}`}`);
  if (query) {
    for (const [k, v] of Object.entries(query)) {
      if (v !== undefined && v !== null && v !== "") {
        url.searchParams.set(k, String(v));
      }
    }
  }
  return url.toString();
}

export async function apiRequest<T>(
  path: string,
  options: {
    method?: string;
    query?: Record<string, string | number | boolean | undefined | null>;
    body?: BodyInit | Record<string, unknown> | unknown[] | null;
    headers?: Record<string, string>;
    rawBody?: boolean;
    skipAuthRedirect?: boolean;
  } = {},
): Promise<{ data: T; headers: Headers; status: number }> {
  const token = getStoredToken();
  const headers = new Headers(options.headers);
  if (token && !headers.has("Authorization")) {
    headers.set("Authorization", `Bearer ${token}`);
  }

  let body: BodyInit | undefined;
  if (options.body !== undefined && options.body !== null) {
    if (options.rawBody || typeof options.body === "string" || options.body instanceof Blob || options.body instanceof ArrayBuffer || options.body instanceof Uint8Array || options.body instanceof FormData) {
      body = options.body as BodyInit;
    } else {
      headers.set("Content-Type", "application/json");
      body = JSON.stringify(options.body);
    }
  }

  const resp = await fetch(buildApiUrl(path, options.query), {
    method: options.method || "GET",
    headers,
    body,
  });

  if (resp.status === 401 && !options.skipAuthRedirect && unauthorizedHandler) {
    unauthorizedHandler();
  }

  if (!resp.ok) {
    let message = `Request failed (${resp.status})`;
    let code = "api_error";
    let parsed: Record<string, unknown> | null = null;
    try {
      parsed = (await resp.json()) as Record<string, unknown>;
      if (typeof parsed.message === "string") message = parsed.message;
      if (typeof parsed.code === "string") code = parsed.code;
      else if (typeof parsed.error === "string") code = parsed.error;
    } catch {
      const text = await resp.text().catch(() => "");
      if (text) message = text;
    }
    throw new ApiError(resp.status, message, code, parsed);
  }

  if (resp.status === 204) {
    return { data: undefined as T, headers: resp.headers, status: resp.status };
  }

  const ct = resp.headers.get("content-type") || "";
  if (ct.includes("application/json")) {
    const data = (await resp.json()) as T;
    return { data, headers: resp.headers, status: resp.status };
  }
  const text = (await resp.text()) as unknown as T;
  return { data: text, headers: resp.headers, status: resp.status };
}

export interface UserView {
  id: string;
  email: string;
  is_root_admin: boolean;
}

export interface MeTenantView {
  id: string;
  uid: string;
  slug: string;
  role: "owner" | "member";
  status: string;
}

export interface MeResponse {
  user: UserView;
  tenants: MeTenantView[];
}

export interface AppSummaryView {
  id: string;
  tenant_id: string;
  slug: string;
  description: string;
  schema_version: number;
  created_at: string;
  updated_at: string;
}

export interface AppBucketView {
  name: string;
  public_read: boolean;
  created_at: string;
}

export interface AppDirView {
  rel_path: string;
  created_at: string;
}

export interface AppRepoView {
  name: string;
  default_branch: string;
  created_at: string;
}

export interface MigrationRecordView {
  id: string;
  ordinal: number;
  checksum: string;
  applied_by: string;
  applied_at: string;
}

export interface AppDetailView {
  app: AppSummaryView;
  buckets: AppBucketView[];
  dirs: AppDirView[];
  repos?: AppRepoView[];
  migrations: MigrationRecordView[];
}

export interface ColumnSchema {
  name: string;
  pg_type: string;
  nullable: boolean;
  has_default: boolean;
  is_primary_key: boolean;
  is_generated: boolean;
  enum_values: string[] | null;
  check_values: string[] | null;
}

export interface ForeignKeySchema {
  name: string;
  columns: string[];
  ref_schema: string;
  ref_table: string;
  ref_columns: string[];
  on_delete: string;
  on_update: string;
}

export interface IndexSchema {
  name: string;
  unique: boolean;
  definition: string;
}

export interface TableSchema {
  name: string;
  kind: "table" | "view" | "materialized_view";
  row_estimate: number;
  columns: ColumnSchema[];
  primary_key: string[];
  foreign_keys: ForeignKeySchema[];
  indexes: IndexSchema[];
}

export interface SchemaCatalog {
  app: string;
  schema_version: number;
  tables: TableSchema[];
}

export interface TenantCatalogApp {
  app: AppSummaryView;
  buckets: AppBucketView[];
  dirs: AppDirView[];
  repos: AppRepoView[];
  migrations: MigrationRecordView[];
  tables: TableSchema[];
}

export interface TenantCatalogResponse {
  tenant: {
    id: string;
    uid: string;
    slug: string;
  };
  apps: TenantCatalogApp[];
}

export interface MachineSummaryView {
  id: string;
  slug: string;
  status: string;
  os: string;
  arch: string;
  ephemeral: boolean;
  app_scopes: { mode: "all" } | { mode: "list"; apps: string[] };
  tags: string[];
  offered_capabilities: string[];
}

export interface AuditLogRow {
  id: number;
  ts: string;
  user_id: string | null;
  agent_id: string | null;
  app_slug: string | null;
  surface: string;
  action: string;
  resource: string;
  status_code: number;
  latency_ms: number;
}

export async function loginApi(email: string, password: string) {
  const { data } = await apiRequest<{ token: string; user: UserView }>("/v1/auth/login", {
    method: "POST",
    body: { email, password },
    skipAuthRedirect: true,
  });
  return data;
}

export async function fetchMeApi() {
  const { data } = await apiRequest<MeResponse>("/v1/auth/me");
  return data;
}

export async function listAppsApi(tenant: string) {
  const { data } = await apiRequest<AppSummaryView[]>("/v1/apps", { query: { tenant } });
  return data;
}

export async function getAppApi(tenant: string, app: string) {
  const { data } = await apiRequest<AppDetailView>(`/v1/apps/${encodeURIComponent(app)}`, {
    query: { tenant },
  });
  return data;
}

export async function getSchemaApi(tenant: string, app: string) {
  const { data } = await apiRequest<SchemaCatalog>(`/v1/apps/${encodeURIComponent(app)}/db/schema`, {
    query: { tenant },
  });
  return data;
}

export async function listAuditApi(tenant: string, limit = 15) {
  const { data } = await apiRequest<AuditLogRow[]>(`/v1/tenants/${encodeURIComponent(tenant)}/audit`, {
    query: { limit },
  });
  return data;
}

export async function getTenantCatalogApi(tenant: string) {
  const { data } = await apiRequest<TenantCatalogResponse>(
    `/v1/tenants/${encodeURIComponent(tenant)}/catalog`,
  );
  return data;
}

export async function listMachinesSummaryApi(tenant: string) {
  const { data } = await apiRequest<MachineSummaryView[]>("/v1/machines", {
    query: { tenant },
  });
  return data;
}
