use std::collections::{HashMap, HashSet};
use std::ffi::{CStr, CString};
use std::fs::File;
use std::io;
use std::mem::MaybeUninit;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::fs::FileExt;
use std::path::Path;
#[cfg(target_os = "macos")]
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use brevity_core::machine_config::{FsRootConfig, MachinePolicy};
use brevity_proto::fs::{
    AttrResponse, DirEntry, Empty, FileAttr, FileKind, LockOp, ReadDirResponse, ReadResponse,
    ReadlinkResponse, StatFsResponse, WriteResponse,
};
use brevity_proto::machine::{
    fs_op_request, fs_op_response, unary_response, ActorMeta, FsOpRequest, FsOpResponse, RpcError,
    UnaryResponse,
};

const MAX_IO_CHUNK: usize = 1024 * 1024;
const HANDLE_IDLE_TTL: Duration = Duration::from_secs(600);

#[cfg(target_os = "linux")]
const RESOLVE_NO_SYMLINKS: u64 = 0x04;
#[cfg(target_os = "linux")]
const RESOLVE_BENEATH: u64 = 0x08;

#[cfg(target_os = "linux")]
#[repr(C)]
struct OpenHow {
    flags: u64,
    mode: u64,
    resolve: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EntryKind {
    File,
    Dir,
    Symlink,
}

#[derive(Debug, Clone)]
struct FsAttr {
    dev: u64,
    ino: u64,
    kind: EntryKind,
    size: u64,
    blocks: u64,
    atime_sec: i64,
    atime_nsec: u32,
    mtime_sec: i64,
    mtime_nsec: u32,
    ctime_sec: i64,
    ctime_nsec: u32,
    mode: u32,
    nlink: u32,
    uid: u32,
    gid: u32,
}

#[derive(Debug, Clone, Copy)]
struct OpenOpts {
    read: bool,
    write: bool,
    create: bool,
    exclusive: bool,
    truncate: bool,
    append: bool,
    mode: u32,
}

struct OpenHandle {
    owner_key: String,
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
pub struct MachineFsDispatcher {
    inner: Arc<Mutex<HandleInner>>,
    next_id: Arc<AtomicU64>,
}

impl Default for MachineFsDispatcher {
    fn default() -> Self {
        Self::new()
    }
}

impl MachineFsDispatcher {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(HandleInner::default())),
            next_id: Arc::new(AtomicU64::new(1)),
        }
    }

    pub fn clear_all(&self) {
        let mut guard = self.inner.lock().unwrap();
        guard.handles.clear();
        guard.locks.clear();
    }

    pub fn handle(
        &self,
        policy: &MachinePolicy,
        actor: Option<&ActorMeta>,
        stream_id: u64,
        req: FsOpRequest,
    ) -> UnaryResponse {
        let owner_key = actor_owner_key(actor);
        match self.dispatch(policy, &owner_key, req) {
            Ok(reply) => UnaryResponse {
                stream_id,
                result: Some(unary_response::Result::FsReply(reply)),
            },
            Err(err) => UnaryResponse {
                stream_id,
                result: Some(unary_response::Result::Error(err)),
            },
        }
    }

    fn dispatch(
        &self,
        policy: &MachinePolicy,
        owner_key: &str,
        req: FsOpRequest,
    ) -> Result<FsOpResponse, RpcError> {
        if !policy.fs.enabled {
            return Err(fs_err(
                403,
                "fs_disabled",
                libc::EACCES,
                "filesystem access is disabled in machine.toml",
            ));
        }
        self.evict_expired();
        let Some(op) = req.op else {
            return Err(fs_err(400, "invalid_fs_op", libc::EINVAL, "empty fs op"));
        };

        match op {
            fs_op_request::Op::Lookup(r) => {
                let joined = join_virtual(&r.parent, &r.name);
                let attr = self.getattr_path(policy, &joined)?;
                Ok(FsOpResponse {
                    reply: Some(fs_op_response::Reply::Attr(AttrResponse {
                        attr: Some(attr),
                    })),
                })
            }
            fs_op_request::Op::GetAttr(r) => {
                let attr = self.getattr_path(policy, &r.path)?;
                Ok(FsOpResponse {
                    reply: Some(fs_op_response::Reply::Attr(AttrResponse {
                        attr: Some(attr),
                    })),
                })
            }
            fs_op_request::Op::SetAttr(r) => {
                let (root, rel) = resolve_target_root(policy, &r.path, true)?;
                let jail = RootJail::open(&root.path).map_err(io_to_rpc)?;
                let atime = r.atime_sec.map(|s| (s, r.atime_nsec.unwrap_or(0)));
                let mtime = r.mtime_sec.map(|s| (s, r.mtime_nsec.unwrap_or(0)));
                let attr = jail
                    .setattr(&rel, r.size, r.mode, atime, mtime)
                    .map_err(io_to_rpc)?;
                Ok(FsOpResponse {
                    reply: Some(fs_op_response::Reply::Attr(AttrResponse {
                        attr: Some(to_proto_attr(&attr)),
                    })),
                })
            }
            fs_op_request::Op::ReadDirPlus(r) => {
                let entries = self.readdir_path(policy, &r.path)?;
                Ok(FsOpResponse {
                    reply: Some(fs_op_response::Reply::ReadDir(ReadDirResponse { entries })),
                })
            }
            fs_op_request::Op::Mkdir(r) => {
                let (root, rel) = resolve_target_root(policy, &r.path, true)?;
                if rel.is_empty() {
                    return Err(fs_err(
                        403,
                        "read_only",
                        libc::EROFS,
                        "cannot create root directory",
                    ));
                }
                let jail = RootJail::open(&root.path).map_err(io_to_rpc)?;
                let attr = jail.mkdir(&rel, r.mode).map_err(io_to_rpc)?;
                Ok(FsOpResponse {
                    reply: Some(fs_op_response::Reply::Attr(AttrResponse {
                        attr: Some(to_proto_attr(&attr)),
                    })),
                })
            }
            fs_op_request::Op::Rmdir(r) => {
                let (root, rel) = resolve_target_root(policy, &r.path, true)?;
                if rel.is_empty() {
                    return Err(fs_err(
                        403,
                        "read_only",
                        libc::EROFS,
                        "cannot remove root directory",
                    ));
                }
                let jail = RootJail::open(&root.path).map_err(io_to_rpc)?;
                jail.rmdir(&rel).map_err(io_to_rpc)?;
                Ok(FsOpResponse {
                    reply: Some(fs_op_response::Reply::Empty(Empty {})),
                })
            }
            fs_op_request::Op::Unlink(r) => {
                let (root, rel) = resolve_target_root(policy, &r.path, true)?;
                if rel.is_empty() {
                    return Err(fs_err(
                        403,
                        "read_only",
                        libc::EROFS,
                        "cannot unlink root directory",
                    ));
                }
                let jail = RootJail::open(&root.path).map_err(io_to_rpc)?;
                jail.unlink(&rel).map_err(io_to_rpc)?;
                Ok(FsOpResponse {
                    reply: Some(fs_op_response::Reply::Empty(Empty {})),
                })
            }
            fs_op_request::Op::DeleteRecursive(r) => {
                let (root, rel) = resolve_target_root(policy, &r.path, true)?;
                if rel.is_empty() {
                    return Err(fs_err(
                        403,
                        "read_only",
                        libc::EROFS,
                        "cannot recursively delete root directory",
                    ));
                }
                let jail = RootJail::open(&root.path).map_err(io_to_rpc)?;
                jail.delete_recursive(&rel).map_err(io_to_rpc)?;
                Ok(FsOpResponse {
                    reply: Some(fs_op_response::Reply::Empty(Empty {})),
                })
            }
            fs_op_request::Op::Rename(r) => {
                let (old_root, old_rel) = resolve_target_root(policy, &r.old_path, true)?;
                let (new_root, new_rel) = resolve_target_root(policy, &r.new_path, true)?;
                if old_rel.is_empty() || new_rel.is_empty() {
                    return Err(fs_err(
                        403,
                        "read_only",
                        libc::EROFS,
                        "cannot rename root directory",
                    ));
                }
                if old_root.name != new_root.name {
                    return Err(fs_err(
                        400,
                        "cross_root_rename",
                        libc::EXDEV,
                        "cross-root rename not supported",
                    ));
                }
                let jail = RootJail::open(&old_root.path).map_err(io_to_rpc)?;
                jail.rename(&old_rel, &new_rel).map_err(io_to_rpc)?;
                Ok(FsOpResponse {
                    reply: Some(fs_op_response::Reply::Empty(Empty {})),
                })
            }
            fs_op_request::Op::Symlink(r) => {
                let (root, rel) = resolve_target_root(policy, &r.link_path, true)?;
                if rel.is_empty() {
                    return Err(fs_err(
                        403,
                        "read_only",
                        libc::EROFS,
                        "cannot create symlink at root",
                    ));
                }
                let jail = RootJail::open(&root.path).map_err(io_to_rpc)?;
                let attr = jail.symlink(&rel, &r.target).map_err(io_to_rpc)?;
                Ok(FsOpResponse {
                    reply: Some(fs_op_response::Reply::Attr(AttrResponse {
                        attr: Some(to_proto_attr(&attr)),
                    })),
                })
            }
            fs_op_request::Op::Readlink(r) => {
                let (root, rel) = resolve_target_root(policy, &r.path, false)?;
                if rel.is_empty() {
                    return Err(fs_err(
                        400,
                        "not_symlink",
                        libc::EINVAL,
                        "root is not a symlink",
                    ));
                }
                let jail = RootJail::open(&root.path).map_err(io_to_rpc)?;
                let target = jail.readlink(&rel).map_err(io_to_rpc)?;
                Ok(FsOpResponse {
                    reply: Some(fs_op_response::Reply::Readlink(ReadlinkResponse { target })),
                })
            }
            fs_op_request::Op::StatFs(r) => {
                let root = match resolve_target_root(policy, &r.path, false) {
                    Ok((rt, _)) => Some(rt),
                    Err(_) => policy.fs.roots.first(),
                };
                if let Some(rt) = root {
                    let jail = RootJail::open(&rt.path).map_err(io_to_rpc)?;
                    let info = jail.statfs().map_err(io_to_rpc)?;
                    return Ok(FsOpResponse {
                        reply: Some(fs_op_response::Reply::StatFs(info)),
                    });
                }
                Ok(FsOpResponse {
                    reply: Some(fs_op_response::Reply::StatFs(StatFsResponse {
                        blocks: 1_000_000,
                        bfree: 1_000_000,
                        bavail: 1_000_000,
                        files: 1_000_000,
                        ffree: 1_000_000,
                        bsize: 4096,
                        namelen: 255,
                        frsize: 4096,
                    })),
                })
            }
            fs_op_request::Op::Open(r) => {
                let needs_write = r.write || r.create || r.truncate || r.append;
                let (root, rel) = resolve_target_root(policy, &r.path, needs_write)?;
                if rel.is_empty() {
                    return Err(fs_err(
                        400,
                        "is_dir",
                        libc::EISDIR,
                        "cannot open root directory as file",
                    ));
                }
                let jail = RootJail::open(&root.path).map_err(io_to_rpc)?;
                let (file, attr) = jail
                    .open_file(
                        &rel,
                        OpenOpts {
                            read: r.read || !needs_write,
                            write: needs_write,
                            create: r.create,
                            exclusive: r.exclusive,
                            truncate: r.truncate,
                            append: r.append,
                            mode: r.mode,
                        },
                    )
                    .map_err(io_to_rpc)?;
                let handle_id = self.insert_handle(
                    owner_key.to_owned(),
                    needs_write,
                    (attr.dev, attr.ino),
                    file,
                );
                Ok(FsOpResponse {
                    reply: Some(fs_op_response::Reply::Open(
                        brevity_proto::fs::OpenResponse {
                            handle_id,
                            attr: Some(to_proto_attr(&attr)),
                        },
                    )),
                })
            }
            fs_op_request::Op::Read(r) => {
                let (file, _) = self.get_handle(r.handle_id, owner_key, false)?;
                let len = (r.size as usize).min(MAX_IO_CHUNK);
                let mut buf = vec![0u8; len];
                let n = file.read_at(&mut buf, r.offset).map_err(io_to_rpc)?;
                buf.truncate(n);
                Ok(FsOpResponse {
                    reply: Some(fs_op_response::Reply::Read(ReadResponse { data: buf })),
                })
            }
            fs_op_request::Op::Write(r) => {
                if r.data.len() > MAX_IO_CHUNK {
                    return Err(fs_err(
                        400,
                        "chunk_too_large",
                        libc::EMSGSIZE,
                        "write chunk exceeds 1 MiB",
                    ));
                }
                let (file, _) = self.get_handle(r.handle_id, owner_key, true)?;
                let n = file.write_at(&r.data, r.offset).map_err(io_to_rpc)?;
                Ok(FsOpResponse {
                    reply: Some(fs_op_response::Reply::Write(WriteResponse {
                        written: n as u32,
                    })),
                })
            }
            fs_op_request::Op::Flush(r) => {
                let (file, _) = self.get_handle(r.handle_id, owner_key, false)?;
                let _ = file.sync_data();
                Ok(FsOpResponse {
                    reply: Some(fs_op_response::Reply::Empty(Empty {})),
                })
            }
            fs_op_request::Op::Fsync(r) => {
                let (file, _) = self.get_handle(r.handle_id, owner_key, false)?;
                if r.datasync {
                    file.sync_data().map_err(io_to_rpc)?;
                } else {
                    file.sync_all().map_err(io_to_rpc)?;
                }
                Ok(FsOpResponse {
                    reply: Some(fs_op_response::Reply::Empty(Empty {})),
                })
            }
            fs_op_request::Op::Release(r) => {
                self.remove_handle(r.handle_id, owner_key)?;
                Ok(FsOpResponse {
                    reply: Some(fs_op_response::Reply::Empty(Empty {})),
                })
            }
            fs_op_request::Op::Flock(r) => {
                let op = LockOp::try_from(r.op).unwrap_or(LockOp::Unspecified);
                self.flock_handle(r.handle_id, owner_key, op)?;
                Ok(FsOpResponse {
                    reply: Some(fs_op_response::Reply::Empty(Empty {})),
                })
            }
        }
    }

    fn getattr_path(&self, policy: &MachinePolicy, raw_path: &str) -> Result<FileAttr, RpcError> {
        let trimmed = raw_path.trim_matches('/');
        if trimmed.is_empty() && !is_direct_root(policy) {
            return Ok(virtual_root_attr());
        }
        let (root, rel) = resolve_target_root(policy, raw_path, false)?;
        let jail = RootJail::open(&root.path).map_err(io_to_rpc)?;
        let attr = jail.getattr(&rel).map_err(io_to_rpc)?;
        Ok(to_proto_attr(&attr))
    }

    fn readdir_path(
        &self,
        policy: &MachinePolicy,
        raw_path: &str,
    ) -> Result<Vec<DirEntry>, RpcError> {
        let trimmed = raw_path.trim_matches('/');
        if trimmed.is_empty() && !is_direct_root(policy) {
            let mut entries = Vec::with_capacity(policy.fs.roots.len());
            for root in &policy.fs.roots {
                if let Ok(jail) = RootJail::open(&root.path) {
                    if let Ok(attr) = jail.getattr("") {
                        entries.push(DirEntry {
                            name: root.name.clone(),
                            attr: Some(to_proto_attr(&attr)),
                        });
                    }
                }
            }
            return Ok(entries);
        }
        let (root, rel) = resolve_target_root(policy, raw_path, false)?;
        let jail = RootJail::open(&root.path).map_err(io_to_rpc)?;
        let raw = jail.readdir_plus(&rel).map_err(io_to_rpc)?;
        Ok(raw
            .into_iter()
            .map(|(name, attr)| DirEntry {
                name,
                attr: Some(to_proto_attr(&attr)),
            })
            .collect())
    }

    fn evict_expired(&self) {
        let now = Instant::now();
        let mut guard = self.inner.lock().unwrap();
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

    fn insert_handle(
        &self,
        owner_key: String,
        writable: bool,
        dev_ino: (u64, u64),
        file: File,
    ) -> u64 {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let mut guard = self.inner.lock().unwrap();
        guard.handles.insert(
            id,
            OpenHandle {
                owner_key,
                writable,
                dev_ino,
                file: Arc::new(file),
                last_used: Instant::now(),
            },
        );
        id
    }

    fn get_handle(
        &self,
        handle_id: u64,
        owner_key: &str,
        require_write: bool,
    ) -> Result<(Arc<File>, (u64, u64)), RpcError> {
        let mut guard = self.inner.lock().unwrap();
        let h = guard
            .handles
            .get_mut(&handle_id)
            .ok_or_else(|| fs_err(400, "bad_handle", libc::EBADF, "invalid file handle"))?;
        if h.owner_key != owner_key {
            return Err(fs_err(
                403,
                "forbidden",
                libc::EACCES,
                "handle belongs to another caller",
            ));
        }
        if require_write && !h.writable {
            return Err(fs_err(
                403,
                "read_only",
                libc::EBADF,
                "handle not opened for writing",
            ));
        }
        h.last_used = Instant::now();
        Ok((h.file.clone(), h.dev_ino))
    }

    fn remove_handle(&self, handle_id: u64, owner_key: &str) -> Result<(), RpcError> {
        let mut guard = self.inner.lock().unwrap();
        let Some(h) = guard.handles.get(&handle_id) else {
            return Ok(());
        };
        if h.owner_key != owner_key {
            return Err(fs_err(
                403,
                "forbidden",
                libc::EACCES,
                "handle belongs to another caller",
            ));
        }
        let dev_ino = h.dev_ino;
        guard.handles.remove(&handle_id);
        release_lock_locked(&mut guard.locks, dev_ino, handle_id);
        Ok(())
    }

    fn flock_handle(&self, handle_id: u64, owner_key: &str, op: LockOp) -> Result<(), RpcError> {
        let mut guard = self.inner.lock().unwrap();
        let Some(h) = guard.handles.get_mut(&handle_id) else {
            return Err(fs_err(
                400,
                "bad_handle",
                libc::EBADF,
                "invalid file handle",
            ));
        };
        if h.owner_key != owner_key {
            return Err(fs_err(
                403,
                "forbidden",
                libc::EACCES,
                "handle belongs to another caller",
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
                        return Err(fs_err(
                            409,
                            "locked",
                            libc::EWOULDBLOCK,
                            "file exclusively locked",
                        ));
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
                        return Err(fs_err(
                            409,
                            "locked",
                            libc::EWOULDBLOCK,
                            "file exclusively locked",
                        ));
                    }
                }
                if entry.shared.iter().any(|&id| id != handle_id) {
                    return Err(fs_err(
                        409,
                        "locked",
                        libc::EWOULDBLOCK,
                        "file shared locked",
                    ));
                }
                entry.shared.remove(&handle_id);
                entry.exclusive = Some(handle_id);
                Ok(())
            }
            LockOp::Unspecified => Err(fs_err(400, "invalid", libc::EINVAL, "invalid lock op")),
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

fn actor_owner_key(actor: Option<&ActorMeta>) -> String {
    match actor {
        Some(a) if !a.token_id.is_empty() => format!("tok:{}:{}", a.tenant_id, a.token_id),
        Some(a) => format!("usr:{}:{}", a.tenant_id, a.user_id),
        None => "anon".to_owned(),
    }
}

fn is_direct_root(policy: &MachinePolicy) -> bool {
    policy.fs.roots.len() == 1
        && policy.fs.roots[0].name == "root"
        && policy.fs.roots[0].path == Path::new("/")
}

fn resolve_target_root<'a>(
    policy: &'a MachinePolicy,
    raw_path: &str,
    require_write: bool,
) -> Result<(&'a FsRootConfig, String), RpcError> {
    let trimmed = raw_path.trim_matches('/');
    let (root, rel) = if is_direct_root(policy) {
        (&policy.fs.roots[0], trimmed.to_owned())
    } else {
        if trimmed.is_empty() {
            return Err(fs_err(
                403,
                "read_only",
                libc::EROFS,
                "machine fs root is read-only",
            ));
        }
        let (first, rest) = match trimmed.split_once('/') {
            Some((a, b)) => (a, b),
            None => (trimmed, ""),
        };
        let root = policy
            .fs
            .roots
            .iter()
            .find(|r| r.name == first)
            .ok_or_else(|| {
                fs_err(
                    404,
                    "not_found",
                    libc::ENOENT,
                    &format!("fs root '{first}' not found"),
                )
            })?;
        (root, rest.to_owned())
    };
    if require_write && (policy.fs.read_only || root.read_only) {
        return Err(fs_err(
            403,
            "read_only",
            libc::EROFS,
            &format!("fs root '{}' is read-only", root.name),
        ));
    }
    Ok((root, rel))
}

fn join_virtual(parent: &str, name: &str) -> String {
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
        size: 0,
        blocks: 0,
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
    FileAttr {
        ino: a.ino,
        kind: match a.kind {
            EntryKind::File => FileKind::File as i32,
            EntryKind::Dir => FileKind::Dir as i32,
            EntryKind::Symlink => FileKind::Symlink as i32,
        },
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

struct RootJail {
    root_fd: OwnedFd,
    #[cfg(target_os = "macos")]
    root_canonical: PathBuf,
}

impl RootJail {
    fn open(root_path: &Path) -> Result<Self, io::Error> {
        let canonical = std::fs::canonicalize(root_path)?;
        let c_path = cstr_from_str(
            canonical
                .to_str()
                .ok_or_else(|| io::Error::from_raw_os_error(libc::EINVAL))?,
        )?;
        let fd = unsafe {
            libc::open(
                c_path.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            root_fd: unsafe { OwnedFd::from_raw_fd(fd) },
            #[cfg(target_os = "macos")]
            root_canonical: canonical,
        })
    }

    fn open_component(
        &self,
        dir_fd: RawFd,
        name: &str,
        flags: i32,
        mode: u32,
    ) -> Result<OwnedFd, io::Error> {
        #[cfg(target_os = "linux")]
        {
            openat2_linux(dir_fd, name, flags as u64, mode as u64)
        }
        #[cfg(target_os = "macos")]
        {
            let c_name = cstr_from_str(name)?;
            let fd = unsafe {
                libc::openat(
                    dir_fd,
                    c_name.as_ptr(),
                    flags | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                    mode as libc::c_uint,
                )
            };
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            let owned = unsafe { OwnedFd::from_raw_fd(fd) };
            verify_macos_containment(owned.as_raw_fd(), &self.root_canonical)?;
            Ok(owned)
        }
    }

    fn open_parent<'a>(&self, parts: &[&'a str]) -> Result<(OwnedFd, &'a str), io::Error> {
        let (leaf, dirs) = parts
            .split_last()
            .ok_or_else(|| io::Error::from_raw_os_error(libc::EINVAL))?;
        let mut cur = dup_fd(self.root_fd.as_raw_fd())?;
        for seg in dirs {
            cur = self.open_component(
                cur.as_raw_fd(),
                seg,
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
                0,
            )?;
        }
        Ok((cur, leaf))
    }

    fn getattr(&self, rel: &str) -> Result<FsAttr, io::Error> {
        let parts = split_clean_components(rel)?;
        if parts.is_empty() {
            return fstat_fd(self.root_fd.as_raw_fd());
        }
        let (parent_fd, leaf) = self.open_parent(&parts)?;
        fstatat_nofollow(parent_fd.as_raw_fd(), leaf)
    }

    fn setattr(
        &self,
        rel: &str,
        size: Option<u64>,
        mode: Option<u32>,
        atime: Option<(i64, u32)>,
        mtime: Option<(i64, u32)>,
    ) -> Result<FsAttr, io::Error> {
        let parts = split_clean_components(rel)?;
        if parts.is_empty() {
            if let Some(m) = mode {
                let rc =
                    unsafe { libc::fchmod(self.root_fd.as_raw_fd(), (m & 0o7777) as libc::mode_t) };
                if rc < 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            if atime.is_some() || mtime.is_some() {
                let times = build_timespecs(atime, mtime);
                let rc = unsafe { libc::futimens(self.root_fd.as_raw_fd(), times.as_ptr()) };
                if rc < 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            return fstat_fd(self.root_fd.as_raw_fd());
        }
        let (parent_fd, leaf) = self.open_parent(&parts)?;
        let c_leaf = cstr_from_str(leaf)?;
        if let Some(new_size) = size {
            let file_fd = self.open_component(
                parent_fd.as_raw_fd(),
                leaf,
                libc::O_WRONLY | libc::O_CLOEXEC,
                0,
            )?;
            let rc = unsafe { libc::ftruncate(file_fd.as_raw_fd(), new_size as libc::off_t) };
            if rc < 0 {
                return Err(io::Error::last_os_error());
            }
        }
        if let Some(m) = mode {
            let cur = fstatat_nofollow(parent_fd.as_raw_fd(), leaf)?;
            if cur.kind != EntryKind::Symlink {
                let rc = unsafe {
                    libc::fchmodat(
                        parent_fd.as_raw_fd(),
                        c_leaf.as_ptr(),
                        (m & 0o7777) as libc::mode_t,
                        0,
                    )
                };
                if rc < 0 {
                    return Err(io::Error::last_os_error());
                }
            }
        }
        if atime.is_some() || mtime.is_some() {
            let times = build_timespecs(atime, mtime);
            let rc = unsafe {
                libc::utimensat(
                    parent_fd.as_raw_fd(),
                    c_leaf.as_ptr(),
                    times.as_ptr(),
                    libc::AT_SYMLINK_NOFOLLOW,
                )
            };
            if rc < 0 {
                return Err(io::Error::last_os_error());
            }
        }
        fstatat_nofollow(parent_fd.as_raw_fd(), leaf)
    }

    fn readdir_plus(&self, rel: &str) -> Result<Vec<(String, FsAttr)>, io::Error> {
        let parts = split_clean_components(rel)?;
        let dir_fd = if parts.is_empty() {
            dup_fd(self.root_fd.as_raw_fd())?
        } else {
            let (parent_fd, leaf) = self.open_parent(&parts)?;
            self.open_component(
                parent_fd.as_raw_fd(),
                leaf,
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
                0,
            )?
        };
        let dup_for_dir = dup_fd(dir_fd.as_raw_fd())?;
        let raw_fd = dup_for_dir.as_raw_fd();
        std::mem::forget(dup_for_dir);
        let dir_ptr = unsafe { libc::fdopendir(raw_fd) };
        if dir_ptr.is_null() {
            let err = io::Error::last_os_error();
            unsafe { libc::close(raw_fd) };
            return Err(err);
        }
        let mut out = Vec::new();
        loop {
            set_errno(0);
            let entry = unsafe { libc::readdir(dir_ptr) };
            if entry.is_null() {
                break;
            }
            let name_c = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) };
            let Ok(name) = name_c.to_str() else {
                continue;
            };
            if name == "." || name == ".." {
                continue;
            }
            if let Ok(attr) = fstatat_nofollow(dir_fd.as_raw_fd(), name) {
                out.push((name.to_owned(), attr));
            }
        }
        unsafe { libc::closedir(dir_ptr) };
        out.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(out)
    }

    fn mkdir(&self, rel: &str, mode: u32) -> Result<FsAttr, io::Error> {
        let parts = split_clean_components(rel)?;
        let (parent_fd, leaf) = self.open_parent(&parts)?;
        let c_leaf = cstr_from_str(leaf)?;
        let m = if mode == 0 { 0o755 } else { mode & 0o7777 };
        let rc =
            unsafe { libc::mkdirat(parent_fd.as_raw_fd(), c_leaf.as_ptr(), m as libc::mode_t) };
        if rc < 0 {
            return Err(io::Error::last_os_error());
        }
        fstatat_nofollow(parent_fd.as_raw_fd(), leaf)
    }

    fn rmdir(&self, rel: &str) -> Result<(), io::Error> {
        let parts = split_clean_components(rel)?;
        let (parent_fd, leaf) = self.open_parent(&parts)?;
        let c_leaf = cstr_from_str(leaf)?;
        let rc =
            unsafe { libc::unlinkat(parent_fd.as_raw_fd(), c_leaf.as_ptr(), libc::AT_REMOVEDIR) };
        if rc < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn unlink(&self, rel: &str) -> Result<(), io::Error> {
        let parts = split_clean_components(rel)?;
        let (parent_fd, leaf) = self.open_parent(&parts)?;
        let c_leaf = cstr_from_str(leaf)?;
        let rc = unsafe { libc::unlinkat(parent_fd.as_raw_fd(), c_leaf.as_ptr(), 0) };
        if rc < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn delete_recursive(&self, rel: &str) -> Result<(), io::Error> {
        let parts = split_clean_components(rel)?;
        let (parent_fd, leaf) = self.open_parent(&parts)?;
        let attr = fstatat_nofollow(parent_fd.as_raw_fd(), leaf)?;
        if attr.kind != EntryKind::Dir {
            let c_leaf = cstr_from_str(leaf)?;
            let rc = unsafe { libc::unlinkat(parent_fd.as_raw_fd(), c_leaf.as_ptr(), 0) };
            if rc < 0 {
                return Err(io::Error::last_os_error());
            }
            return Ok(());
        }
        let dir_fd = self.open_component(
            parent_fd.as_raw_fd(),
            leaf,
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
            0,
        )?;
        self.clear_dir_fd(dir_fd.as_raw_fd())?;
        let c_leaf = cstr_from_str(leaf)?;
        let rc =
            unsafe { libc::unlinkat(parent_fd.as_raw_fd(), c_leaf.as_ptr(), libc::AT_REMOVEDIR) };
        if rc < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn clear_dir_fd(&self, dir_fd: RawFd) -> Result<(), io::Error> {
        let dup_for_dir = dup_fd(dir_fd)?;
        let raw_fd = dup_for_dir.as_raw_fd();
        std::mem::forget(dup_for_dir);
        let dir_ptr = unsafe { libc::fdopendir(raw_fd) };
        if dir_ptr.is_null() {
            let err = io::Error::last_os_error();
            unsafe { libc::close(raw_fd) };
            return Err(err);
        }
        let mut names = Vec::new();
        loop {
            let entry = unsafe { libc::readdir(dir_ptr) };
            if entry.is_null() {
                break;
            }
            let name_c = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) };
            if let Ok(name) = name_c.to_str() {
                if name != "." && name != ".." {
                    names.push(name.to_owned());
                }
            }
        }
        unsafe { libc::closedir(dir_ptr) };

        for name in names {
            let attr = fstatat_nofollow(dir_fd, &name)?;
            let c_name = cstr_from_str(&name)?;
            if attr.kind == EntryKind::Dir {
                let child_fd = self.open_component(
                    dir_fd,
                    &name,
                    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
                    0,
                )?;
                self.clear_dir_fd(child_fd.as_raw_fd())?;
                let rc = unsafe { libc::unlinkat(dir_fd, c_name.as_ptr(), libc::AT_REMOVEDIR) };
                if rc < 0 {
                    return Err(io::Error::last_os_error());
                }
            } else {
                let rc = unsafe { libc::unlinkat(dir_fd, c_name.as_ptr(), 0) };
                if rc < 0 {
                    return Err(io::Error::last_os_error());
                }
            }
        }
        Ok(())
    }

    fn rename(&self, old_rel: &str, new_rel: &str) -> Result<(), io::Error> {
        let old_parts = split_clean_components(old_rel)?;
        let new_parts = split_clean_components(new_rel)?;
        let (old_parent, old_leaf) = self.open_parent(&old_parts)?;
        let (new_parent, new_leaf) = self.open_parent(&new_parts)?;
        let c_old = cstr_from_str(old_leaf)?;
        let c_new = cstr_from_str(new_leaf)?;
        let rc = unsafe {
            libc::renameat(
                old_parent.as_raw_fd(),
                c_old.as_ptr(),
                new_parent.as_raw_fd(),
                c_new.as_ptr(),
            )
        };
        if rc < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn symlink(&self, link_rel: &str, target: &str) -> Result<FsAttr, io::Error> {
        let parts = split_clean_components(link_rel)?;
        let (parent_fd, leaf) = self.open_parent(&parts)?;
        let c_leaf = cstr_from_str(leaf)?;
        let c_target = cstr_from_str(target)?;
        let rc =
            unsafe { libc::symlinkat(c_target.as_ptr(), parent_fd.as_raw_fd(), c_leaf.as_ptr()) };
        if rc < 0 {
            return Err(io::Error::last_os_error());
        }
        fstatat_nofollow(parent_fd.as_raw_fd(), leaf)
    }

    fn readlink(&self, rel: &str) -> Result<String, io::Error> {
        let parts = split_clean_components(rel)?;
        let (parent_fd, leaf) = self.open_parent(&parts)?;
        let c_leaf = cstr_from_str(leaf)?;
        let mut buf = vec![0u8; 4096];
        let n = unsafe {
            libc::readlinkat(
                parent_fd.as_raw_fd(),
                c_leaf.as_ptr(),
                buf.as_mut_ptr() as *mut libc::c_char,
                buf.len(),
            )
        };
        if n < 0 {
            return Err(io::Error::last_os_error());
        }
        buf.truncate(n as usize);
        String::from_utf8(buf).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))
    }

    #[allow(clippy::unnecessary_cast)]
    fn statfs(&self) -> Result<StatFsResponse, io::Error> {
        let mut st = MaybeUninit::<libc::statvfs>::uninit();
        let rc = unsafe { libc::fstatvfs(self.root_fd.as_raw_fd(), st.as_mut_ptr()) };
        if rc < 0 {
            return Err(io::Error::last_os_error());
        }
        let st = unsafe { st.assume_init() };
        Ok(StatFsResponse {
            blocks: st.f_blocks as u64,
            bfree: st.f_bfree as u64,
            bavail: st.f_bavail as u64,
            files: st.f_files as u64,
            ffree: st.f_ffree as u64,
            bsize: st.f_bsize as u32,
            namelen: st.f_namemax as u32,
            frsize: st.f_frsize as u32,
        })
    }

    fn open_file(&self, rel: &str, opts: OpenOpts) -> Result<(File, FsAttr), io::Error> {
        let parts = split_clean_components(rel)?;
        let (parent_fd, leaf) = self.open_parent(&parts)?;
        let mut flags = libc::O_CLOEXEC;
        flags |= match (opts.read, opts.write) {
            (true, true) => libc::O_RDWR,
            (false, true) => libc::O_WRONLY,
            _ => libc::O_RDONLY,
        };
        if opts.create {
            flags |= libc::O_CREAT;
        }
        if opts.exclusive {
            flags |= libc::O_EXCL;
        }
        if opts.truncate {
            flags |= libc::O_TRUNC;
        }
        if opts.append {
            flags |= libc::O_APPEND;
        }
        let mode = if opts.create {
            if opts.mode == 0 {
                0o644
            } else {
                opts.mode & 0o7777
            }
        } else {
            0
        };
        let owned = self.open_component(parent_fd.as_raw_fd(), leaf, flags, mode)?;
        let attr = fstat_fd(owned.as_raw_fd())?;
        if attr.kind == EntryKind::Dir {
            return Err(io::Error::from_raw_os_error(libc::EISDIR));
        }
        let raw_fd = owned.as_raw_fd();
        std::mem::forget(owned);
        let file = unsafe { File::from_raw_fd(raw_fd) };
        Ok((file, attr))
    }
}

#[cfg(target_os = "linux")]
fn openat2_linux(dir_fd: RawFd, name: &str, flags: u64, mode: u64) -> Result<OwnedFd, io::Error> {
    let c_name = cstr_from_str(name)?;
    let how = OpenHow {
        flags,
        mode,
        resolve: RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS,
    };
    let fd = unsafe {
        libc::syscall(
            libc::SYS_openat2,
            dir_fd,
            c_name.as_ptr(),
            &how as *const OpenHow,
            std::mem::size_of::<OpenHow>(),
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedFd::from_raw_fd(fd as RawFd) })
}

#[cfg(target_os = "macos")]
fn verify_macos_containment(fd: RawFd, root_canonical: &Path) -> Result<(), io::Error> {
    let mut buf = [0u8; libc::PATH_MAX as usize];
    let rc = unsafe { libc::fcntl(fd, libc::F_GETPATH, buf.as_mut_ptr()) };
    if rc < 0 {
        return Err(io::Error::last_os_error());
    }
    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    let path_str =
        std::str::from_utf8(&buf[..end]).map_err(|_| io::Error::from_raw_os_error(libc::EACCES))?;
    let resolved = PathBuf::from(path_str);
    if !resolved.starts_with(root_canonical) {
        return Err(io::Error::from_raw_os_error(libc::EACCES));
    }
    Ok(())
}

pub fn split_clean_components(rel: &str) -> Result<Vec<&str>, io::Error> {
    if rel.as_bytes().contains(&0) {
        return Err(io::Error::from_raw_os_error(libc::EINVAL));
    }
    let mut out = Vec::new();
    for seg in rel.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            return Err(io::Error::from_raw_os_error(libc::EACCES));
        }
        out.push(seg);
    }
    Ok(out)
}

fn cstr_from_str(s: &str) -> Result<CString, io::Error> {
    CString::new(s).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))
}

fn dup_fd(fd: RawFd) -> Result<OwnedFd, io::Error> {
    let duped = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 0) };
    if duped < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedFd::from_raw_fd(duped) })
}

fn fstat_fd(fd: RawFd) -> Result<FsAttr, io::Error> {
    let mut st = MaybeUninit::<libc::stat>::uninit();
    let rc = unsafe { libc::fstat(fd, st.as_mut_ptr()) };
    if rc < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(stat_to_attr(&unsafe { st.assume_init() }))
}

fn fstatat_nofollow(dir_fd: RawFd, name: &str) -> Result<FsAttr, io::Error> {
    let c_name = cstr_from_str(name)?;
    let mut st = MaybeUninit::<libc::stat>::uninit();
    let rc = unsafe {
        libc::fstatat(
            dir_fd,
            c_name.as_ptr(),
            st.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    if rc < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(stat_to_attr(&unsafe { st.assume_init() }))
}

#[allow(clippy::unnecessary_cast)]
fn stat_to_attr(st: &libc::stat) -> FsAttr {
    let kind = match st.st_mode & libc::S_IFMT {
        libc::S_IFDIR => EntryKind::Dir,
        libc::S_IFLNK => EntryKind::Symlink,
        _ => EntryKind::File,
    };
    FsAttr {
        dev: st.st_dev as u64,
        ino: st.st_ino,
        kind,
        size: st.st_size.max(0) as u64,
        blocks: st.st_blocks.max(0) as u64,
        atime_sec: st.st_atime,
        atime_nsec: st.st_atime_nsec.max(0) as u32,
        mtime_sec: st.st_mtime,
        mtime_nsec: st.st_mtime_nsec.max(0) as u32,
        ctime_sec: st.st_ctime,
        ctime_nsec: st.st_ctime_nsec.max(0) as u32,
        mode: (st.st_mode & 0o7777) as u32,
        nlink: st.st_nlink as u32,
        uid: st.st_uid,
        gid: st.st_gid,
    }
}

fn build_timespecs(atime: Option<(i64, u32)>, mtime: Option<(i64, u32)>) -> [libc::timespec; 2] {
    let a = match atime {
        Some((sec, nsec)) => libc::timespec {
            tv_sec: sec,
            tv_nsec: nsec as libc::c_long,
        },
        None => libc::timespec {
            tv_sec: 0,
            tv_nsec: libc::UTIME_OMIT,
        },
    };
    let m = match mtime {
        Some((sec, nsec)) => libc::timespec {
            tv_sec: sec,
            tv_nsec: nsec as libc::c_long,
        },
        None => libc::timespec {
            tv_sec: 0,
            tv_nsec: libc::UTIME_OMIT,
        },
    };
    [a, m]
}

#[cfg(target_os = "linux")]
fn set_errno(val: i32) {
    unsafe {
        *libc::__errno_location() = val;
    }
}

#[cfg(target_os = "macos")]
fn set_errno(val: i32) {
    unsafe {
        *libc::__error() = val;
    }
}

fn io_to_rpc(err: io::Error) -> RpcError {
    let errno = err.raw_os_error().unwrap_or(libc::EIO);
    let (status_code, code) = match errno {
        libc::ENOENT => (404, "not_found"),
        libc::EEXIST | libc::ENOTEMPTY => (409, "conflict"),
        libc::EACCES | libc::EPERM | libc::EROFS | libc::ELOOP | libc::EXDEV => (403, "forbidden"),
        libc::EINVAL | libc::ENOTDIR | libc::EISDIR => (400, "invalid"),
        _ => (500, "io_error"),
    };
    RpcError {
        status_code,
        code: code.to_owned(),
        errno,
        message: err.to_string(),
    }
}

fn fs_err(status_code: u32, code: &str, errno: i32, message: &str) -> RpcError {
    RpcError {
        status_code,
        code: code.to_owned(),
        errno,
        message: message.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::split_clean_components;

    #[test]
    fn normalizes_and_rejects_traversal() {
        assert_eq!(
            split_clean_components("a/b//c/.").unwrap(),
            vec!["a", "b", "c"]
        );
        assert!(split_clean_components("../etc/passwd").is_err());
        assert!(split_clean_components("a/../b").is_err());
        assert!(split_clean_components("bad\0name").is_err());
    }
}
