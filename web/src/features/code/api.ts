import { apiRequest } from "@/lib/api";

export interface RepoListItem {
  name: string;
  default_branch: string;
  head_sha: string | null;
  is_empty: boolean;
  clone_path: string;
  created_at: string;
}

export interface BranchInfo {
  name: string;
  sha: string;
  is_default: boolean;
  subject: string;
  committed_at: string;
}

export interface TagInfo {
  name: string;
  sha: string;
}

export interface RefsResponse {
  default_branch: string;
  is_empty: boolean;
  branches: BranchInfo[];
  tags: TagInfo[];
}

export interface TreeEntry {
  name: string;
  path: string;
  kind: "file" | "dir" | "symlink";
  mode: string;
  sha: string;
  size: number | null;
}

export interface TreeResponse {
  ref_name: string;
  commit_sha: string | null;
  path: string;
  is_empty: boolean;
  entries: TreeEntry[];
}

export interface BlobResponse {
  ref_name: string;
  commit_sha: string;
  path: string;
  sha: string;
  size: number;
  is_binary: boolean;
  truncated: boolean;
  content: string | null;
}

export interface CommitInfo {
  sha: string;
  short_sha: string;
  parents: string[];
  author_name: string;
  author_email: string;
  committed_at: string;
  subject: string;
  body: string;
}

export interface CommitsResponse {
  ref_name: string;
  commits: CommitInfo[];
  next_cursor: string | null;
}

export interface DiffFileStat {
  path: string;
  status: string;
  additions: number | null;
  deletions: number | null;
}

export interface DiffResponse {
  base: string | null;
  head: string;
  files: DiffFileStat[];
  patch: string;
  truncated: boolean;
}

export interface CreateBranchResponse {
  name: string;
  sha: string;
}

export interface PutFileResponse {
  branch: string;
  commit_sha: string;
  blob_sha: string;
  path: string;
}

export interface MergeResponse {
  target_branch: string;
  commit_sha: string;
  fast_forward: boolean;
  deleted_source: boolean;
}

export async function listReposApi(tenant: string, app: string) {
  const { data } = await apiRequest<RepoListItem[]>(
    `/v1/apps/${encodeURIComponent(app)}/repos`,
    { query: { tenant } },
  );
  return data;
}

export async function listRefsApi(tenant: string, app: string, repo: string) {
  const { data } = await apiRequest<RefsResponse>(
    `/v1/apps/${encodeURIComponent(app)}/repos/${encodeURIComponent(repo)}/refs`,
    { query: { tenant } },
  );
  return data;
}

export async function getTreeApi(
  tenant: string,
  app: string,
  repo: string,
  ref?: string,
  path?: string,
) {
  const { data } = await apiRequest<TreeResponse>(
    `/v1/apps/${encodeURIComponent(app)}/repos/${encodeURIComponent(repo)}/tree`,
    { query: { tenant, ref, path } },
  );
  return data;
}

export async function getBlobApi(
  tenant: string,
  app: string,
  repo: string,
  ref: string,
  path: string,
) {
  const { data } = await apiRequest<BlobResponse>(
    `/v1/apps/${encodeURIComponent(app)}/repos/${encodeURIComponent(repo)}/blob`,
    { query: { tenant, ref, path } },
  );
  return data;
}

export async function listCommitsApi(
  tenant: string,
  app: string,
  repo: string,
  ref?: string,
  limit = 40,
  cursor?: string,
) {
  const { data } = await apiRequest<CommitsResponse>(
    `/v1/apps/${encodeURIComponent(app)}/repos/${encodeURIComponent(repo)}/commits`,
    { query: { tenant, ref, limit, cursor } },
  );
  return data;
}

export async function getDiffApi(
  tenant: string,
  app: string,
  repo: string,
  params: { commit?: string; base?: string; head?: string },
) {
  const { data } = await apiRequest<DiffResponse>(
    `/v1/apps/${encodeURIComponent(app)}/repos/${encodeURIComponent(repo)}/diff`,
    { query: { tenant, ...params } },
  );
  return data;
}

export async function createBranchApi(
  tenant: string,
  app: string,
  repo: string,
  body: { name: string; from_ref: string },
) {
  const { data } = await apiRequest<CreateBranchResponse>(
    `/v1/apps/${encodeURIComponent(app)}/repos/${encodeURIComponent(repo)}/branches`,
    { method: "POST", query: { tenant }, body },
  );
  return data;
}

export async function putFileApi(
  tenant: string,
  app: string,
  repo: string,
  body: {
    branch: string;
    path: string;
    content: string;
    message: string;
    expected_head_sha: string | null;
  },
) {
  const { data } = await apiRequest<PutFileResponse>(
    `/v1/apps/${encodeURIComponent(app)}/repos/${encodeURIComponent(repo)}/file`,
    { method: "PUT", query: { tenant }, body },
  );
  return data;
}

export async function mergeBranchApi(
  tenant: string,
  app: string,
  repo: string,
  body: {
    source_branch: string;
    target_branch: string;
    message?: string;
    expected_target_sha?: string;
    delete_source?: boolean;
  },
) {
  const { data } = await apiRequest<MergeResponse>(
    `/v1/apps/${encodeURIComponent(app)}/repos/${encodeURIComponent(repo)}/merge`,
    { method: "POST", query: { tenant }, body },
  );
  return data;
}
