use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path as FsPath, PathBuf};
use std::process::Stdio;
use std::time::Instant;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::Row;
use tokio::io::AsyncWriteExt;
use uuid::Uuid;

use brevity_core::error::BrevityError;
use brevity_core::ids::{
    validate_branch_name, validate_ref_name, validate_repo_path, AppSlug, RepoName,
};

use crate::code::git::{git_repo_command, repo_dir, resolve_head_sha, GIT_PLUMBING_TIMEOUT};
use crate::code::{resolve_app_code_context, resolve_repo_context};
use crate::control::audit::{record_audit, AuditEntry};
use crate::control::auth::Principal;
use crate::control::{ApiError, AppState};

const MAX_TEXT_BLOB_BYTES: usize = 2 * 1024 * 1024;
const MAX_DIFF_PATCH_BYTES: usize = 1024 * 1024;
const ZERO_OID: &str = "0000000000000000000000000000000000000000";

struct TempIndexGuard(PathBuf);

impl Drop for TempIndexGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[derive(Debug, Deserialize)]
pub struct CodeTenantQuery {
    pub tenant: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct TreeQuery {
    pub tenant: Option<String>,
    #[serde(rename = "ref")]
    pub ref_name: Option<String>,
    pub path: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct BlobQuery {
    pub tenant: Option<String>,
    #[serde(rename = "ref")]
    pub ref_name: Option<String>,
    pub path: String,
}

#[derive(Debug, Deserialize)]
pub struct CommitsQuery {
    pub tenant: Option<String>,
    #[serde(rename = "ref")]
    pub ref_name: Option<String>,
    pub limit: Option<usize>,
    pub cursor: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct DiffQuery {
    pub tenant: Option<String>,
    pub commit: Option<String>,
    pub base: Option<String>,
    pub head: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct CreateBranchRequest {
    pub name: String,
    pub from_ref: String,
}

#[derive(Debug, Deserialize)]
pub struct PutFileRequest {
    pub branch: String,
    pub path: String,
    pub content: String,
    pub message: String,
    pub expected_head_sha: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct MergeRequest {
    pub source_branch: String,
    pub target_branch: String,
    pub message: Option<String>,
    pub expected_target_sha: Option<String>,
    pub delete_source: Option<bool>,
}

#[derive(Debug, Serialize)]
pub struct RepoListItem {
    pub name: String,
    pub default_branch: String,
    pub head_sha: Option<String>,
    pub is_empty: bool,
    pub clone_path: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Serialize)]
pub struct BranchInfo {
    pub name: String,
    pub sha: String,
    pub is_default: bool,
    pub subject: String,
    pub committed_at: String,
}

#[derive(Debug, Serialize)]
pub struct TagInfo {
    pub name: String,
    pub sha: String,
}

#[derive(Debug, Serialize)]
pub struct RefsResponse {
    pub default_branch: String,
    pub is_empty: bool,
    pub branches: Vec<BranchInfo>,
    pub tags: Vec<TagInfo>,
}

#[derive(Debug, Serialize)]
pub struct TreeEntry {
    pub name: String,
    pub path: String,
    pub kind: &'static str,
    pub mode: String,
    pub sha: String,
    pub size: Option<u64>,
}

#[derive(Debug, Serialize)]
pub struct TreeResponse {
    pub ref_name: String,
    pub commit_sha: Option<String>,
    pub path: String,
    pub is_empty: bool,
    pub entries: Vec<TreeEntry>,
}

#[derive(Debug, Serialize)]
pub struct BlobResponse {
    pub ref_name: String,
    pub commit_sha: String,
    pub path: String,
    pub sha: String,
    pub size: u64,
    pub is_binary: bool,
    pub truncated: bool,
    pub content: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct CommitInfo {
    pub sha: String,
    pub short_sha: String,
    pub parents: Vec<String>,
    pub author_name: String,
    pub author_email: String,
    pub committed_at: String,
    pub subject: String,
    pub body: String,
}

#[derive(Debug, Serialize)]
pub struct CommitsResponse {
    pub ref_name: String,
    pub commits: Vec<CommitInfo>,
    pub next_cursor: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct DiffFileStat {
    pub path: String,
    pub status: String,
    pub additions: Option<u64>,
    pub deletions: Option<u64>,
}

#[derive(Debug, Serialize)]
pub struct DiffResponse {
    pub base: Option<String>,
    pub head: String,
    pub files: Vec<DiffFileStat>,
    pub patch: String,
    pub truncated: bool,
}

#[derive(Debug, Serialize)]
pub struct CreateBranchResponse {
    pub name: String,
    pub sha: String,
}

#[derive(Debug, Serialize)]
pub struct PutFileResponse {
    pub branch: String,
    pub commit_sha: String,
    pub blob_sha: String,
    pub path: String,
}

#[derive(Debug, Serialize)]
pub struct MergeResponse {
    pub target_branch: String,
    pub commit_sha: String,
    pub fast_forward: bool,
    pub deleted_source: bool,
}

pub async fn list_repos(
    State(state): State<AppState>,
    principal: Principal,
    Path(app_param): Path<String>,
    Query(query): Query<CodeTenantQuery>,
) -> Result<Json<Vec<RepoListItem>>, ApiError> {
    let app_slug = AppSlug::parse(&app_param)?;
    let ctx = resolve_app_code_context(
        &state,
        &principal,
        query.tenant.as_deref(),
        &app_slug,
        false,
    )
    .await?;

    let rows = sqlx::query(
        "SELECT name, default_branch, created_at \
         FROM app_repos WHERE app_id = $1 ORDER BY name ASC",
    )
    .bind(ctx.app_id)
    .fetch_all(&state.control_pool)
    .await
    .map_err(|e| BrevityError::Internal(format!("list repos failed: {e}")))?;

    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let name: String = row.get("name");
        let default_branch: String = row.get("default_branch");
        let created_at: DateTime<Utc> = row.get("created_at");
        let parsed = RepoName::parse(&name)?;
        let path = repo_dir(&state.config.git_root, &ctx.tenant_uid, &ctx.app_slug, &parsed);
        let head_sha = if path.join("HEAD").is_file() {
            resolve_head_sha(&state.config.git_bin, &path).await?
        } else {
            None
        };
        let is_empty = head_sha.is_none();
        out.push(RepoListItem {
            clone_path: format!("/v1/git/{}/{}/{}.git", ctx.tenant.slug, ctx.app_slug, name),
            name,
            default_branch,
            head_sha,
            is_empty,
            created_at,
        });
    }

    Ok(Json(out))
}

pub async fn list_refs(
    State(state): State<AppState>,
    principal: Principal,
    Path((app_param, repo_param)): Path<(String, String)>,
    Query(query): Query<CodeTenantQuery>,
) -> Result<Json<RefsResponse>, ApiError> {
    let app_slug = AppSlug::parse(&app_param)?;
    let repo_name = RepoName::parse(&repo_param)?;
    let ctx = resolve_repo_context(
        &state,
        &principal,
        query.tenant.as_deref(),
        &app_slug,
        &repo_name,
        false,
    )
    .await?;

    let branch_out = run_git_capture(
        &state.config.git_bin,
        &ctx.repo_path,
        &[
            "for-each-ref",
            "--sort=-committerdate",
            "--format=%(refname:short)%00%(objectname)%00%(committerdate:iso-strict)%00%(contents:subject)",
            "refs/heads",
        ],
        None,
        &[],
    )
    .await?;

    let mut branches = Vec::new();
    for line in String::from_utf8_lossy(&branch_out.stdout).lines() {
        if line.is_empty() {
            continue;
        }
        let mut parts = line.splitn(4, '\0');
        let name = parts.next().unwrap_or("").to_owned();
        let sha = parts.next().unwrap_or("").to_owned();
        let committed_at = parts.next().unwrap_or("").to_owned();
        let subject = parts.next().unwrap_or("").to_owned();
        if !name.is_empty() && !sha.is_empty() {
            let is_default = name == ctx.default_branch;
            branches.push(BranchInfo {
                name,
                sha,
                is_default,
                subject,
                committed_at,
            });
        }
    }

    let tag_out = run_git_capture(
        &state.config.git_bin,
        &ctx.repo_path,
        &[
            "for-each-ref",
            "--sort=-creatordate",
            "--format=%(refname:short)%00%(objectname)",
            "refs/tags",
        ],
        None,
        &[],
    )
    .await?;

    let mut tags = Vec::new();
    for line in String::from_utf8_lossy(&tag_out.stdout).lines() {
        if line.is_empty() {
            continue;
        }
        let mut parts = line.splitn(2, '\0');
        let name = parts.next().unwrap_or("").to_owned();
        let sha = parts.next().unwrap_or("").to_owned();
        if !name.is_empty() && !sha.is_empty() {
            tags.push(TagInfo { name, sha });
        }
    }

    let is_empty = branches.is_empty() && resolve_head_sha(&state.config.git_bin, &ctx.repo_path).await?.is_none();

    Ok(Json(RefsResponse {
        default_branch: ctx.default_branch,
        is_empty,
        branches,
        tags,
    }))
}

pub async fn get_tree(
    State(state): State<AppState>,
    principal: Principal,
    Path((app_param, repo_param)): Path<(String, String)>,
    Query(query): Query<TreeQuery>,
) -> Result<Json<TreeResponse>, ApiError> {
    let app_slug = AppSlug::parse(&app_param)?;
    let repo_name = RepoName::parse(&repo_param)?;
    let ctx = resolve_repo_context(
        &state,
        &principal,
        query.tenant.as_deref(),
        &app_slug,
        &repo_name,
        false,
    )
    .await?;

    let ref_name = query
        .ref_name
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or(&ctx.default_branch)
        .to_owned();
    validate_ref_name(&ref_name)?;

    let rel_path = query
        .path
        .as_deref()
        .unwrap_or("")
        .trim_matches('/')
        .to_owned();
    if !rel_path.is_empty() {
        validate_repo_path(&rel_path)?;
    }

    let Some(commit_sha) = resolve_commit_sha(&state.config.git_bin, &ctx.repo_path, &ref_name).await? else {
        if ref_name == ctx.default_branch
            && resolve_head_sha(&state.config.git_bin, &ctx.repo_path).await?.is_none()
            && rel_path.is_empty()
        {
            return Ok(Json(TreeResponse {
                ref_name,
                commit_sha: None,
                path: rel_path,
                is_empty: true,
                entries: Vec::new(),
            }));
        }
        return Err(BrevityError::NotFound(format!("ref '{ref_name}' not found")).into());
    };

    let tree_spec = if rel_path.is_empty() {
        commit_sha.clone()
    } else {
        let obj_spec = format!("{commit_sha}:{rel_path}");
        let kind_out = run_git_capture(
            &state.config.git_bin,
            &ctx.repo_path,
            &["cat-file", "-t", &obj_spec],
            None,
            &[],
        )
        .await?;
        if !kind_out.status.success() {
            return Err(BrevityError::NotFound(format!("path '{rel_path}' not found")).into());
        }
        let kind = String::from_utf8_lossy(&kind_out.stdout).trim().to_owned();
        if kind != "tree" {
            return Err(BrevityError::Validation(format!("path '{rel_path}' is not a directory")).into());
        }
        obj_spec
    };

    let ls_out = run_git_capture(
        &state.config.git_bin,
        &ctx.repo_path,
        &["ls-tree", "-l", "-z", &tree_spec],
        None,
        &[],
    )
    .await?;
    if !ls_out.status.success() {
        let stderr = String::from_utf8_lossy(&ls_out.stderr);
        return Err(BrevityError::Internal(format!("git ls-tree failed: {}", stderr.trim())).into());
    }

    let mut entries = Vec::new();
    for raw_rec in ls_out.stdout.split(|&b| b == 0) {
        if raw_rec.is_empty() {
            continue;
        }
        let rec = String::from_utf8_lossy(raw_rec);
        let Some((meta, name)) = rec.split_once('\t') else {
            continue;
        };
        let mut fields = meta.split_whitespace();
        let mode = fields.next().unwrap_or("").to_owned();
        let obj_type = fields.next().unwrap_or("");
        let sha = fields.next().unwrap_or("").to_owned();
        let size_str = fields.next().unwrap_or("-");
        let size = size_str.parse::<u64>().ok();
        let kind = if mode == "120000" {
            "symlink"
        } else if obj_type == "tree" {
            "dir"
        } else {
            "file"
        };
        let full_path = if rel_path.is_empty() {
            name.to_owned()
        } else {
            format!("{rel_path}/{name}")
        };
        entries.push(TreeEntry {
            name: name.to_owned(),
            path: full_path,
            kind,
            mode,
            sha,
            size,
        });
    }

    entries.sort_by(|a, b| {
        let rank = |k: &str| if k == "dir" { 0u8 } else { 1u8 };
        rank(a.kind).cmp(&rank(b.kind)).then_with(|| a.name.cmp(&b.name))
    });

    Ok(Json(TreeResponse {
        ref_name,
        commit_sha: Some(commit_sha),
        path: rel_path,
        is_empty: false,
        entries,
    }))
}

pub async fn get_blob(
    State(state): State<AppState>,
    principal: Principal,
    Path((app_param, repo_param)): Path<(String, String)>,
    Query(query): Query<BlobQuery>,
) -> Result<Json<BlobResponse>, ApiError> {
    let app_slug = AppSlug::parse(&app_param)?;
    let repo_name = RepoName::parse(&repo_param)?;
    let ctx = resolve_repo_context(
        &state,
        &principal,
        query.tenant.as_deref(),
        &app_slug,
        &repo_name,
        false,
    )
    .await?;

    let ref_name = query
        .ref_name
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or(&ctx.default_branch)
        .to_owned();
    validate_ref_name(&ref_name)?;
    let path = query.path.trim_matches('/').to_owned();
    validate_repo_path(&path)?;

    let commit_sha = resolve_commit_sha(&state.config.git_bin, &ctx.repo_path, &ref_name)
        .await?
        .ok_or_else(|| BrevityError::NotFound(format!("ref '{ref_name}' not found")))?;

    let obj_spec = format!("{commit_sha}:{path}");
    let rev_out = run_git_capture(
        &state.config.git_bin,
        &ctx.repo_path,
        &["rev-parse", "--verify", "-q", &obj_spec],
        None,
        &[],
    )
    .await?;
    if !rev_out.status.success() {
        return Err(BrevityError::NotFound(format!("file '{path}' not found")).into());
    }
    let blob_sha = String::from_utf8_lossy(&rev_out.stdout).trim().to_owned();

    let type_out = run_git_capture(
        &state.config.git_bin,
        &ctx.repo_path,
        &["cat-file", "-t", &blob_sha],
        None,
        &[],
    )
    .await?;
    let obj_type = String::from_utf8_lossy(&type_out.stdout).trim().to_owned();
    if obj_type != "blob" {
        return Err(BrevityError::Unprocessable(format!("path '{path}' is not a file")).into());
    }

    let size_out = run_git_capture(
        &state.config.git_bin,
        &ctx.repo_path,
        &["cat-file", "-s", &blob_sha],
        None,
        &[],
    )
    .await?;
    let size = String::from_utf8_lossy(&size_out.stdout)
        .trim()
        .parse::<u64>()
        .unwrap_or(0);

    if size as usize > MAX_TEXT_BLOB_BYTES {
        return Ok(Json(BlobResponse {
            ref_name,
            commit_sha,
            path,
            sha: blob_sha,
            size,
            is_binary: false,
            truncated: true,
            content: None,
        }));
    }

    let cat_out = run_git_capture(
        &state.config.git_bin,
        &ctx.repo_path,
        &["cat-file", "blob", &blob_sha],
        None,
        &[],
    )
    .await?;
    if !cat_out.status.success() {
        return Err(BrevityError::Internal("git cat-file blob failed".to_owned()).into());
    }

    let sample_len = cat_out.stdout.len().min(8192);
    let has_nul = cat_out.stdout[..sample_len].contains(&0);
    let (is_binary, content) = if has_nul {
        (true, None)
    } else {
        match String::from_utf8(cat_out.stdout) {
            Ok(text) => (false, Some(text)),
            Err(_) => (true, None),
        }
    };

    Ok(Json(BlobResponse {
        ref_name,
        commit_sha,
        path,
        sha: blob_sha,
        size,
        is_binary,
        truncated: false,
        content,
    }))
}

pub async fn list_commits(
    State(state): State<AppState>,
    principal: Principal,
    Path((app_param, repo_param)): Path<(String, String)>,
    Query(query): Query<CommitsQuery>,
) -> Result<Json<CommitsResponse>, ApiError> {
    let app_slug = AppSlug::parse(&app_param)?;
    let repo_name = RepoName::parse(&repo_param)?;
    let ctx = resolve_repo_context(
        &state,
        &principal,
        query.tenant.as_deref(),
        &app_slug,
        &repo_name,
        false,
    )
    .await?;

    let ref_name = query
        .ref_name
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or(&ctx.default_branch)
        .to_owned();
    validate_ref_name(&ref_name)?;

    let start_ref = if let Some(ref cur) = query.cursor {
        validate_ref_name(cur)?;
        cur.clone()
    } else {
        ref_name.clone()
    };

    let limit = query.limit.unwrap_or(50).clamp(1, 200);
    let Some(_) = resolve_commit_sha(&state.config.git_bin, &ctx.repo_path, &start_ref).await? else {
        if query.cursor.is_none()
            && ref_name == ctx.default_branch
            && resolve_head_sha(&state.config.git_bin, &ctx.repo_path).await?.is_none()
        {
            return Ok(Json(CommitsResponse {
                ref_name,
                commits: Vec::new(),
                next_cursor: None,
            }));
        }
        return Err(BrevityError::NotFound(format!("ref '{start_ref}' not found")).into());
    };

    let max_arg = format!("{}", limit + 1);
    let log_out = run_git_capture(
        &state.config.git_bin,
        &ctx.repo_path,
        &[
            "log",
            "-n",
            &max_arg,
            "--format=%H%x1f%h%x1f%P%x1f%an%x1f%ae%x1f%cI%x1f%s%x1f%b%x1e",
            &start_ref,
            "--",
        ],
        None,
        &[],
    )
    .await?;
    if !log_out.status.success() {
        let stderr = String::from_utf8_lossy(&log_out.stderr);
        return Err(BrevityError::Internal(format!("git log failed: {}", stderr.trim())).into());
    }

    let mut commits = Vec::new();
    for rec in String::from_utf8_lossy(&log_out.stdout).split('\x1e') {
        let rec = rec.trim_start_matches(['\n', '\r']);
        if rec.is_empty() {
            continue;
        }
        let fields: Vec<&str> = rec.split('\x1f').collect();
        if fields.len() < 8 {
            continue;
        }
        let parents = fields[2]
            .split_whitespace()
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .collect();
        commits.push(CommitInfo {
            sha: fields[0].to_owned(),
            short_sha: fields[1].to_owned(),
            parents,
            author_name: fields[3].to_owned(),
            author_email: fields[4].to_owned(),
            committed_at: fields[5].to_owned(),
            subject: fields[6].to_owned(),
            body: fields[7].trim_end().to_owned(),
        });
    }

    let next_cursor = if commits.len() > limit {
        commits.pop().map(|c| c.sha)
    } else {
        None
    };

    Ok(Json(CommitsResponse {
        ref_name,
        commits,
        next_cursor,
    }))
}

pub async fn get_diff(
    State(state): State<AppState>,
    principal: Principal,
    Path((app_param, repo_param)): Path<(String, String)>,
    Query(query): Query<DiffQuery>,
) -> Result<Json<DiffResponse>, ApiError> {
    let app_slug = AppSlug::parse(&app_param)?;
    let repo_name = RepoName::parse(&repo_param)?;
    let ctx = resolve_repo_context(
        &state,
        &principal,
        query.tenant.as_deref(),
        &app_slug,
        &repo_name,
        false,
    )
    .await?;

    let (base_out, head_out, numstat_raw, status_raw, patch_raw) = if let Some(ref commit) =
        query.commit
    {
        validate_ref_name(commit)?;
        let sha = resolve_commit_sha(&state.config.git_bin, &ctx.repo_path, commit)
            .await?
            .ok_or_else(|| BrevityError::NotFound(format!("commit '{commit}' not found")))?;
        let ns = run_git_capture(
            &state.config.git_bin,
            &ctx.repo_path,
            &["show", "--format=", "--numstat", "-m", "--first-parent", &sha],
            None,
            &[],
        )
        .await?;
        let st = run_git_capture(
            &state.config.git_bin,
            &ctx.repo_path,
            &[
                "show",
                "--format=",
                "--name-status",
                "-m",
                "--first-parent",
                &sha,
            ],
            None,
            &[],
        )
        .await?;
        let pt = run_git_capture(
            &state.config.git_bin,
            &ctx.repo_path,
            &["show", "--format=", "--patch", "-m", "--first-parent", &sha],
            None,
            &[],
        )
        .await?;
        (None, sha, ns.stdout, st.stdout, pt.stdout)
    } else {
        let base_ref = query
            .base
            .as_deref()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| BrevityError::Validation("provide commit or both base and head".to_owned()))?;
        let head_ref = query
            .head
            .as_deref()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| BrevityError::Validation("provide commit or both base and head".to_owned()))?;
        validate_ref_name(base_ref)?;
        validate_ref_name(head_ref)?;

        let base_sha = resolve_commit_sha(&state.config.git_bin, &ctx.repo_path, base_ref)
            .await?
            .ok_or_else(|| BrevityError::NotFound(format!("base ref '{base_ref}' not found")))?;
        let head_sha = resolve_commit_sha(&state.config.git_bin, &ctx.repo_path, head_ref)
            .await?
            .ok_or_else(|| BrevityError::NotFound(format!("head ref '{head_ref}' not found")))?;

        let has_merge_base = run_git_capture(
            &state.config.git_bin,
            &ctx.repo_path,
            &["merge-base", &base_sha, &head_sha],
            None,
            &[],
        )
        .await?
        .status
        .success();

        let range = if has_merge_base {
            format!("{base_sha}...{head_sha}")
        } else {
            format!("{base_sha}..{head_sha}")
        };
        let ns = run_git_capture(
            &state.config.git_bin,
            &ctx.repo_path,
            &["diff", "--numstat", &range],
            None,
            &[],
        )
        .await?;
        let st = run_git_capture(
            &state.config.git_bin,
            &ctx.repo_path,
            &["diff", "--name-status", &range],
            None,
            &[],
        )
        .await?;
        let pt = run_git_capture(
            &state.config.git_bin,
            &ctx.repo_path,
            &["diff", &range],
            None,
            &[],
        )
        .await?;
        (Some(base_sha), head_sha, ns.stdout, st.stdout, pt.stdout)
    };

    let files = parse_diff_stats(
        &String::from_utf8_lossy(&numstat_raw),
        &String::from_utf8_lossy(&status_raw),
    );
    let truncated = patch_raw.len() > MAX_DIFF_PATCH_BYTES;
    let patch_slice = if truncated {
        &patch_raw[..MAX_DIFF_PATCH_BYTES]
    } else {
        &patch_raw
    };
    let patch = String::from_utf8_lossy(patch_slice).into_owned();

    Ok(Json(DiffResponse {
        base: base_out,
        head: head_out,
        files,
        patch,
        truncated,
    }))
}

pub async fn create_branch(
    State(state): State<AppState>,
    principal: Principal,
    Path((app_param, repo_param)): Path<(String, String)>,
    Query(query): Query<CodeTenantQuery>,
    Json(req): Json<CreateBranchRequest>,
) -> Result<(StatusCode, Json<CreateBranchResponse>), ApiError> {
    let start = Instant::now();
    let app_slug = AppSlug::parse(&app_param)?;
    let repo_name = RepoName::parse(&repo_param)?;
    validate_branch_name(&req.name)?;
    validate_ref_name(&req.from_ref)?;

    let ctx = resolve_repo_context(
        &state,
        &principal,
        query.tenant.as_deref(),
        &app_slug,
        &repo_name,
        true,
    )
    .await?;

    let target_sha = resolve_commit_sha(&state.config.git_bin, &ctx.repo_path, &req.from_ref)
        .await?
        .ok_or_else(|| BrevityError::NotFound(format!("ref '{}' not found", req.from_ref)))?;

    let full_ref = format!("refs/heads/{}", req.name);
    if resolve_exact_ref(&state.config.git_bin, &ctx.repo_path, &full_ref)
        .await?
        .is_some()
    {
        return Err(BrevityError::Conflict(format!("branch '{}' already exists", req.name)).into());
    }

    let upd = run_git_capture(
        &state.config.git_bin,
        &ctx.repo_path,
        &["update-ref", &full_ref, &target_sha, ZERO_OID],
        None,
        &[],
    )
    .await?;
    if !upd.status.success() {
        return Err(BrevityError::Conflict(format!(
            "failed to create branch '{}': {}",
            req.name,
            String::from_utf8_lossy(&upd.stderr).trim()
        ))
        .into());
    }

    record_audit(
        &state.control_pool,
        AuditEntry {
            tenant_id: Some(ctx.tenant.id),
            user_id: principal.user_id(),
            agent_id: principal.agent_id(),
            token_id: principal.token_id(),
            app_slug: Some(ctx.app_slug.as_str()),
            surface: "code_api",
            action: "branch_create",
            resource: ctx.repo_name.as_str(),
            status_code: 201,
            latency_ms: start.elapsed().as_millis() as i32,
            meta: json!({ "branch": req.name, "sha": target_sha }),
        },
    )
    .await?;

    Ok((
        StatusCode::CREATED,
        Json(CreateBranchResponse {
            name: req.name,
            sha: target_sha,
        }),
    ))
}

pub async fn put_file(
    State(state): State<AppState>,
    principal: Principal,
    Path((app_param, repo_param)): Path<(String, String)>,
    Query(query): Query<CodeTenantQuery>,
    Json(req): Json<PutFileRequest>,
) -> Result<Json<PutFileResponse>, ApiError> {
    let start = Instant::now();
    let app_slug = AppSlug::parse(&app_param)?;
    let repo_name = RepoName::parse(&repo_param)?;
    validate_branch_name(&req.branch)?;
    let path = req.path.trim_matches('/').to_owned();
    validate_repo_path(&path)?;

    if req.message.trim().is_empty() {
        return Err(BrevityError::Unprocessable("commit message must not be empty".to_owned()).into());
    }
    if req.content.len() > MAX_TEXT_BLOB_BYTES {
        return Err(BrevityError::PayloadTooLarge(format!(
            "file content exceeds limit of {MAX_TEXT_BLOB_BYTES} bytes"
        ))
        .into());
    }

    let ctx = resolve_repo_context(
        &state,
        &principal,
        query.tenant.as_deref(),
        &app_slug,
        &repo_name,
        true,
    )
    .await?;

    let full_ref = format!("refs/heads/{}", req.branch);
    let current_head = resolve_exact_ref(&state.config.git_bin, &ctx.repo_path, &full_ref).await?;
    let expected = req
        .expected_head_sha
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    if current_head.as_deref() != expected {
        return Err(BrevityError::Conflict(format!(
            "branch '{}' head changed (expected {:?}, found {:?})",
            req.branch, expected, current_head
        ))
        .into());
    }

    let (author_name, author_email) = resolve_git_author(&state, &principal).await?;

    let hash_out = run_git_capture(
        &state.config.git_bin,
        &ctx.repo_path,
        &["hash-object", "-w", "--stdin"],
        Some(req.content.as_bytes()),
        &[],
    )
    .await?;
    if !hash_out.status.success() {
        return Err(BrevityError::Internal("git hash-object failed".to_owned()).into());
    }
    let blob_sha = String::from_utf8_lossy(&hash_out.stdout).trim().to_owned();

    let idx_guard = TempIndexGuard(
        ctx.repo_path
            .join(format!("brevity-idx-{}", Uuid::new_v4().simple())),
    );
    let idx_env = idx_guard.0.to_string_lossy().into_owned();
    let idx_envs = [("GIT_INDEX_FILE", idx_env.as_str())];

    if let Some(ref parent_sha) = current_head {
        let rt = run_git_capture(
            &state.config.git_bin,
            &ctx.repo_path,
            &["read-tree", parent_sha],
            None,
            &idx_envs,
        )
        .await?;
        if !rt.status.success() {
            return Err(BrevityError::Internal(format!(
                "git read-tree failed: {}",
                String::from_utf8_lossy(&rt.stderr).trim()
            ))
            .into());
        }
    }

    let cacheinfo = format!("100644,{blob_sha},{path}");
    let ui = run_git_capture(
        &state.config.git_bin,
        &ctx.repo_path,
        &["update-index", "--add", "--cacheinfo", &cacheinfo],
        None,
        &idx_envs,
    )
    .await?;
    if !ui.status.success() {
        return Err(BrevityError::Internal(format!(
            "git update-index failed: {}",
            String::from_utf8_lossy(&ui.stderr).trim()
        ))
        .into());
    }

    let wt = run_git_capture(
        &state.config.git_bin,
        &ctx.repo_path,
        &["write-tree"],
        None,
        &idx_envs,
    )
    .await?;
    if !wt.status.success() {
        return Err(BrevityError::Internal("git write-tree failed".to_owned()).into());
    }
    let tree_sha = String::from_utf8_lossy(&wt.stdout).trim().to_owned();
    drop(idx_guard);

    let mut commit_args = vec!["commit-tree", tree_sha.as_str()];
    if let Some(ref parent_sha) = current_head {
        commit_args.push("-p");
        commit_args.push(parent_sha.as_str());
    }
    let author_envs = [
        ("GIT_AUTHOR_NAME", author_name.as_str()),
        ("GIT_AUTHOR_EMAIL", author_email.as_str()),
        ("GIT_COMMITTER_NAME", author_name.as_str()),
        ("GIT_COMMITTER_EMAIL", author_email.as_str()),
    ];
    let ct = run_git_capture(
        &state.config.git_bin,
        &ctx.repo_path,
        &commit_args,
        Some(req.message.as_bytes()),
        &author_envs,
    )
    .await?;
    if !ct.status.success() {
        return Err(BrevityError::Internal(format!(
            "git commit-tree failed: {}",
            String::from_utf8_lossy(&ct.stderr).trim()
        ))
        .into());
    }
    let commit_sha = String::from_utf8_lossy(&ct.stdout).trim().to_owned();

    let old_oid = current_head.as_deref().unwrap_or(ZERO_OID);
    let upd = run_git_capture(
        &state.config.git_bin,
        &ctx.repo_path,
        &["update-ref", &full_ref, &commit_sha, old_oid],
        None,
        &[],
    )
    .await?;
    if !upd.status.success() {
        return Err(BrevityError::Conflict(format!(
            "concurrent update on branch '{}'",
            req.branch
        ))
        .into());
    }

    record_audit(
        &state.control_pool,
        AuditEntry {
            tenant_id: Some(ctx.tenant.id),
            user_id: principal.user_id(),
            agent_id: principal.agent_id(),
            token_id: principal.token_id(),
            app_slug: Some(ctx.app_slug.as_str()),
            surface: "code_api",
            action: "file_commit",
            resource: ctx.repo_name.as_str(),
            status_code: 200,
            latency_ms: start.elapsed().as_millis() as i32,
            meta: json!({ "branch": req.branch, "path": path, "commit_sha": commit_sha }),
        },
    )
    .await?;

    Ok(Json(PutFileResponse {
        branch: req.branch,
        commit_sha,
        blob_sha,
        path,
    }))
}

pub async fn merge_branch(
    State(state): State<AppState>,
    principal: Principal,
    Path((app_param, repo_param)): Path<(String, String)>,
    Query(query): Query<CodeTenantQuery>,
    Json(req): Json<MergeRequest>,
) -> Result<Response, ApiError> {
    let start = Instant::now();
    let app_slug = AppSlug::parse(&app_param)?;
    let repo_name = RepoName::parse(&repo_param)?;
    validate_branch_name(&req.source_branch)?;
    validate_branch_name(&req.target_branch)?;

    if req.source_branch == req.target_branch {
        return Err(BrevityError::Unprocessable(
            "source_branch and target_branch must differ".to_owned(),
        )
        .into());
    }

    let delete_source = req.delete_source.unwrap_or(false);
    if delete_source && principal.agent_id().is_some() {
        return Err(BrevityError::Forbidden(
            "agent tokens cannot delete branches".to_owned(),
        )
        .into());
    }

    let ctx = resolve_repo_context(
        &state,
        &principal,
        query.tenant.as_deref(),
        &app_slug,
        &repo_name,
        true,
    )
    .await?;

    let source_ref = format!("refs/heads/{}", req.source_branch);
    let target_ref = format!("refs/heads/{}", req.target_branch);
    let source_sha = resolve_exact_ref(&state.config.git_bin, &ctx.repo_path, &source_ref)
        .await?
        .ok_or_else(|| {
            BrevityError::NotFound(format!("source branch '{}' not found", req.source_branch))
        })?;
    let target_sha = resolve_exact_ref(&state.config.git_bin, &ctx.repo_path, &target_ref)
        .await?
        .ok_or_else(|| {
            BrevityError::NotFound(format!("target branch '{}' not found", req.target_branch))
        })?;

    if let Some(ref exp) = req.expected_target_sha {
        if exp.trim() != target_sha {
            return Err(BrevityError::Conflict(format!(
                "target branch '{}' head changed (expected {}, found {})",
                req.target_branch, exp, target_sha
            ))
            .into());
        }
    }

    let source_already_merged = source_sha == target_sha
        || run_git_capture(
            &state.config.git_bin,
            &ctx.repo_path,
            &["merge-base", "--is-ancestor", &source_sha, &target_sha],
            None,
            &[],
        )
        .await?
        .status
        .success();

    let (final_sha, fast_forward) = if source_already_merged {
        (target_sha.clone(), true)
    } else {
        let can_ff = run_git_capture(
            &state.config.git_bin,
            &ctx.repo_path,
            &["merge-base", "--is-ancestor", &target_sha, &source_sha],
            None,
            &[],
        )
        .await?
        .status
        .success();

        if can_ff {
            let upd = run_git_capture(
                &state.config.git_bin,
                &ctx.repo_path,
                &["update-ref", &target_ref, &source_sha, &target_sha],
                None,
                &[],
            )
            .await?;
            if !upd.status.success() {
                return Err(BrevityError::Conflict(format!(
                    "concurrent update on target branch '{}'",
                    req.target_branch
                ))
                .into());
            }
            (source_sha.clone(), true)
        } else {
            let mt = run_git_capture(
                &state.config.git_bin,
                &ctx.repo_path,
                &[
                    "merge-tree",
                    "--write-tree",
                    "--name-only",
                    "--no-messages",
                    "-z",
                    &target_sha,
                    &source_sha,
                ],
                None,
                &[],
            )
            .await?;
            if mt.status.code() == Some(1) {
                let mut tokens = mt
                    .stdout
                    .split(|&b| b == 0)
                    .map(|s| String::from_utf8_lossy(s).into_owned());
                let _ = tokens.next();
                let conflicts: Vec<String> = tokens
                    .filter(|s| !s.is_empty())
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect();
                return Ok((
                    StatusCode::CONFLICT,
                    Json(json!({
                        "code": "merge_conflict",
                        "message": format!(
                            "merge conflict merging '{}' into '{}'",
                            req.source_branch, req.target_branch
                        ),
                        "conflicts": conflicts,
                    })),
                )
                    .into_response());
            }
            if !mt.status.success() {
                return Err(BrevityError::Internal(format!(
                    "git merge-tree failed: {}",
                    String::from_utf8_lossy(&mt.stderr).trim()
                ))
                .into());
            }

            let tree_sha = mt
                .stdout
                .split(|&b| b == 0)
                .next()
                .map(|s| String::from_utf8_lossy(s).trim().to_owned())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| BrevityError::Internal("empty merge-tree output".to_owned()))?;

            let (author_name, author_email) = resolve_git_author(&state, &principal).await?;
            let msg = req
                .message
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .unwrap_or_else(|| {
                    format!(
                        "Merge branch '{}' into '{}'",
                        req.source_branch, req.target_branch
                    )
                });
            let author_envs = [
                ("GIT_AUTHOR_NAME", author_name.as_str()),
                ("GIT_AUTHOR_EMAIL", author_email.as_str()),
                ("GIT_COMMITTER_NAME", author_name.as_str()),
                ("GIT_COMMITTER_EMAIL", author_email.as_str()),
            ];
            let ct = run_git_capture(
                &state.config.git_bin,
                &ctx.repo_path,
                &[
                    "commit-tree",
                    &tree_sha,
                    "-p",
                    &target_sha,
                    "-p",
                    &source_sha,
                ],
                Some(msg.as_bytes()),
                &author_envs,
            )
            .await?;
            if !ct.status.success() {
                return Err(BrevityError::Internal(format!(
                    "git commit-tree failed: {}",
                    String::from_utf8_lossy(&ct.stderr).trim()
                ))
                .into());
            }
            let merge_sha = String::from_utf8_lossy(&ct.stdout).trim().to_owned();

            let upd = run_git_capture(
                &state.config.git_bin,
                &ctx.repo_path,
                &["update-ref", &target_ref, &merge_sha, &target_sha],
                None,
                &[],
            )
            .await?;
            if !upd.status.success() {
                return Err(BrevityError::Conflict(format!(
                    "concurrent update on target branch '{}'",
                    req.target_branch
                ))
                .into());
            }
            (merge_sha, false)
        }
    };

    let mut deleted_source = false;
    if delete_source && req.source_branch != ctx.default_branch {
        let del = run_git_capture(
            &state.config.git_bin,
            &ctx.repo_path,
            &["update-ref", "-d", &source_ref, &source_sha],
            None,
            &[],
        )
        .await?;
        deleted_source = del.status.success();
    }

    record_audit(
        &state.control_pool,
        AuditEntry {
            tenant_id: Some(ctx.tenant.id),
            user_id: principal.user_id(),
            agent_id: principal.agent_id(),
            token_id: principal.token_id(),
            app_slug: Some(ctx.app_slug.as_str()),
            surface: "code_api",
            action: "branch_merge",
            resource: ctx.repo_name.as_str(),
            status_code: 200,
            latency_ms: start.elapsed().as_millis() as i32,
            meta: json!({
                "source_branch": req.source_branch,
                "target_branch": req.target_branch,
                "commit_sha": final_sha,
                "fast_forward": fast_forward,
                "deleted_source": deleted_source,
            }),
        },
    )
    .await?;

    Ok((
        StatusCode::OK,
        Json(MergeResponse {
            target_branch: req.target_branch,
            commit_sha: final_sha,
            fast_forward,
            deleted_source,
        }),
    )
        .into_response())
}

async fn resolve_git_author(
    state: &AppState,
    principal: &Principal,
) -> Result<(String, String), BrevityError> {
    match principal {
        Principal::User { email, .. } => {
            let name = email.split('@').next().unwrap_or("user").to_owned();
            Ok((name, email.clone()))
        }
        Principal::RootAdmin { user_id: Some(uid) } => {
            let email: Option<String> =
                sqlx::query_scalar("SELECT email FROM users WHERE id = $1")
                    .bind(uid)
                    .fetch_optional(&state.control_pool)
                    .await
                    .map_err(|e| BrevityError::Internal(format!("user email lookup failed: {e}")))?;
            let resolved = email.unwrap_or_else(|| "root@brevity.local".to_owned());
            let name = resolved.split('@').next().unwrap_or("root").to_owned();
            Ok((name, resolved))
        }
        Principal::RootAdmin { user_id: None } => {
            Ok(("root".to_owned(), "root@brevity.local".to_owned()))
        }
        Principal::Token(tok) => {
            let name = tok.agent_id.clone();
            let email = format!("{}@brevity.local", tok.agent_id);
            Ok((name, email))
        }
    }
}

async fn resolve_commit_sha(
    git_bin: &str,
    repo_path: &FsPath,
    ref_name: &str,
) -> Result<Option<String>, BrevityError> {
    let spec = format!("{ref_name}^{{commit}}");
    let out = run_git_capture(git_bin, repo_path, &["rev-parse", "--verify", "-q", &spec], None, &[]).await?;
    if !out.status.success() {
        return Ok(None);
    }
    let sha = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    if sha.is_empty() {
        Ok(None)
    } else {
        Ok(Some(sha))
    }
}

async fn resolve_exact_ref(
    git_bin: &str,
    repo_path: &FsPath,
    full_ref: &str,
) -> Result<Option<String>, BrevityError> {
    let out = run_git_capture(
        git_bin,
        repo_path,
        &["rev-parse", "--verify", "-q", full_ref],
        None,
        &[],
    )
    .await?;
    if !out.status.success() {
        return Ok(None);
    }
    let sha = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    if sha.is_empty() {
        Ok(None)
    } else {
        Ok(Some(sha))
    }
}

async fn run_git_capture(
    git_bin: &str,
    repo_path: &FsPath,
    args: &[&str],
    stdin_bytes: Option<&[u8]>,
    envs: &[(&str, &str)],
) -> Result<std::process::Output, BrevityError> {
    let mut cmd = git_repo_command(git_bin, repo_path);
    for (k, v) in envs {
        cmd.env(k, v);
    }
    cmd.args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    if let Some(data) = stdin_bytes {
        cmd.stdin(Stdio::piped());
        let mut child = cmd
            .spawn()
            .map_err(|e| BrevityError::Internal(format!("git spawn failed: {e}")))?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(data)
                .await
                .map_err(|e| BrevityError::Internal(format!("git stdin write failed: {e}")))?;
            let _ = stdin.shutdown().await;
            drop(stdin);
        }
        tokio::time::timeout(GIT_PLUMBING_TIMEOUT, child.wait_with_output())
            .await
            .map_err(|_| BrevityError::GatewayTimeout("git command timed out".to_owned()))?
            .map_err(|e| BrevityError::Internal(format!("git command failed: {e}")))
    } else {
        cmd.stdin(Stdio::null());
        tokio::time::timeout(GIT_PLUMBING_TIMEOUT, cmd.output())
            .await
            .map_err(|_| BrevityError::GatewayTimeout("git command timed out".to_owned()))?
            .map_err(|e| BrevityError::Internal(format!("git command failed: {e}")))
    }
}

fn parse_diff_stats(numstat: &str, name_status: &str) -> Vec<DiffFileStat> {
    let mut status_map: BTreeMap<String, String> = BTreeMap::new();
    for line in name_status.lines() {
        let mut parts = line.split('\t');
        let Some(st) = parts.next().filter(|s| !s.is_empty()) else {
            continue;
        };
        let path = match (parts.next(), parts.next()) {
            (Some(_), Some(new_p)) if st.starts_with('R') || st.starts_with('C') => new_p,
            (Some(p), _) => p,
            _ => continue,
        };
        status_map.insert(path.to_owned(), st.chars().next().unwrap_or('M').to_string());
    }

    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for line in numstat.lines() {
        let mut parts = line.split('\t');
        let (Some(add_s), Some(del_s), Some(path)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        let clean_path = path.to_owned();
        let status = status_map
            .get(&clean_path)
            .cloned()
            .unwrap_or_else(|| "M".to_owned());
        seen.insert(clean_path.clone());
        out.push(DiffFileStat {
            path: clean_path,
            status,
            additions: add_s.parse::<u64>().ok(),
            deletions: del_s.parse::<u64>().ok(),
        });
    }

    for (path, status) in status_map {
        if seen.insert(path.clone()) {
            out.push(DiffFileStat {
                path,
                status,
                additions: None,
                deletions: None,
            });
        }
    }

    out
}
