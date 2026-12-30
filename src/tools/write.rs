use super::{parse_input, resolve_path, Tool, ToolCtx, ToolError, ToolOutput};
use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Deserialize)]
struct Params {
    #[serde(rename = "filePath")]
    file_path: String,
    content: String,
}

/// The checks `execute` makes before it writes, in order:
/// resolve the path, the T18 key guard, the symlink checks, whether the
/// path exists ([`before_read_first`]), then read-first
/// ([`read_first`]). Shared with [`WriteTool::refusal_before_ask`] so the
/// two cannot drift. It takes `&ToolCtx` and only reads the file system
/// (metadata, link targets), so it changes nothing: it is run once before
/// the question and once more by `execute`.
fn before_guard(file_path: &str, ctx: &ToolCtx) -> Result<(std::path::PathBuf, bool), ToolError> {
    let (path, existed) = before_read_first(file_path, ctx)?;
    read_first(&path, existed, ctx)?;
    Ok((path, existed))
}

/// The checks in [`before_guard`] up to read-first: resolve the path, the
/// T18 key guard, the symlink checks, whether the path exists.
fn before_read_first(file_path: &str, ctx: &ToolCtx) -> Result<(std::path::PathBuf, bool), ToolError> {
    let path = resolve_path(ctx, file_path)?;
    // T18: writes deny too (overwriting a key is destruction and a
    // poisoning vector), and the check runs before create_dir_all so
    // nothing is ever created under a secrets dir.
    ctx.guard.check(&path)?;
    refuse_broken_link(&path, "write")?;
    let existed = path.exists();
    Ok((path, existed))
}

/// v050 (ROADMAP T64 P0a note): a dangling symlink is refused for every
/// extension. Following it would create the link's target, which the key
/// guard checked only as the link's own path. A link that cannot be
/// followed for another reason (a loop) is refused too, with the reason,
/// rather than reported later as a file created by something else. `tool`
/// is the name the refusal gives; spreadsheet shares this since
/// path-guard-p1.
pub(crate) fn refuse_broken_link(path: &std::path::Path, tool: &str) -> Result<(), ToolError> {
    if !std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        return Ok(());
    }
    match std::fs::metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let to = std::fs::read_link(path).map(|t| t.display().to_string()).unwrap_or_default();
            Err(ToolError::failed(format!(
                "{} is a symbolic link to {to}, which does not exist; {tool} does not create files through a dangling link. Write to the target path itself if that is the file you mean.",
                path.display()
            )))
        }
        Err(e) => Err(ToolError::failed(format!(
            "{} is a symbolic link {tool} cannot follow ({e}); nothing was written.",
            path.display()
        ))),
        Ok(_) => Ok(()),
    }
}

/// T19 read-first enforcement: the write prompt has always promised this
/// failure; for weak models the promise must be real. New files are
/// unaffected.
///
/// write-ident-p1: a path that was read may hold another file by now, moved
/// or renamed there by something else; that one has not been read. Not asked
/// for a document: only temur's own last write of one is ever replaced.
fn read_first(path: &std::path::Path, existed: bool, ctx: &ToolCtx) -> Result<(), ToolError> {
    if existed && !ctx.was_read(path) {
        return Err(ToolError::failed(format!(
            "{} exists but has not been read in this session. Read it first, or use edit for targeted changes.",
            path.display()
        )));
    }
    let is_document = path.extension().and_then(|e| e.to_str()).is_some_and(super::office::is_document);
    // A path that cannot be held is left to `write_text`, which says why.
    if existed && !is_document && super::safe_write::Target::find(path).is_ok_and(|t| !ctx.may_replace_held(&t, false)) {
        return Err(ToolError::failed(format!(
            "{} is not the file this session last read or wrote; nothing was written. Read it, then write again.",
            path.display()
        )));
    }
    Ok(())
}

pub struct WriteTool;

impl Tool for WriteTool {
    /// T46: The registry asks before dispatch: this tool has one
    /// question and no second one to compose with.
    fn approval_site(&self) -> crate::tools::ApprovalSite {
        crate::tools::ApprovalSite::Registry
    }

    fn name(&self) -> &'static str {
        "write"
    }
    fn description(&self) -> &'static str {
        include_str!("prompts/write.txt")
    }
    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "filePath": {"type": "string", "description": "The absolute path to the file to write (must be absolute, not relative)"},
                "content": {"type": "string", "description": "The content to write to the file"}
            },
            "required": ["filePath", "content"]
        })
    }

    /// Decided before the registry asks, through `execute`'s own checks in
    /// `execute`'s order (dogfood fixes p2, P1, 2026-12-08):
    /// - a check before read-first that would fail (the T18 key guard, a
    ///   dangling or looping link, arguments that do not parse): no
    ///   refusal here; the user is asked and `execute` gives that failure,
    ///   as before;
    /// - read-first: refused here, before the question. `execute` would
    ///   refuse the call whatever the answer, so asking first only cost a
    ///   question whose yes changed nothing (v0.45.8 dogfood: replacing an
    ///   unread workbook asked 2-3 times).
    fn refusal_before_ask(&self, input: &Value, ctx: &mut ToolCtx) -> Option<ToolError> {
        // `execute`'s parse succeeds exactly when both fields are strings
        // (`Params` ignores other keys), so this is the same test without
        // copying the content (parsing from &Value added about 22 KB to
        // the i686 binary, v056 G; a clone would copy every write's body).
        let file_path = input.get("filePath").and_then(Value::as_str)?;
        if !input.get("content").is_some_and(Value::is_string) {
            return None;
        }
        let (path, existed) = before_read_first(file_path, ctx).ok()?;
        read_first(&path, existed, ctx).err()
    }

    fn execute(&self, input: Value, ctx: &mut ToolCtx) -> Result<ToolOutput, ToolError> {
        let p: Params = parse_input(input)?;
        let (path, existed) = before_guard(&p.file_path, ctx)?;
        // T30 (T29 queue finding 6, measured 2026-08-12): a weak model
        // grepped, read three files, then wrote 8 bytes over the 30-byte
        // file holding the answer and reported success. The read-first
        // guard permitted it correctly (the model HAD just read it), so
        // nothing here is a guard defect; what was missing is any trace
        // that content was destroyed. The successful result now says so
        // whenever there was content to lose, with no smallness threshold:
        // deciding which overwrites are worth mentioning is a judgment the
        // tool has no standing to make. u64 because a file length is a file
        // length, not a pointer width.
        let prior_bytes: u64 = if existed {
            std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0)
        } else {
            0
        };
        // T54 P2 (D23): a .xlsx path means the content is CSV and the file
        // is a workbook. No new tool, no new parameter, no prompt cost:
        // the model already writes correct CSV today, it just had nowhere
        // to put it. Everything above this line (the guard, read-first,
        // the overwrite accounting) is untouched and applies unchanged.
        // T60: a .docx or .pdf path means the content is Markdown and the
        // file is a document, by the same rule. Same guard, same
        // read-first, same overwrite accounting above.
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_default();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| ToolError::failed(e.to_string()))?;
        }
        // overwrite-p1 (option a), replacing T64 P0a's move-aside: a write
        // over an existing document that is not temur's own last write of
        // that path in this session leaves that file untouched, and the
        // content goes to a new path beside it
        // ([`ToolCtx::document_write_target`]). temur's own document is
        // replaced directly (T65 P1). The rule keys on every extension read
        // extracts, not only the three written as documents: plain text
        // over an .ods is the same loss.
        let is_document = super::office::is_document(&ext);
        let redirect = if existed && is_document {
            ctx.document_write_target(&path)?
        } else {
            None
        };
        let target = redirect.clone().unwrap_or_else(|| path.clone());
        let target_existed = if redirect.is_some() { target.exists() } else { existed };
        let own = target_existed && is_document && ctx.is_own_document_write(&target);
        // How many characters the PDF's WinAnsi encoding could not hold
        // and wrote as `?`. Reported only when nonzero, so the model can
        // tell the user; every other path leaves it at zero.
        let mut outside_winansi: u64 = 0;
        // path-guard-p1: the guard once more, now that the directories exist
        // and the path resolves in full, right before the file is opened.
        ctx.guard.check(&target)?;
        #[cfg(test)]
        super::swap_tests::reach("checked");
        let written = match ext.as_str() {
            "xlsx" => save_document(ctx, &target, target_existed, &mut |open| super::office::write_csv_as_xlsx(open, &p.content)),
            "docx" => save_document(ctx, &target, target_existed, &mut |open| super::office::write_markdown_as_docx(open, &p.content)),
            "pdf" => save_document(ctx, &target, target_existed, &mut |open| {
                super::office::write_markdown_as_pdf(open, &p.content).map(|n| outside_winansi = n)
            }),
            _ => write_text(ctx, &target, target_existed, is_document, p.content.as_bytes()).map(|()| p.content.len() as u64),
        };
        // For a plain write this is the content's length; for a workbook or
        // a document it is the size of the file written.
        let written_bytes: u64 = match written {
            Ok(n) => n,
            Err(e) => {
                return Err(match &redirect {
                    // A new copy that failed half-way is already removed, so
                    // no broken document is left beside the original; one
                    // that something else created is not this call's to
                    // remove.
                    Some(_) => ToolError::failed(format!("{e}; {} was NOT changed", path.display())),
                    None => e,
                });
            }
        };
        let replaced = if prior_bytes > 0 {
            format!(", replaced {prior_bytes} bytes of prior content")
        } else {
            String::new()
        };
        let unencodable = if outside_winansi > 0 {
            format!(", {outside_winansi} characters outside WinAnsi replaced")
        } else {
            String::new()
        };
        let output = if redirect.is_some() {
            ctx.record_saved_beside(&path, &target);
            saved_beside(&path, &target, &format!("({written_bytes} bytes{unencodable})"))
        } else if own {
            format!("Replaced {} ({written_bytes} bytes{unencodable})", target.display())
        } else {
            format!(
                "{} {} ({written_bytes} bytes{replaced}{unencodable})",
                if existed { "Overwrote" } else { "Created" },
                path.display()
            )
        };
        // The transcript line names the file actually written.
        let title = if redirect.is_some() { target.display().to_string() } else { p.file_path };
        Ok(ToolOutput { title, output })
    }
}

/// overwrite-p1 (option a): the result of a document write that went to a
/// new path because `original` was not temur's own. Shared with the
/// spreadsheet tool so the two say the same thing.
pub(crate) fn saved_beside(original: &std::path::Path, new: &std::path::Path, counts: &str) -> String {
    format!(
        "{} was NOT changed. Your content was saved as a new file, {} {counts}. Tell the user the new version is at {} and the original is unchanged at {}.",
        original.display(),
        new.display(),
        new.display(),
        original.display()
    )
}

/// v050: write's text path. An existing file is replaced through the shared
/// safe write (a symlink resolved first, so the link stays a link); a new
/// file is created exclusively and removed again if its write fails.
///
/// text-swap-p1: an existing file is held ([`ToolCtx::hold`]) and the
/// read-first and own-document rules are asked about the held file, which is
/// the one replaced. A successful write knows the file's content: overwrites
/// of its own output need no re-read. T65 P1: a document written as text
/// (.ods) is remembered as temur's own, also half-written, which the retry
/// should replace directly.
fn write_text(ctx: &mut ToolCtx, path: &std::path::Path, existed: bool, is_document: bool, bytes: &[u8]) -> Result<(), ToolError> {
    use super::safe_write::{self, WriteError};
    let mut fill = |w: &mut dyn std::io::Write| w.write_all(bytes);
    if !existed {
        // Asked about once it is open too, before it has any content, as a
        // new document is.
        let (real, f) = create_checked(ctx, path, &mut |f| fill(f).map(Ok))?;
        ctx.record_held(&real, safe_write::FileId::of(&f), f.metadata().ok().filter(|_| is_document));
        return Ok(());
    }
    let mut target = ctx.hold(path, "write")?;
    if !ctx.may_replace_held(&target, is_document) {
        return Err(super::changed_text(path, "write"));
    }
    let result = safe_write::replace_existing(&mut target, "write", &mut fill);
    if result.is_ok() || (is_document && matches!(result, Err(WriteError::Incomplete { .. }))) {
        ctx.record_held(&target.real, target.id(), target.metadata().ok().filter(|_| is_document));
    }
    result.map_err(|e| replace_error(path, e))
}

/// Why a file was not replaced, for write and memory.
pub(crate) fn replace_error(path: &std::path::Path, e: super::safe_write::WriteError) -> ToolError {
    use super::safe_write::WriteError;
    let shown = path.display();
    ToolError::failed(match e {
        WriteError::Changed => return super::changed_text(path, "write"),
        WriteError::Untouched(r) => format!("{shown}: writing the new content failed ({r}); the file is unchanged."),
        WriteError::Incomplete { error, temp } => format!(
            "{shown}: writing the new content failed ({error}), so {shown} may be incomplete; the new content is kept at {}.",
            temp.display()
        ),
        WriteError::Direct(r) => r,
    })
}

/// path-guard-p1, link-swap: opens `path` once and runs `save` on that open
/// file, so the writer fills the file that was checked, whatever `path`
/// leads to by then. Returns the file's size.
///
/// A path the caller found free is created exclusively, so a file that
/// appeared meanwhile is refused with write's text. If `save` fails, the
/// file this call created is removed and the error is `save`'s own. An
/// existing file is replaced only if the open file is still temur's own
/// last write. Either way the key guard and the permission rules are asked
/// about the open file ([`check_opened`]).
pub(crate) fn save_document(
    ctx: &mut ToolCtx,
    path: &std::path::Path,
    existed: bool,
    save: &mut dyn FnMut(super::office::Open) -> Result<(), ToolError>,
) -> Result<u64, ToolError> {
    let shown = path.display();
    let mut fill = |f: &std::fs::File| {
        save(&mut || {
            f.set_len(0)?;
            f.try_clone()
        })
    };
    let (real, file, result) = if existed {
        let f = std::fs::OpenOptions::new()
            .write(true)
            .open(path)
            .map_err(|e| ToolError::failed(format!("{shown} could not be opened for writing ({e}); nothing was written.")))?;
        let real = check_opened(ctx, path, existed, &f)?;
        let result = fill(&f);
        (real, f, result)
    } else {
        let (real, f) = create_checked(ctx, path, &mut |f| Ok(fill(f)))?;
        (real, f, Ok(()))
    };
    // T65 P1: temur's own output, whole or (an existing file whose writer
    // failed) partial, so the next write replaces it directly.
    let m = file.metadata().map_err(|e| ToolError::failed(e.to_string()))?;
    let len = m.len();
    ctx.record_held(&real, super::safe_write::FileId::of(&file), Some(m));
    result.map(|()| len)
}

/// Creates `path`, which the caller found free, asks [`check_opened`] about
/// the new file, and only then has `fill` write it. The file and its real
/// path. `fill` fails with an I/O error, or with a text of its own.
fn create_checked(
    ctx: &ToolCtx,
    path: &std::path::Path,
    fill: &mut dyn FnMut(&mut std::fs::File) -> std::io::Result<Result<(), ToolError>>,
) -> Result<(std::path::PathBuf, std::fs::File), ToolError> {
    let mut real = Err(None);
    let made = super::safe_write::create_new_with(
        path,
        &mut |f| {
            let done = match check_opened(ctx, path, false, f) {
                Ok(r) => {
                    real = Ok(r);
                    fill(f)?
                }
                Err(e) => Err(e),
            };
            done.map_err(|e| {
                real = Err(Some(e));
                std::io::ErrorKind::Other.into()
            })
        },
        &std::fs::File::sync_all,
    );
    match (made, real) {
        (Ok(f), Ok(real)) => Ok((real, f)),
        (Err(_), Err(Some(own))) => Err(own),
        (Err(e), _) => Err(new_file_error(path, e)),
        // Not reached: a file that was made was checked.
        (Ok(_), Err(_)) => Err(super::changed_text(path, "write")),
    }
}

/// The checks on `f`, the file a document write has just opened by the name
/// `path`, before anything is written to it:
/// - `path` still leads to that file. Its real path is the one judged;
/// - a new file has no second name, or the real path would be only one of
///   the places it is in;
/// - the key guard and the permission rules let the call use that path;
/// - an existing file is still temur's own last write.
fn check_opened(ctx: &ToolCtx, path: &std::path::Path, existed: bool, f: &std::fs::File) -> Result<std::path::PathBuf, ToolError> {
    use std::os::unix::fs::MetadataExt;
    #[cfg(test)]
    super::swap_tests::reach("created");
    // Found by walking the real path, which follows no link, so a switched
    // link cannot make the rules judge a path the file is not at.
    let target = ctx.hold(path, "write")?;
    let there = target.metadata().ok().filter(|m| existed || m.nlink() < 2);
    let ours = there.is_some_and(|m| super::safe_write::is_open_file(Ok(m), f));
    if !ours || (existed && !ctx.may_replace_held(&target, true)) {
        return Err(super::changed_text(path, "write"));
    }
    Ok(target.real)
}

/// Why a new file was not written, for write and spreadsheet.
pub(crate) fn new_file_error(path: &std::path::Path, e: super::safe_write::NewFileError) -> ToolError {
    use super::safe_write::NewFileError;
    let shown = path.display();
    ToolError::failed(match e {
        NewFileError::Exists => format!("{shown} was created by something else while this write ran; read it, then write again."),
        NewFileError::Failed { error, removed: true } => {
            format!("{shown}: writing the new file failed ({error}); no file was left there.")
        }
        NewFileError::Failed { error, removed: false } => {
            format!("{shown}: writing the new file failed ({error}); a partial file may be left there.")
        }
    })
}

#[cfg(test)]
mod tests {
    use super::super::office::{self, SheetCell, SheetSpec};
    use super::*;
    use std::path::Path;

    type Writer = (&'static str, fn(office::Open) -> Result<(), ToolError>);

    /// The four document writers, each writing a 7.
    const WRITERS: [Writer; 4] = [
        ("xlsx", |p| {
            let sheets = [SheetSpec { name: "S".into(), rows: vec![vec![SheetCell::Number(7.0)]] }];
            office::write_workbook(p, &sheets, &[])
        }),
        ("xlsx", |p| office::write_csv_as_xlsx(p, "a,7\n")),
        ("docx", |p| office::write_markdown_as_docx(p, "seven 7\n")),
        ("pdf", |p| office::write_markdown_as_pdf(p, "seven 7\n").map(drop)),
    ];

    fn text(p: &Path) -> String {
        office::extract(p, 0, 10).unwrap().0
    }

    /// `cur` links to `a`; `z` holds an older, unread file of the same name.
    struct Swap {
        dir: tempfile::TempDir,
        name: String,
    }
    impl Swap {
        fn new(ext: &str) -> Swap {
            let dir = tempfile::tempdir().unwrap();
            for d in ["a", "z"] {
                std::fs::create_dir(dir.path().join(d)).unwrap();
            }
            let s = Swap { dir, name: format!("r.{ext}") };
            std::os::unix::fs::symlink("a", s.dir.path().join("cur")).unwrap();
            std::fs::write(s.at("z"), "older").unwrap();
            s
        }
        fn at(&self, d: &str) -> std::path::PathBuf {
            self.dir.path().join(d).join(&self.name)
        }
        fn flip(&self, to: &str) {
            let tmp = self.dir.path().join("tmp");
            std::os::unix::fs::symlink(to, &tmp).unwrap();
            std::fs::rename(&tmp, self.dir.path().join("cur")).unwrap();
        }
    }

    #[test]
    fn a_new_document_replaces_nothing() {
        for (ext, write) in WRITERS {
            let dir = tempfile::tempdir().unwrap();
            let mut ctx = ToolCtx::new(dir.path().to_path_buf());
            let p = dir.path().join(format!("b.{ext}"));
            std::fs::write(&p, "placeholder").unwrap();
            assert_eq!(
                save_document(&mut ctx, &p, false, &mut |to| write(to)).unwrap_err().to_string(),
                format!("{} was created by something else while this write ran; read it, then write again.", p.display())
            );
            assert_eq!(std::fs::read(&p).unwrap(), b"placeholder");
            std::fs::remove_file(&p).unwrap();
            let n = save_document(&mut ctx, &p, false, &mut |to| write(to)).unwrap();
            assert_eq!(n, std::fs::metadata(&p).unwrap().len());
            let first = text(&p);
            assert!(first.contains('7'), "{first}");
            assert!(ctx.is_own_document_write(&p) && ctx.was_read(&p));
            // temur's own is replaced, whole.
            save_document(&mut ctx, &p, true, &mut |to| write(to)).unwrap();
            assert_eq!(text(&p), first);
            std::fs::remove_file(&p).unwrap();
            let failed = save_document(&mut ctx, &p, false, &mut |_| Err(ToolError::failed("its own error")));
            assert_eq!(failed.unwrap_err().to_string(), "its own error");
            assert!(!p.exists());
        }
    }

    /// path-guard-p1: a failed writer removes only the file its call created.
    #[test]
    fn a_failed_document_leaves_every_other_file() {
        let dir = tempfile::tempdir().unwrap();
        let mut ctx = ToolCtx::new(dir.path().to_path_buf());
        let p = dir.path().join("b.xlsx");
        let other = dir.path().join("other");
        std::fs::write(&other, "someone else's").unwrap();
        let mut swapped = |_: office::Open| {
            std::fs::rename(&other, &p).unwrap();
            Err(ToolError::failed("its own error"))
        };
        assert_eq!(save_document(&mut ctx, &p, false, &mut swapped).unwrap_err().to_string(), "its own error");
        assert_eq!(std::fs::read(&p).unwrap(), b"someone else's");
    }

    /// The directory link is switched between the create and the writer's
    /// open: the created file gets the document, the older one is intact and
    /// is not taken for read or for temur's own.
    #[test]
    fn a_link_switched_before_the_writer_opens_replaces_nothing() {
        for (ext, write) in WRITERS {
            let s = Swap::new(ext);
            let mut ctx = ToolCtx::new(s.dir.path().to_path_buf());
            save_document(&mut ctx, &s.at("cur"), false, &mut |to| {
                s.flip("z");
                write(to)
            })
            .unwrap();
            assert_eq!(std::fs::read(s.at("z")).unwrap(), b"older", "{ext}");
            assert!(text(&s.at("a")).contains('7'), "{ext}");
            assert!(!ctx.is_own_document_write(&s.at("z")) && !ctx.was_read(&s.at("z")));
        }
    }

    /// The new name itself replaced by a link to an older file.
    #[test]
    fn a_name_switched_to_a_link_replaces_nothing() {
        for (ext, write) in WRITERS {
            let s = Swap::new(ext);
            let mut ctx = ToolCtx::new(s.dir.path().to_path_buf());
            save_document(&mut ctx, &s.at("a"), false, &mut |to| {
                std::fs::remove_file(s.at("a")).unwrap();
                std::os::unix::fs::symlink(s.at("z"), s.at("a")).unwrap();
                write(to)
            })
            .unwrap();
            assert_eq!(std::fs::read(s.at("z")).unwrap(), b"older", "{ext}");
        }
    }

    /// temur's own document, rewritten: switched before the open it is
    /// refused, switched after it the open file is the one replaced.
    #[test]
    fn an_existing_document_switched_replaces_nothing() {
        for (ext, write) in WRITERS {
            let s = Swap::new(ext);
            let mut ctx = ToolCtx::new(s.dir.path().to_path_buf());
            save_document(&mut ctx, &s.at("cur"), false, &mut |to| write(to)).unwrap();
            save_document(&mut ctx, &s.at("cur"), true, &mut |to| {
                s.flip("z");
                write(to)
            })
            .unwrap();
            assert_eq!(std::fs::read(s.at("z")).unwrap(), b"older", "{ext}");
            let e = save_document(&mut ctx, &s.at("cur"), true, &mut |_| panic!("not reached")).unwrap_err();
            assert!(e.to_string().contains("was changed by something else"), "{e}");
            assert_eq!(std::fs::read(s.at("z")).unwrap(), b"older", "{ext}");
            assert!(!ctx.is_own_document_write(&s.at("z")));
        }
    }

    /// The link leads into a key directory by the time of the create: the
    /// writer never runs, and the empty file is removed.
    #[test]
    fn a_link_into_a_key_directory_is_refused() {
        for existing in [false, true] {
            let s = Swap::new("xlsx");
            let mut ctx = ToolCtx::new(s.dir.path().to_path_buf());
            ctx.guard = crate::tools::KeyGuard::from_paths([if existing {
                s.at("z")
            } else {
                std::fs::remove_file(s.at("z")).unwrap();
                s.dir.path().join("z/api.key")
            }]);
            s.flip("z");
            let e = save_document(&mut ctx, &s.at("cur"), existing, &mut |_| panic!("not reached")).unwrap_err();
            assert!(e.to_string().contains("is blocked"), "{e}");
            assert_eq!(s.at("z").exists(), existing);
            if existing {
                assert_eq!(std::fs::read(s.at("z")).unwrap(), b"older");
            }
        }
    }

    /// The rules judged the call while the link led to `a`; by the open it
    /// leads to `z`, which a rule denies, or asks about without this call's
    /// approval. The writer never runs and no file is left.
    #[test]
    fn a_link_into_a_ruled_directory_is_refused() {
        use crate::permission::{Action, PermissionSet, Rule};
        for (action, approved, refused) in [
            (Action::Deny, vec![], true),
            (Action::Ask, vec![], true),
            (Action::Ask, (0..8).collect(), false),
        ] {
            for (ext, write) in WRITERS {
                let s = Swap::new(ext);
                std::fs::remove_file(s.at("z")).unwrap();
                let mut ctx = ToolCtx::new(s.dir.path().to_path_buf());
                let rule = Rule { tool: "write".into(), pattern: "z/**".into(), action, builtin: false };
                ctx.permissions = PermissionSet::new(vec![rule], s.dir.path(), None).unwrap();
                ctx.call.tool = "write";
                ctx.call.approved = approved.clone();
                s.flip("z");
                let out = save_document(&mut ctx, &s.at("cur"), false, &mut |to| {
                    assert!(!refused);
                    write(to)
                });
                assert_eq!(out.is_err(), refused, "{ext}");
                assert_eq!(s.at("z").exists(), !refused, "{ext}");
                if let Err(e) = out {
                    assert!(e.to_string().contains("permission rule"), "{e}");
                }
            }
        }
    }

    /// The file was created in `z`, given a second name in `a`, and the link
    /// switched back: `cur` leads to it by an innocent path, and it is still
    /// in `z`. Refused until `a` holds its only name.
    #[test]
    fn a_new_file_with_a_second_name_is_refused() {
        let s = Swap::new("xlsx");
        let ctx = ToolCtx::new(s.dir.path().to_path_buf());
        std::fs::remove_file(s.at("z")).unwrap();
        let f = std::fs::File::create(s.at("z")).unwrap();
        std::fs::hard_link(s.at("z"), s.at("a")).unwrap();
        let e = check_opened(&ctx, &s.at("cur"), false, &f).unwrap_err();
        assert!(e.to_string().contains("was changed by something else"), "{e}");
        std::fs::remove_file(s.at("z")).unwrap();
        check_opened(&ctx, &s.at("cur"), false, &f).unwrap();
    }

    /// A writer that fails before it opens its output leaves temur's own
    /// earlier document whole; the next write still replaces it directly.
    #[test]
    fn a_writer_that_fails_early_leaves_the_existing_document() {
        let dir = tempfile::tempdir().unwrap();
        let mut ctx = ToolCtx::new(dir.path().to_path_buf());
        let p = dir.path().join("b.pdf");
        let (_, write) = WRITERS[3];
        save_document(&mut ctx, &p, false, &mut |to| write(to)).unwrap();
        let was = std::fs::read(&p).unwrap();
        let e = save_document(&mut ctx, &p, true, &mut |_| Err(ToolError::failed("its own error"))).unwrap_err();
        assert_eq!(e.to_string(), "its own error");
        assert_eq!(std::fs::read(&p).unwrap(), was);
        assert!(ctx.is_own_document_write(&p));
        // A shorter document leaves nothing of the longer one behind.
        save_document(&mut ctx, &p, true, &mut |to| office::write_markdown_as_docx(to, &"long ".repeat(9000))).unwrap();
        save_document(&mut ctx, &p, true, &mut |to| write(to)).unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), was);
    }
}
