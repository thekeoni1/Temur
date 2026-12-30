//! v050: one way to replace a file's content without truncating it on a
//! failure, shared by the text edit, write's text path and the xlsx edit.
//!
//! The normal path writes the whole new content to a temporary file beside
//! the target (created by this call, mode 0600), fsyncs it, gives it the
//! target's permissions and renames it over the target, so a failure at any
//! step leaves the target as it was. A target the rename would change in
//! some other way (more than one hard link, another owner or group, extended
//! attributes or ACLs) is written through instead: the target keeps its
//! inode and is rewritten from the temporary, which is complete and fsynced
//! before the target is opened. A directory the user cannot write gets its
//! temporary in the system temp directory, and is written through too. Only
//! a temporary file this call created is ever removed, and it is kept, and
//! named, when the target may be incomplete.
//!
//! text-swap-p1: the target is found once ([`Target`]) and every later step
//! goes through its open directory or an open file, never back through the
//! path, so a link or directory switched meanwhile changes nothing.
//!
//! Moved here from edit/xlsx.rs (v048) and widened; xlsx keeps its texts.

use std::ffi::{CStr, CString, OsStr};
use std::fs::{File, Metadata, OpenOptions, Permissions};
use std::io::{self, Read, Seek, Write};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// How many temporary-file names a write tries before it refuses.
pub(crate) const TEMP_TRIES: u32 = 16;

/// Why replacing a file's content failed.
#[derive(Debug)]
pub(crate) enum WriteError {
    /// The target was never opened for writing; it is as it was.
    Untouched(String),
    /// The target was truncated and not rewritten in full, twice; the
    /// complete new content is kept at `temp`.
    Incomplete { error: String, temp: PathBuf },
    /// Not a regular file (a FIFO or a device): written directly, as
    /// `std::fs::write` does, and that write failed.
    Direct(String),
    /// The name leads to another file than the one that was checked;
    /// nothing was written.
    Changed,
}

/// Why creating a new file failed.
#[derive(Debug)]
pub(crate) enum NewFileError {
    /// Something else created the path after the caller's existence check.
    Exists,
    /// The write failed; `removed` says whether the file this call created
    /// was removed again (or never created).
    Failed { error: String, removed: bool },
}

/// The content source: writes the whole new content into the writer.
pub(crate) type Fill<'a> = &'a mut dyn FnMut(&mut dyn Write) -> io::Result<()>;

/// `name` inside the open directory `dir`, opened without following a link
/// at `name` itself (O_PATH | O_NOFOLLOW opens the link). A file the call
/// creates is mode 0600.
fn open_at(dir: &File, name: &CStr, flags: libc::c_int) -> io::Result<File> {
    use std::os::fd::FromRawFd;
    loop {
        // SAFETY: `dir` and `name` outlive the call, and a descriptor it
        // returns is new and owned by nothing else. The 64-bit call, so a
        // 32-bit build opens files over 2 GiB.
        let fd = unsafe {
            libc::openat64(dir.as_raw_fd(), name.as_ptr(), flags | libc::O_NOFOLLOW | libc::O_CLOEXEC, 0o600 as libc::c_uint)
        };
        if fd >= 0 {
            return Ok(unsafe { File::from_raw_fd(fd) });
        }
        let e = io::Error::last_os_error();
        if e.kind() != io::ErrorKind::Interrupted {
            return Err(e);
        }
    }
}

/// `dir` opened to reach names in it, following links in its path. O_PATH:
/// a directory that can be written but not listed will do.
fn open_dir(dir: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    OpenOptions::new().read(true).custom_flags(libc::O_PATH | libc::O_DIRECTORY).open(dir)
}

fn c_name(name: &OsStr) -> io::Result<CString> {
    CString::new(name.as_bytes()).map_err(io::Error::from)
}

/// `name` in `dir`, by O_PATH, if it is the file `m` describes. Nothing is
/// followed.
fn still_at(dir: &File, name: &CStr, m: &Metadata) -> Option<File> {
    open_at(dir, name, libc::O_PATH).ok().filter(|f| f.metadata().is_ok_and(|n| same_file(&n, m)))
}

fn same_file(a: &Metadata, b: &Metadata) -> bool {
    (a.dev(), a.ino()) == (b.dev(), b.ino())
}

/// write-ident-p1: which file it is, not where it is. Kept for each file the
/// session reads or writes, so `write` can tell when its path leads to
/// another one. With the time the file was created, where that is known:
/// ext4 gives a removed file's inode number to a next new one, so the
/// second of two saves by rename can have the number of the file read.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct FileId {
    dev: u64,
    ino: u64,
    born: [u32; 3],
}

impl FileId {
    /// All zeros if fstat fails. Two such are equal, so the check would let
    /// the write through; accepted, since fstat on a file that is open does
    /// not fail in practice.
    pub fn of(f: &File) -> FileId {
        f.metadata().map(|m| FileId { dev: m.dev(), ino: m.ino(), born: born(f) }).unwrap_or_default()
    }
}

/// When `f` was created. By system call: std has no creation time on musl,
/// so the release would lack a check that the debug build has, and libc has
/// statx for musl only when built with `musl_v1_2_3`.
fn born(f: &File) -> [u32; 3] {
    let mut buf = [0u32; 64];
    // SAFETY: `f` is open, the path is empty and `buf` has the 256 bytes of
    // the kernel's `struct statx`.
    let got = unsafe {
        libc::syscall(libc::SYS_statx, f.as_raw_fd(), c"".as_ptr(), libc::AT_EMPTY_PATH, STATX_BTIME, buf.as_mut_ptr())
    };
    birth_in(got == 0, &buf)
}

const STATX_BTIME: u32 = 0x800;

/// `stx_btime` (byte 80: seconds, nanoseconds) of a `struct statx`. Zeros if
/// the call failed (a kernel before statx, a sandbox) or `stx_mask` says that
/// the file system has no creation time: then device and inode decide alone.
fn birth_in(ok: bool, buf: &[u32; 64]) -> [u32; 3] {
    if ok && buf[0] & STATX_BTIME != 0 { [buf[20], buf[21], buf[22]] } else { [0; 3] }
}

/// text-swap-p1: an existing file found once and held, so every later step
/// is about that file and that directory, whatever the path leads to by
/// then.
pub(crate) struct Target {
    /// Where the file is, no link in it: the directory was reached from `/`
    /// one name at a time without following any. This is the path the key
    /// guard and the permission rules are asked about.
    pub real: PathBuf,
    dir: File,
    name: CString,
    /// The file itself, by O_PATH: opens nothing for reading or writing (a
    /// FIFO does not block) and keeps the inode from being reused.
    held: File,
}

impl Target {
    /// The file `path` leads to now. A symlink is followed, so the link
    /// stays a link and its target is what changes.
    pub fn find(path: &Path) -> Result<Target, WriteError> {
        let failed = |e: io::Error| match e.raw_os_error() {
            // The path led to a file a moment ago (the caller looked); it
            // went away, or something in the real path became a link after it
            // was resolved.
            Some(libc::ELOOP | libc::ENOTDIR | libc::ENOENT) => WriteError::Changed,
            _ => WriteError::Untouched(e.to_string()),
        };
        let real = std::fs::canonicalize(path).map_err(failed)?;
        #[cfg(test)]
        super::swap_tests::reach("resolved");
        let mut dir = open_dir(Path::new("/")).map_err(failed)?;
        let mut name = c".".to_owned();
        for part in real.as_os_str().as_bytes().split(|b| *b == b'/').filter(|p| !p.is_empty()) {
            // The name so far is a directory; "." is `/` itself.
            dir = open_at(&dir, &name, libc::O_PATH | libc::O_DIRECTORY).map_err(failed)?;
            name = c_name(OsStr::from_bytes(part)).map_err(failed)?;
        }
        let held = open_at(&dir, &name, libc::O_PATH).map_err(failed)?;
        if held.metadata().map_err(failed)?.is_symlink() {
            return Err(WriteError::Changed);
        }
        Ok(Target { real, dir, name, held })
    }

    pub fn metadata(&self) -> io::Result<Metadata> {
        self.held.metadata()
    }

    pub fn id(&self) -> FileId {
        FileId::of(&self.held)
    }

    /// The held file, opened with `flags`; `None` when its name in its
    /// directory is another file by now. Compared after the open, on the
    /// open files: an overlay file system may move a file to another device
    /// when it is first opened for writing.
    pub fn open(&self, flags: libc::c_int) -> io::Result<Option<File>> {
        match open_at(&self.dir, &self.name, flags) {
            Ok(f) => Ok(is_open_file(self.held.metadata(), &f).then_some(f)),
            Err(e) if matches!(e.raw_os_error(), Some(libc::ELOOP | libc::ENOENT)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Whether the held file still has its name.
    fn in_place(&self) -> bool {
        self.held.metadata().is_ok_and(|m| still_at(&self.dir, &self.name, &m).is_some())
    }
}

/// A temporary file this call created: its name in `dir`, and the open file.
#[derive(Debug)]
pub(crate) struct Temp {
    name: CString,
    file: File,
}

/// Why a temporary file could not be created.
#[derive(Debug)]
pub(crate) enum TempError {
    /// The directory refuses new files (EACCES): row D's fallback applies.
    Denied(String),
    Other(String),
}

/// Each filesystem step, so a test can make any one of them fail, or change
/// the tree just before it.
pub(crate) struct Steps<'a> {
    pub create_temp: &'a dyn Fn(&File, &str, &str) -> Result<Temp, TempError>,
    pub probe: &'a dyn Fn(&Target) -> io::Result<Option<File>>,
    pub sync: &'a dyn Fn(&File) -> io::Result<()>,
    pub set_mode: &'a dyn Fn(&File, Permissions) -> io::Result<()>,
    pub rename: &'a dyn Fn(&File, &CStr, &CStr) -> io::Result<()>,
    pub empty: &'a dyn Fn(&File) -> io::Result<()>,
    pub xattrs: &'a dyn Fn(&File) -> bool,
}

fn real_probe(target: &Target) -> io::Result<Option<File>> {
    target.open(libc::O_WRONLY)
}

/// Renames `from` over `to`, both in `dir`.
fn real_rename(dir: &File, from: &CStr, to: &CStr) -> io::Result<()> {
    let d = dir.as_raw_fd();
    // SAFETY: `dir` and both names outlive the call.
    match unsafe { libc::renameat(d, from.as_ptr(), d, to.as_ptr()) } {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}

fn real_empty(mut f: &File) -> io::Result<()> {
    f.set_len(0)?;
    f.rewind()
}

pub(crate) const REAL: Steps<'static> = Steps {
    create_temp: &create_temp,
    probe: &real_probe,
    sync: &File::sync_all,
    set_mode: &File::set_permissions,
    rename: &real_rename,
    empty: &real_empty,
    xattrs: &has_xattrs_outside_security,
};

/// Replaces the content of `target` with what `fill` writes; `target` then
/// holds the file with the new content. `tag` names the temporary (`edit`
/// or `write`).
pub(crate) fn replace_existing(target: &mut Target, tag: &str, fill: Fill) -> Result<(), WriteError> {
    replace_with(target, tag, fill, &REAL, &std::env::temp_dir())
}

pub(crate) fn replace_with(
    target: &mut Target,
    tag: &str,
    fill: Fill,
    steps: &Steps,
    fallback_dir: &Path,
) -> Result<(), WriteError> {
    let untouched = |e: io::Error| WriteError::Untouched(e.to_string());
    // Row G, and BEFORE the writable probe: opening a FIFO for writing
    // blocks until a reader appears, and a rename would replace a device
    // node with a regular file. A non-regular target is written directly,
    // as std::fs::write always did.
    if !target.metadata().map_err(untouched)?.is_file() {
        let direct = |e: io::Error| WriteError::Direct(e.to_string());
        let mut f = target.open(libc::O_WRONLY).map_err(direct)?.ok_or(WriteError::Changed)?;
        return fill(&mut f).map_err(direct);
    }
    // Row H: a rename would replace a file the user cannot write (the
    // directory's permission is what a rename checks), so the target must
    // open for writing first. Not truncated: this open changes nothing. A
    // write-through uses this same open file.
    let old = (steps.probe)(target).map_err(untouched)?.ok_or(WriteError::Changed)?;
    let name = target.real.file_name().unwrap_or_default().to_string_lossy();
    let beside = target.real.parent().unwrap_or(Path::new("/"));
    let elsewhere;
    let (dir, dir_path, tmp) = match (steps.create_temp)(&target.dir, &name, tag) {
        Ok(t) => (&target.dir, beside, t),
        // Row D: a writable file in a directory that takes no new files.
        Err(TempError::Denied(_)) => {
            let made = open_dir(fallback_dir)
                .map_err(|e| TempError::Other(e.to_string()))
                .and_then(|d| (steps.create_temp)(&d, &name, tag).map(|t| (d, t)));
            match made {
                Ok((d, t)) => {
                    elsewhere = d;
                    (&elsewhere, fallback_dir, t)
                }
                Err(TempError::Denied(e) | TempError::Other(e)) => {
                    return Err(WriteError::Untouched(format!(
                        "could not create a temporary file beside it or in {}: {e}",
                        fallback_dir.display()
                    )))
                }
            }
        }
        Err(TempError::Other(e)) => return Err(WriteError::Untouched(e)),
    };
    let same_dir = std::ptr::eq(dir, &target.dir);
    let Temp { name: tmp_name, file } = tmp;
    let ours = file.metadata().map_err(untouched)?;
    let result = place(fill, target, old, &tmp_name, file, same_dir, steps);
    if let Err(Through::Failed(error)) = result {
        return Err(WriteError::Incomplete { error, temp: dir_path.join(OsStr::from_bytes(tmp_name.to_bytes())) });
    }
    // After a rename the name is gone, and this removes nothing.
    remove_at(dir, &tmp_name, &ours, &|| {});
    let renamed = result.map_err(|e| match e {
        Through::NotOpened(e) => WriteError::Untouched(e),
        _ => WriteError::Changed,
    })?;
    // Held from here on, so the caller sees the new file's size and time as
    // they are after the rename: a mount may set the time on close.
    if let Some(new) = renamed {
        target.held = new;
    }
    Ok(())
}

/// The temporary filled and fsynced, then renamed over the target or
/// written through; after a rename, the new file under the target's name.
/// The target must still have its name right before either; what is left is
/// that name being replaced, in that same directory, between this check and
/// the rename.
fn place(
    fill: Fill,
    target: &Target,
    old: File,
    tmp: &CStr,
    file: File,
    same_dir: bool,
    steps: &Steps,
) -> Result<Option<File>, Through> {
    let untouched = |e: io::Error| Through::NotOpened(e.to_string());
    let mut out = io::BufWriter::new(file);
    fill(&mut out).map_err(untouched)?;
    let file = out.into_inner().map_err(|e| untouched(e.into_error()))?;
    (steps.sync)(&file).map_err(untouched)?;
    let meta = old.metadata().map_err(untouched)?;
    let tmp_meta = file.metadata().map_err(untouched)?;
    if !same_dir || needs_write_through(meta.nlink(), owner(&meta), owner(&tmp_meta), (steps.xattrs)(&old)) {
        if !target.in_place() {
            return Err(Through::Changed);
        }
        let mut open = || (steps.empty)(&old).map(|()| &old);
        write_through(&mut &file, tmp_meta.len(), &mut open, &|f| (steps.sync)(f))?;
        return Ok(None);
    }
    (steps.set_mode)(&file, meta.permissions()).map_err(untouched)?;
    // Closed first: a Windows-backed mount may refuse to rename an open file
    // or to replace one.
    drop((old, file));
    if !target.in_place() || still_at(&target.dir, tmp, &tmp_meta).is_none() {
        return Err(Through::Changed);
    }
    (steps.rename)(&target.dir, tmp, &target.name).map_err(untouched)?;
    Ok(still_at(&target.dir, &target.name, &tmp_meta))
}

/// Whether `m` describes the open file `f`: same device and inode.
pub(crate) fn is_open_file(m: io::Result<Metadata>, f: &File) -> bool {
    matches!((m, f.metadata()), (Ok(a), Ok(b)) if same_file(&a, &b))
}

/// Removes `f`, the file this call created as `path`, and says whether it
/// did. Something may have put another file under the name since
/// (path-guard-p1), or switched a link in the path (link-swap-p1), so the
/// directory is opened once: the name must be `f` in that directory, and is
/// removed from that same directory, wherever `path` leads by then. What is
/// left is the name itself being replaced there between the two calls.
/// `checked` runs between them, for the tests.
fn remove_created(path: &Path, f: &File, checked: &dyn Fn()) -> bool {
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    match (open_dir(parent), path.file_name().map(c_name), f.metadata()) {
        (Ok(dir), Some(Ok(name)), Ok(ours)) => remove_at(&dir, &name, &ours, checked),
        _ => false,
    }
}

/// Removes `name` from the open directory `dir` if it is still the file
/// `ours` describes.
fn remove_at(dir: &File, name: &CStr, ours: &Metadata, checked: &dyn Fn()) -> bool {
    if still_at(dir, name, ours).is_none() {
        return false;
    }
    checked();
    // SAFETY: `dir` and `name` outlive the call.
    unsafe { libc::unlinkat(dir.as_raw_fd(), name.as_ptr(), 0) == 0 }
}

/// Creates `path`, which did not exist, with what `fill` writes: O_EXCL,
/// the default mode (0666 less the umask, as `std::fs::write` gives), then
/// fsync. On a failure the file this call created is removed, so no
/// partial file is left. The open file is returned.
pub(crate) fn create_new_with(
    path: &Path,
    fill: &mut dyn FnMut(&mut File) -> io::Result<()>,
    sync: &dyn Fn(&File) -> io::Result<()>,
) -> Result<File, NewFileError> {
    let mut f = match OpenOptions::new().write(true).create_new(true).open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Err(NewFileError::Exists),
        Err(e) => return Err(NewFileError::Failed { error: e.to_string(), removed: true }),
    };
    let result = fill(&mut f).and_then(|()| sync(&f));
    match result {
        Ok(()) => Ok(f),
        Err(e) => {
            let removed = remove_created(path, &f, &|| {});
            drop(f);
            Err(NewFileError::Failed { error: e.to_string(), removed })
        }
    }
}

/// A new temporary file in `dir`, never one that was there:
/// `.{name}.temur-{tag}-{pid}-{n}.tmp` for n below [`TEMP_TRIES`], the next
/// n on AlreadyExists, mode 0600. Open for reading too: a write-through
/// reads it back.
pub(crate) fn create_temp(dir: &File, name: &str, tag: &str) -> Result<Temp, TempError> {
    let pid = std::process::id();
    let mut last = String::new();
    for n in 0..TEMP_TRIES {
        last = format!(".{name}.temur-{tag}-{pid}-{n}.tmp");
        let tmp = c_name(OsStr::new(&last)).map_err(|e| TempError::Other(e.to_string()))?;
        match open_at(dir, &tmp, libc::O_RDWR | libc::O_CREAT | libc::O_EXCL) {
            Ok(file) => return Ok(Temp { name: tmp, file }),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => return Err(TempError::Denied(e.to_string())),
            Err(e) => return Err(TempError::Other(e.to_string())),
        }
    }
    Err(TempError::Other(format!("could not create a temporary file beside it: {last} already exists")))
}

/// A rename gives the file a new inode with the writing user's owner and
/// group and no extended attributes; writing through keeps the inode. So a
/// file with more than one hard link, another owner or group than a new
/// file here gets, or extended attributes outside `security.`, is written
/// through.
pub(crate) fn needs_write_through(links: u64, target_ids: (u32, u32), new_ids: (u32, u32), xattrs: bool) -> bool {
    links > 1 || target_ids != new_ids || xattrs
}

#[derive(Debug)]
pub(crate) enum Through {
    /// The target could not be opened; nothing was truncated.
    NotOpened(String),
    /// Opened (so truncated) and not written in full, twice.
    Failed(String),
    /// See [`WriteError::Changed`].
    Changed,
}

/// Copies `len` bytes of `source` into the target `open` truncates and
/// opens, then `finish`es it. A failure after the open is retried once from
/// the start of `source` (the restore); the caller keeps `source` until
/// this returns Ok.
pub(crate) fn write_through<S, W>(
    source: &mut S,
    len: u64,
    open: &mut dyn FnMut() -> io::Result<W>,
    finish: &dyn Fn(&mut W) -> io::Result<()>,
) -> Result<(), Through>
where
    S: Read + Seek,
    W: Write,
{
    let mut last = String::new();
    for attempt in 0..2u32 {
        let mut w = match open() {
            Ok(w) => w,
            Err(e) if attempt == 0 => return Err(Through::NotOpened(e.to_string())),
            Err(e) => return Err(Through::Failed(e.to_string())),
        };
        let pass = (|| -> io::Result<()> {
            source.seek(io::SeekFrom::Start(0))?;
            // As trait objects: the file-to-file copy the types would pick is
            // over 2 KB of code for a rare path.
            let copied = io::copy(&mut (source as &mut dyn Read), &mut (&mut w as &mut dyn Write))?;
            if copied != len {
                return Err(io::Error::other(format!("wrote {copied} of {len} bytes")));
            }
            w.flush()?;
            finish(&mut w)
        })();
        match pass {
            Ok(()) => return Ok(()),
            Err(e) => last = e.to_string(),
        }
    }
    Err(Through::Failed(last))
}

/// Whether a `listxattr` name list (NUL-separated) holds a name outside
/// `security.`. Those are skipped: on SELinux systems every file carries
/// `security.selinux`, and a renamed file gets the label a new file there
/// gets.
pub(crate) fn names_need_through(list: &[u8]) -> bool {
    list.split(|b| *b == 0).filter(|n| !n.is_empty()).any(|n| !n.starts_with(b"security."))
}

/// Row C: extended attributes (ACLs are `system.posix_acl_*`) a rename
/// would drop. The size is queried first, then the names; ERANGE (the list
/// grew in between) is retried once. A filesystem without xattrs (ENOTSUP)
/// has none; any other failure answers true, so the file is written
/// through rather than risk dropping them.
pub(crate) fn has_xattrs_outside_security(f: &File) -> bool {
    let fd = f.as_raw_fd();
    for _ in 0..2u32 {
        // SAFETY: `f` is open; a null list with size 0 asks only for the
        // size.
        let size = unsafe { libc::flistxattr(fd, std::ptr::null_mut(), 0) };
        if size < 0 {
            let errno = io::Error::last_os_error().raw_os_error();
            return errno != Some(libc::ENOTSUP);
        }
        let want = size as u64;
        if want == 0 {
            return false;
        }
        let Ok(len) = usize::try_from(want) else {
            return true;
        };
        let mut buf = vec![0u8; len];
        // SAFETY: `buf` holds `len` writable bytes.
        let got = unsafe { libc::flistxattr(fd, buf.as_mut_ptr().cast(), len) };
        if got < 0 {
            if io::Error::last_os_error().raw_os_error() == Some(libc::ERANGE) {
                continue;
            }
            return true;
        }
        let got = got as u64;
        buf.truncate(usize::try_from(got).unwrap_or(len));
        return names_need_through(&buf);
    }
    true
}

fn owner(meta: &Metadata) -> (u32, u32) {
    (meta.uid(), meta.gid())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_through_is_for_links_other_owners_and_xattrs() {
        assert!(!needs_write_through(1, (1000, 1000), (1000, 1000), false));
        assert!(needs_write_through(2, (1000, 1000), (1000, 1000), false));
        assert!(needs_write_through(1, (0, 1000), (1000, 1000), false));
        assert!(needs_write_through(1, (1000, 50), (1000, 1000), false));
        assert!(needs_write_through(1, (1000, 1000), (1000, 1000), true));
    }

    #[test]
    fn only_names_outside_security_need_write_through() {
        assert!(!names_need_through(b""));
        assert!(!names_need_through(b"security.selinux\0"));
        assert!(names_need_through(b"user.x\0"));
        assert!(names_need_through(b"system.posix_acl_access\0"));
        assert!(names_need_through(b"security.selinux\0trusted.y\0"));
    }

    /// write-ident-p1: no creation time where the call failed or the file
    /// system has none; device and inode are compared all the same.
    #[test]
    fn a_file_without_a_creation_time_is_told_by_device_and_inode() {
        let mut buf = [7u32; 64];
        (buf[0], buf[20], buf[21], buf[22]) = (STATX_BTIME | 1, 1, 2, 3);
        assert_eq!(birth_in(true, &buf), [1, 2, 3]);
        assert_eq!(birth_in(false, &buf), [0; 3]);
        buf[0] = !STATX_BTIME;
        assert_eq!(birth_in(true, &buf), [0; 3]);
        // procfs has none.
        let (a, b) = (File::open("/proc/self/stat").unwrap(), File::open("/proc/self/status").unwrap());
        assert_eq!(born(&a), [0; 3]);
        assert_eq!(FileId::of(&a), FileId::of(&a));
        assert_ne!(FileId::of(&a), FileId::of(&b));
    }

    /// write-ident-p1: the kernel's answer is read from the right place: the
    /// creation time stays when the file changes, and std, where it has one
    /// (not on musl), gives the same.
    #[test]
    fn the_creation_time_is_the_kernels() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a");
        std::fs::write(&p, "one").unwrap();
        let id = FileId::of(&File::open(&p).unwrap());
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&p, "two, in place").unwrap();
        let f = File::open(&p).unwrap();
        assert_eq!(FileId::of(&f), id);
        if let Ok(t) = f.metadata().unwrap().created() {
            let t = t.duration_since(std::time::UNIX_EPOCH).unwrap();
            assert_eq!(id.born, [t.as_secs() as u32, (t.as_secs() >> 32) as u32, t.subsec_nanos()]);
        }
    }

    /// A writer that fails after a few bytes on chosen passes.
    struct Flaky<'a> {
        out: &'a std::cell::RefCell<Vec<u8>>,
        fail: bool,
    }

    impl Write for Flaky<'_> {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if self.fail && !self.out.borrow().is_empty() {
                return Err(io::Error::other("disk full"));
            }
            let n = if self.fail { buf.len().min(3) } else { buf.len() };
            self.out.borrow_mut().extend_from_slice(&buf[..n]);
            Ok(n)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// v048: the write-through restores once from the kept copy, and says
    /// when it could not; an open failure touched nothing.
    #[test]
    fn write_through_restores_once_then_reports() {
        let data = b"the edited workbook".to_vec();
        let len = data.len() as u64;
        let out = std::cell::RefCell::new(Vec::new());
        let finish = |_: &mut Flaky| Ok(());
        // Fails on the first pass (truncated, 3 bytes), succeeds on the second.
        let mut pass = 0u32;
        let mut open = || {
            pass += 1;
            out.borrow_mut().clear();
            Ok(Flaky { out: &out, fail: pass == 1 })
        };
        let mut src = io::Cursor::new(data.clone());
        assert!(write_through(&mut src, len, &mut open, &finish).is_ok());
        assert_eq!(*out.borrow(), data);
        // Fails both passes.
        let mut open = || {
            out.borrow_mut().clear();
            Ok(Flaky { out: &out, fail: true })
        };
        let mut src = io::Cursor::new(data.clone());
        assert!(matches!(write_through(&mut src, len, &mut open, &finish), Err(Through::Failed(e)) if e == "disk full"));
        // The target cannot be opened: nothing truncated.
        let mut open = || -> io::Result<Flaky> { Err(io::Error::from(io::ErrorKind::PermissionDenied)) };
        let mut src = io::Cursor::new(data.clone());
        assert!(matches!(write_through(&mut src, len, &mut open, &finish), Err(Through::NotOpened(_))));
        // A short source is a failure, not a success.
        let mut open = || {
            out.borrow_mut().clear();
            Ok(Flaky { out: &out, fail: false })
        };
        let mut src = io::Cursor::new(data.clone());
        assert!(matches!(write_through(&mut src, len + 1, &mut open, &finish), Err(Through::Failed(e)) if e.starts_with("wrote 19 of 20 bytes")));
    }

    /// v048: a temporary file is created 0600 (no group or other bits under
    /// any umask), a name that exists is skipped and left alone, and 16
    /// taken names refuse.
    #[cfg(unix)]
    #[test]
    fn temp_files_are_new_and_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let pid = std::process::id();
        let d = open_dir(dir.path()).unwrap();
        let made = |t: &Temp| t.name.to_str().unwrap().to_string();
        let p = create_temp(&d, "a.xlsx", "edit").unwrap();
        assert_eq!(made(&p), format!(".a.xlsx.temur-edit-{pid}-0.tmp"));
        assert_eq!(std::fs::metadata(dir.path().join(made(&p))).unwrap().permissions().mode() & 0o077, 0);
        let q = create_temp(&d, "a.xlsx", "edit").unwrap();
        assert_eq!(made(&q), format!(".a.xlsx.temur-edit-{pid}-1.tmp"));
        for n in 2..TEMP_TRIES {
            std::fs::write(dir.path().join(format!(".a.xlsx.temur-edit-{pid}-{n}.tmp")), b"theirs").unwrap();
        }
        let Err(TempError::Other(err)) = create_temp(&d, "a.xlsx", "edit") else { panic!("expected Other") };
        assert_eq!(err, format!("could not create a temporary file beside it: .a.xlsx.temur-edit-{pid}-15.tmp already exists"));
        assert_eq!(std::fs::read(dir.path().join(format!(".a.xlsx.temur-edit-{pid}-15.tmp"))).unwrap(), b"theirs");
        assert_eq!(made(&create_temp(&d, "b.txt", "write").unwrap()), format!(".b.txt.temur-write-{pid}-0.tmp"));
    }

    // ---------------------------------------- v050: a failure at each step

    const OLD: &[u8] = b"old content\n";
    const NEW: &[u8] = b"new content, longer than the old\n";

    fn fixture() -> (tempfile::TempDir, tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let fallback = tempfile::tempdir().unwrap();
        let target = dir.path().join("f.txt");
        std::fs::write(&target, OLD).unwrap();
        (dir, fallback, target)
    }

    fn temps_in(dir: &Path) -> Vec<String> {
        std::fs::read_dir(dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.contains(".temur-"))
            .collect()
    }

    fn new_fill() -> impl FnMut(&mut dyn Write) -> io::Result<()> {
        |w: &mut dyn Write| w.write_all(NEW)
    }

    fn find(p: &Path) -> Target {
        Target::find(p).unwrap()
    }

    fn untouched(r: Result<(), WriteError>, target: &Path, dirs: &[&Path], want: &str) {
        match r {
            Err(WriteError::Untouched(e)) => assert!(e.contains(want), "{e}"),
            other => panic!("expected Untouched({want}), got {other:?}"),
        }
        assert_eq!(std::fs::read(target).unwrap(), OLD);
        for d in dirs {
            assert!(temps_in(d).is_empty(), "{:?}", temps_in(d));
        }
    }

    fn fail(what: &'static str) -> io::Error {
        io::Error::other(what)
    }

    #[test]
    fn the_normal_path_renames_and_leaves_no_temp() {
        let (dir, fb, target) = fixture();
        replace_with(&mut find(&target), "edit", &mut new_fill(), &REAL, fb.path()).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), NEW);
        assert!(temps_in(dir.path()).is_empty());
    }

    #[test]
    fn a_failure_before_the_rename_leaves_the_target_and_no_temp() {
        let (dir, fb, target) = fixture();
        let dirs = [dir.path(), fb.path()];
        // temp create (not EACCES)
        let s = Steps { create_temp: &|_, _, _| Err(TempError::Other("no inodes".into())), ..REAL };
        untouched(replace_with(&mut find(&target), "edit", &mut new_fill(), &s, fb.path()), &target, &dirs, "no inodes");
        // fill
        let mut bad_fill = |w: &mut dyn Write| -> io::Result<()> {
            w.write_all(b"half")?;
            Err(fail("fill failed"))
        };
        untouched(replace_with(&mut find(&target), "edit", &mut bad_fill, &REAL, fb.path()), &target, &dirs, "fill failed");
        // fsync
        let s = Steps { sync: &|_| Err(fail("fsync failed")), ..REAL };
        untouched(replace_with(&mut find(&target), "edit", &mut new_fill(), &s, fb.path()), &target, &dirs, "fsync failed");
        // final mode
        let s = Steps { set_mode: &|_, _| Err(fail("chmod failed")), ..REAL };
        untouched(replace_with(&mut find(&target), "edit", &mut new_fill(), &s, fb.path()), &target, &dirs, "chmod failed");
        // rename
        let s = Steps { rename: &|_, _, _| Err(fail("rename failed")), ..REAL };
        untouched(replace_with(&mut find(&target), "edit", &mut new_fill(), &s, fb.path()), &target, &dirs, "rename failed");
        // the writable probe (row H)
        let s = Steps { probe: &|_| Err(io::Error::from(io::ErrorKind::PermissionDenied)), ..REAL };
        untouched(replace_with(&mut find(&target), "edit", &mut new_fill(), &s, fb.path()), &target, &dirs, "ermission denied");
    }

    /// Row D: the directory refuses the temporary, so it is made in the
    /// fallback directory and the target is written through from it.
    #[test]
    fn an_unwritable_directory_uses_the_fallback_and_writes_through() {
        let (dir, fb, target) = fixture();
        let create = |d: &File, n: &str, t: &str| {
            if is_open_file(std::fs::metadata(dir.path()), d) {
                Err(TempError::Denied("Permission denied (os error 13)".into()))
            } else {
                create_temp(d, n, t)
            }
        };
        // A rename must not be used: the temp is in another directory.
        let s = Steps { create_temp: &create, rename: &|_, _, _| panic!("renamed"), ..REAL };
        replace_with(&mut find(&target), "edit", &mut new_fill(), &s, fb.path()).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), NEW);
        assert!(temps_in(fb.path()).is_empty());
        // The fallback refuses too: untouched, with the exact text.
        let s = Steps { create_temp: &|_, _, _| Err(TempError::Denied("Permission denied (os error 13)".into())), ..REAL };
        match replace_with(&mut find(&target), "edit", &mut new_fill(), &s, fb.path()) {
            Err(WriteError::Untouched(e)) => assert_eq!(
                e,
                format!("could not create a temporary file beside it or in {}: Permission denied (os error 13)", fb.path().display())
            ),
            other => panic!("{other:?}"),
        }
        assert_eq!(std::fs::read(&target).unwrap(), NEW);
    }

    /// Rows A-D share the write-through: an open failure touches nothing; a
    /// failure after the truncate is retried once from the kept copy; two
    /// failures keep the copy, complete, and name it.
    #[test]
    fn write_through_failures_keep_the_new_content() {
        let (dir, fb, target) = fixture();
        let through = |_: &File| true;
        // open fails: untouched, temp removed
        let s = Steps { xattrs: &through, empty: &|_| Err(fail("open failed")), ..REAL };
        untouched(replace_with(&mut find(&target), "edit", &mut new_fill(), &s, fb.path()), &target, &[dir.path()], "open failed");
        // the first pass fails after the truncate, the restore succeeds
        // sync call 1 is the temp's own fsync; call 2 ends the first pass
        // over the target, call 3 the restore.
        let passes = std::cell::Cell::new(0u32);
        let sync = |f: &File| {
            passes.set(passes.get() + 1);
            if passes.get() == 2 { Err(fail("EIO")) } else { f.sync_all() }
        };
        let s = Steps { xattrs: &through, sync: &sync, ..REAL };
        replace_with(&mut find(&target), "edit", &mut new_fill(), &s, fb.path()).unwrap();
        assert_eq!(passes.get(), 3);
        assert_eq!(std::fs::read(&target).unwrap(), NEW);
        assert!(temps_in(dir.path()).is_empty());
        // both passes fail: Incomplete, the temp kept with the full new content
        std::fs::write(&target, OLD).unwrap();
        let calls = std::cell::Cell::new(0u32);
        let sync = |f: &File| {
            calls.set(calls.get() + 1);
            if calls.get() == 1 { f.sync_all() } else { Err(fail("disk full")) }
        };
        let s = Steps { xattrs: &through, sync: &sync, ..REAL };
        match replace_with(&mut find(&target), "edit", &mut new_fill(), &s, fb.path()) {
            Err(WriteError::Incomplete { error, temp }) => {
                assert_eq!(error, "disk full");
                assert_eq!(temp.parent().unwrap(), dir.path());
                assert_eq!(std::fs::read(&temp).unwrap(), NEW);
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(temps_in(dir.path()).len(), 1);
    }

    #[test]
    fn a_new_file_is_removed_when_its_write_fails() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("n.txt");
        let bad = |w: &mut dyn Write| -> io::Result<()> {
            w.write_all(b"part")?;
            Err(fail("No space left on device (os error 28)"))
        };
        match create_new_with(&p, &mut |f| bad(f), &File::sync_all) {
            Err(NewFileError::Failed { error, removed: true }) => assert_eq!(error, "No space left on device (os error 28)"),
            other => panic!("{other:?}"),
        }
        assert!(!p.exists());
        match create_new_with(&p, &mut |f| new_fill()(f), &|_| Err(fail("fsync failed"))) {
            Err(NewFileError::Failed { error, removed: true }) => assert_eq!(error, "fsync failed"),
            other => panic!("{other:?}"),
        }
        assert!(!p.exists());
        let new = || create_new_with(&p, &mut |f| new_fill()(f), &File::sync_all);
        new().unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), NEW);
        assert!(matches!(new(), Err(NewFileError::Exists)));
    }

    /// link-swap-p1: the directory is switched between the check and the
    /// delete, as a link and as a real directory: the created file goes and
    /// the older one stays. Switched before the check, nothing is deleted.
    #[test]
    fn a_failed_new_file_never_takes_an_older_one_with_it() {
        use std::os::unix::fs::symlink;
        for linked in [true, false] {
            for before in [false, true] {
                let tmp = tempfile::tempdir().unwrap();
                let at = |p: &str| tmp.path().join(p);
                for d in ["a", "z"] {
                    std::fs::create_dir(at(d)).unwrap();
                }
                std::fs::write(at("z/n.txt"), OLD).unwrap();
                symlink("a", at("cur")).unwrap();
                let switch = || {
                    if linked {
                        std::fs::remove_file(at("cur")).unwrap();
                    } else {
                        std::fs::rename(at("a"), at("moved")).unwrap();
                    }
                    symlink("z", at(if linked { "cur" } else { "a" })).unwrap();
                };
                let path = at(if linked { "cur/n.txt" } else { "a/n.txt" });
                let f = File::create_new(&path).unwrap();
                if before {
                    switch();
                }
                let removed = remove_created(&path, &f, &|| {
                    assert!(!before);
                    switch()
                });
                assert_eq!(std::fs::read(at("z/n.txt")).unwrap(), OLD, "linked {linked} before {before}");
                assert_eq!(removed, !before);
                assert_eq!(at(if linked { "a/n.txt" } else { "moved/n.txt" }).exists(), before);
            }
        }
    }

    /// text-swap-p1: the target's directory is switched for a link to
    /// another one right before each step in turn, for the rename, the
    /// write-through and the fallback directory. The held file is changed
    /// and the older file of the same name keeps its bytes and its mode. So
    /// does a file put there under the temporary's exact name.
    #[test]
    fn a_directory_switched_before_any_step_reaches_no_other_file() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        const STEPS: [&str; 7] = ["probe", "create", "sync", "xattrs", "mode", "rename", "empty"];
        for way in ["rename", "through", "fallback"] {
            for at_step in STEPS {
                let tmp = tempfile::tempdir().unwrap();
                let at = |p: &str| tmp.path().join(p);
                for d in ["d", "z", "fb"] {
                    std::fs::create_dir(at(d)).unwrap();
                }
                std::fs::write(at("d/f.txt"), OLD).unwrap();
                std::fs::write(at("z/f.txt"), b"older").unwrap();
                std::fs::set_permissions(at("z/f.txt"), PermissionsExt::from_mode(0o640)).unwrap();
                let mut target = find(&at("d/f.txt"));
                let switched = std::cell::Cell::new(false);
                let planted = std::cell::RefCell::new(Vec::new());
                let step = |name: &str| {
                    if name == at_step && !switched.replace(true) {
                        std::fs::rename(at("d"), at("moved")).unwrap();
                        symlink("z", at("d")).unwrap();
                        std::fs::rename(at("fb"), at("fb-moved")).unwrap();
                        symlink("z", at("fb")).unwrap();
                        for name in temps_in(&at("moved")).into_iter().chain(temps_in(&at("fb-moved"))) {
                            std::fs::write(at("z").join(&name), b"planted").unwrap();
                            std::fs::set_permissions(at("z").join(&name), PermissionsExt::from_mode(0o604)).unwrap();
                            planted.borrow_mut().push(name);
                        }
                    }
                };
                let first = std::cell::Cell::new(true);
                let ours = std::fs::metadata(at("d/f.txt")).unwrap();
                let s = Steps {
                    probe: &|t| (step("probe"), real_probe(t)).1,
                    create_temp: &|d, n, t| {
                        step("create");
                        if way == "fallback" && first.replace(false) {
                            return Err(TempError::Denied("no".into()));
                        }
                        create_temp(d, n, t)
                    },
                    sync: &|f| (step("sync"), f.sync_all()).1,
                    xattrs: &|f| {
                        step("xattrs");
                        assert!(same_file(&f.metadata().unwrap(), &ours), "asked about another file");
                        way == "through"
                    },
                    set_mode: &|f, p| (step("mode"), f.set_permissions(p)).1,
                    rename: &|d, a, b| (step("rename"), real_rename(d, a, b)).1,
                    empty: &|f| (step("empty"), real_empty(f)).1,
                };
                replace_with(&mut target, "edit", &mut new_fill(), &s, &at("fb")).unwrap();
                let mine = if switched.get() { "moved/f.txt" } else { "d/f.txt" };
                assert_eq!(std::fs::read(at(mine)).unwrap(), NEW, "{way} {at_step}");
                assert_eq!(std::fs::read(at("z/f.txt")).unwrap(), b"older", "{way} {at_step}");
                assert_eq!(std::fs::metadata(at("z/f.txt")).unwrap().permissions().mode() & 0o777, 0o640);
                for name in planted.borrow().iter() {
                    let p = at("z").join(name);
                    assert_eq!(std::fs::read(&p).unwrap(), b"planted", "{way} {at_step}");
                    assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o604, "{way} {at_step}");
                    std::fs::remove_file(p).unwrap();
                }
                for d in ["d", "z", "fb", "moved", "fb-moved"].into_iter().filter(|d| at(d).exists()) {
                    assert!(temps_in(&at(d)).is_empty(), "{way} {at_step} {d}");
                }
                // Each way runs its own steps, so every one was switched at.
                let runs = match at_step {
                    "mode" | "rename" => way == "rename",
                    "empty" => way != "rename",
                    "xattrs" => way != "fallback",
                    _ => true,
                };
                assert_eq!(switched.get(), runs, "{way} {at_step}");
            }
        }
    }

    /// Another file put under the target's own name, or under the temporary
    /// one's, before the last check: refused, and neither file is touched.
    #[test]
    fn a_name_that_is_another_file_by_now_is_refused() {
        for through in [false, true] {
            for taken in ["target", "temp"] {
                let (dir, fb, target) = fixture();
                let mut held = find(&target);
                let take = |_: &File| {
                    let name = if taken == "target" { target.clone() } else { dir.path().join(&temps_in(dir.path())[0]) };
                    std::fs::write(dir.path().join("new"), b"theirs").unwrap();
                    std::fs::rename(dir.path().join("new"), name).unwrap();
                    through
                };
                let s = Steps { xattrs: &take, ..REAL };
                let result = replace_with(&mut held, "edit", &mut new_fill(), &s, fb.path());
                if (through, taken) == (true, "temp") {
                    // Not reached by name: the open temporary file is read.
                    result.unwrap();
                    assert_eq!(std::fs::read(&target).unwrap(), NEW);
                    assert_eq!(temps_in(dir.path()).len(), 1);
                    continue;
                }
                assert!(matches!(result, Err(WriteError::Changed)), "{through} {taken}");
                let want: &[u8] = if taken == "target" { b"theirs" } else { OLD };
                assert_eq!(std::fs::read(&target).unwrap(), want);
                assert_eq!(temps_in(dir.path()).len(), usize::from(taken == "temp"));
            }
        }
    }

    /// The walk opens no link, a link as the target is followed first and
    /// stays a link, and a directory that can be searched but not listed is
    /// no obstacle.
    #[test]
    fn a_target_is_found_through_links_and_search_only_directories() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let (dir, fb, target) = fixture();
        let root = dir.path().canonicalize().unwrap();
        std::fs::create_dir(root.join("sub")).unwrap();
        std::fs::rename(&target, root.join("sub/f.txt")).unwrap();
        symlink("sub", root.join("project")).unwrap();
        symlink("project/f.txt", root.join("link.txt")).unwrap();
        let mode = |m| std::fs::set_permissions(root.join("sub"), PermissionsExt::from_mode(m)).unwrap();
        mode(0o311);
        let mut held = find(&root.join("link.txt"));
        assert_eq!(held.real, root.join("sub/f.txt"));
        replace_with(&mut held, "edit", &mut new_fill(), &REAL, fb.path()).unwrap();
        mode(0o755);
        assert_eq!(std::fs::read(root.join("sub/f.txt")).unwrap(), NEW);
        assert_eq!(std::fs::read_link(root.join("link.txt")).unwrap(), Path::new("project/f.txt"));
        let d = open_dir(&root).unwrap();
        assert!(open_at(&d, c"project", libc::O_PATH | libc::O_DIRECTORY).is_err());
        assert!(open_at(&d, c"sub", libc::O_PATH | libc::O_DIRECTORY).is_ok());
    }

    /// A mount may set a file's time when it is closed or renamed: the target
    /// holds the new file afterwards, with its size and time as they are then.
    #[test]
    fn the_target_holds_the_new_file_as_it_is_after_the_rename() {
        for through in [false, true] {
            let (_dir, fb, target) = fixture();
            let mut held = find(&target);
            let later = std::time::SystemTime::now() + std::time::Duration::from_secs(100);
            let rename = |d: &File, a: &CStr, b: &CStr| {
                real_rename(d, a, b)?;
                File::options().write(true).open(&target)?.set_modified(later)
            };
            let s = Steps { rename: &rename, xattrs: &|_| through, ..REAL };
            replace_with(&mut held, "write", &mut new_fill(), &s, fb.path()).unwrap();
            let (now, there) = (held.metadata().unwrap(), std::fs::metadata(&target).unwrap());
            assert!(same_file(&now, &there), "{through}");
            assert_eq!((now.len(), now.modified().unwrap()), (NEW.len() as u64, there.modified().unwrap()));
        }
    }

    /// A FIFO is written directly. Switched after it was found, the one found
    /// gets the content; with another file under its name, nothing does.
    #[test]
    fn a_fifo_is_written_directly_and_only_the_one_found() {
        use std::os::unix::fs::{symlink, FileTypeExt, OpenOptionsExt};
        for case in ["plain", "directory switched", "name taken"] {
            let tmp = tempfile::tempdir().unwrap();
            let at = |p: &str| tmp.path().join(p);
            for d in ["d", "z"] {
                std::fs::create_dir(at(d)).unwrap();
            }
            std::fs::write(at("z/f"), b"older").unwrap();
            let name = c_name(at("d/f").as_os_str()).unwrap();
            assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
            // A reader, so that opening the FIFO for writing does not block.
            let mut reader = OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(at("d/f")).unwrap();
            let mut held = find(&at("d/f"));
            match case {
                "directory switched" => {
                    std::fs::rename(at("d"), at("moved")).unwrap();
                    symlink("z", at("d")).unwrap();
                }
                "name taken" => std::fs::rename(at("z/f"), at("d/f")).unwrap(),
                _ => {}
            }
            let result = replace_with(&mut held, "write", &mut new_fill(), &REAL, tmp.path());
            let other = if case == "name taken" { "d/f" } else { "z/f" };
            assert_eq!(std::fs::read(at(other)).unwrap(), b"older", "{case}");
            let mut got = Vec::new();
            let _ = reader.read_to_end(&mut got);
            if case == "name taken" {
                assert!(matches!(result, Err(WriteError::Changed)), "{case}");
                assert!(got.is_empty());
            } else {
                result.unwrap();
                assert_eq!(got, NEW, "{case}");
                let there = if case == "plain" { "d/f" } else { "moved/f" };
                assert!(std::fs::metadata(at(there)).unwrap().file_type().is_fifo(), "{case}");
            }
        }
    }
}
