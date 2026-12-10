import { apiRequest } from "../../lib/api";
import type {
  DistinctItem,
  SavedQueryRecord,
  SqlResponse,
  StructuredQueryRequest,
  StructuredQueryResponse,
  UiViewRecord,
  ViewConfig,
  ViewType,
  ViewVisibility,
} from "./types";

export async function queryTableApi(
  tenant: string,
  app: string,
  table: string,
  req: StructuredQueryRequest,
): Promise<StructuredQueryResponse> {
  const { data } = await apiRequest<StructuredQueryResponse>(
    `/v1/apps/${encodeURIComponent(app)}/db/tables/${encodeURIComponent(table)}/query`,
    {
      method: "POST",
      query: { tenant },
      body: req as unknown as Record<string, unknown>,
    },
  );
  return data;
}

export async function distinctValuesApi(
  tenant: string,
  app: string,
  table: string,
  column: string,
  q?: string,
  limit = 100,
): Promise<DistinctItem[]> {
  const { data } = await apiRequest<{ values: DistinctItem[] }>(
    `/v1/apps/${encodeURIComponent(app)}/db/tables/${encodeURIComponent(table)}/distinct/${encodeURIComponent(column)}`,
    {
      query: { tenant, q: q || undefined, limit },
    },
  );
  return data.values;
}

export async function insertRowsApi(
  tenant: string,
  app: string,
  table: string,
  payload: Record<string, unknown> | Record<string, unknown>[],
): Promise<Record<string, unknown>[]> {
  const { data } = await apiRequest<Record<string, unknown>[]>(
    `/v1/apps/${encodeURIComponent(app)}/db/tables/${encodeURIComponent(table)}`,
    {
      method: "POST",
      query: { tenant },
      body: payload,
    },
  );
  return data;
}

export async function patchRowByPkApi(
  tenant: string,
  app: string,
  table: string,
  pkValues: Record<string, unknown>,
  patch: Record<string, unknown>,
): Promise<Record<string, unknown>[]> {
  const query: Record<string, string> = { tenant };
  for (const [k, v] of Object.entries(pkValues)) {
    query[k] = v === null || v === undefined ? "is.null" : `eq.${String(v)}`;
  }
  const { data } = await apiRequest<Record<string, unknown>[]>(
    `/v1/apps/${encodeURIComponent(app)}/db/tables/${encodeURIComponent(table)}`,
    {
      method: "PATCH",
      query,
      body: patch,
    },
  );
  return data;
}

export async function deleteRowByPkApi(
  tenant: string,
  app: string,
  table: string,
  pkValues: Record<string, unknown>,
): Promise<{ deleted: number }> {
  const query: Record<string, string> = { tenant };
  for (const [k, v] of Object.entries(pkValues)) {
    query[k] = v === null || v === undefined ? "is.null" : `eq.${String(v)}`;
  }
  const { data } = await apiRequest<{ deleted: number }>(
    `/v1/apps/${encodeURIComponent(app)}/db/tables/${encodeURIComponent(table)}`,
    {
      method: "DELETE",
      query,
    },
  );
  return data;
}

export async function listViewsApi(
  tenant: string,
  app: string,
  table?: string,
): Promise<UiViewRecord[]> {
  const { data } = await apiRequest<UiViewRecord[]>(
    `/v1/apps/${encodeURIComponent(app)}/ui/views`,
    { query: { tenant, table: table || undefined } },
  );
  return data;
}

export async function createViewApi(
  tenant: string,
  app: string,
  req: {
    table_name: string;
    name: string;
    view_type: ViewType;
    visibility: ViewVisibility;
    position?: number;
    config: ViewConfig;
  },
): Promise<UiViewRecord> {
  const { data } = await apiRequest<UiViewRecord>(
    `/v1/apps/${encodeURIComponent(app)}/ui/views`,
    {
      method: "POST",
      query: { tenant },
      body: req as unknown as Record<string, unknown>,
    },
  );
  return data;
}

export async function updateViewApi(
  tenant: string,
  app: string,
  id: string,
  req: {
    name?: string;
    visibility?: ViewVisibility;
    position?: number;
    config?: ViewConfig;
  },
): Promise<UiViewRecord> {
  const { data } = await apiRequest<UiViewRecord>(
    `/v1/apps/${encodeURIComponent(app)}/ui/views/${encodeURIComponent(id)}`,
    {
      method: "PATCH",
      query: { tenant },
      body: req as unknown as Record<string, unknown>,
    },
  );
  return data;
}

export async function deleteViewApi(tenant: string, app: string, id: string) {
  await apiRequest(`/v1/apps/${encodeURIComponent(app)}/ui/views/${encodeURIComponent(id)}`, {
    method: "DELETE",
    query: { tenant },
  });
}

export async function listSavedQueriesApi(
  tenant: string,
  app?: string,
): Promise<SavedQueryRecord[]> {
  const { data } = await apiRequest<SavedQueryRecord[]>("/v1/ui/queries", {
    query: { tenant, app: app || undefined },
  });
  return data;
}

export async function createSavedQueryApi(
  tenant: string,
  req: {
    app_slug: string | null;
    name: string;
    description?: string;
    sql: string;
    params?: unknown[];
    visibility: ViewVisibility;
  },
): Promise<SavedQueryRecord> {
  const { data } = await apiRequest<SavedQueryRecord>("/v1/ui/queries", {
    method: "POST",
    query: { tenant },
    body: req as unknown as Record<string, unknown>,
  });
  return data;
}

export async function updateSavedQueryApi(
  tenant: string,
  id: string,
  req: {
    app_slug?: string | null;
    name?: string;
    description?: string;
    sql?: string;
    params?: unknown[];
    visibility?: ViewVisibility;
  },
): Promise<SavedQueryRecord> {
  const { data } = await apiRequest<SavedQueryRecord>(
    `/v1/ui/queries/${encodeURIComponent(id)}`,
    {
      method: "PATCH",
      query: { tenant },
      body: req as unknown as Record<string, unknown>,
    },
  );
  return data;
}

export async function deleteSavedQueryApi(tenant: string, id: string) {
  await apiRequest(`/v1/ui/queries/${encodeURIComponent(id)}`, {
    method: "DELETE",
    query: { tenant },
  });
}

export async function runSqlApi(
  tenant: string,
  appSlug: string | null,
  sql: string,
  params: unknown[],
  timeoutMs = 30000,
): Promise<SqlResponse> {
  const path = appSlug ? `/v1/apps/${encodeURIComponent(appSlug)}/db/sql` : "/v1/db/sql";
  const { data } = await apiRequest<SqlResponse>(path, {
    method: "POST",
    query: { tenant },
    body: { sql, params, timeout_ms: timeoutMs },
  });
  return data;
}
