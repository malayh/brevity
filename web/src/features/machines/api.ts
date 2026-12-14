import { apiRequest, buildApiUrl, getApiBaseUrl, getStoredToken } from "@/lib/api";

export type AppScopeJson = { mode: "all" } | { mode: "list"; apps: string[] };

export interface MachineFsRoot {
  name: string;
  read_only: boolean;
}

export interface MachineServiceItem {
  name: string;
  protocol: string;
  builtin: boolean;
}

export interface MachineLeaseView {
  machine_id: string;
  surface: string;
  holder_token_id: string | null;
  holder_user_id: string | null;
  holder_agent_id: string;
  reason: string;
  expires_at: string;
  created_at: string;
}

export interface MachineView {
  id: string;
  tenant_id: string;
  slug: string;
  app_scopes: AppScopeJson;
  tags: string[];
  ephemeral: boolean;
  ephemeral_grace_secs: number;
  status: "online" | "offline" | string;
  os: string;
  arch: string;
  hostname: string;
  agent_version: string;
  offered_capabilities: string[];
  fs_roots: MachineFsRoot[];
  services: MachineServiceItem[];
  system_info: Record<string, unknown>;
  last_seen_at: string | null;
  disconnected_at: string | null;
  created_at: string;
}

export interface MachineDetailResponse extends MachineView {
  leases: MachineLeaseView[];
}

export interface JoinTokenView {
  id: string;
  tenant_id: string;
  name: string;
  token_prefix: string;
  app_scopes: AppScopeJson;
  forced_tags: string[];
  ephemeral_only: boolean;
  max_uses: number | null;
  uses_count: number;
  expires_at: string | null;
  revoked_at: string | null;
  created_at: string;
}

export interface CreateJoinTokenResponse {
  token: string;
  metadata: JoinTokenView;
}

export interface MachineDirEntry {
  name: string;
  kind: "file" | "dir" | "symlink";
  size: number;
  mode: number;
  mtime_sec: number;
}

export interface ScreenInfoView {
  width: number;
  height: number;
  backend: string;
  control_enabled: boolean;
}

export interface ConnectedBrowserView {
  id: string;
  label: string;
  browser: string;
  mode: string;
  is_default: boolean;
  paused: boolean;
  attached_tabs: number;
  humanize?: boolean;
  dedicated_window?: boolean;
  show_cursor?: boolean;
}

export interface BrowserEnsureResponse {
  service: string;
  remote_port: number;
  browser: string;
  cdp_ready: boolean;
  browser_id?: string | null;
  mode?: string | null;
}

export function parseConnectedBrowsers(
  systemInfo: Record<string, unknown>,
): ConnectedBrowserView[] {
  const raw = systemInfo?.browsers;
  if (!Array.isArray(raw)) return [];
  return raw
    .filter((item): item is Record<string, unknown> => Boolean(item) && typeof item === "object")
    .map((item) => ({
      id: String(item.id ?? ""),
      label: String(item.label ?? ""),
      browser: String(item.browser ?? "Chromium"),
      mode: String(item.mode ?? "extension"),
      is_default: Boolean(item.is_default),
      paused: Boolean(item.paused),
      attached_tabs: Number(item.attached_tabs ?? 0),
      humanize: Boolean(item.humanize),
      dedicated_window: Boolean(item.dedicated_window),
      show_cursor: Boolean(item.show_cursor),
    }))
    .filter((b) => b.id.length > 0);
}

export async function listMachinesApi(tenant: string) {
  const { data } = await apiRequest<MachineView[]>("/v1/machines", { query: { tenant } });
  return data;
}

export async function getMachineApi(tenant: string, slug: string) {
  const { data } = await apiRequest<MachineDetailResponse>(
    `/v1/machines/${encodeURIComponent(slug)}`,
    { query: { tenant } },
  );
  return data;
}

export async function pingMachineApi(tenant: string, slug: string) {
  const { data } = await apiRequest<{ status: string; machine: string; latency_ms: number }>(
    `/v1/machines/${encodeURIComponent(slug)}/ping`,
    { method: "POST", query: { tenant } },
  );
  return data;
}

export async function revokeMachineApi(tenant: string, slug: string) {
  const { data } = await apiRequest<{ revoked: string; machine_id: string }>(
    `/v1/machines/${encodeURIComponent(slug)}`,
    { method: "DELETE", query: { tenant } },
  );
  return data;
}

export async function listJoinTokensApi(tenant: string) {
  const { data } = await apiRequest<JoinTokenView[]>(
    `/v1/tenants/${encodeURIComponent(tenant)}/machine-tokens`,
  );
  return data;
}

export async function createJoinTokenApi(
  tenant: string,
  req: {
    name: string;
    app_scopes: AppScopeJson;
    forced_tags: string[];
    ephemeral_only: boolean;
    max_uses?: number | null;
    expires_at?: string | null;
  },
) {
  const { data } = await apiRequest<CreateJoinTokenResponse>(
    `/v1/tenants/${encodeURIComponent(tenant)}/machine-tokens`,
    { method: "POST", body: req as unknown as Record<string, unknown> },
  );
  return data;
}

export async function revokeJoinTokenApi(tenant: string, id: string) {
  const { data } = await apiRequest<{ id: string; revoked_at: string }>(
    `/v1/tenants/${encodeURIComponent(tenant)}/machine-tokens/${encodeURIComponent(id)}`,
    { method: "DELETE" },
  );
  return data;
}

export async function acquireLeaseApi(
  tenant: string,
  slug: string,
  req: { surface: string; ttl_secs: number; reason: string },
) {
  const { data } = await apiRequest<MachineLeaseView>(
    `/v1/machines/${encodeURIComponent(slug)}/leases`,
    { method: "POST", query: { tenant }, body: req },
  );
  return data;
}

export async function releaseLeaseApi(
  tenant: string,
  slug: string,
  surface: string,
  force = false,
) {
  await apiRequest(
    `/v1/machines/${encodeURIComponent(slug)}/leases/${encodeURIComponent(surface)}`,
    { method: "DELETE", query: { tenant, force: force ? "true" : undefined } },
  );
}

export async function ensureBrowserApi(
  tenant: string,
  slug: string,
  headlessOverride?: boolean,
  browser?: string,
) {
  const body: Record<string, unknown> = {};
  if (headlessOverride !== undefined) body.headless_override = headlessOverride;
  if (browser && browser.trim().length > 0) body.browser = browser.trim();
  const { data } = await apiRequest<BrowserEnsureResponse>(
    `/v1/machines/${encodeURIComponent(slug)}/browser/ensure`,
    {
      method: "POST",
      query: { tenant },
      body,
    },
  );
  return data;
}

export async function createWsTicketApi(
  tenant: string,
  slug: string,
  kind: "pty" | "vnc",
  viewOnly?: boolean,
) {
  const { data } = await apiRequest<{ ticket: string; expires_at: string }>(
    `/v1/machines/${encodeURIComponent(slug)}/ws-ticket`,
    {
      method: "POST",
      query: { tenant },
      body: viewOnly === undefined ? { kind } : { kind, view_only: viewOnly },
    },
  );
  return data;
}

export function buildWsUrl(
  path: string,
  query?: Record<string, string | number | boolean | undefined | null>,
): string {
  const httpUrl = buildApiUrl(path, query);
  return httpUrl.replace(/^http(s?):\/\//i, "ws$1://");
}

export async function execMachineStreamApi(
  tenant: string,
  slug: string,
  body: { cmd: string[]; shell?: boolean; cwd?: string; timeout_secs?: number },
  onEvent: (ev: { type: string; data?: string; exit_code?: number; timed_out?: boolean; message?: string }) => void,
  signal?: AbortSignal,
) {
  const token = getStoredToken();
  const headers = new Headers({ "Content-Type": "application/json" });
  if (token) headers.set("Authorization", `Bearer ${token}`);
  const resp = await fetch(
    buildApiUrl(`/v1/machines/${encodeURIComponent(slug)}/exec`, { tenant, stream: "true" }),
    {
      method: "POST",
      headers,
      body: JSON.stringify(body),
      signal,
    },
  );
  if (!resp.ok) {
    let msg = `Exec failed (${resp.status})`;
    try {
      const parsed = (await resp.json()) as { message?: string };
      if (parsed.message) msg = parsed.message;
    } catch {
      const txt = await resp.text().catch(() => "");
      if (txt) msg = txt;
    }
    throw new Error(msg);
  }
  const reader = resp.body?.getReader();
  if (!reader) return;
  const decoder = new TextDecoder();
  let buf = "";
  while (true) {
    const { done, value } = await reader.read();
    if (done) break;
    buf += decoder.decode(value, { stream: true });
    let idx = buf.indexOf("\n");
    while (idx >= 0) {
      const line = buf.slice(0, idx).trim();
      buf = buf.slice(idx + 1);
      if (line) {
        try {
          onEvent(JSON.parse(line));
        } catch {
          onEvent({ type: "stdout", data: line });
        }
      }
      idx = buf.indexOf("\n");
    }
  }
  if (buf.trim()) {
    try {
      onEvent(JSON.parse(buf.trim()));
    } catch {
      onEvent({ type: "stdout", data: buf });
    }
  }
}

function encodePathSegments(relPath: string): string {
  return relPath
    .split("/")
    .filter(Boolean)
    .map(encodeURIComponent)
    .join("/");
}

export async function listMachineFsApi(tenant: string, slug: string, path: string) {
  const { data } = await apiRequest<MachineDirEntry[]>(
    `/v1/machines/${encodeURIComponent(slug)}/fs/list`,
    { query: { tenant, path } },
  );
  return data;
}

export async function readMachineFsTextApi(tenant: string, slug: string, relPath: string) {
  const encoded = encodePathSegments(relPath);
  const { data, headers } = await apiRequest<string>(
    `/v1/machines/${encodeURIComponent(slug)}/fs/file/${encoded}`,
    { query: { tenant } },
  );
  return {
    text: typeof data === "string" ? data : JSON.stringify(data, null, 2),
    etag: headers.get("etag") || "",
  };
}

export async function writeMachineFsApi(
  tenant: string,
  slug: string,
  relPath: string,
  content: BodyInit,
  ifMatch?: string,
) {
  const encoded = encodePathSegments(relPath);
  const headers: Record<string, string> = {};
  if (ifMatch) headers["If-Match"] = ifMatch;
  const { data, headers: respHeaders } = await apiRequest<{
    path: string;
    size: number;
    etag: string;
    mtime_sec: number;
  }>(`/v1/machines/${encodeURIComponent(slug)}/fs/file/${encoded}`, {
    method: "PUT",
    query: { tenant },
    headers,
    body: content,
    rawBody: true,
  });
  return { ...data, etag: data.etag || respHeaders.get("etag") || "" };
}

export async function mkdirMachineFsApi(tenant: string, slug: string, relPath: string) {
  const encoded = encodePathSegments(relPath);
  await apiRequest(`/v1/machines/${encodeURIComponent(slug)}/fs/mkdir/${encoded}`, {
    method: "POST",
    query: { tenant },
  });
}

export async function renameMachineFsApi(tenant: string, slug: string, from: string, to: string) {
  await apiRequest(`/v1/machines/${encodeURIComponent(slug)}/fs/rename`, {
    method: "POST",
    query: { tenant },
    body: { from, to },
  });
}

export async function deleteMachineFsApi(
  tenant: string,
  slug: string,
  relPath: string,
  recursive = false,
) {
  const encoded = encodePathSegments(relPath);
  await apiRequest(`/v1/machines/${encodeURIComponent(slug)}/fs/file/${encoded}`, {
    method: "DELETE",
    query: { tenant, recursive: recursive ? "true" : undefined },
  });
}

export async function presignMachineFsApi(
  tenant: string,
  slug: string,
  relPath: string,
  ttlSecs = 900,
) {
  const encoded = encodePathSegments(relPath);
  const { data } = await apiRequest<{ url: string; path: string; method: string; expires_at: string }>(
    `/v1/machines/${encodeURIComponent(slug)}/fs/presign/${encoded}`,
    { method: "POST", query: { tenant }, body: { method: "GET", ttl_secs: ttlSecs } },
  );
  const base = getApiBaseUrl();
  const fullUrl = data.url.startsWith("http") ? data.url : `${base}${data.path}`;
  return { ...data, url: fullUrl };
}

export async function getScreenInfoApi(tenant: string, slug: string) {
  const { data } = await apiRequest<ScreenInfoView>(
    `/v1/machines/${encodeURIComponent(slug)}/screen/info`,
    { query: { tenant } },
  );
  return data;
}

export async function fetchScreenshotApi(
  tenant: string,
  slug: string,
  format: "jpeg" | "png" = "jpeg",
  quality = 80,
) {
  const token = getStoredToken();
  const headers = new Headers();
  if (token) headers.set("Authorization", `Bearer ${token}`);
  const resp = await fetch(
    buildApiUrl(`/v1/machines/${encodeURIComponent(slug)}/screen/screenshot`, {
      tenant,
      format,
      quality,
    }),
    { headers },
  );
  if (!resp.ok) {
    throw new Error(`Screenshot failed (${resp.status})`);
  }
  const blob = await resp.blob();
  return {
    blob,
    screenWidth: Number(resp.headers.get("x-screen-width") || "0"),
    screenHeight: Number(resp.headers.get("x-screen-height") || "0"),
    imageWidth: Number(resp.headers.get("x-image-width") || "0"),
    imageHeight: Number(resp.headers.get("x-image-height") || "0"),
  };
}

export async function sendScreenInputApi(
  tenant: string,
  slug: string,
  payload: {
    action: string;
    x?: number;
    y?: number;
    button?: string;
    delta_x?: number;
    delta_y?: number;
    text?: string;
    keys?: string[];
  },
) {
  await apiRequest(`/v1/machines/${encodeURIComponent(slug)}/screen/input`, {
    method: "POST",
    query: { tenant },
    body: payload as Record<string, unknown>,
  });
}

export async function getClipboardApi(tenant: string, slug: string) {
  const { data } = await apiRequest<{ text: string }>(
    `/v1/machines/${encodeURIComponent(slug)}/clipboard`,
    { query: { tenant } },
  );
  return data.text;
}

export async function putClipboardApi(tenant: string, slug: string, text: string) {
  await apiRequest(`/v1/machines/${encodeURIComponent(slug)}/clipboard`, {
    method: "PUT",
    query: { tenant },
    body: { text },
  });
}

export function formatAppScope(scope: AppScopeJson): string {
  if (scope.mode === "all") return "all apps";
  return scope.apps.length > 0 ? scope.apps.join(", ") : "none";
}

export function machineMatchesApps(scope: AppScopeJson, selectedApps: string[]): boolean {
  if (selectedApps.length === 0) return true;
  if (scope.mode === "all") return true;
  return scope.apps.some((a) => selectedApps.includes(a));
}
