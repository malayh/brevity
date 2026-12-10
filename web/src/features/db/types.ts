export type ViewType = "grid" | "list" | "kanban" | "gallery" | "calendar" | "form";
export type ViewVisibility = "shared" | "personal";
export type RowHeightMode = "short" | "medium" | "tall" | "extra";

export type FilterOp =
  | "eq"
  | "neq"
  | "gt"
  | "gte"
  | "lt"
  | "lte"
  | "contains"
  | "not_contains"
  | "starts_with"
  | "ends_with"
  | "in"
  | "not_in"
  | "is_null"
  | "is_not_null";

export interface FilterCondition {
  column: string;
  op: FilterOp;
  value?: unknown;
}

export interface FilterGroup {
  op: "and" | "or";
  conditions: FilterNode[];
}

export type FilterNode = FilterGroup | FilterCondition;

export function isFilterGroup(node: FilterNode): node is FilterGroup {
  return "conditions" in node && Array.isArray(node.conditions);
}

export interface SortSpec {
  column: string;
  dir: "asc" | "desc";
  nulls?: "first" | "last";
}

export type AggregateFn =
  | "count"
  | "count_empty"
  | "count_filled"
  | "count_unique"
  | "sum"
  | "avg"
  | "min"
  | "max";

export interface AggregateSpec {
  column: string;
  fn: AggregateFn;
}

export interface ViewConfig {
  hiddenColumns?: string[];
  columnOrder?: string[];
  columnWidths?: Record<string, number>;
  pinnedColumns?: string[];
  filter?: FilterGroup | null;
  sort?: SortSpec[];
  groupBy?: string | null;
  rowHeight?: RowHeightMode;
  aggregations?: Record<string, AggregateFn>;
  kanban?: {
    stackColumn: string;
    laneOrder?: string[];
    hiddenLanes?: string[];
    cardFields?: string[];
    coverColumn?: string;
    aggregateColumn?: string;
    aggregateFn?: AggregateFn;
  };
  gallery?: {
    coverColumn?: string;
    coverFit?: "cover" | "contain";
    titleColumn?: string;
    cardFields?: string[];
  };
  calendar?: {
    dateColumn: string;
    endDateColumn?: string;
    titleColumn?: string;
    defaultMode?: "month" | "week" | "day";
  };
  list?: {
    titleColumn?: string;
    subtitleColumn?: string;
    badgeColumns?: string[];
  };
  form?: {
    heading?: string;
    description?: string;
    fields?: Array<{
      column: string;
      label?: string;
      help?: string;
      hidden?: boolean;
      required?: boolean;
    }>;
  };
}

export interface UiViewRecord {
  id: string;
  tenant_id: string;
  app_slug: string;
  table_name: string;
  name: string;
  view_type: ViewType;
  visibility: ViewVisibility;
  position: number;
  config: ViewConfig;
  created_by: string;
  created_at: string;
  updated_at: string;
}

export interface SavedQueryRecord {
  id: string;
  tenant_id: string;
  app_slug: string | null;
  name: string;
  description: string;
  sql: string;
  params: unknown[];
  visibility: ViewVisibility;
  created_by: string;
  created_at: string;
  updated_at: string;
}

export interface StructuredQueryRequest {
  select?: string[];
  filter?: FilterGroup | null;
  search?: string;
  sort?: SortSpec[];
  group_by?: string | null;
  aggregates?: AggregateSpec[];
  limit?: number;
  offset?: number;
  include_total?: boolean;
}

export interface GroupBucket {
  value: unknown;
  count: number;
  aggregates: Record<string, unknown>;
}

export interface StructuredQueryResponse {
  rows: Record<string, unknown>[];
  total: number | null;
  aggregates: Record<string, unknown>;
  groups: GroupBucket[] | null;
}

export interface DistinctItem {
  value: unknown;
  count: number;
}

export interface SqlResponse {
  columns: string[];
  rows: unknown[][];
  rows_affected: number;
}
