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
//! Moved here from edit/xlsx.rs (v048) and widened; xlsx keeps its texts.

use std::fs::{File, Metadata, OpenOptions, Permissions};
use std::io::{self, Read, Seek, Write};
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

/// Why a temporary file could not be created.
#[derive(Debug)]
pub(crate) enum TempError {
    /// The directory refuses new files (EACCES): row D's fallback applies.
    Denied(String),
    Other(String),
}

/// Each filesystem step, so a test can make any one of them fail.
pub(crate) struct Steps<'a> {
    pub create_temp: &'a dyn Fn(&Path, &str, &str) -> Result<(PathBuf, File), TempError>,
    pub probe: &'a dyn Fn(&Path) -> io::Result<()>,
    pub sync: &'a dyn Fn(&File) -> io::Result<()>,
    pub set_mode: &'a dyn Fn(&Path, Permissions) -> io::Result<()>,
    pub rename: &'a dyn Fn(&Path, &Path) -> io::Result<()>,
    pub open_through: &'a dyn Fn(&Path) -> io::Result<File>,
    pub xattrs: &'a dyn Fn(&Path) -> bool,
}

fn real_probe(target: &Path) -> io::Result<()> {
    OpenOptions::new().write(true).open(target).map(drop)
}

fn real_open_through(target: &Path) -> io::Result<File> {
    OpenOptions::new().write(true).truncate(true).open(target)
}

pub(crate) const REAL: Steps<'static> = Steps {
    create_temp: &create_temp,
    probe: &real_probe,
    sync: &File::sync_all,
    set_mode: &|p, perm| std::fs::set_permissions(p, perm),
    rename: &|a, b| std::fs::rename(a, b),
    open_through: &real_open_through,
    xattrs: &has_xattrs_outside_security,
};

/// Replaces the content of the existing file `target` (canonical: the
/// caller resolves symlinks, so a link stays a link) with what `fill`
/// writes. `tag` names the temporary (`edit` or `write`).
pub(crate) fn replace_existing(target: &Path, tag: &str, fill: Fill) -> Result<(), WriteError> {
    replace_with(target, tag, fill, &REAL, &std::env::temp_dir())
}

pub(crate) fn replace_with(
    target: &Path,
    tag: &str,
    fill: Fill,
    steps: &Steps,
    fallback_dir: &Path,
) -> Result<(), WriteError> {
    let untouched = |e: io::Error| WriteError::Untouched(e.to_string());
    let meta = std::fs::metadata(target).map_err(untouched)?;
    // Row G, and BEFORE the writable probe: opening a FIFO for writing
    // blocks until a reader appears, and a rename would replace a device
    // node with a regular file. A non-regular target is written directly,
    // as std::fs::write always did.
    if !meta.is_file() {
        let mut f = OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(target)
            .map_err(|e| WriteError::Direct(e.to_string()))?;
        return fill(&mut f).map_err(|e| WriteError::Direct(e.to_string()));
    }
    // Row H: a rename would replace a file the user cannot write (the
    // directory's permission is what a rename checks), so the target must
    // open for writing first. Not truncated: this open changes nothing.
    (steps.probe)(target).map_err(untouched)?;
    let dir = target
        .parent()
        .ok_or_else(|| WriteError::Untouched("the file has no directory".into()))?;
    let name = target.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let (tmp, file, elsewhere) = match (steps.create_temp)(dir, &name, tag) {
        Ok((p, f)) => (p, f, false),
        // Row D: a writable file in a directory that takes no new files.
        Err(TempError::Denied(_)) => match (steps.create_temp)(fallback_dir, &name, tag) {
            Ok((p, f)) => (p, f, true),
            Err(TempError::Denied(e) | TempError::Other(e)) => {
                return Err(WriteError::Untouched(format!(
                    "could not create a temporary file beside it or in {}: {e}",
                    fallback_dir.display()
                )))
            }
        },
        Err(TempError::Other(e)) => return Err(WriteError::Untouched(e)),
    };
    let result = place(fill, file, &tmp, target, &meta, elsewhere, steps);
    if let Err(WriteError::Untouched(_)) = result {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// The temporary filled and fsynced, then renamed over the target or
/// written through.
fn place(
    fill: Fill,
    file: File,
    tmp: &Path,
    target: &Path,
    meta: &Metadata,
    elsewhere: bool,
    steps: &Steps,
) -> Result<(), WriteError> {
    let untouched = |e: io::Error| WriteError::Untouched(e.to_string());
    let mut out = io::BufWriter::new(file);
    fill(&mut out).map_err(untouched)?;
    let file = out.into_inner().map_err(|e| untouched(e.into_error()))?;
    (steps.sync)(&file).map_err(untouched)?;
    let tmp_meta = file.metadata().map_err(untouched)?;
    drop(file);
    let through = elsewhere
        || needs_write_through(hard_links(meta), owner(meta), owner(&tmp_meta), (steps.xattrs)(target));
    if through {
        let mut source = File::open(tmp).map_err(untouched)?;
        let mut open = || (steps.open_through)(target);
        let finish = |f: &mut File| (steps.sync)(f);
        return match write_through(&mut source, tmp_meta.len(), &mut open, &finish) {
            Ok(()) => {
                let _ = std::fs::remove_file(tmp);
                Ok(())
            }
            Err(Through::NotOpened(e)) => Err(WriteError::Untouched(e)),
            Err(Through::Failed(error)) => Err(WriteError::Incomplete { error, temp: tmp.to_path_buf() }),
        };
    }
    (steps.set_mode)(tmp, meta.permissions()).map_err(untouched)?;
    (steps.rename)(tmp, target).map_err(untouched)
}

/// Creates `path`, which did not exist, with what `fill` writes: O_EXCL,
/// the default mode (0666 less the umask, as `std::fs::write` gives), then
/// fsync. On a failure the file this call created is removed, so no
/// partial file is left.
pub(crate) fn create_new(path: &Path, fill: Fill) -> Result<(), NewFileError> {
    create_new_with(path, &mut |f| fill(f), &File::sync_all).map(drop)
}

/// Whether `m` describes the open file `f`: same device and inode.
pub(crate) fn is_open_file(m: io::Result<Metadata>, f: &File) -> bool {
    use std::os::unix::fs::MetadataExt;
    matches!((m, f.metadata()), (Ok(a), Ok(b)) if (a.dev(), a.ino()) == (b.dev(), b.ino()))
}

/// Removes `f`, the file this call created as `path`, and says whether it
/// did. Something may have put another file under the name since
/// (path-guard-p1), or switched a link in the path (link-swap-p1), so the
/// directory is opened once: the name must be `f` in that directory, and is
/// removed from that same directory, wherever `path` leads by then. What is
/// left is the name itself being replaced there between the two calls.
/// `checked` runs between them, for the tests.
fn remove_created(path: &Path, f: &File, checked: &dyn Fn()) -> bool {
    use std::os::fd::AsRawFd;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let Some(Ok(name)) = path.file_name().map(|n| std::ffi::CString::new(n.as_bytes())) else {
        return false;
    };
    // O_PATH: a directory that can be written but not listed will do.
    let dir = OpenOptions::new().read(true).custom_flags(libc::O_PATH | libc::O_DIRECTORY).open(parent);
    let (Ok(dir), Ok(ours)) = (dir, f.metadata()) else {
        return false;
    };
    // SAFETY: `dir` and `name` outlive both calls, and `there` is a plain C
    // struct, valid as zeroes, that fstatat64 fills. The 64-bit call, as a
    // 32-bit inode number may not hold the file's.
    unsafe {
        let mut there: libc::stat64 = std::mem::zeroed();
        if libc::fstatat64(dir.as_raw_fd(), name.as_ptr(), &mut there, libc::AT_SYMLINK_NOFOLLOW) != 0
            || (there.st_dev, there.st_ino) != (ours.dev(), ours.ino())
        {
            return false;
        }
        checked();
        libc::unlinkat(dir.as_raw_fd(), name.as_ptr(), 0) == 0
    }
}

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
/// n on AlreadyExists, mode 0600 on unix.
pub(crate) fn create_temp(dir: &Path, name: &str, tag: &str) -> Result<(PathBuf, File), TempError> {
    let pid = std::process::id();
    let mut last = String::new();
    for n in 0..TEMP_TRIES {
        last = format!(".{name}.temur-{tag}-{pid}-{n}.tmp");
        let tmp = dir.join(&last);
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&tmp) {
            Ok(f) => return Ok((tmp, f)),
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
            let copied = io::copy(source, &mut w)?;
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
#[cfg(target_os = "linux")]
pub(crate) fn has_xattrs_outside_security(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(c) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
        return true;
    };
    for _ in 0..2u32 {
        // SAFETY: `c` is a valid NUL-terminated path; a null list with size
        // 0 asks only for the size.
        let size = unsafe { libc::listxattr(c.as_ptr(), std::ptr::null_mut(), 0) };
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
        let got = unsafe { libc::listxattr(c.as_ptr(), buf.as_mut_ptr().cast(), len) };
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

#[cfg(not(target_os = "linux"))]
pub(crate) fn has_xattrs_outside_security(_path: &Path) -> bool {
    false
}

#[cfg(unix)]
fn owner(meta: &Metadata) -> (u32, u32) {
    use std::os::unix::fs::MetadataExt;
    (meta.uid(), meta.gid())
}

#[cfg(not(unix))]
fn owner(_meta: &Metadata) -> (u32, u32) {
    (0, 0)
}

#[cfg(unix)]
fn hard_links(meta: &Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    meta.nlink()
}

#[cfg(not(unix))]
fn hard_links(_meta: &Metadata) -> u64 {
    1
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
        let (p, _f) = create_temp(dir.path(), "a.xlsx", "edit").unwrap();
        assert_eq!(p, dir.path().join(format!(".a.xlsx.temur-edit-{pid}-0.tmp")));
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o077, 0);
        let (q, _g) = create_temp(dir.path(), "a.xlsx", "edit").unwrap();
        assert_eq!(q, dir.path().join(format!(".a.xlsx.temur-edit-{pid}-1.tmp")));
        for n in 2..TEMP_TRIES {
            std::fs::write(dir.path().join(format!(".a.xlsx.temur-edit-{pid}-{n}.tmp")), b"theirs").unwrap();
        }
        let Err(TempError::Other(err)) = create_temp(dir.path(), "a.xlsx", "edit") else { panic!("expected Other") };
        assert_eq!(err, format!("could not create a temporary file beside it: .a.xlsx.temur-edit-{pid}-15.tmp already exists"));
        assert_eq!(std::fs::read(dir.path().join(format!(".a.xlsx.temur-edit-{pid}-15.tmp"))).unwrap(), b"theirs");
        let (w, _h) = create_temp(dir.path(), "b.txt", "write").unwrap();
        assert_eq!(w, dir.path().join(format!(".b.txt.temur-write-{pid}-0.tmp")));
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
        replace_with(&target, "edit", &mut new_fill(), &REAL, fb.path()).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), NEW);
        assert!(temps_in(dir.path()).is_empty());
    }

    #[test]
    fn a_failure_before_the_rename_leaves_the_target_and_no_temp() {
        let (dir, fb, target) = fixture();
        let dirs = [dir.path(), fb.path()];
        // temp create (not EACCES)
        let s = Steps { create_temp: &|_, _, _| Err(TempError::Other("no inodes".into())), ..REAL };
        untouched(replace_with(&target, "edit", &mut new_fill(), &s, fb.path()), &target, &dirs, "no inodes");
        // fill
        let mut bad_fill = |w: &mut dyn Write| -> io::Result<()> {
            w.write_all(b"half")?;
            Err(fail("fill failed"))
        };
        untouched(replace_with(&target, "edit", &mut bad_fill, &REAL, fb.path()), &target, &dirs, "fill failed");
        // fsync
        let s = Steps { sync: &|_| Err(fail("fsync failed")), ..REAL };
        untouched(replace_with(&target, "edit", &mut new_fill(), &s, fb.path()), &target, &dirs, "fsync failed");
        // final mode
        let s = Steps { set_mode: &|_, _| Err(fail("chmod failed")), ..REAL };
        untouched(replace_with(&target, "edit", &mut new_fill(), &s, fb.path()), &target, &dirs, "chmod failed");
        // rename
        let s = Steps { rename: &|_, _| Err(fail("rename failed")), ..REAL };
        untouched(replace_with(&target, "edit", &mut new_fill(), &s, fb.path()), &target, &dirs, "rename failed");
        // the writable probe (row H)
        let s = Steps { probe: &|_| Err(io::Error::from(io::ErrorKind::PermissionDenied)), ..REAL };
        untouched(replace_with(&target, "edit", &mut new_fill(), &s, fb.path()), &target, &dirs, "ermission denied");
    }

    /// Row D: the directory refuses the temporary, so it is made in the
    /// fallback directory and the target is written through from it.
    #[test]
    fn an_unwritable_directory_uses_the_fallback_and_writes_through() {
        let (dir, fb, target) = fixture();
        let here = dir.path().to_path_buf();
        let create = move |d: &Path, n: &str, t: &str| {
            if d == here {
                Err(TempError::Denied("Permission denied (os error 13)".into()))
            } else {
                create_temp(d, n, t)
            }
        };
        // A rename must not be used: the temp is in another directory.
        let s = Steps { create_temp: &create, rename: &|_, _| panic!("renamed"), ..REAL };
        replace_with(&target, "edit", &mut new_fill(), &s, fb.path()).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), NEW);
        assert!(temps_in(fb.path()).is_empty());
        // The fallback refuses too: untouched, with the exact text.
        let s = Steps { create_temp: &|_, _, _| Err(TempError::Denied("Permission denied (os error 13)".into())), ..REAL };
        match replace_with(&target, "edit", &mut new_fill(), &s, fb.path()) {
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
        let through = |_: &Path| true;
        // open fails: untouched, temp removed
        let s = Steps { xattrs: &through, open_through: &|_| Err(fail("open failed")), ..REAL };
        untouched(replace_with(&target, "edit", &mut new_fill(), &s, fb.path()), &target, &[dir.path()], "open failed");
        // the first pass fails after the truncate, the restore succeeds
        // sync call 1 is the temp's own fsync; call 2 ends the first pass
        // over the target, call 3 the restore.
        let passes = std::cell::Cell::new(0u32);
        let sync = |f: &File| {
            passes.set(passes.get() + 1);
            if passes.get() == 2 { Err(fail("EIO")) } else { f.sync_all() }
        };
        let s = Steps { xattrs: &through, sync: &sync, ..REAL };
        replace_with(&target, "edit", &mut new_fill(), &s, fb.path()).unwrap();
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
        match replace_with(&target, "edit", &mut new_fill(), &s, fb.path()) {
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
        create_new(&p, &mut new_fill()).unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), NEW);
        assert!(matches!(create_new(&p, &mut new_fill()), Err(NewFileError::Exists)));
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
}
