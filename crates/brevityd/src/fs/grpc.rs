#![allow(clippy::result_large_err)]

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io;
use std::os::unix::fs::FileExt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::json;
use tonic::metadata::MetadataValue;
use tonic::{Request, Response, Status};
use uuid::Uuid;

use brevity_core::auth::{has_capability, AppScope, Capability, MachineScope};
use brevity_core::ids::{AppSlug, TenantUid};
use brevity_proto::fs::fs_service_server::FsService;
use brevity_proto::fs::{
    AttrResponse, DirEntry, Empty, FileAttr, FileKind, FlockRequest, FsyncRequest, HandleRequest,
    LockOp, LookupRequest, MkdirRequest, OpenRequest, OpenResponse, PathRequest, ReadDirRequest,
    ReadDirResponse, ReadRequest, ReadResponse, ReadlinkResponse, RenameRequest, SetAttrRequest,
    StatFsRequest, StatFsResponse, SymlinkRequest, WriteRequest, WriteResponse,
};
use brevity_proto::machine::{
    fs_op_request, fs_op_response, unary_request, unary_response, FsOpRequest,
};

use crate::control::audit::OwnedAuditEntry;
use crate::control::auth::{
    authenticate_bearer, resolve_user_token_with_id, CachedToken, Principal,
};
use crate::control::tenants::{check_tenant_access, resolve_tenant, TenantAccess};
use crate::control::AppState;
use crate::fs::jail::{AppJail, EntryKind, FsAttr, OpenOpts};
use crate::machines::exec::build_actor_meta;
use crate::machines::http::resolve_machine_access;
use crate::machines::leases::check_lease_conflict;
use crate::machines::MachineApiError;

const MAX_IO_CHUNK: usize = 1024 * 1024;
const HANDLE_IDLE_TTL: Duration = Duration::from_secs(600);

struct OpenHandle {
    token_id: Uuid,
    tenant_id: Uuid,
    writable: bool,
    dev_ino: (u64, u64),
    file: Arc<File>,
    last_used: Instant,
}

#[derive(Default)]
struct LockEntry {
    shared: HashSet<u64>,
    exclusive: Option<u64>,
}

#[derive(Default)]
struct HandleInner {
    handles: HashMap<u64, OpenHandle>,
    locks: HashMap<(u64, u64), LockEntry>,
}

#[derive(Clone)]
pub struct FsHandleManager {
    inner: Arc<Mutex<HandleInner>>,
    next_id: Arc<AtomicU64>,
}

impl FsHandleManager {
    pub fn spawn() -> Self {
        let mgr = Self {
            inner: Arc::new(Mutex::new(HandleInner::default())),
            next_id: Arc::new(AtomicU64::new(1)),
        };
        let bg = mgr.inner.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(60));
            loop {
                tick.tick().await;
                let now = Instant::now();
                let mut guard = bg.lock().unwrap();
                let expired: Vec<(u64, (u64, u64))> = guard
                    .handles
                    .iter()
                    .filter(|(_, h)| now.duration_since(h.last_used) > HANDLE_IDLE_TTL)
                    .map(|(id, h)| (*id, h.dev_ino))
                    .collect();
                for (id, dev_ino) in expired {
                    guard.handles.remove(&id);
                    release_lock_locked(&mut guard.locks, dev_ino, id);
                }
            }
        });
        mgr
    }

    pub fn insert(
        &self,
        token_id: Uuid,
        tenant_id: Uuid,
        writable: bool,
        dev_ino: (u64, u64),
        file: File,
    ) -> u64 {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let mut guard = self.inner.lock().unwrap();
        guard.handles.insert(
            id,
            OpenHandle {
                token_id,
                tenant_id,
                writable,
                dev_ino,
                file: Arc::new(file),
                last_used: Instant::now(),
            },
        );
        id
    }

    pub fn get(
        &self,
        handle_id: u64,
        token_id: Uuid,
        tenant_id: Uuid,
        require_write: bool,
    ) -> Result<(Arc<File>, (u64, u64)), Status> {
        let mut guard = self.inner.lock().unwrap();
        let h = guard
            .handles
            .get_mut(&handle_id)
            .ok_or_else(|| errno_status(libc::EBADF, "invalid file handle"))?;
        if h.token_id != token_id || h.tenant_id != tenant_id {
            return Err(errno_status(
                libc::EACCES,
                "handle belongs to another token",
            ));
        }
        if require_write && !h.writable {
            return Err(errno_status(libc::EBADF, "handle not opened for writing"));
        }
        h.last_used = Instant::now();
        Ok((h.file.clone(), h.dev_ino))
    }

    pub fn remove(&self, handle_id: u64, token_id: Uuid, tenant_id: Uuid) -> Result<(), Status> {
        let mut guard = self.inner.lock().unwrap();
        let Some(h) = guard.handles.get(&handle_id) else {
            return Ok(());
        };
        if h.token_id != token_id || h.tenant_id != tenant_id {
            return Err(errno_status(
                libc::EACCES,
                "handle belongs to another token",
            ));
        }
        let dev_ino = h.dev_ino;
        guard.handles.remove(&handle_id);
        release_lock_locked(&mut guard.locks, dev_ino, handle_id);
        Ok(())
    }

    pub fn flock(
        &self,
        handle_id: u64,
        token_id: Uuid,
        tenant_id: Uuid,
        op: LockOp,
    ) -> Result<(), Status> {
        let mut guard = self.inner.lock().unwrap();
        let Some(h) = guard.handles.get_mut(&handle_id) else {
            return Err(errno_status(libc::EBADF, "invalid file handle"));
        };
        if h.token_id != token_id || h.tenant_id != tenant_id {
            return Err(errno_status(
                libc::EACCES,
                "handle belongs to another token",
            ));
        }
        h.last_used = Instant::now();
        let dev_ino = h.dev_ino;
        match op {
            LockOp::Unlock => {
                release_lock_locked(&mut guard.locks, dev_ino, handle_id);
                Ok(())
            }
            LockOp::Shared => {
                let entry = guard.locks.entry(dev_ino).or_default();
                if let Some(owner) = entry.exclusive {
                    if owner != handle_id {
                        return Err(errno_status(libc::EWOULDBLOCK, "file exclusively locked"));
                    }
                    entry.exclusive = None;
                }
                entry.shared.insert(handle_id);
                Ok(())
            }
            LockOp::Exclusive => {
                let entry = guard.locks.entry(dev_ino).or_default();
                if let Some(owner) = entry.exclusive {
                    if owner != handle_id {
                        return Err(errno_status(libc::EWOULDBLOCK, "file exclusively locked"));
                    }
                }
                if entry.shared.iter().any(|&id| id != handle_id) {
                    return Err(errno_status(libc::EWOULDBLOCK, "file shared locked"));
                }
                entry.shared.remove(&handle_id);
                entry.exclusive = Some(handle_id);
                Ok(())
            }
            LockOp::Unspecified => Err(errno_status(libc::EINVAL, "invalid lock op")),
        }
    }

    pub fn revoke_token(&self, token_id: Uuid) {
        let mut guard = self.inner.lock().unwrap();
        let doomed: Vec<(u64, (u64, u64))> = guard
            .handles
            .iter()
            .filter(|(_, h)| h.token_id == token_id)
            .map(|(id, h)| (*id, h.dev_ino))
            .collect();
        for (id, dev_ino) in doomed {
            guard.handles.remove(&id);
            release_lock_locked(&mut guard.locks, dev_ino, id);
        }
    }
}

fn release_lock_locked(
    locks: &mut HashMap<(u64, u64), LockEntry>,
    dev_ino: (u64, u64),
    handle_id: u64,
) {
    if let Some(entry) = locks.get_mut(&dev_ino) {
        entry.shared.remove(&handle_id);
        if entry.exclusive == Some(handle_id) {
            entry.exclusive = None;
        }
        if entry.shared.is_empty() && entry.exclusive.is_none() {
            locks.remove(&dev_ino);
        }
    }
}

pub struct FsGrpcService {
    state: AppState,
}

impl FsGrpcService {
    pub fn new(state: AppState) -> Self {
        Self { state }
    }

    async fn auth<T>(
        &self,
        req: &Request<T>,
        require_write: bool,
    ) -> Result<(CachedToken, TenantUid), Status> {
        let raw = req
            .metadata()
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| Status::unauthenticated("missing authorization metadata"))?;
        let bearer = raw
            .strip_prefix("Bearer ")
            .ok_or_else(|| Status::unauthenticated("expected Bearer token"))?
            .trim();
        let (principal, pat_id) = if bearer.starts_with("brv_pat_") {
            let (p, id) = resolve_user_token_with_id(&self.state, bearer)
                .await
                .map_err(|e| Status::unauthenticated(e.to_string()))?;
            (p, Some(id))
        } else {
            let p = authenticate_bearer(&self.state, bearer)
                .await
                .map_err(|e| Status::unauthenticated(e.to_string()))?;
            (p, None)
        };

        match principal {
            Principal::Token(tok) => {
                let needed = if require_write {
                    Capability::FsWrite
                } else {
                    Capability::FsRead
                };
                if !has_capability(&tok.capabilities, needed) {
                    return Err(errno_status(
                        libc::EACCES,
                        &format!("{needed} capability required"),
                    ));
                }

                let tenant = resolve_tenant(&self.state.control_pool, &tok.tenant_id.to_string())
                    .await
                    .map_err(|e| Status::internal(e.to_string()))?;
                let tenant_uid =
                    TenantUid::parse(&tenant.uid).map_err(|e| Status::internal(e.to_string()))?;
                Ok((tok, tenant_uid))
            }
            Principal::User { .. } | Principal::RootAdmin { .. } => {
                let tenant_ident = req
                    .metadata()
                    .get("x-brevity-tenant")
                    .and_then(|v| v.to_str().ok())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        Status::invalid_argument(
                            "x-brevity-tenant metadata required for user token",
                        )
                    })?;
                let tenant = resolve_tenant(&self.state.control_pool, tenant_ident)
                    .await
                    .map_err(|e| Status::not_found(e.to_string()))?;
                let access = if require_write {
                    TenantAccess::MemberWrite
                } else {
                    TenantAccess::Read
                };
                check_tenant_access(&self.state.control_pool, &principal, &tenant, access)
                    .await
                    .map_err(|e| errno_status(libc::EACCES, &e.to_string()))?;
                let tenant_uid =
                    TenantUid::parse(&tenant.uid).map_err(|e| Status::internal(e.to_string()))?;
                let actor = match &principal {
                    Principal::User { email, .. } => format!("user:{email}"),
                    Principal::RootAdmin { .. } => "root_admin".to_owned(),
                    Principal::Token(_) => unreachable!(),
                };
                let tok = CachedToken {
                    id: pat_id
                        .or_else(|| principal.user_id())
                        .unwrap_or_else(Uuid::nil),
                    tenant_id: tenant.id,
                    user_id: principal.user_id(),
                    agent_id: actor,
                    app_scopes: AppScope::All,
                    machine_scopes: MachineScope::All,
                    capabilities: vec![
                        Capability::FsRead,
                        Capability::FsWrite,
                        Capability::MachineFsRead,
                        Capability::MachineFsWrite,
                    ],
                    expires_at: None,
                };
                Ok((tok, tenant_uid))
            }
        }
    }

    async fn ensure_app_permitted(&self, tok: &CachedToken, app: &AppSlug) -> Result<(), Status> {
        if !tok.app_scopes.allows(app) {
            return Err(errno_status(libc::EACCES, "app not in token scope"));
        }
        let exists: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM apps WHERE tenant_id = $1 AND slug = $2")
                .bind(tok.tenant_id)
                .bind(app.as_str())
                .fetch_optional(&self.state.control_pool)
                .await
                .map_err(|e| Status::internal(e.to_string()))?;
        if exists.is_none() {
            return Err(errno_status(libc::ENOENT, "app not found"));
        }
        Ok(())
    }

    async fn permitted_apps(&self, tok: &CachedToken) -> Result<Vec<AppSlug>, Status> {
        let slugs: Vec<String> =
            sqlx::query_scalar("SELECT slug FROM apps WHERE tenant_id = $1 ORDER BY slug ASC")
                .bind(tok.tenant_id)
                .fetch_all(&self.state.control_pool)
                .await
                .map_err(|e| Status::internal(e.to_string()))?;
        let mut out = Vec::new();
        for s in slugs {
            if let Ok(app) = AppSlug::parse(&s) {
                if tok.app_scopes.allows(&app) {
                    out.push(app);
                }
            }
        }
        Ok(out)
    }

    async fn relay_machine_fs<T>(
        &self,
        request: &Request<T>,
        machine_slug: &str,
        require_write: bool,
        op: fs_op_request::Op,
        audit_info: Option<(&str, String)>,
    ) -> Result<fs_op_response::Reply, Status> {
        let start = Instant::now();
        let raw = request
            .metadata()
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| Status::unauthenticated("missing authorization metadata"))?;
        let bearer = raw
            .strip_prefix("Bearer ")
            .ok_or_else(|| Status::unauthenticated("expected Bearer token"))?
            .trim();
        let (principal, pat_id) = if bearer.starts_with("brv_pat_") {
            let (p, id) = resolve_user_token_with_id(&self.state, bearer)
                .await
                .map_err(|e| Status::unauthenticated(e.to_string()))?;
            (p, Some(id))
        } else {
            let p = authenticate_bearer(&self.state, bearer)
                .await
                .map_err(|e| Status::unauthenticated(e.to_string()))?;
            (p, None)
        };
        let tenant_hdr = request
            .metadata()
            .get("x-brevity-tenant")
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let cap = if require_write {
            Capability::MachineFsWrite
        } else {
            Capability::MachineFsRead
        };
        let (tenant, machine) =
            resolve_machine_access(&self.state, &principal, tenant_hdr, machine_slug, cap)
                .await
                .map_err(machine_err_to_status)?;

        if require_write {
            check_lease_conflict(&self.state.control_pool, machine.id, &principal, "fs")
                .await
                .map_err(machine_err_to_status)?;
        }

        let Some(session) = self.state.machines.get(machine.id) else {
            return Err(errno_status(libc::EHOSTUNREACH, "machine is offline"));
        };

        let actor = build_actor_meta(tenant.id, &principal);
        let resp = self
            .state
            .machines
            .call_unary(
                &session,
                actor,
                unary_request::Payload::FsOp(FsOpRequest { op: Some(op) }),
                Duration::from_secs(30),
            )
            .await
            .map_err(|e| errno_status(libc::EIO, &e.to_string()))?;

        let reply = match resp.result {
            Some(unary_response::Result::FsReply(r)) => r
                .reply
                .ok_or_else(|| errno_status(libc::EIO, "empty machine fs reply"))?,
            Some(unary_response::Result::Error(err)) => {
                let code = if err.errno != 0 { err.errno } else { libc::EIO };
                return Err(errno_status(code, &err.message));
            }
            _ => return Err(errno_status(libc::EIO, "unexpected machine fs reply")),
        };

        if let Some((action, res_path)) = audit_info {
            self.state.audit_batcher.enqueue(OwnedAuditEntry {
                tenant_id: Some(tenant.id),
                user_id: principal.user_id(),
                agent_id: principal.agent_id().map(ToOwned::to_owned),
                token_id: principal.token_id().or(pat_id),
                app_slug: None,
                surface: "machine_fs",
                action: action.to_owned(),
                resource: format!("{}:{}", machine.slug, res_path),
                status_code: 0,
                latency_ms: start.elapsed().as_millis() as i32,
                meta: json!({ "transport": "fuse_grpc" }),
            });
        }
        Ok(reply)
    }

    fn audit(
        &self,
        tok: &CachedToken,
        app: &AppSlug,
        action: &str,
        resource: &str,
        start: Instant,
    ) {
        self.state.audit_batcher.enqueue(OwnedAuditEntry {
            tenant_id: Some(tok.tenant_id),
            user_id: tok.user_id,
            agent_id: Some(tok.agent_id.clone()),
            token_id: (!tok.id.is_nil()).then_some(tok.id),
            app_slug: Some(app.as_str().to_owned()),
            surface: "fs_grpc",
            action: action.to_owned(),
            resource: resource.to_owned(),
            status_code: 0,
            latency_ms: start.elapsed().as_millis() as i32,
            meta: json!({}),
        });
    }
}

#[tonic::async_trait]
impl FsService for FsGrpcService {
    async fn lookup(
        &self,
        request: Request<LookupRequest>,
    ) -> Result<Response<AttrResponse>, Status> {
        if let Some(m) = machine_header(&request) {
            let req_body = request.get_ref().clone();
            return match self
                .relay_machine_fs(
                    &request,
                    &m,
                    false,
                    fs_op_request::Op::Lookup(req_body),
                    None,
                )
                .await?
            {
                fs_op_response::Reply::Attr(a) => Ok(Response::new(a)),
                _ => Err(errno_status(libc::EIO, "unexpected lookup reply")),
            };
        }
        let (tok, tid) = self.auth(&request, false).await?;
        let req = request.into_inner();
        let joined = join_virtual_path(&req.parent, &req.name);
        let attr = self.getattr_inner(&tok, &tid, &joined).await?;
        Ok(Response::new(AttrResponse { attr: Some(attr) }))
    }

    async fn get_attr(
        &self,
        request: Request<PathRequest>,
    ) -> Result<Response<AttrResponse>, Status> {
        if let Some(m) = machine_header(&request) {
            let req_body = request.get_ref().clone();
            return match self
                .relay_machine_fs(
                    &request,
                    &m,
                    false,
                    fs_op_request::Op::GetAttr(req_body),
                    None,
                )
                .await?
            {
                fs_op_response::Reply::Attr(a) => Ok(Response::new(a)),
                _ => Err(errno_status(libc::EIO, "unexpected getattr reply")),
            };
        }
        let (tok, tid) = self.auth(&request, false).await?;
        let req = request.into_inner();
        let attr = self.getattr_inner(&tok, &tid, &req.path).await?;
        Ok(Response::new(AttrResponse { attr: Some(attr) }))
    }

    async fn set_attr(
        &self,
        request: Request<SetAttrRequest>,
    ) -> Result<Response<AttrResponse>, Status> {
        if let Some(m) = machine_header(&request) {
            let req_body = request.get_ref().clone();
            let p = req_body.path.clone();
            return match self
                .relay_machine_fs(
                    &request,
                    &m,
                    true,
                    fs_op_request::Op::SetAttr(req_body),
                    Some(("setattr", p)),
                )
                .await?
            {
                fs_op_response::Reply::Attr(a) => Ok(Response::new(a)),
                _ => Err(errno_status(libc::EIO, "unexpected setattr reply")),
            };
        }
        let start = Instant::now();
        let (tok, tid) = self.auth(&request, true).await?;
        let req = request.into_inner();
        let (app, rel) = match parse_virtual_path(&req.path)? {
            VirtualTarget::TenantRoot => {
                return Err(errno_status(libc::EROFS, "tenant root is read-only"))
            }
            VirtualTarget::AppPath { app, rel } => (app, rel),
        };
        self.ensure_app_permitted(&tok, &app).await?;
        let jail = AppJail::open(&self.state.config.fs_root, &tid, &app).map_err(io_to_status)?;
        let atime = req.atime_sec.map(|s| (s, req.atime_nsec.unwrap_or(0)));
        let mtime = req.mtime_sec.map(|s| (s, req.mtime_nsec.unwrap_or(0)));
        let attr = jail
            .setattr(&rel, req.size, req.mode, atime, mtime)
            .map_err(io_to_status)?;
        self.audit(&tok, &app, "setattr", &rel, start);
        Ok(Response::new(AttrResponse {
            attr: Some(to_proto_attr(&attr)),
        }))
    }

    async fn read_dir_plus(
        &self,
        request: Request<ReadDirRequest>,
    ) -> Result<Response<ReadDirResponse>, Status> {
        if let Some(m) = machine_header(&request) {
            let req_body = request.get_ref().clone();
            return match self
                .relay_machine_fs(
                    &request,
                    &m,
                    false,
                    fs_op_request::Op::ReadDirPlus(req_body),
                    None,
                )
                .await?
            {
                fs_op_response::Reply::ReadDir(r) => Ok(Response::new(r)),
                _ => Err(errno_status(libc::EIO, "unexpected readdir reply")),
            };
        }
        let (tok, tid) = self.auth(&request, false).await?;
        let req = request.into_inner();
        match parse_virtual_path(&req.path)? {
            VirtualTarget::TenantRoot => {
                let apps = self.permitted_apps(&tok).await?;
                let mut entries = Vec::with_capacity(apps.len());
                for app in apps {
                    let jail = AppJail::open(&self.state.config.fs_root, &tid, &app)
                        .map_err(io_to_status)?;
                    let attr = jail.getattr("").map_err(io_to_status)?;
                    entries.push(DirEntry {
                        name: app.as_str().to_owned(),
                        attr: Some(to_proto_attr(&attr)),
                    });
                }
                Ok(Response::new(ReadDirResponse { entries }))
            }
            VirtualTarget::AppPath { app, rel } => {
                self.ensure_app_permitted(&tok, &app).await?;
                let jail =
                    AppJail::open(&self.state.config.fs_root, &tid, &app).map_err(io_to_status)?;
                let raw = jail.readdir_plus(&rel).map_err(io_to_status)?;
                let entries = raw
                    .into_iter()
                    .map(|(name, attr)| DirEntry {
                        name,
                        attr: Some(to_proto_attr(&attr)),
                    })
                    .collect();
                Ok(Response::new(ReadDirResponse { entries }))
            }
        }
    }

    async fn mkdir(
        &self,
        request: Request<MkdirRequest>,
    ) -> Result<Response<AttrResponse>, Status> {
        if let Some(m) = machine_header(&request) {
            let req_body = request.get_ref().clone();
            let p = req_body.path.clone();
            return match self
                .relay_machine_fs(
                    &request,
                    &m,
                    true,
                    fs_op_request::Op::Mkdir(req_body),
                    Some(("mkdir", p)),
                )
                .await?
            {
                fs_op_response::Reply::Attr(a) => Ok(Response::new(a)),
                _ => Err(errno_status(libc::EIO, "unexpected mkdir reply")),
            };
        }
        let start = Instant::now();
        let (tok, tid) = self.auth(&request, true).await?;
        let req = request.into_inner();
        let (app, rel) = match parse_virtual_path(&req.path)? {
            VirtualTarget::TenantRoot => {
                return Err(errno_status(libc::EROFS, "tenant root is read-only"))
            }
            VirtualTarget::AppPath { app, rel } => {
                if rel.is_empty() {
                    return Err(errno_status(
                        libc::EROFS,
                        "cannot create app directory via FS",
                    ));
                }
                (app, rel)
            }
        };
        self.ensure_app_permitted(&tok, &app).await?;
        let jail = AppJail::open(&self.state.config.fs_root, &tid, &app).map_err(io_to_status)?;
        let attr = jail.mkdir(&rel, req.mode).map_err(io_to_status)?;
        self.audit(&tok, &app, "mkdir", &rel, start);
        Ok(Response::new(AttrResponse {
            attr: Some(to_proto_attr(&attr)),
        }))
    }

    async fn rmdir(&self, request: Request<PathRequest>) -> Result<Response<Empty>, Status> {
        if let Some(m) = machine_header(&request) {
            let req_body = request.get_ref().clone();
            let p = req_body.path.clone();
            self.relay_machine_fs(
                &request,
                &m,
                true,
                fs_op_request::Op::Rmdir(req_body),
                Some(("rmdir", p)),
            )
            .await?;
            return Ok(Response::new(Empty {}));
        }
        let start = Instant::now();
        let (tok, tid) = self.auth(&request, true).await?;
        let req = request.into_inner();
        let (app, rel) = match parse_virtual_path(&req.path)? {
            VirtualTarget::TenantRoot => {
                return Err(errno_status(libc::EROFS, "tenant root is read-only"))
            }
            VirtualTarget::AppPath { app, rel } => {
                if rel.is_empty() {
                    return Err(errno_status(
                        libc::EROFS,
                        "cannot remove app directory via FS",
                    ));
                }
                (app, rel)
            }
        };
        self.ensure_app_permitted(&tok, &app).await?;
        let jail = AppJail::open(&self.state.config.fs_root, &tid, &app).map_err(io_to_status)?;
        jail.rmdir(&rel).map_err(io_to_status)?;
        self.audit(&tok, &app, "rmdir", &rel, start);
        Ok(Response::new(Empty {}))
    }

    async fn unlink(&self, request: Request<PathRequest>) -> Result<Response<Empty>, Status> {
        if let Some(m) = machine_header(&request) {
            let req_body = request.get_ref().clone();
            let p = req_body.path.clone();
            self.relay_machine_fs(
                &request,
                &m,
                true,
                fs_op_request::Op::Unlink(req_body),
                Some(("unlink", p)),
            )
            .await?;
            return Ok(Response::new(Empty {}));
        }
        let start = Instant::now();
        let (tok, tid) = self.auth(&request, true).await?;
        let req = request.into_inner();
        let (app, rel) = match parse_virtual_path(&req.path)? {
            VirtualTarget::TenantRoot => {
                return Err(errno_status(libc::EROFS, "tenant root is read-only"))
            }
            VirtualTarget::AppPath { app, rel } => {
                if rel.is_empty() {
                    return Err(errno_status(libc::EROFS, "cannot unlink app directory"));
                }
                (app, rel)
            }
        };
        self.ensure_app_permitted(&tok, &app).await?;
        let jail = AppJail::open(&self.state.config.fs_root, &tid, &app).map_err(io_to_status)?;
        jail.unlink(&rel).map_err(io_to_status)?;
        self.audit(&tok, &app, "unlink", &rel, start);
        Ok(Response::new(Empty {}))
    }

    async fn rename(&self, request: Request<RenameRequest>) -> Result<Response<Empty>, Status> {
        if let Some(m) = machine_header(&request) {
            let req_body = request.get_ref().clone();
            let label = format!("{}->{}", req_body.old_path, req_body.new_path);
            self.relay_machine_fs(
                &request,
                &m,
                true,
                fs_op_request::Op::Rename(req_body),
                Some(("rename", label)),
            )
            .await?;
            return Ok(Response::new(Empty {}));
        }
        let start = Instant::now();
        let (tok, tid) = self.auth(&request, true).await?;
        let req = request.into_inner();
        let (old_app, old_rel) = match parse_virtual_path(&req.old_path)? {
            VirtualTarget::TenantRoot => {
                return Err(errno_status(libc::EROFS, "tenant root is read-only"))
            }
            VirtualTarget::AppPath { app, rel } if !rel.is_empty() => (app, rel),
            _ => return Err(errno_status(libc::EROFS, "cannot rename app root")),
        };
        let (new_app, new_rel) = match parse_virtual_path(&req.new_path)? {
            VirtualTarget::TenantRoot => {
                return Err(errno_status(libc::EROFS, "tenant root is read-only"))
            }
            VirtualTarget::AppPath { app, rel } if !rel.is_empty() => (app, rel),
            _ => return Err(errno_status(libc::EROFS, "cannot rename onto app root")),
        };
        if old_app != new_app {
            return Err(errno_status(libc::EXDEV, "cross-app rename not supported"));
        }
        self.ensure_app_permitted(&tok, &old_app).await?;
        let jail =
            AppJail::open(&self.state.config.fs_root, &tid, &old_app).map_err(io_to_status)?;
        jail.rename(&old_rel, &new_rel).map_err(io_to_status)?;
        self.audit(
            &tok,
            &old_app,
            "rename",
            &format!("{old_rel}->{new_rel}"),
            start,
        );
        Ok(Response::new(Empty {}))
    }

    async fn symlink(
        &self,
        request: Request<SymlinkRequest>,
    ) -> Result<Response<AttrResponse>, Status> {
        if let Some(m) = machine_header(&request) {
            let req_body = request.get_ref().clone();
            let p = req_body.link_path.clone();
            return match self
                .relay_machine_fs(
                    &request,
                    &m,
                    true,
                    fs_op_request::Op::Symlink(req_body),
                    Some(("symlink", p)),
                )
                .await?
            {
                fs_op_response::Reply::Attr(a) => Ok(Response::new(a)),
                _ => Err(errno_status(libc::EIO, "unexpected symlink reply")),
            };
        }
        let start = Instant::now();
        let (tok, tid) = self.auth(&request, true).await?;
        let req = request.into_inner();
        let (app, rel) = match parse_virtual_path(&req.link_path)? {
            VirtualTarget::TenantRoot => {
                return Err(errno_status(libc::EROFS, "tenant root is read-only"))
            }
            VirtualTarget::AppPath { app, rel } if !rel.is_empty() => (app, rel),
            _ => {
                return Err(errno_status(
                    libc::EROFS,
                    "cannot create symlink at app root",
                ))
            }
        };
        self.ensure_app_permitted(&tok, &app).await?;
        let jail = AppJail::open(&self.state.config.fs_root, &tid, &app).map_err(io_to_status)?;
        let attr = jail.symlink(&rel, &req.target).map_err(io_to_status)?;
        self.audit(&tok, &app, "symlink", &rel, start);
        Ok(Response::new(AttrResponse {
            attr: Some(to_proto_attr(&attr)),
        }))
    }

    async fn readlink(
        &self,
        request: Request<PathRequest>,
    ) -> Result<Response<ReadlinkResponse>, Status> {
        if let Some(m) = machine_header(&request) {
            let req_body = request.get_ref().clone();
            return match self
                .relay_machine_fs(
                    &request,
                    &m,
                    false,
                    fs_op_request::Op::Readlink(req_body),
                    None,
                )
                .await?
            {
                fs_op_response::Reply::Readlink(r) => Ok(Response::new(r)),
                _ => Err(errno_status(libc::EIO, "unexpected readlink reply")),
            };
        }
        let (tok, tid) = self.auth(&request, false).await?;
        let req = request.into_inner();
        let (app, rel) = match parse_virtual_path(&req.path)? {
            VirtualTarget::TenantRoot => {
                return Err(errno_status(libc::EINVAL, "tenant root is not a symlink"))
            }
            VirtualTarget::AppPath { app, rel } if !rel.is_empty() => (app, rel),
            _ => return Err(errno_status(libc::EINVAL, "app root is not a symlink")),
        };
        self.ensure_app_permitted(&tok, &app).await?;
        let jail = AppJail::open(&self.state.config.fs_root, &tid, &app).map_err(io_to_status)?;
        let target = jail.readlink(&rel).map_err(io_to_status)?;
        Ok(Response::new(ReadlinkResponse { target }))
    }

    async fn stat_fs(
        &self,
        request: Request<StatFsRequest>,
    ) -> Result<Response<StatFsResponse>, Status> {
        if let Some(m) = machine_header(&request) {
            let req_body = request.get_ref().clone();
            return match self
                .relay_machine_fs(
                    &request,
                    &m,
                    false,
                    fs_op_request::Op::StatFs(req_body),
                    None,
                )
                .await?
            {
                fs_op_response::Reply::StatFs(r) => Ok(Response::new(r)),
                _ => Err(errno_status(libc::EIO, "unexpected statfs reply")),
            };
        }
        let (tok, tid) = self.auth(&request, false).await?;
        let req = request.into_inner();
        let app = match parse_virtual_path(&req.path)? {
            VirtualTarget::AppPath { app, .. } => {
                self.ensure_app_permitted(&tok, &app).await?;
                Some(app)
            }
            VirtualTarget::TenantRoot => self.permitted_apps(&tok).await?.into_iter().next(),
        };
        if let Some(app) = app {
            let jail =
                AppJail::open(&self.state.config.fs_root, &tid, &app).map_err(io_to_status)?;
            let info = jail.statfs().map_err(io_to_status)?;
            return Ok(Response::new(StatFsResponse {
                blocks: info.blocks,
                bfree: info.bfree,
                bavail: info.bavail,
                files: info.files,
                ffree: info.ffree,
                bsize: info.bsize,
                namelen: info.namelen,
                frsize: info.frsize,
            }));
        }
        Ok(Response::new(StatFsResponse {
            blocks: 1_000_000,
            bfree: 1_000_000,
            bavail: 1_000_000,
            files: 1_000_000,
            ffree: 1_000_000,
            bsize: 4096,
            namelen: 255,
            frsize: 4096,
        }))
    }

    async fn open(&self, request: Request<OpenRequest>) -> Result<Response<OpenResponse>, Status> {
        if let Some(m) = machine_header(&request) {
            let req_body = request.get_ref().clone();
            let needs_write =
                req_body.write || req_body.create || req_body.truncate || req_body.append;
            let audit = if needs_write {
                Some(("open_write", req_body.path.clone()))
            } else {
                None
            };
            return match self
                .relay_machine_fs(
                    &request,
                    &m,
                    needs_write,
                    fs_op_request::Op::Open(req_body),
                    audit,
                )
                .await?
            {
                fs_op_response::Reply::Open(r) => Ok(Response::new(r)),
                _ => Err(errno_status(libc::EIO, "unexpected open reply")),
            };
        }
        let start = Instant::now();
        let needs_write = {
            let r = request.get_ref();
            r.write || r.create || r.truncate || r.append
        };
        let (tok, tid) = self.auth(&request, needs_write).await?;
        let req = request.into_inner();
        let (app, rel) = match parse_virtual_path(&req.path)? {
            VirtualTarget::TenantRoot => {
                return Err(errno_status(libc::EISDIR, "cannot open tenant root"))
            }
            VirtualTarget::AppPath { app, rel } if !rel.is_empty() => (app, rel),
            _ => return Err(errno_status(libc::EISDIR, "cannot open app root")),
        };
        self.ensure_app_permitted(&tok, &app).await?;
        let jail = AppJail::open(&self.state.config.fs_root, &tid, &app).map_err(io_to_status)?;
        let (file, attr) = jail
            .open_file(
                &rel,
                OpenOpts {
                    read: req.read || !needs_write,
                    write: needs_write,
                    create: req.create,
                    exclusive: req.exclusive,
                    truncate: req.truncate,
                    append: req.append,
                    mode: req.mode,
                },
            )
            .map_err(io_to_status)?;
        let handle_id = self.state.fs_handles.insert(
            tok.id,
            tok.tenant_id,
            needs_write,
            (attr.dev, attr.ino),
            file,
        );
        if needs_write {
            self.audit(&tok, &app, "open_write", &rel, start);
        }
        Ok(Response::new(OpenResponse {
            handle_id,
            attr: Some(to_proto_attr(&attr)),
        }))
    }

    async fn read(&self, request: Request<ReadRequest>) -> Result<Response<ReadResponse>, Status> {
        if let Some(m) = machine_header(&request) {
            let req_body = *request.get_ref();
            return match self
                .relay_machine_fs(&request, &m, false, fs_op_request::Op::Read(req_body), None)
                .await?
            {
                fs_op_response::Reply::Read(r) => Ok(Response::new(r)),
                _ => Err(errno_status(libc::EIO, "unexpected read reply")),
            };
        }
        let (tok, _) = self.auth(&request, false).await?;
        let req = request.into_inner();
        let (file, _) = self
            .state
            .fs_handles
            .get(req.handle_id, tok.id, tok.tenant_id, false)?;
        let len = (req.size as usize).min(MAX_IO_CHUNK);
        let mut buf = vec![0u8; len];
        let n = file.read_at(&mut buf, req.offset).map_err(io_to_status)?;
        buf.truncate(n);
        Ok(Response::new(ReadResponse { data: buf }))
    }

    async fn write(
        &self,
        request: Request<WriteRequest>,
    ) -> Result<Response<WriteResponse>, Status> {
        if let Some(m) = machine_header(&request) {
            let req_body = request.get_ref().clone();
            return match self
                .relay_machine_fs(&request, &m, true, fs_op_request::Op::Write(req_body), None)
                .await?
            {
                fs_op_response::Reply::Write(r) => Ok(Response::new(r)),
                _ => Err(errno_status(libc::EIO, "unexpected write reply")),
            };
        }
        let (tok, _) = self.auth(&request, true).await?;
        let req = request.into_inner();
        if req.data.len() > MAX_IO_CHUNK {
            return Err(errno_status(libc::EMSGSIZE, "write chunk exceeds 1 MiB"));
        }
        let (file, _) = self
            .state
            .fs_handles
            .get(req.handle_id, tok.id, tok.tenant_id, true)?;
        let n = file.write_at(&req.data, req.offset).map_err(io_to_status)?;
        Ok(Response::new(WriteResponse { written: n as u32 }))
    }

    async fn flush(&self, request: Request<HandleRequest>) -> Result<Response<Empty>, Status> {
        if let Some(m) = machine_header(&request) {
            let req_body = *request.get_ref();
            self.relay_machine_fs(
                &request,
                &m,
                false,
                fs_op_request::Op::Flush(req_body),
                None,
            )
            .await?;
            return Ok(Response::new(Empty {}));
        }
        let (tok, _) = self.auth(&request, false).await?;
        let req = request.into_inner();
        let (file, _) = self
            .state
            .fs_handles
            .get(req.handle_id, tok.id, tok.tenant_id, false)?;
        let _ = file.sync_data();
        Ok(Response::new(Empty {}))
    }

    async fn fsync(&self, request: Request<FsyncRequest>) -> Result<Response<Empty>, Status> {
        if let Some(m) = machine_header(&request) {
            let req_body = *request.get_ref();
            self.relay_machine_fs(
                &request,
                &m,
                false,
                fs_op_request::Op::Fsync(req_body),
                None,
            )
            .await?;
            return Ok(Response::new(Empty {}));
        }
        let (tok, _) = self.auth(&request, false).await?;
        let req = request.into_inner();
        let (file, _) = self
            .state
            .fs_handles
            .get(req.handle_id, tok.id, tok.tenant_id, false)?;
        if req.datasync {
            file.sync_data().map_err(io_to_status)?;
        } else {
            file.sync_all().map_err(io_to_status)?;
        }
        Ok(Response::new(Empty {}))
    }

    async fn release(&self, request: Request<HandleRequest>) -> Result<Response<Empty>, Status> {
        if let Some(m) = machine_header(&request) {
            let req_body = *request.get_ref();
            self.relay_machine_fs(
                &request,
                &m,
                false,
                fs_op_request::Op::Release(req_body),
                None,
            )
            .await?;
            return Ok(Response::new(Empty {}));
        }
        let (tok, _) = self.auth(&request, false).await?;
        let req = request.into_inner();
        self.state
            .fs_handles
            .remove(req.handle_id, tok.id, tok.tenant_id)?;
        Ok(Response::new(Empty {}))
    }

    async fn flock(&self, request: Request<FlockRequest>) -> Result<Response<Empty>, Status> {
        if let Some(m) = machine_header(&request) {
            let req_body = *request.get_ref();
            self.relay_machine_fs(
                &request,
                &m,
                false,
                fs_op_request::Op::Flock(req_body),
                None,
            )
            .await?;
            return Ok(Response::new(Empty {}));
        }
        let (tok, _) = self.auth(&request, false).await?;
        let req = request.into_inner();
        let op = LockOp::try_from(req.op).unwrap_or(LockOp::Unspecified);
        self.state
            .fs_handles
            .flock(req.handle_id, tok.id, tok.tenant_id, op)?;
        Ok(Response::new(Empty {}))
    }
}

impl FsGrpcService {
    async fn getattr_inner(
        &self,
        tok: &CachedToken,
        tid: &TenantUid,
        path: &str,
    ) -> Result<FileAttr, Status> {
        match parse_virtual_path(path)? {
            VirtualTarget::TenantRoot => Ok(virtual_root_attr()),
            VirtualTarget::AppPath { app, rel } => {
                self.ensure_app_permitted(tok, &app).await?;
                let jail =
                    AppJail::open(&self.state.config.fs_root, tid, &app).map_err(io_to_status)?;
                let attr = jail.getattr(&rel).map_err(io_to_status)?;
                Ok(to_proto_attr(&attr))
            }
        }
    }
}

enum VirtualTarget {
    TenantRoot,
    AppPath { app: AppSlug, rel: String },
}

fn parse_virtual_path(raw: &str) -> Result<VirtualTarget, Status> {
    let trimmed = raw.trim_matches('/');
    if trimmed.is_empty() {
        return Ok(VirtualTarget::TenantRoot);
    }
    let (first, rest) = match trimmed.split_once('/') {
        Some((a, b)) => (a, b),
        None => (trimmed, ""),
    };
    let app = AppSlug::parse(first).map_err(|_| errno_status(libc::ENOENT, "invalid app path"))?;
    Ok(VirtualTarget::AppPath {
        app,
        rel: rest.to_owned(),
    })
}

fn join_virtual_path(parent: &str, name: &str) -> String {
    let p = parent.trim_matches('/');
    let n = name.trim_matches('/');
    if p.is_empty() {
        n.to_owned()
    } else if n.is_empty() {
        p.to_owned()
    } else {
        format!("{p}/{n}")
    }
}

fn virtual_root_attr() -> FileAttr {
    FileAttr {
        ino: 1,
        kind: FileKind::Dir as i32,
        size: 4096,
        blocks: 8,
        atime_sec: 0,
        atime_nsec: 0,
        mtime_sec: 0,
        mtime_nsec: 0,
        ctime_sec: 0,
        ctime_nsec: 0,
        mode: 0o555,
        nlink: 2,
        uid: 0,
        gid: 0,
    }
}

fn to_proto_attr(a: &FsAttr) -> FileAttr {
    let kind = match a.kind {
        EntryKind::File => FileKind::File as i32,
        EntryKind::Dir => FileKind::Dir as i32,
        EntryKind::Symlink => FileKind::Symlink as i32,
    };
    FileAttr {
        ino: a.ino,
        kind,
        size: a.size,
        blocks: a.blocks,
        atime_sec: a.atime_sec,
        atime_nsec: a.atime_nsec,
        mtime_sec: a.mtime_sec,
        mtime_nsec: a.mtime_nsec,
        ctime_sec: a.ctime_sec,
        ctime_nsec: a.ctime_nsec,
        mode: a.mode,
        nlink: a.nlink,
        uid: a.uid,
        gid: a.gid,
    }
}

fn io_to_status(err: io::Error) -> Status {
    let code = err.raw_os_error().unwrap_or(libc::EIO);
    errno_status(code, &err.to_string())
}

fn machine_header<T>(req: &Request<T>) -> Option<String> {
    req.metadata()
        .get("x-brevity-machine")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

fn machine_err_to_status(err: MachineApiError) -> Status {
    match err {
        MachineApiError::Offline { machine, .. } => errno_status(
            libc::EHOSTUNREACH,
            &format!("machine '{machine}' is offline"),
        ),
        MachineApiError::Leased {
            surface,
            holder_agent_id,
            ..
        } => errno_status(
            libc::EBUSY,
            &format!("machine surface '{surface}' leased by '{holder_agent_id}'"),
        ),
        MachineApiError::Rpc {
            status, message, ..
        } => match status.as_u16() {
            401 | 403 => errno_status(libc::EACCES, &message),
            404 => errno_status(libc::ENOENT, &message),
            400 => errno_status(libc::EINVAL, &message),
            409 => errno_status(libc::EBUSY, &message),
            503 => errno_status(libc::EHOSTUNREACH, &message),
            _ => errno_status(libc::EIO, &message),
        },
        MachineApiError::Brevity(b) => match b.status_code() {
            401 | 403 => errno_status(libc::EACCES, &b.to_string()),
            404 => errno_status(libc::ENOENT, &b.to_string()),
            400 => errno_status(libc::EINVAL, &b.to_string()),
            _ => errno_status(libc::EIO, &b.to_string()),
        },
    }
}

fn errno_status(errno: i32, msg: &str) -> Status {
    let mut status = match errno {
        libc::ENOENT => Status::not_found(msg),
        libc::EACCES | libc::EPERM => Status::permission_denied(msg),
        libc::EEXIST => Status::already_exists(msg),
        libc::EINVAL | libc::EISDIR | libc::ENOTDIR | libc::ELOOP => Status::invalid_argument(msg),
        libc::EROFS | libc::EXDEV | libc::ENOTEMPTY | libc::EBUSY | libc::EWOULDBLOCK => {
            Status::failed_precondition(msg)
        }
        _ => Status::internal(msg),
    };
    if let Ok(val) = MetadataValue::try_from(errno.to_string()) {
        status.metadata_mut().insert("x-brevity-errno", val);
    }
    status
}
