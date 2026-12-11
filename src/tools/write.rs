use super::{parse_input, resolve_path, Tool, ToolCtx, ToolError, ToolOutput};
use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Deserialize)]
struct Params {
    #[serde(rename = "filePath")]
    file_path: String,
    content: String,
}

/// The checks `execute` makes before the v047 workbook guard, in order:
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
    let path = resolve_path(ctx, file_path);
    // T18: writes deny too (overwriting a key is destruction and a
    // poisoning vector), and the check runs before create_dir_all so
    // nothing is ever created under a secrets dir.
    ctx.guard.check(&path)?;
    // v050 (ROADMAP T64 P0a note): a dangling symlink is refused for
    // every extension. Following it would create the link's target,
    // which the guard above checked only as the link's own path.
    // A link that cannot be followed for another reason (a loop) is
    // refused too, with the reason, rather than reported later as a
    // file created by something else.
    if let Ok(m) = std::fs::symlink_metadata(&path) {
        if m.file_type().is_symlink() {
            match std::fs::metadata(&path) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    let to = std::fs::read_link(&path).map(|t| t.display().to_string()).unwrap_or_default();
                    return Err(ToolError::failed(format!(
                        "{} is a symbolic link to {to}, which does not exist; write does not create files through a dangling link. Write to the target path itself if that is the file you mean.",
                        path.display()
                    )));
                }
                Err(e) => {
                    return Err(ToolError::failed(format!(
                        "{} is a symbolic link write cannot follow ({e}); nothing was written.",
                        path.display()
                    )));
                }
                Ok(_) => {}
            }
        }
    }
    let existed = path.exists();
    Ok((path, existed))
}

/// T19 read-first enforcement: the write prompt has always promised this
/// failure; for weak models the promise must be real. New files are
/// unaffected.
fn read_first(path: &std::path::Path, existed: bool, ctx: &ToolCtx) -> Result<(), ToolError> {
    if existed && !ctx.was_read(path) {
        return Err(ToolError::failed(format!(
            "{} exists but has not been read in this session. Read it first, or use edit for targeted changes.",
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
    ///   unread workbook asked 2-3 times);
    /// - the v047 workbook guard (v056, K3 A1): refused here, as before.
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
        if let Err(e) = read_first(&path, existed, ctx) {
            return Some(e);
        }
        let xlsx = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("xlsx"));
        if !(xlsx && existed) {
            return None;
        }
        ctx.xlsx_replace_guard(&path, file_path).err()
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
        let as_document = super::office::writes_as_document(&ext);
        // v047 write guard: the first write over an existing workbook is
        // refused once with a pointer to edit; the next one proceeds.
        if ext == "xlsx" && existed {
            ctx.xlsx_replace_guard(&path, &p.file_path)?;
        }
        // v056 (K3 A1): after the guard, so the check the registry runs
        // before asking (which stops at the guard) creates nothing. When
        // the guard runs the file exists, so its parent does too and this
        // was a no-op at its old place before the guard.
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
        let written = match ext.as_str() {
            "xlsx" => super::office::write_csv_as_xlsx(&target, &p.content),
            "docx" => super::office::write_markdown_as_docx(&target, &p.content),
            "pdf" => super::office::write_markdown_as_pdf(&target, &p.content).map(|n| outside_winansi = n),
            _ => write_text(&target, target_existed, p.content.as_bytes()),
        };
        if let Err(e) = written {
            // T65 P1: the write went straight over temur's own output, so
            // whatever is there now is temur's own too, whether the writer
            // left a partial document (the .docx writer streams into the
            // file) or never touched it. Re-recording it means the retry
            // replaces that partial directly.
            if own {
                ctx.record_document_write(&target);
            }
            return Err(match &redirect {
                Some(_) => {
                    // A new copy that failed half-way is removed, so no
                    // broken document is left beside the original.
                    if !target_existed && as_document {
                        let _ = std::fs::remove_file(&target);
                    }
                    ToolError::failed(format!("{e}; {} was NOT changed", path.display()))
                }
                None => e,
            });
        }
        // For a plain write those are the same number. For a workbook or a
        // document they are not, and reporting the source's length as the
        // file's size would be a number the model could not reconcile with
        // anything it later sees on disk.
        let written_bytes: u64 = if as_document {
            std::fs::metadata(&target).map(|m| m.len()).unwrap_or(0)
        } else {
            p.content.len() as u64
        };
        // A successful write knows the file's content: overwrites of its own
        // output (e.g. iterating on a generated file) need no re-read. Keyed
        // on the path actually written.
        ctx.record_read(&target);
        if ext == "xlsx" && !target_existed {
            ctx.record_created_workbook(&target);
        }
        // T65 P1: a document is remembered more precisely than that, by the
        // bytes it was left holding, so the next write over the same path
        // can tell temur's own output from the user's document.
        if is_document {
            ctx.record_document_write(&target);
        }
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
fn write_text(path: &std::path::Path, existed: bool, bytes: &[u8]) -> Result<(), ToolError> {
    use super::safe_write::{self, NewFileError, WriteError};
    let shown = path.display();
    let mut fill = |w: &mut dyn std::io::Write| w.write_all(bytes);
    if existed {
        let target = std::fs::canonicalize(path).map_err(|e| ToolError::failed(e.to_string()))?;
        return safe_write::replace_existing(&target, "write", &mut fill).map_err(|e| {
            ToolError::failed(match e {
                WriteError::Untouched(r) => format!("{shown}: writing the new content failed ({r}); the file is unchanged."),
                WriteError::Incomplete { error, temp } => format!(
                    "{shown}: writing the new content failed ({error}), so {shown} may be incomplete; the new content is kept at {}.",
                    temp.display()
                ),
                WriteError::Direct(r) => r,
            })
        });
    }
    safe_write::create_new(path, &mut fill).map_err(|e| {
        ToolError::failed(match e {
            NewFileError::Exists => format!("{shown} was created by something else while this write ran; read it, then write again."),
            NewFileError::Failed { error, removed: true } => {
                format!("{shown}: writing the new file failed ({error}); no file was left there.")
            }
            NewFileError::Failed { error, removed: false } => {
                format!("{shown}: writing the new file failed ({error}); a partial file may be left there.")
            }
        })
    })
}
