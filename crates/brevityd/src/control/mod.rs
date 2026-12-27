pub mod audit;
pub mod auth;
pub mod crypto;
pub mod tenants;
pub mod tokens;

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{DefaultBodyLimit, State};
use axum::http::header::{
    ACCEPT_RANGES, AUTHORIZATION, CONTENT_DISPOSITION, CONTENT_RANGE, CONTENT_TYPE, ETAG, IF_MATCH,
    IF_NONE_MATCH, RANGE,
};
use axum::http::{HeaderName, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post};
use axum::{Json, Router};
use chrono::Utc;
use moka::future::Cache;
use serde::Serialize;
use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;
use tower_http::cors::{AllowOrigin, CorsLayer};
use tower_http::trace::TraceLayer;
use uuid::Uuid;

use brevity_core::error::BrevityError;
use brevity_core::provisioner::ResourceProvisioner;

use crate::apply;
use crate::blob;
use crate::blob::store::{BackingResourceProvisioner, BlobStore};
use crate::code;
use crate::config::Config;
use crate::control::audit::AuditBatcher;
use crate::control::auth::CachedToken;
use crate::control::crypto::sigv4_head_headers;
use crate::db;
use crate::db::catalog::CatalogCache;
use crate::db::roles::RolePoolCache;
use crate::fs::grpc::FsHandleManager;
use crate::fs::http as fs_http;
use crate::machines;
use crate::machines::registry::MachineRegistry;
use crate::machines::ws_ticket::{WsTicket, WS_TICKET_TTL_SECS};
use crate::pgproxy::ActivePgSessions;
use crate::pitr;
use crate::ui;

#[derive(Clone)]
pub struct AppState {
    pub config: Config,
    pub control_pool: PgPool,
    pub admin_pool: PgPool,
    pub http_client: reqwest::Client,
    pub token_cache: Cache<[u8; 32], CachedToken>,
    pub provisioner: Arc<dyn ResourceProvisioner>,
    pub role_pools: RolePoolCache,
    pub catalog_cache: CatalogCache,
    pub audit_batcher: AuditBatcher,
    pub active_pg_sessions: ActivePgSessions,
    pub blob_store: BlobStore,
    pub fs_handles: FsHandleManager,
    pub pitr_semaphore: Arc<tokio::sync::Semaphore>,
    pub machines: MachineRegistry,
    pub ws_tickets: Cache<[u8; 32], WsTicket>,
}

impl AppState {
    pub async fn init(config: Config) -> Result<Self, BrevityError> {
        config.ensure_local_dirs()?;

        let control_pool = PgPoolOptions::new()
            .max_connections(16)
            .connect(&config.database_url)
            .await
            .map_err(|e| BrevityError::Internal(format!("control db connect failed: {e}")))?;

        sqlx::migrate!("./migrations")
            .run(&control_pool)
            .await
            .map_err(|e| BrevityError::Internal(format!("control db migrations failed: {e}")))?;

        let admin_pool = PgPoolOptions::new()
            .max_connections(4)
            .connect(&config.pg_admin_url)
            .await
            .map_err(|e| BrevityError::Internal(format!("admin db connect failed: {e}")))?;

        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();

        let http_client = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
            .map_err(|e| BrevityError::Internal(format!("http client init failed: {e}")))?;

        let token_cache = Cache::builder()
            .max_capacity(10_000)
            .time_to_live(Duration::from_secs(5))
            .build();

        let blob_store = BlobStore::from_config(&config)?;
        let provisioner: Arc<dyn ResourceProvisioner> = Arc::new(BackingResourceProvisioner::new(
            blob_store.clone(),
            config.fs_root.clone(),
            config.git_root.clone(),
            config.git_bin.clone(),
        ));
        let role_pools = RolePoolCache::new();
        let catalog_cache = CatalogCache::new();
        let audit_batcher = AuditBatcher::spawn(control_pool.clone());
        let active_pg_sessions = ActivePgSessions::default();
        let fs_handles = FsHandleManager::spawn();
        let pitr_semaphore = Arc::new(tokio::sync::Semaphore::new(1));
        machines::reaper::reconcile_online_on_startup(&control_pool).await?;
        machines::reaper::spawn_ephemeral_reaper(control_pool.clone(), Duration::from_secs(15));
        let machine_registry = MachineRegistry::new();
        let ws_tickets = Cache::builder()
            .max_capacity(4096)
            .time_to_live(Duration::from_secs(WS_TICKET_TTL_SECS as u64))
            .build();

        Ok(Self {
            config,
            control_pool,
            admin_pool,
            http_client,
            token_cache,
            provisioner,
            role_pools,
            catalog_cache,
            audit_batcher,
            active_pg_sessions,
            blob_store,
            fs_handles,
            pitr_semaphore,
            machines: machine_registry,
            ws_tickets,
        })
    }
}

pub struct ApiError(pub BrevityError);

impl From<BrevityError> for ApiError {
    fn from(value: BrevityError) -> Self {
        Self(value)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status =
            StatusCode::from_u16(self.0.status_code()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        (status, Json(self.0.body())).into_response()
    }
}

#[derive(Debug, Serialize)]
pub struct HealthResponse {
    pub db: String,
    pub s3: String,
    pub fs: String,
    pub git: String,
}

pub fn build_router(state: AppState) -> Router {
    let cors_origins: Vec<HeaderValue> = state
        .config
        .cors_origins
        .iter()
        .filter_map(|o| HeaderValue::from_str(o).ok())
        .collect();

    let mut router = Router::new()
        .route("/healthz", get(healthz))
        .route("/v1/bootstrap/admin", post(auth::bootstrap_admin))
        .route("/v1/auth/login", post(auth::login))
        .route("/v1/auth/me", get(auth::me))
        .route(
            "/v1/auth/tokens",
            post(auth::create_user_token).get(auth::list_user_tokens),
        )
        .route("/v1/auth/tokens/{id}", delete(auth::revoke_user_token))
        .route(
            "/v1/tenants",
            post(tenants::create_tenant).get(tenants::list_tenants),
        )
        .route("/v1/tenants/{tenant}/users", post(tenants::add_tenant_user))
        .route(
            "/v1/tenants/{tenant}/tokens",
            post(tokens::create_token).get(tokens::list_tokens),
        )
        .route(
            "/v1/tenants/{tenant}/tokens/{id}",
            delete(tokens::revoke_tenant_token),
        )
        .route("/v1/tokens/{id}", delete(tokens::revoke_token_by_id))
        .route("/v1/tenants/{tenant}/audit", get(audit::list_audit))
        .route("/v1/tenants/{tenant}/catalog", get(ui::tenant_catalog))
        .route("/v1/apps/apply", post(apply::apply_manifest))
        .route("/v1/apps", get(apply::list_apps))
        .route("/v1/apps/{app}", get(apply::get_app))
        .route("/v1/apps/{app}/migrations", get(apply::list_app_migrations))
        .route("/v1/apps/{app}/db/schema", get(db::rest::get_schema))
        .route(
            "/v1/apps/{app}/db/tables/{table}",
            get(db::rest::query_table)
                .post(db::rest::insert_table)
                .patch(db::rest::patch_table)
                .delete(db::rest::delete_table),
        )
        .route(
            "/v1/apps/{app}/db/tables/{table}/query",
            post(db::query::structured_query),
        )
        .route(
            "/v1/apps/{app}/db/tables/{table}/distinct/{column}",
            get(db::query::distinct_values),
        )
        .route("/v1/apps/{app}/db/sql", post(db::sql::app_sql))
        .route("/v1/db/sql", post(db::sql::tenant_sql))
        .route(
            "/v1/apps/{app}/ui/views",
            get(ui::list_views).post(ui::create_view),
        )
        .route(
            "/v1/apps/{app}/ui/views/{id}",
            patch(ui::update_view).delete(ui::delete_view),
        )
        .route(
            "/v1/ui/queries",
            get(ui::list_saved_queries).post(ui::create_saved_query),
        )
        .route(
            "/v1/ui/queries/{id}",
            patch(ui::update_saved_query).delete(ui::delete_saved_query),
        )
        .route("/v1/apps/{app}/blobs/{bucket}", get(blob::http::list_blobs))
        .route(
            "/v1/apps/{app}/blobs/{bucket}/{*key}",
            get(blob::http::get_blob)
                .put(blob::http::put_blob)
                .head(blob::http::head_blob)
                .delete(blob::http::delete_blob)
                .post(blob::http::presign_blob),
        )
        .route("/v1/apps/{app}/fs/list", get(fs_http::list_dir))
        .route(
            "/v1/apps/{app}/fs/file/{*path}",
            get(fs_http::read_file)
                .put(fs_http::write_file)
                .delete(fs_http::delete_path),
        )
        .route(
            "/v1/apps/{app}/fs/presign/{*path}",
            post(fs_http::presign_file),
        )
        .route("/v1/apps/{app}/fs/rename", post(fs_http::rename_path))
        .route("/v1/apps/{app}/fs/mkdir/{*path}", post(fs_http::mkdir_path))
        .route("/v1/apps/{app}/repos", get(code::rest::list_repos))
        .route("/v1/apps/{app}/repos/{repo}/refs", get(code::rest::list_refs))
        .route("/v1/apps/{app}/repos/{repo}/tree", get(code::rest::get_tree))
        .route("/v1/apps/{app}/repos/{repo}/blob", get(code::rest::get_blob))
        .route(
            "/v1/apps/{app}/repos/{repo}/commits",
            get(code::rest::list_commits),
        )
        .route("/v1/apps/{app}/repos/{repo}/diff", get(code::rest::get_diff))
        .route(
            "/v1/apps/{app}/repos/{repo}/branches",
            post(code::rest::create_branch),
        )
        .route("/v1/apps/{app}/repos/{repo}/file", axum::routing::put(code::rest::put_file))
        .route(
            "/v1/apps/{app}/repos/{repo}/merge",
            post(code::rest::merge_branch),
        )
        .merge(
            Router::new()
                .route(
                    "/v1/git/{tenant}/{app}/{repo}/info/refs",
                    get(code::smart_http::info_refs),
                )
                .route(
                    "/v1/git/{tenant}/{app}/{repo}/git-upload-pack",
                    post(code::smart_http::upload_pack),
                )
                .route(
                    "/v1/git/{tenant}/{app}/{repo}/git-receive-pack",
                    post(code::smart_http::receive_pack),
                )
                .layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/v1/tenants/{tenant}/recovery",
            post(pitr::api::start_recovery),
        )
        .route(
            "/v1/tenants/{tenant}/recovery/{job_id}",
            get(pitr::api::get_recovery).delete(pitr::api::cleanup_recovery),
        )
        .route(
            "/v1/tenants/{tenant}/recovery/{job_id}/promote",
            post(pitr::api::promote_recovery),
        )
        .route(
            "/v1/tenants/{tenant}/machine-tokens",
            post(machines::http::create_join_token).get(machines::http::list_join_tokens),
        )
        .route(
            "/v1/tenants/{tenant}/machine-tokens/{id}",
            delete(machines::http::revoke_join_token),
        )
        .route("/v1/machines/enroll", post(machines::http::enroll_machine))
        .route("/v1/machines", get(machines::http::list_machines))
        .route(
            "/v1/machines/{machine}",
            get(machines::http::get_machine).delete(machines::http::delete_machine),
        )
        .route(
            "/v1/machines/{machine}/ping",
            post(machines::http::ping_machine),
        )
        .route(
            "/v1/machines/{machine}/ws-ticket",
            post(machines::ws_ticket::create_ws_ticket),
        )
        .route(
            "/v1/machines/{machine}/exec",
            post(machines::exec::exec_command),
        )
        .route("/v1/machines/{machine}/pty", get(machines::exec::pty_ws))
        .route(
            "/v1/machines/{machine}/fs/list",
            get(machines::fs_http::list_dir),
        )
        .route(
            "/v1/machines/{machine}/fs/file/{*path}",
            get(machines::fs_http::read_file)
                .put(machines::fs_http::write_file)
                .delete(machines::fs_http::delete_path),
        )
        .route(
            "/v1/machines/{machine}/fs/presign/{*path}",
            post(machines::fs_http::presign_file),
        )
        .route(
            "/v1/machines/{machine}/fs/mkdir/{*path}",
            post(machines::fs_http::mkdir_path),
        )
        .route(
            "/v1/machines/{machine}/fs/rename",
            post(machines::fs_http::rename_path),
        )
        .route(
            "/v1/machines/{machine}/tunnel",
            get(machines::net::tunnel_ws),
        )
        .route(
            "/v1/machines/{machine}/browser/ensure",
            post(machines::net::browser_ensure),
        )
        .route(
            "/v1/machines/{machine}/browser/action",
            post(machines::net::browser_action),
        )
        .route(
            "/v1/machines/{machine}/screen/info",
            get(machines::screen::screen_info),
        )
        .route(
            "/v1/machines/{machine}/screen/screenshot",
            get(machines::screen::screen_screenshot),
        )
        .route(
            "/v1/machines/{machine}/screen/input",
            post(machines::screen::screen_input),
        )
        .route(
            "/v1/machines/{machine}/screen/vnc",
            get(machines::screen::screen_vnc_ws),
        )
        .route(
            "/v1/machines/{machine}/clipboard",
            get(machines::screen::clipboard_get).put(machines::screen::clipboard_put),
        )
        .route(
            "/v1/machines/{machine}/leases",
            post(machines::http::acquire_machine_lease).get(machines::http::list_machine_leases),
        )
        .route(
            "/v1/machines/{machine}/leases/{surface}",
            delete(machines::http::release_machine_lease),
        )
        .layer(TraceLayer::new_for_http())
        .with_state(state);

    if !cors_origins.is_empty() {
        let cors = CorsLayer::new()
            .allow_origin(AllowOrigin::list(cors_origins))
            .allow_methods([
                Method::GET,
                Method::POST,
                Method::PUT,
                Method::PATCH,
                Method::DELETE,
                Method::HEAD,
                Method::OPTIONS,
            ])
            .allow_headers([
                AUTHORIZATION,
                CONTENT_TYPE,
                HeaderName::from_static("prefer"),
                IF_MATCH,
                IF_NONE_MATCH,
                RANGE,
            ])
            .expose_headers([
                HeaderName::from_static("x-total-count"),
                HeaderName::from_static("x-screen-width"),
                HeaderName::from_static("x-screen-height"),
                HeaderName::from_static("x-image-width"),
                HeaderName::from_static("x-image-height"),
                ETAG,
                CONTENT_DISPOSITION,
                CONTENT_RANGE,
                ACCEPT_RANGES,
            ]);
        router = router.layer(cors);
    }

    router
}

async fn healthz(State(state): State<AppState>) -> (StatusCode, Json<HealthResponse>) {
    let db_status = match sqlx::query_scalar::<_, i32>("SELECT 1")
        .fetch_one(&state.control_pool)
        .await
    {
        Ok(_) => "ok".to_owned(),
        Err(e) => format!("error: {e}"),
    };

    let s3_status = match check_s3_bucket(&state).await {
        Ok(()) => "ok".to_owned(),
        Err(e) => format!("error: {e}"),
    };

    let fs_status = match check_fs_writable(&state.config.fs_root)
        .and_then(|()| check_fs_writable(&state.config.recovery_dir))
    {
        Ok(()) => "ok".to_owned(),
        Err(e) => format!("error: {e}"),
    };

    let git_status = match check_fs_writable(&state.config.git_root) {
        Ok(()) => match code::git::check_git_version(&state.config.git_bin).await {
            Ok(()) => "ok".to_owned(),
            Err(e) => format!("error: {e}"),
        },
        Err(e) => format!("error: {e}"),
    };

    let all_ok =
        db_status == "ok" && s3_status == "ok" && fs_status == "ok" && git_status == "ok";
    let status = if all_ok {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };

    (
        status,
        Json(HealthResponse {
            db: db_status,
            s3: s3_status,
            fs: fs_status,
            git: git_status,
        }),
    )
}

async fn check_s3_bucket(state: &AppState) -> Result<(), String> {
    let endpoint = state.config.s3_endpoint.trim_end_matches('/');
    let url_str = format!("{}/{}", endpoint, state.config.s3_bucket);
    let parsed = reqwest::Url::parse(&url_str).map_err(|e| e.to_string())?;
    let host = match (parsed.host_str(), parsed.port()) {
        (Some(h), Some(p)) => format!("{h}:{p}"),
        (Some(h), None) => h.to_owned(),
        _ => return Err("missing s3 host".to_owned()),
    };
    let canonical_uri = format!("/{}", state.config.s3_bucket);
    let (amz_date, payload_hash, auth) = sigv4_head_headers(
        &host,
        &canonical_uri,
        &state.config.s3_access_key,
        &state.config.s3_secret_key,
        &state.config.s3_region,
        Utc::now(),
    )
    .map_err(|e| e.to_string())?;

    let resp = state
        .http_client
        .head(parsed)
        .header("host", host)
        .header("x-amz-date", amz_date)
        .header("x-amz-content-sha256", payload_hash)
        .header("authorization", auth)
        .send()
        .await
        .map_err(|e| e.to_string())?;

    if resp.status().is_success() {
        Ok(())
    } else {
        Err(format!("s3 head returned {}", resp.status()))
    }
}

fn check_fs_writable(dir: &Path) -> Result<(), String> {
    if !dir.is_dir() {
        return Err(format!("{} is not a directory", dir.display()));
    }
    let probe = dir.join(format!(".healthz_{}", Uuid::new_v4()));
    fs::write(&probe, b"ok").map_err(|e| format!("write {}: {e}", dir.display()))?;
    let _ = fs::remove_file(&probe);
    Ok(())
}
