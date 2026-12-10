use std::ffi::{CStr, CString};
use std::fs::File;
use std::io;
use std::mem::MaybeUninit;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::path::Path;

use brevity_core::error::BrevityError;
use brevity_core::ids::{AppSlug, TenantUid};
use brevity_core::manifest::DirSpec;

use crate::config::ensure_dir_0700;

const RESOLVE_NO_SYMLINKS: u64 = 0x04;
const RESOLVE_BENEATH: u64 = 0x08;

#[repr(C)]
struct OpenHow {
    flags: u64,
    mode: u64,
    resolve: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    File,
    Dir,
    Symlink,
}

#[derive(Debug, Clone)]
pub struct FsAttr {
    pub dev: u64,
    pub ino: u64,
    pub kind: EntryKind,
    pub size: u64,
    pub blocks: u64,
    pub atime_sec: i64,
    pub atime_nsec: u32,
    pub mtime_sec: i64,
    pub mtime_nsec: u32,
    pub ctime_sec: i64,
    pub ctime_nsec: u32,
    pub mode: u32,
    pub nlink: u32,
    pub uid: u32,
    pub gid: u32,
}

#[derive(Debug, Clone)]
pub struct StatFsInfo {
    pub blocks: u64,
    pub bfree: u64,
    pub bavail: u64,
    pub files: u64,
    pub ffree: u64,
    pub bsize: u32,
    pub namelen: u32,
    pub frsize: u32,
}

#[derive(Debug, Clone, Copy)]
pub struct OpenOpts {
    pub read: bool,
    pub write: bool,
    pub create: bool,
    pub exclusive: bool,
    pub truncate: bool,
    pub append: bool,
    pub mode: u32,
}

pub struct AppJail {
    root_fd: OwnedFd,
}

impl AppJail {
    pub fn open(fs_root: &Path, tenant_uid: &TenantUid, app: &AppSlug) -> Result<Self, io::Error> {
        let tenant_dir = fs_root.join(tenant_uid.as_str());
        let app_dir = tenant_dir.join(app.as_str());
        if !app_dir.exists() {
            let _ = ensure_dir_0700(&tenant_dir);
            let _ = ensure_dir_0700(&app_dir);
        }
        let c_path = cstr_from_str(
            app_dir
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
        })
    }

    pub fn ensure_dir_tree(&self, rel: &str) -> Result<(), io::Error> {
        let parts = split_clean_components(rel)?;
        let mut cur_fd = dup_fd(self.root_fd.as_raw_fd())?;
        for seg in parts {
            let c_seg = cstr_from_str(seg)?;
            let rc = unsafe { libc::mkdirat(cur_fd.as_raw_fd(), c_seg.as_ptr(), 0o755) };
            if rc < 0 {
                let err = io::Error::last_os_error();
                if err.raw_os_error() != Some(libc::EEXIST) {
                    return Err(err);
                }
            }
            cur_fd = openat2(
                cur_fd.as_raw_fd(),
                seg,
                (libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC) as u64,
                0,
            )?;
        }
        Ok(())
    }

    pub fn getattr(&self, rel: &str) -> Result<FsAttr, io::Error> {
        let parts = split_clean_components(rel)?;
        if parts.is_empty() {
            return fstat_fd(self.root_fd.as_raw_fd());
        }
        let (parent_fd, leaf) = self.open_parent(&parts)?;
        fstatat_nofollow(parent_fd.as_raw_fd(), leaf)
    }

    pub fn setattr(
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
            let file_fd = openat2(
                parent_fd.as_raw_fd(),
                leaf,
                (libc::O_WRONLY | libc::O_CLOEXEC) as u64,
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

    pub fn readdir_plus(&self, rel: &str) -> Result<Vec<(String, FsAttr)>, io::Error> {
        let parts = split_clean_components(rel)?;
        let dir_fd = if parts.is_empty() {
            dup_fd(self.root_fd.as_raw_fd())?
        } else {
            let rel_joined = parts.join("/");
            openat2(
                self.root_fd.as_raw_fd(),
                &rel_joined,
                (libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC) as u64,
                0,
            )?
        };
        let stat_fd = dup_fd(dir_fd.as_raw_fd())?;

        let raw_dir = unsafe { libc::fdopendir(dir_fd.as_raw_fd()) };
        if raw_dir.is_null() {
            return Err(io::Error::last_os_error());
        }
        std::mem::forget(dir_fd);

        let mut entries = Vec::new();
        loop {
            let ent = unsafe { libc::readdir(raw_dir) };
            if ent.is_null() {
                break;
            }
            let c_name = unsafe { CStr::from_ptr((*ent).d_name.as_ptr()) };
            let name = match c_name.to_str() {
                Ok(s) => s,
                Err(_) => continue,
            };
            if name == "." || name == ".." {
                continue;
            }
            if let Ok(attr) = fstatat_nofollow(stat_fd.as_raw_fd(), name) {
                entries.push((name.to_owned(), attr));
            }
        }
        unsafe {
            libc::closedir(raw_dir);
        }
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(entries)
    }

    pub fn mkdir(&self, rel: &str, mode: u32) -> Result<FsAttr, io::Error> {
        let parts = split_clean_components(rel)?;
        if parts.is_empty() {
            return Err(io::Error::from_raw_os_error(libc::EEXIST));
        }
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

    pub fn rmdir(&self, rel: &str) -> Result<(), io::Error> {
        let parts = split_clean_components(rel)?;
        if parts.is_empty() {
            return Err(io::Error::from_raw_os_error(libc::EBUSY));
        }
        let (parent_fd, leaf) = self.open_parent(&parts)?;
        let c_leaf = cstr_from_str(leaf)?;
        let rc =
            unsafe { libc::unlinkat(parent_fd.as_raw_fd(), c_leaf.as_ptr(), libc::AT_REMOVEDIR) };
        if rc < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub fn unlink(&self, rel: &str) -> Result<(), io::Error> {
        let parts = split_clean_components(rel)?;
        if parts.is_empty() {
            return Err(io::Error::from_raw_os_error(libc::EISDIR));
        }
        let (parent_fd, leaf) = self.open_parent(&parts)?;
        let c_leaf = cstr_from_str(leaf)?;
        let rc = unsafe { libc::unlinkat(parent_fd.as_raw_fd(), c_leaf.as_ptr(), 0) };
        if rc < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub fn remove_tree(&self, rel: &str) -> Result<(), io::Error> {
        let parts = split_clean_components(rel)?;
        if parts.is_empty() {
            return Err(io::Error::from_raw_os_error(libc::EBUSY));
        }
        let (parent_fd, leaf) = self.open_parent(&parts)?;
        remove_tree_at(parent_fd.as_raw_fd(), leaf)
    }

    pub fn rename(&self, old_rel: &str, new_rel: &str) -> Result<(), io::Error> {
        let old_parts = split_clean_components(old_rel)?;
        let new_parts = split_clean_components(new_rel)?;
        if old_parts.is_empty() || new_parts.is_empty() {
            return Err(io::Error::from_raw_os_error(libc::EBUSY));
        }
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

    pub fn symlink(&self, link_rel: &str, target: &str) -> Result<FsAttr, io::Error> {
        let parts = split_clean_components(link_rel)?;
        if parts.is_empty() {
            return Err(io::Error::from_raw_os_error(libc::EEXIST));
        }
        let (parent_fd, leaf) = self.open_parent(&parts)?;
        let c_target = cstr_from_str(target)?;
        let c_leaf = cstr_from_str(leaf)?;
        let rc =
            unsafe { libc::symlinkat(c_target.as_ptr(), parent_fd.as_raw_fd(), c_leaf.as_ptr()) };
        if rc < 0 {
            return Err(io::Error::last_os_error());
        }
        fstatat_nofollow(parent_fd.as_raw_fd(), leaf)
    }

    pub fn readlink(&self, rel: &str) -> Result<String, io::Error> {
        let parts = split_clean_components(rel)?;
        if parts.is_empty() {
            return Err(io::Error::from_raw_os_error(libc::EINVAL));
        }
        let (parent_fd, leaf) = self.open_parent(&parts)?;
        let c_leaf = cstr_from_str(leaf)?;
        let mut buf = vec![0u8; 4096];
        let n = unsafe {
            libc::readlinkat(
                parent_fd.as_raw_fd(),
                c_leaf.as_ptr(),
                buf.as_mut_ptr().cast::<libc::c_char>(),
                buf.len(),
            )
        };
        if n < 0 {
            return Err(io::Error::last_os_error());
        }
        buf.truncate(n as usize);
        String::from_utf8(buf).map_err(|_| io::Error::from_raw_os_error(libc::EILSEQ))
    }

    pub fn statfs(&self) -> Result<StatFsInfo, io::Error> {
        let mut vfs = MaybeUninit::<libc::statvfs>::uninit();
        let rc = unsafe { libc::fstatvfs(self.root_fd.as_raw_fd(), vfs.as_mut_ptr()) };
        if rc < 0 {
            return Err(io::Error::last_os_error());
        }
        let vfs = unsafe { vfs.assume_init() };
        Ok(StatFsInfo {
            blocks: vfs.f_blocks,
            bfree: vfs.f_bfree,
            bavail: vfs.f_bavail,
            files: vfs.f_files,
            ffree: vfs.f_ffree,
            bsize: vfs.f_bsize as u32,
            namelen: vfs.f_namemax as u32,
            frsize: vfs.f_frsize as u32,
        })
    }

    pub fn open_file(&self, rel: &str, opts: OpenOpts) -> Result<(File, FsAttr), io::Error> {
        let parts = split_clean_components(rel)?;
        if parts.is_empty() {
            return Err(io::Error::from_raw_os_error(libc::EISDIR));
        }
        let (parent_fd, leaf) = self.open_parent(&parts)?;

        let mut flags: u64 = libc::O_CLOEXEC as u64;
        flags |= match (opts.read, opts.write) {
            (true, true) => libc::O_RDWR as u64,
            (false, true) => libc::O_WRONLY as u64,
            _ => libc::O_RDONLY as u64,
        };
        if opts.create {
            flags |= libc::O_CREAT as u64;
        }
        if opts.exclusive {
            flags |= libc::O_EXCL as u64;
        }
        if opts.truncate {
            flags |= libc::O_TRUNC as u64;
        }
        if opts.append {
            flags |= libc::O_APPEND as u64;
        }
        let mode = if opts.create {
            let m = if opts.mode == 0 {
                0o644
            } else {
                opts.mode & 0o7777
            };
            u64::from(m)
        } else {
            0
        };

        let owned = openat2(parent_fd.as_raw_fd(), leaf, flags, mode)?;
        let attr = fstat_fd(owned.as_raw_fd())?;
        if attr.kind == EntryKind::Dir {
            return Err(io::Error::from_raw_os_error(libc::EISDIR));
        }
        let file = File::from(owned);
        Ok((file, attr))
    }

    fn open_parent<'a>(&self, parts: &'a [&'a str]) -> Result<(OwnedFd, &'a str), io::Error> {
        let leaf = *parts
            .last()
            .ok_or_else(|| io::Error::from_raw_os_error(libc::EINVAL))?;
        if parts.len() == 1 {
            return Ok((dup_fd(self.root_fd.as_raw_fd())?, leaf));
        }
        let parent_rel = parts[..parts.len() - 1].join("/");
        let fd = openat2(
            self.root_fd.as_raw_fd(),
            &parent_rel,
            (libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC) as u64,
            0,
        )?;
        Ok((fd, leaf))
    }
}

pub fn provision_app_dirs(
    fs_root: &Path,
    tenant_uid: &TenantUid,
    app: &AppSlug,
    dirs: &[DirSpec],
) -> Result<(), BrevityError> {
    let jail = AppJail::open(fs_root, tenant_uid, app)
        .map_err(|e| BrevityError::Internal(format!("open app fs jail failed: {e}")))?;
    for dir in dirs {
        jail.ensure_dir_tree(&dir.path).map_err(|e| {
            BrevityError::Internal(format!("provision dir '{}' failed: {e}", dir.path))
        })?;
    }
    Ok(())
}

fn openat2(dirfd: RawFd, rel: &str, flags: u64, mode: u64) -> Result<OwnedFd, io::Error> {
    let c_rel = cstr_from_str(rel)?;
    let how = OpenHow {
        flags,
        mode,
        resolve: RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS,
    };
    let fd = unsafe {
        libc::syscall(
            libc::SYS_openat2,
            dirfd,
            c_rel.as_ptr(),
            &how as *const OpenHow,
            std::mem::size_of::<OpenHow>(),
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedFd::from_raw_fd(fd as RawFd) })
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
    Ok(stat_to_attr(unsafe { st.assume_init() }))
}

fn fstatat_nofollow(dirfd: RawFd, name: &str) -> Result<FsAttr, io::Error> {
    let c_name = cstr_from_str(name)?;
    let mut st = MaybeUninit::<libc::stat>::uninit();
    let rc = unsafe {
        libc::fstatat(
            dirfd,
            c_name.as_ptr(),
            st.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    if rc < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(stat_to_attr(unsafe { st.assume_init() }))
}

fn stat_to_attr(st: libc::stat) -> FsAttr {
    let kind = match st.st_mode & libc::S_IFMT {
        libc::S_IFDIR => EntryKind::Dir,
        libc::S_IFLNK => EntryKind::Symlink,
        _ => EntryKind::File,
    };
    FsAttr {
        dev: st.st_dev,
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
        mode: st.st_mode & 0o7777,
        nlink: st.st_nlink as u32,
        uid: st.st_uid,
        gid: st.st_gid,
    }
}

fn build_timespecs(atime: Option<(i64, u32)>, mtime: Option<(i64, u32)>) -> [libc::timespec; 2] {
    let a = match atime {
        Some((sec, nsec)) => libc::timespec {
            tv_sec: sec,
            tv_nsec: i64::from(nsec),
        },
        None => libc::timespec {
            tv_sec: 0,
            tv_nsec: libc::UTIME_OMIT,
        },
    };
    let m = match mtime {
        Some((sec, nsec)) => libc::timespec {
            tv_sec: sec,
            tv_nsec: i64::from(nsec),
        },
        None => libc::timespec {
            tv_sec: 0,
            tv_nsec: libc::UTIME_OMIT,
        },
    };
    [a, m]
}

pub fn split_clean_components(raw: &str) -> Result<Vec<&str>, io::Error> {
    let trimmed = raw.trim_matches('/');
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let mut parts = Vec::new();
    for seg in trimmed.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." || seg.contains('\0') {
            return Err(io::Error::from_raw_os_error(libc::EACCES));
        }
        parts.push(seg);
    }
    Ok(parts)
}

fn cstr_from_str(s: &str) -> Result<CString, io::Error> {
    CString::new(s).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))
}

fn remove_tree_at(parent_fd: RawFd, leaf: &str) -> Result<(), io::Error> {
    let attr = fstatat_nofollow(parent_fd, leaf)?;
    let c_leaf = cstr_from_str(leaf)?;
    if attr.kind != EntryKind::Dir {
        let rc = unsafe { libc::unlinkat(parent_fd, c_leaf.as_ptr(), 0) };
        if rc < 0 {
            return Err(io::Error::last_os_error());
        }
        return Ok(());
    }

    let dir_fd = openat2(
        parent_fd,
        leaf,
        (libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC) as u64,
        0,
    )?;
    let iter_fd = dup_fd(dir_fd.as_raw_fd())?;
    let raw_dir = unsafe { libc::fdopendir(iter_fd.as_raw_fd()) };
    if raw_dir.is_null() {
        return Err(io::Error::last_os_error());
    }
    std::mem::forget(iter_fd);

    let mut children = Vec::new();
    loop {
        let ent = unsafe { libc::readdir(raw_dir) };
        if ent.is_null() {
            break;
        }
        let c_name = unsafe { CStr::from_ptr((*ent).d_name.as_ptr()) };
        if let Ok(name) = c_name.to_str() {
            if name != "." && name != ".." {
                children.push(name.to_owned());
            }
        }
    }
    unsafe {
        libc::closedir(raw_dir);
    }

    for child in children {
        remove_tree_at(dir_fd.as_raw_fd(), &child)?;
    }
    drop(dir_fd);

    let rc = unsafe { libc::unlinkat(parent_fd, c_leaf.as_ptr(), libc::AT_REMOVEDIR) };
    if rc < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
