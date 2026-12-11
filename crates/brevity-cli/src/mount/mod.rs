use std::ffi::{OsStr, OsString};
use std::num::NonZeroU32;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::Result as AnyResult;
use bytes::Bytes;
use fuse3::path::prelude::*;
use fuse3::raw::MountHandle;
use fuse3::{Errno, FileType, MountOptions, Result, SetAttr};
use futures_util::stream::{self, Iter};
use tonic::metadata::MetadataValue;
use tonic::transport::Channel;
use tonic::{Request as TonicRequest, Status};

use crate::grpc::build_grpc_endpoint;

use brevity_proto::fs::fs_service_client::FsServiceClient;
use brevity_proto::fs::{
    FileAttr as ProtoAttr, FileKind, FsyncRequest, HandleRequest, LookupRequest, MkdirRequest,
    OpenRequest, PathRequest, ReadDirRequest, ReadRequest, RenameRequest, SetAttrRequest,
    StatFsRequest, SymlinkRequest, WriteRequest,
};

const FOPEN_DIRECT_IO: u32 = 1 << 0;

pub struct BrevityFuseFs {
    channel: Channel,
    token: String,
    app_prefix: Option<String>,
    machine: Option<String>,
    tenant: Option<String>,
    cache_ttl: Duration,
    uid: u32,
    gid: u32,
}

impl BrevityFuseFs {
    pub async fn connect(
        grpc_url: &str,
        token: String,
        app_prefix: Option<String>,
        machine: Option<String>,
        tenant: Option<String>,
        cache_ttl: Duration,
    ) -> AnyResult<Self> {
        let endpoint = build_grpc_endpoint(grpc_url)?;
        let channel = endpoint.connect().await?;
        let uid = unsafe { libc::geteuid() };
        let gid = unsafe { libc::getegid() };
        Ok(Self {
            channel,
            token,
            app_prefix,
            machine,
            tenant,
            cache_ttl,
            uid,
            gid,
        })
    }

    fn client(&self) -> FsServiceClient<Channel> {
        FsServiceClient::new(self.channel.clone())
    }

    fn authed<T>(&self, msg: T) -> Result<TonicRequest<T>> {
        let mut req = TonicRequest::new(msg);
        let val = MetadataValue::try_from(format!("Bearer {}", self.token))
            .map_err(|_| Errno::from(libc::EACCES))?;
        req.metadata_mut().insert("authorization", val);
        if let Some(ref slug) = self.machine {
            let mval =
                MetadataValue::try_from(slug.as_str()).map_err(|_| Errno::from(libc::EINVAL))?;
            req.metadata_mut().insert("x-brevity-machine", mval);
        }
        if let Some(ref tenant) = self.tenant {
            let tval =
                MetadataValue::try_from(tenant.as_str()).map_err(|_| Errno::from(libc::EINVAL))?;
            req.metadata_mut().insert("x-brevity-tenant", tval);
        }
        Ok(req)
    }

    fn map_path(&self, raw: &OsStr) -> Result<String> {
        let s = raw.to_str().ok_or_else(|| Errno::from(libc::EINVAL))?;
        let trimmed = s.trim_matches('/');
        match &self.app_prefix {
            Some(app) => {
                if trimmed.is_empty() {
                    Ok(app.clone())
                } else {
                    Ok(format!("{app}/{trimmed}"))
                }
            }
            None => Ok(trimmed.to_owned()),
        }
    }

    fn map_child(&self, parent: &OsStr, name: &OsStr) -> Result<String> {
        let p = self.map_path(parent)?;
        let n = name.to_str().ok_or_else(|| Errno::from(libc::EINVAL))?;
        if p.is_empty() {
            Ok(n.to_owned())
        } else {
            Ok(format!("{p}/{n}"))
        }
    }

    fn attr_ttl_for(&self, kind: FileType) -> Duration {
        if kind == FileType::Directory {
            self.cache_ttl
        } else {
            Duration::ZERO
        }
    }

    fn to_fuse_attr(&self, p: ProtoAttr) -> FileAttr {
        let kind = match FileKind::try_from(p.kind).unwrap_or(FileKind::File) {
            FileKind::Dir => FileType::Directory,
            FileKind::Symlink => FileType::Symlink,
            _ => FileType::RegularFile,
        };
        FileAttr {
            size: p.size,
            blocks: p.blocks,
            atime: to_system_time(p.atime_sec, p.atime_nsec),
            mtime: to_system_time(p.mtime_sec, p.mtime_nsec),
            ctime: to_system_time(p.ctime_sec, p.ctime_nsec),
            kind,
            perm: (p.mode & 0o7777) as u16,
            nlink: p.nlink.max(1),
            uid: self.uid,
            gid: self.gid,
            rdev: 0,
            blksize: 4096,
        }
    }
}

pub async fn start_mount(
    mountpoint: &Path,
    grpc_url: &str,
    token: String,
    app: Option<String>,
    cache_ttl: Duration,
) -> AnyResult<MountHandle> {
    start_mount_with_machine(mountpoint, grpc_url, token, app, None, cache_ttl).await
}

pub async fn start_mount_with_machine(
    mountpoint: &Path,
    grpc_url: &str,
    token: String,
    app: Option<String>,
    machine: Option<String>,
    cache_ttl: Duration,
) -> AnyResult<MountHandle> {
    start_mount_full(mountpoint, grpc_url, token, app, machine, None, cache_ttl).await
}

pub async fn start_mount_full(
    mountpoint: &Path,
    grpc_url: &str,
    token: String,
    app: Option<String>,
    machine: Option<String>,
    tenant: Option<String>,
    cache_ttl: Duration,
) -> AnyResult<MountHandle> {
    let fs = BrevityFuseFs::connect(grpc_url, token, app, machine, tenant, cache_ttl).await?;
    let mut opts = MountOptions::default();
    opts.fs_name("brevity")
        .write_back(false)
        .uid(fs.uid)
        .gid(fs.gid);
    let handle = Session::new(opts)
        .mount_with_unprivileged(fs, mountpoint)
        .await?;
    Ok(handle)
}

impl PathFilesystem for BrevityFuseFs {
    type DirEntryStream<'a> = Iter<std::vec::IntoIter<Result<DirectoryEntry>>>;
    type DirEntryPlusStream<'a> = Iter<std::vec::IntoIter<Result<DirectoryEntryPlus>>>;

    async fn init(&self, _req: Request) -> Result<ReplyInit> {
        Ok(ReplyInit {
            max_write: NonZeroU32::new(1024 * 1024).unwrap(),
        })
    }

    async fn destroy(&self, _req: Request) {}

    async fn lookup(&self, _req: Request, parent: &OsStr, name: &OsStr) -> Result<ReplyEntry> {
        let parent_path = self.map_path(parent)?;
        let name_str = name
            .to_str()
            .ok_or_else(|| Errno::from(libc::EINVAL))?
            .to_owned();
        let mut client = self.client();
        let resp = client
            .lookup(self.authed(LookupRequest {
                parent: parent_path,
                name: name_str,
            })?)
            .await
            .map_err(status_to_errno)?
            .into_inner();
        let attr = self.to_fuse_attr(resp.attr.ok_or_else(|| Errno::from(libc::EIO))?);
        Ok(ReplyEntry {
            ttl: self.attr_ttl_for(attr.kind),
            attr,
        })
    }

    async fn getattr(
        &self,
        _req: Request,
        path: Option<&OsStr>,
        _fh: Option<u64>,
        _flags: u32,
    ) -> Result<ReplyAttr> {
        let p = self.map_path(path.ok_or_else(|| Errno::from(libc::ENOENT))?)?;
        let mut client = self.client();
        let resp = client
            .get_attr(self.authed(PathRequest { path: p })?)
            .await
            .map_err(status_to_errno)?
            .into_inner();
        let attr = self.to_fuse_attr(resp.attr.ok_or_else(|| Errno::from(libc::EIO))?);
        Ok(ReplyAttr {
            ttl: self.attr_ttl_for(attr.kind),
            attr,
        })
    }

    async fn setattr(
        &self,
        _req: Request,
        path: Option<&OsStr>,
        _fh: Option<u64>,
        set_attr: SetAttr,
    ) -> Result<ReplyAttr> {
        let p = self.map_path(path.ok_or_else(|| Errno::from(libc::ENOENT))?)?;
        let mut client = self.client();
        let resp = client
            .set_attr(self.authed(SetAttrRequest {
                path: p,
                size: set_attr.size,
                mode: set_attr.mode,
                atime_sec: set_attr.atime.map(|t| t.sec),
                atime_nsec: set_attr.atime.map(|t| t.nsec),
                mtime_sec: set_attr.mtime.map(|t| t.sec),
                mtime_nsec: set_attr.mtime.map(|t| t.nsec),
            })?)
            .await
            .map_err(status_to_errno)?
            .into_inner();
        let attr = self.to_fuse_attr(resp.attr.ok_or_else(|| Errno::from(libc::EIO))?);
        Ok(ReplyAttr {
            ttl: self.attr_ttl_for(attr.kind),
            attr,
        })
    }

    async fn readlink(&self, _req: Request, path: &OsStr) -> Result<ReplyData> {
        let p = self.map_path(path)?;
        let mut client = self.client();
        let resp = client
            .readlink(self.authed(PathRequest { path: p })?)
            .await
            .map_err(status_to_errno)?
            .into_inner();
        Ok(ReplyData {
            data: Bytes::from(resp.target.into_bytes()),
        })
    }

    async fn symlink(
        &self,
        _req: Request,
        parent: &OsStr,
        name: &OsStr,
        link_path: &OsStr,
    ) -> Result<ReplyEntry> {
        let full = self.map_child(parent, name)?;
        let target = link_path
            .to_str()
            .ok_or_else(|| Errno::from(libc::EINVAL))?
            .to_owned();
        let mut client = self.client();
        let resp = client
            .symlink(self.authed(SymlinkRequest {
                link_path: full,
                target,
            })?)
            .await
            .map_err(status_to_errno)?
            .into_inner();
        let attr = self.to_fuse_attr(resp.attr.ok_or_else(|| Errno::from(libc::EIO))?);
        Ok(ReplyEntry {
            ttl: self.attr_ttl_for(attr.kind),
            attr,
        })
    }

    async fn mkdir(
        &self,
        _req: Request,
        parent: &OsStr,
        name: &OsStr,
        mode: u32,
        umask: u32,
    ) -> Result<ReplyEntry> {
        let full = self.map_child(parent, name)?;
        let mut client = self.client();
        let resp = client
            .mkdir(self.authed(MkdirRequest {
                path: full,
                mode: mode & !umask,
            })?)
            .await
            .map_err(status_to_errno)?
            .into_inner();
        let attr = self.to_fuse_attr(resp.attr.ok_or_else(|| Errno::from(libc::EIO))?);
        Ok(ReplyEntry {
            ttl: self.attr_ttl_for(attr.kind),
            attr,
        })
    }

    async fn unlink(&self, _req: Request, parent: &OsStr, name: &OsStr) -> Result<()> {
        let full = self.map_child(parent, name)?;
        let mut client = self.client();
        client
            .unlink(self.authed(PathRequest { path: full })?)
            .await
            .map_err(status_to_errno)?;
        Ok(())
    }

    async fn rmdir(&self, _req: Request, parent: &OsStr, name: &OsStr) -> Result<()> {
        let full = self.map_child(parent, name)?;
        let mut client = self.client();
        client
            .rmdir(self.authed(PathRequest { path: full })?)
            .await
            .map_err(status_to_errno)?;
        Ok(())
    }

    async fn rename(
        &self,
        _req: Request,
        origin_parent: &OsStr,
        origin_name: &OsStr,
        parent: &OsStr,
        name: &OsStr,
    ) -> Result<()> {
        let old_path = self.map_child(origin_parent, origin_name)?;
        let new_path = self.map_child(parent, name)?;
        let mut client = self.client();
        client
            .rename(self.authed(RenameRequest { old_path, new_path })?)
            .await
            .map_err(status_to_errno)?;
        Ok(())
    }

    async fn rename2(
        &self,
        req: Request,
        origin_parent: &OsStr,
        origin_name: &OsStr,
        parent: &OsStr,
        name: &OsStr,
        flags: u32,
    ) -> Result<()> {
        if flags != 0 {
            return Err(Errno::from(libc::EINVAL));
        }
        self.rename(req, origin_parent, origin_name, parent, name)
            .await
    }

    async fn open(&self, _req: Request, path: &OsStr, flags: u32) -> Result<ReplyOpen> {
        let p = self.map_path(path)?;
        let accmode = (flags as i32) & libc::O_ACCMODE;
        let read = accmode == libc::O_RDONLY || accmode == libc::O_RDWR;
        let write = accmode == libc::O_WRONLY || accmode == libc::O_RDWR;
        let truncate = ((flags as i32) & libc::O_TRUNC) != 0;
        let append = ((flags as i32) & libc::O_APPEND) != 0;
        let mut client = self.client();
        let resp = client
            .open(self.authed(OpenRequest {
                path: p,
                read,
                write,
                create: false,
                exclusive: false,
                truncate,
                append,
                mode: 0,
            })?)
            .await
            .map_err(status_to_errno)?
            .into_inner();
        let open_flags = if self.cache_ttl.is_zero() {
            FOPEN_DIRECT_IO
        } else {
            0
        };
        Ok(ReplyOpen {
            fh: resp.handle_id,
            flags: open_flags,
        })
    }

    async fn create(
        &self,
        _req: Request,
        parent: &OsStr,
        name: &OsStr,
        mode: u32,
        flags: u32,
    ) -> Result<ReplyCreated> {
        let full = self.map_child(parent, name)?;
        let exclusive = ((flags as i32) & libc::O_EXCL) != 0;
        let truncate = ((flags as i32) & libc::O_TRUNC) != 0;
        let append = ((flags as i32) & libc::O_APPEND) != 0;
        let mut client = self.client();
        let resp = client
            .open(self.authed(OpenRequest {
                path: full,
                read: true,
                write: true,
                create: true,
                exclusive,
                truncate,
                append,
                mode: mode & 0o7777,
            })?)
            .await
            .map_err(status_to_errno)?
            .into_inner();
        let attr = self.to_fuse_attr(resp.attr.ok_or_else(|| Errno::from(libc::EIO))?);
        let open_flags = if self.cache_ttl.is_zero() {
            FOPEN_DIRECT_IO
        } else {
            0
        };
        Ok(ReplyCreated {
            ttl: self.attr_ttl_for(attr.kind),
            attr,
            generation: 0,
            fh: resp.handle_id,
            flags: open_flags,
        })
    }

    async fn read(
        &self,
        _req: Request,
        _path: Option<&OsStr>,
        fh: u64,
        offset: u64,
        size: u32,
    ) -> Result<ReplyData> {
        let mut client = self.client();
        let resp = client
            .read(self.authed(ReadRequest {
                handle_id: fh,
                offset,
                size,
            })?)
            .await
            .map_err(status_to_errno)?
            .into_inner();
        Ok(ReplyData {
            data: Bytes::from(resp.data),
        })
    }

    async fn write(
        &self,
        _req: Request,
        _path: Option<&OsStr>,
        fh: u64,
        offset: u64,
        data: &[u8],
        _write_flags: u32,
        _flags: u32,
    ) -> Result<ReplyWrite> {
        let mut client = self.client();
        let resp = client
            .write(self.authed(WriteRequest {
                handle_id: fh,
                offset,
                data: data.to_vec(),
            })?)
            .await
            .map_err(status_to_errno)?
            .into_inner();
        Ok(ReplyWrite {
            written: resp.written,
        })
    }

    async fn flush(
        &self,
        _req: Request,
        _path: Option<&OsStr>,
        fh: u64,
        _lock_owner: u64,
    ) -> Result<()> {
        let mut client = self.client();
        client
            .flush(self.authed(HandleRequest { handle_id: fh })?)
            .await
            .map_err(status_to_errno)?;
        Ok(())
    }

    async fn fsync(
        &self,
        _req: Request,
        _path: Option<&OsStr>,
        fh: u64,
        datasync: bool,
    ) -> Result<()> {
        let mut client = self.client();
        client
            .fsync(self.authed(FsyncRequest {
                handle_id: fh,
                datasync,
            })?)
            .await
            .map_err(status_to_errno)?;
        Ok(())
    }

    async fn release(
        &self,
        _req: Request,
        _path: Option<&OsStr>,
        fh: u64,
        _flags: u32,
        _lock_owner: u64,
        flush: bool,
    ) -> Result<()> {
        let mut client = self.client();
        if flush {
            let _ = client
                .flush(self.authed(HandleRequest { handle_id: fh })?)
                .await;
        }
        let _ = client
            .release(self.authed(HandleRequest { handle_id: fh })?)
            .await;
        Ok(())
    }

    async fn statfs(&self, _req: Request, path: &OsStr) -> Result<ReplyStatFs> {
        let p = self.map_path(path)?;
        let mut client = self.client();
        let resp = client
            .stat_fs(self.authed(StatFsRequest { path: p })?)
            .await
            .map_err(status_to_errno)?
            .into_inner();
        Ok(ReplyStatFs {
            blocks: resp.blocks,
            bfree: resp.bfree,
            bavail: resp.bavail,
            files: resp.files,
            ffree: resp.ffree,
            bsize: resp.bsize,
            namelen: resp.namelen,
            frsize: resp.frsize,
        })
    }

    async fn opendir(&self, _req: Request, _path: &OsStr, _flags: u32) -> Result<ReplyOpen> {
        Ok(ReplyOpen { fh: 0, flags: 0 })
    }

    async fn readdir<'a>(
        &'a self,
        _req: Request,
        path: &'a OsStr,
        _fh: u64,
        offset: i64,
    ) -> Result<ReplyDirectory<Self::DirEntryStream<'a>>> {
        let p = self.map_path(path)?;
        let mut client = self.client();
        let resp = client
            .read_dir_plus(self.authed(ReadDirRequest { path: p })?)
            .await
            .map_err(status_to_errno)?
            .into_inner();

        let mut all = Vec::with_capacity(resp.entries.len() + 2);
        all.push(Ok(DirectoryEntry {
            kind: FileType::Directory,
            name: OsString::from("."),
            offset: 1,
        }));
        all.push(Ok(DirectoryEntry {
            kind: FileType::Directory,
            name: OsString::from(".."),
            offset: 2,
        }));
        for (idx, ent) in resp.entries.into_iter().enumerate() {
            let kind = ent
                .attr
                .map(|a| self.to_fuse_attr(a).kind)
                .unwrap_or(FileType::RegularFile);
            all.push(Ok(DirectoryEntry {
                kind,
                name: OsString::from(ent.name),
                offset: (idx + 3) as i64,
            }));
        }
        let skip = offset.max(0) as usize;
        let sliced = all.into_iter().skip(skip).collect::<Vec<_>>();
        Ok(ReplyDirectory {
            entries: stream::iter(sliced),
        })
    }

    async fn readdirplus<'a>(
        &'a self,
        _req: Request,
        parent: &'a OsStr,
        _fh: u64,
        offset: u64,
        _lock_owner: u64,
    ) -> Result<ReplyDirectoryPlus<Self::DirEntryPlusStream<'a>>> {
        let p = self.map_path(parent)?;
        let mut client = self.client();
        let resp = client
            .read_dir_plus(self.authed(ReadDirRequest { path: p.clone() })?)
            .await
            .map_err(status_to_errno)?
            .into_inner();
        let self_attr = client
            .get_attr(self.authed(PathRequest { path: p })?)
            .await
            .map_err(status_to_errno)?
            .into_inner()
            .attr
            .map(|a| self.to_fuse_attr(a))
            .ok_or_else(|| Errno::from(libc::EIO))?;

        let mut all = Vec::with_capacity(resp.entries.len() + 2);
        all.push(Ok(DirectoryEntryPlus {
            kind: FileType::Directory,
            name: OsString::from("."),
            offset: 1,
            attr: self_attr,
            entry_ttl: self.cache_ttl,
            attr_ttl: self.cache_ttl,
        }));
        all.push(Ok(DirectoryEntryPlus {
            kind: FileType::Directory,
            name: OsString::from(".."),
            offset: 2,
            attr: self_attr,
            entry_ttl: self.cache_ttl,
            attr_ttl: self.cache_ttl,
        }));
        for (idx, ent) in resp.entries.into_iter().enumerate() {
            let Some(proto_attr) = ent.attr else {
                continue;
            };
            let attr = self.to_fuse_attr(proto_attr);
            all.push(Ok(DirectoryEntryPlus {
                kind: attr.kind,
                name: OsString::from(ent.name),
                offset: (idx + 3) as i64,
                attr,
                entry_ttl: self.cache_ttl,
                attr_ttl: self.attr_ttl_for(attr.kind),
            }));
        }
        let skip = offset as usize;
        let sliced = all.into_iter().skip(skip).collect::<Vec<_>>();
        Ok(ReplyDirectoryPlus {
            entries: stream::iter(sliced),
        })
    }

    async fn access(&self, _req: Request, _path: &OsStr, _mask: u32) -> Result<()> {
        Ok(())
    }
}

fn to_system_time(sec: i64, nsec: u32) -> SystemTime {
    if sec >= 0 {
        UNIX_EPOCH + Duration::new(sec as u64, nsec)
    } else {
        UNIX_EPOCH
    }
}

fn status_to_errno(status: Status) -> Errno {
    if let Some(code) = status
        .metadata()
        .get("x-brevity-errno")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<i32>().ok())
    {
        return Errno::from(code);
    }
    match status.code() {
        tonic::Code::NotFound => Errno::from(libc::ENOENT),
        tonic::Code::PermissionDenied | tonic::Code::Unauthenticated => Errno::from(libc::EACCES),
        tonic::Code::AlreadyExists => Errno::from(libc::EEXIST),
        tonic::Code::InvalidArgument => Errno::from(libc::EINVAL),
        _ => Errno::from(libc::EIO),
    }
}
