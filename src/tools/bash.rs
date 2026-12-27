use super::{parse_input, Tool, ToolCtx, ToolError, ToolOutput};
use serde::Deserialize;
use serde_json::{json, Value};
use std::ffi::CString;
use std::io::Read;
use std::process::{Command, Stdio};
use std::time::Duration;
use wait_timeout::ChildExt;

const DEFAULT_TIMEOUT_MS: u64 = 120_000;
const MAX_TIMEOUT_MS: u64 = 600_000;

// --------------------------------------------------------- T18 layer 2
// The bash key sandbox: an unprivileged user namespace + mount namespace
// in which every existing protected key file is bind-masked with
// /dev/null, so inside the child the key path reads as empty and writes
// are discarded. Sequence verified against user_namespaces(7) and
// mount_namespaces(7)/mount(2):
//   1. unshare(CLONE_NEWUSER | CLONE_NEWNS);
//   2. write "deny" to /proc/self/setgroups (required before gid_map for
//      a process without CAP_SETGID in the parent namespace), then the
//      single-line self-maps "uid uid 1" / "gid gid 1" (the one mapping
//      an unprivileged process may write);
//   3. mount(NULL, "/", NULL, MS_REC | MS_PRIVATE, NULL): most systems
//      default to shared propagation, and the masks must never propagate
//      back to the host;
//   4. mount("/dev/null", <key>, NULL, MS_BIND, NULL) per existing file.
// Everything the pre_exec closure touches is pre-computed BYTES: it runs
// between fork and exec in a threaded process, so it must not allocate.

/// The refusal wording when keys are configured, no sandbox is possible,
/// and no approver is installed (T21: the NON-interactive arm; interactive
/// sessions ask per command instead of refusing). One constant so the tool
/// error and the tests cannot drift.
pub const SANDBOX_REFUSAL: &str = "bash is disabled: key files are configured, and this kernel does not allow the unprivileged user namespace sandbox that isolates them from shell commands. In an interactive session temur asks for per-command approval instead; this non-interactive session cannot ask. The other tools stay guarded. For non-interactive use, set \"allow_bash_without_key_sandbox\": true in config.json to accept running bash WITHOUT the key sandbox.";

/// The denial wording when the user answers no at the approval prompt
/// (T21). Returned as a normal is_error tool_result, so the model can
/// adapt and the turn continues.
pub const APPROVAL_DENIED: &str = "the user declined to run this command";

/// What a spawn should do, given the guard and host facts. Pure, so the
/// whole decision table is unit-testable with an injected probe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SandboxDecision {
    /// No keys configured (or override accepted, or the user approved this
    /// one command): spawn byte-identically to pre-T18 behavior, no
    /// unshare at all.
    Plain,
    Sandboxed,
    /// T21: sandbox unavailable, override off, but an interactive approver
    /// is installed: ask the user about THIS command.
    Ask,
    Refuse,
}

/// Keyless configs never even probe: the invariant is that they spawn
/// exactly as before T18. With keys, a working sandbox always wins
/// (neither the override nor an approver ever preempts it); the override
/// silences the ask entirely; the T21 Ask arm rescues interactive sessions
/// on hosts where the probe fails; non-interactive sessions still refuse.
fn decide_sandbox(
    keys_guarded: bool,
    allow_unsandboxed: bool,
    approver_available: bool,
    probe: impl FnOnce() -> bool,
) -> SandboxDecision {
    if !keys_guarded {
        return SandboxDecision::Plain;
    }
    if probe() {
        return SandboxDecision::Sandboxed;
    }
    if allow_unsandboxed {
        return SandboxDecision::Plain;
    }
    if approver_available {
        SandboxDecision::Ask
    } else {
        SandboxDecision::Refuse
    }
}

/// T46: bash's own approval question, composed when the T21 sandbox
/// question is live too.
///
/// Returns `Some(error)` when the command must not run. `None` proceeds,
/// which covers the paths that never ask: no approver installed (every
/// non-interactive construction, unchanged from T21) and a session allow
/// already held for bash.
///
/// A session allow does NOT answer the sandbox question. When
/// `no_key_sandbox` is set the prompt appears even for a bash the user
/// allowed for the session, because the two questions are different
/// questions and only one of them has been answered.
///
/// An `ask` permission rule rides on the same prompt. No session allow and
/// no flag answers it, and with nobody to ask the command is refused.
fn ask_bash(command: &str, no_key_sandbox: bool, ctx: &mut ToolCtx) -> Option<ToolError> {
    if ctx.refuse_mutations {
        // T46: one-shot -p without --allow-mutations. The question has moved
        // here for bash, so the refusal moves with it; write and edit get the
        // identical wording from the registry site.
        //
        // T21 keeps precedence by construction rather than by an ordering
        // written down here: the Ask arm is only reached when an approver is
        // installed, which -p never has, so a keyed host with no working
        // sandbox still refuses with SANDBOX_REFUSAL and this question is
        // never put.
        return Some(ToolError::failed(crate::tools::mutation_refusal_text("bash")));
    }
    let rule = ctx.asking_rules();
    if rule.is_none() && !no_key_sandbox && ctx.mutation_needs_no_question("bash") {
        return None;
    }
    if ctx.approver.is_none() {
        // T21 unchanged: the Ask arm is only reached when an approver
        // exists, so this can only be a rule with nobody to ask.
        return ctx.rule_refusal(&ctx.call.verdict);
    }
    if ctx.cancel.is_set() {
        return Some(ToolError::failed(if no_key_sandbox {
            APPROVAL_DENIED.to_string()
        } else {
            crate::tools::approval_denied_text("bash")
        }));
    }
    let req = crate::tools::ApprovalRequest {
        tool: "bash".to_string(),
        summary: command.to_string(),
        no_key_sandbox,
        danger: crate::tools::danger_class(command),
        rule,
    };
    let once_only = no_key_sandbox || req.rule.is_some();
    let answer = ctx
        .approver
        .as_mut()
        .map(|ask| ask(&req))
        .unwrap_or(crate::tools::ApprovalAnswer::Deny);
    match answer {
        crate::tools::ApprovalAnswer::AllowOnce => None,
        crate::tools::ApprovalAnswer::AllowSession => {
            // Never offered on a composed or a rule's prompt; if a UI answers it anyway
            // it is honored as a one-time allow and NOT recorded, so the
            // sandbox question, or the rule's, can never be silently
            // pre-answered.
            if !once_only {
                ctx.session_allows.insert("bash".to_string());
            }
            None
        }
        crate::tools::ApprovalAnswer::Deny => Some(ToolError::failed(if no_key_sandbox {
            // T21's message, byte-identical, for the arm T21 owns.
            APPROVAL_DENIED.to_string()
        } else {
            crate::tools::approval_denied_text("bash")
        })),
    }
}

/// Async-signal-safe file write for the pre_exec closure: open/write/
/// close only, errors via errno with no allocation.
///
/// # Safety
/// `path` must be a valid NUL-terminated C string.
unsafe fn write_bytes_raw(path: *const libc::c_char, data: &[u8]) -> std::io::Result<()> {
    let fd = libc::open(path, libc::O_WRONLY);
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let n = libc::write(fd, data.as_ptr() as *const libc::c_void, data.len());
    let write_err = if n < 0 {
        Some(std::io::Error::last_os_error())
    } else if n as usize != data.len() {
        Some(std::io::Error::from_raw_os_error(libc::EIO))
    } else {
        None
    };
    libc::close(fd);
    match write_err {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

/// Install the sandbox pre_exec on `cmd`. `masks` are the (already
/// canonicalized, existing) key files to bind-mask; the probe passes an
/// empty list. All bytes are pre-computed here, before the fork.
fn install_sandbox(cmd: &mut Command, masks: &[std::path::PathBuf]) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::process::CommandExt;
    let c_masks: Vec<CString> = masks
        .iter()
        .map(|p| CString::new(p.as_os_str().as_bytes()))
        .collect::<Result<_, _>>()
        .map_err(|_| std::io::Error::from_raw_os_error(libc::EINVAL))?;
    let devnull = CString::new("/dev/null").unwrap();
    let root = CString::new("/").unwrap();
    let setgroups = CString::new("/proc/self/setgroups").unwrap();
    let uid_map_path = CString::new("/proc/self/uid_map").unwrap();
    let gid_map_path = CString::new("/proc/self/gid_map").unwrap();
    // getuid/getgid in the parent: fork inherits them, and the map line
    // must name the parent-namespace ids anyway.
    let uid = unsafe { libc::getuid() };
    let gid = unsafe { libc::getgid() };
    let uid_map: Vec<u8> = format!("{uid} {uid} 1\n").into_bytes();
    let gid_map: Vec<u8> = format!("{gid} {gid} 1\n").into_bytes();
    unsafe {
        cmd.pre_exec(move || {
            if libc::unshare(libc::CLONE_NEWUSER | libc::CLONE_NEWNS) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            write_bytes_raw(setgroups.as_ptr(), b"deny")?;
            write_bytes_raw(uid_map_path.as_ptr(), &uid_map)?;
            write_bytes_raw(gid_map_path.as_ptr(), &gid_map)?;
            if libc::mount(
                std::ptr::null(),
                root.as_ptr(),
                std::ptr::null(),
                libc::MS_REC | libc::MS_PRIVATE,
                std::ptr::null(),
            ) != 0
            {
                return Err(std::io::Error::last_os_error());
            }
            for mask in &c_masks {
                if libc::mount(
                    devnull.as_ptr(),
                    mask.as_ptr(),
                    std::ptr::null(),
                    libc::MS_BIND,
                    std::ptr::null(),
                ) != 0
                {
                    return Err(std::io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
    Ok(())
}

/// Can this host run the sandbox at all? Answered EMPIRICALLY: spawn
/// `true` through the exact pre_exec sequence (no masks needed) and see
/// whether it exits cleanly. Cached per process; also used by doctor.
pub fn sandbox_available() -> bool {
    static AVAILABLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        // T21 test seam: force the probe to FAIL, so the Ask/Refuse arms
        // are reachable on hosts whose kernel would let the real probe
        // succeed (the e2e suites and the live-smoke fallback). One-way by
        // design: the seam can only make behavior MORE restrictive; there
        // is no way to fake a WORKING sandbox.
        if std::env::var_os("TEMUR_TEST_SANDBOX_UNAVAILABLE").is_some() {
            return false;
        }
        let mut cmd = Command::new("true");
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if install_sandbox(&mut cmd, &[]).is_err() {
            return false;
        }
        matches!(cmd.status(), Ok(s) if s.success())
    })
}

/// Kill the child's whole process group (see `process_group(0)` at spawn),
/// then reap the sh itself. The group kill goes through sh's BUILTIN kill —
/// a kill *binary* does not exist in minimal images (debian base ships none),
/// but the builtin is everywhere sh is, and sh is what spawned the child.
/// Failures are ignored — the direct kill below still ends the sh either way.
fn kill_group(child: &mut std::process::Child) {
    let _ = Command::new("sh")
        .arg("-c")
        .arg(format!("kill -9 -{}", child.id()))
        .status();
    let _ = child.kill();
    let _ = child.wait();
}

#[derive(Deserialize)]
struct Params {
    command: String,
    /// Milliseconds. `default` is required alongside `deserialize_with`
    /// (T33): naming a deserializer turns off serde's implicit "missing
    /// Option is None", and an absent timeout must keep meaning absent.
    #[serde(default, deserialize_with = "super::coerce::lenient_opt_u64")]
    timeout: Option<u64>,
    workdir: Option<String>,
}

/// Where a bash call runs, as decided by [`resolve_workdir`].
#[derive(Debug, PartialEq, Eq)]
enum Workdir {
    /// Run here, the path exactly as today: cwd for an absent or blank
    /// workdir, else `cwd.join(given)` (an absolute workdir is kept as
    /// given, byte for byte).
    Run(std::path::PathBuf),
    /// The workdir was "/" or an ancestor of cwd: run in cwd and start the
    /// result with this line.
    Redirect(String),
}

/// The directory a bash call runs in (v044 W, design (c)). Absent, blank
/// (T31) and anything inside the project directory run as before. "/" and
/// the ancestors of the project directory are what a small model writes
/// when it means "here" (W report: "/" and "/home" on the desktop, "/" on
/// the laptop), and where `find .` or `> out.txt` do damage or lose the
/// output, so they run in cwd with a note. A workdir that does not exist,
/// or whose path goes through a file (`f.txt/x`, ENOTDIR), is refused
/// before the approval prompt and the spawn with the same message, naming
/// the path (p2 B3; the spawn's own error did not). A file named with a
/// trailing slash (`f.txt/`) asks for a directory, gets ENOTDIR and is
/// refused the same way. Any other existing directory, e.g. /tmp, and a
/// plain file path (`f.txt`: the spawn fails with the OS's error) run
/// exactly as before. Inside and outside are decided on
/// canonical paths, compared by component, as the key guard does.
fn resolve_workdir(given: Option<&str>, cwd: &std::path::Path) -> Result<Workdir, String> {
    use super::guard::canonicalize_lenient;
    let Some(w) = given.filter(|w| !w.trim().is_empty()) else {
        return Ok(Workdir::Run(cwd.to_path_buf()));
    };
    let joined = cwd.join(w);
    if let Err(e) = std::fs::metadata(&joined) {
        if matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) {
            return Err(format!(
                "workdir \"{w}\" does not exist or is not a directory. Leave workdir out to run the command in the current directory."
            ));
        }
    }
    let c = canonicalize_lenient(cwd);
    let target = canonicalize_lenient(&joined);
    if !target.starts_with(&c) && c.starts_with(&target) {
        return Ok(Workdir::Redirect(format!(
            "(workdir \"{w}\" is outside the project directory {cwd}; the command ran in {cwd} instead)",
            cwd = cwd.display()
        )));
    }
    Ok(Workdir::Run(joined))
}

/// T60 P2b: the sentence both nudges end with. Measured on Qwen3-4B
/// (t60-2026-09-10, eight task 12 runs on two binaries): asked for a
/// PDF, the model wrote its text to a .txt with the write tool and then
/// reached for a converter under bash (pdftk, pandoc, pip, apt), a
/// redirect of the text into the .pdf name, or the spreadsheet tool,
/// and never once sent the .pdf path to write. The write tool's own
/// description says it writes the format; the prior wins over one
/// sentence, so the correction rides in the result of the command that
/// failed, the T19/T58 shape, at zero prompt tokens.
pub const CONVERTER_NUDGE: &str = "No converter is installed here. The write tool writes a .pdf or .docx from Markdown: call write with the document path as filePath and the Markdown as content.";

/// The command text names a document output.
fn names_document(command: &str) -> bool {
    let lower = command.to_ascii_lowercase();
    lower.contains(".pdf") || lower.contains(".docx")
}

/// The command tries to install something: the shape a converter hunt
/// takes when the converter is missing.
fn names_install(command: &str) -> bool {
    let lower = command.to_ascii_lowercase();
    ["pip install", "pip3 install", "apt-get install", "apt install"]
        .iter()
        .any(|w| lower.contains(w))
}

/// v046 B4: names of document converters (and their packages) a model
/// hunts for when asked for a PDF or Word file. Substrings of the
/// lowercased command: "latex" covers pdflatex, xelatex, lualatex, latexmk
/// and texlive-latex-*; "pdflat" covers names like pdflatmk that only exist
/// in the model's guess (v0.42.1 summary-pdf run).
const CONVERTER_NAMES: &[&str] = &[
    "latex", "pdflat", "texlive", "pandoc", "soffice", "libreoffice",
    "unoconv", "reportlab", "wkhtmltopdf", "weasyprint", "ps2pdf",
    "docx2pdf",
];

/// The command looks for a program or a package rather than using one:
/// a lookup (`which`, `command -v`, `whereis`, `type`, package queries)
/// or a Python import check.
fn names_lookup(command: &str) -> bool {
    names_segment_lookup(command) || command.to_ascii_lowercase().contains("import ")
}

/// A segment of the command starts with a lookup word. v057 A2b: a
/// leading `do`, `then`, `else` or `!` is skipped first, so the lookup
/// inside `for c in ...; do which $c; done` counts.
fn names_segment_lookup(command: &str) -> bool {
    let lower = command.to_ascii_lowercase();
    lower.split(|c: char| c == ';' || c == '&' || c == '|' || c == '(' || c == '`' || c == '$')
        .any(|part| {
            let words: Vec<&str> = part.split_whitespace().collect();
            let skip = words.iter().take_while(|x| matches!(**x, "do" | "then" | "else" | "!")).count();
            let w = &words[skip..];
            matches!(w.first().copied(), Some("which" | "whereis" | "type" | "apt-cache" | "dpkg"))
                || (w.first() == Some(&"command") && w.get(1) == Some(&"-v"))
                || (matches!(w.first().copied(), Some("pip" | "pip3")) && w.get(1) == Some(&"show"))
        })
}

/// v057 A2: a lookup that exited 0 (piped into head, or `|| true`) but
/// whose output shows it found nothing: a "not found" line, or, for a
/// segment lookup whose output was not thrown away, no output at all.
/// An import check prints nothing when it succeeds, so only its text
/// counts.
fn lookup_missed(command: &str, output: &str) -> bool {
    let out = output.to_ascii_lowercase();
    if ["not found", "no packages found", "no module named", "installed: (none)"]
        .iter()
        .any(|s| out.contains(s))
    {
        return true;
    }
    let lower = command.to_ascii_lowercase();
    let discarded = ["> /dev/null", ">/dev/null", "&>", "grep -q"].iter().any(|s| lower.contains(s));
    out.trim().is_empty() && !discarded && names_segment_lookup(command)
}

/// v046 B4: a failed lookup or install of a known converter, or the
/// shell's 127 for one. Whether or not the command names a document: the
/// hunt in the v0.42.1 and v0.43.0 summary-pdf runs never did.
fn converter_hunt(command: &str, exit_code: i32) -> bool {
    let lower = command.to_ascii_lowercase();
    CONVERTER_NAMES.iter().any(|n| lower.contains(n))
        && (exit_code == 127 || names_lookup(command) || names_install(command))
}

/// Case 2: a command that exited 0 and left plain text under a .pdf or
/// .docx name it mentions. Each whitespace-separated word is stripped of
/// quotes and a leading `>` or `>>`; a word ending in either extension
/// is resolved against the working directory and must exist, have been
/// modified at or after `started`, and not begin with the format's
/// signature (`%PDF`, `PK`). The first such word is named.
fn misnamed_document(command: &str, workdir: &std::path::Path, started: std::time::SystemTime) -> Option<String> {
    // Kernel file timestamps come from a coarse clock, a jiffy behind the
    // one SystemTime::now reads, so a file written right after `started`
    // can carry an mtime a few milliseconds before it. The margin covers
    // that and nothing older.
    let floor = started
        .checked_sub(Duration::from_millis(100))
        .unwrap_or(started);
    for raw in command.split_whitespace() {
        let word = raw
            .trim_start_matches('>')
            .trim_matches(|c| c == '"' || c == '\'');
        let lower = word.to_ascii_lowercase();
        let (is_pdf, is_docx) = (lower.ends_with(".pdf"), lower.ends_with(".docx"));
        if !(is_pdf || is_docx) {
            continue;
        }
        let path = workdir.join(word);
        let Ok(meta) = std::fs::metadata(&path) else { continue };
        if !meta.is_file() {
            continue;
        }
        let Ok(mtime) = meta.modified() else { continue };
        if mtime < floor {
            continue;
        }
        let mut head = [0u8; 4];
        let n = std::fs::File::open(&path)
            .and_then(|mut f| f.read(&mut head))
            .unwrap_or(0);
        let genuine = if is_pdf {
            head[..n].starts_with(b"%PDF")
        } else {
            head[..n].starts_with(b"PK")
        };
        if genuine {
            continue;
        }
        let what = if is_pdf { "a PDF" } else { "a Word document" };
        return Some(format!(
            "{} is not {what}: it starts with plain text. {CONVERTER_NUDGE}",
            path.display()
        ));
    }
    None
}

/// The one nudge line a bash result may carry, or None. Case 1 is a
/// missing converter: a document named, and either exit 127 or a failed
/// install (an install that names no document is any failed install on
/// a real box, and the line would talk about PDFs to a user who never
/// asked for one), or, since v046 B4, a failed lookup or install that names
/// a known converter (`converter_hunt`); case 2 is a redirect that left
/// text under a document name.
/// The cases need different exit codes, so at most one can hold. v057 A2:
/// at exit 0, after case 2, a lookup of a known converter whose output
/// shows a miss (`lookup_missed`): the pipe or `|| true` hid its status.
fn converter_nudge(
    command: &str,
    exit_code: i32,
    output: &str,
    workdir: &std::path::Path,
    started: std::time::SystemTime,
) -> Option<String> {
    if exit_code != 0 {
        if (names_document(command) && (exit_code == 127 || names_install(command)))
            || converter_hunt(command, exit_code)
        {
            return Some(CONVERTER_NUDGE.to_string());
        }
        return None;
    }
    if let Some(n) = misnamed_document(command, workdir, started) {
        return Some(n);
    }
    let lower = command.to_ascii_lowercase();
    (CONVERTER_NAMES.iter().any(|n| lower.contains(n))
        && names_lookup(command)
        && lookup_missed(command, output))
    .then(|| CONVERTER_NUDGE.to_string())
}

/// v046 K: what one stream keeps in memory. Each pipe is drained to EOF;
/// the first `STREAM_HEAD_BYTES` and the last `STREAM_TAIL_BYTES` are kept
/// and the middle is counted, never held. A stream of at most
/// `STREAM_HEAD_BYTES + STREAM_TAIL_BYTES` (8 MiB) is kept whole, so its
/// text is byte-identical to the unbounded capture this replaces. Before
/// v046 the capture was unbounded: on i686 a Vec<u8> stops at 1 GiB and the
/// next push panicked (capacity overflow, exit 101).
const STREAM_HEAD_BYTES: usize = 4 * 1024 * 1024;
const STREAM_TAIL_BYTES: usize = 4 * 1024 * 1024;

/// One drained stream: its first bytes, its last bytes, and how many it
/// wrote in all (u64: a stream can pass 4 GiB on a 32-bit target).
struct Captured {
    head: Vec<u8>,
    /// The last bytes, in order (the ring linearized). Empty until the head
    /// is full.
    tail: Vec<u8>,
    total: u64,
}

/// Read `r` to EOF (or to the first error other than EINTR, as
/// `read_to_end` did), keeping at most `head_cap` + `tail_cap` bytes.
/// Draining to EOF means the child never meets a closed pipe on our side.
fn drain_bounded<R: Read>(mut r: R, head_cap: usize, tail_cap: usize) -> Captured {
    // Allocated once at their caps: a push never exceeds them, so Vec
    // growth never reallocates (and never doubles past the cap). The pages
    // are only touched as bytes arrive.
    let mut head: Vec<u8> = Vec::with_capacity(head_cap);
    let mut ring: Vec<u8> = Vec::with_capacity(tail_cap);
    // Next write index once `ring` is full; the oldest byte is there too.
    let mut pos: usize = 0;
    let mut total: u64 = 0;
    let mut chunk = vec![0u8; 64 * 1024];
    loop {
        let n = match r.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        };
        total += n as u64;
        let mut data = &chunk[..n];
        if head.len() < head_cap {
            let take = (head_cap - head.len()).min(data.len());
            head.extend_from_slice(&data[..take]);
            data = &data[take..];
        }
        if data.is_empty() || tail_cap == 0 {
            continue;
        }
        if data.len() >= tail_cap {
            ring.clear();
            ring.extend_from_slice(&data[data.len() - tail_cap..]);
            pos = 0;
            continue;
        }
        if ring.len() < tail_cap {
            let take = (tail_cap - ring.len()).min(data.len());
            ring.extend_from_slice(&data[..take]);
            data = &data[take..];
        }
        if !data.is_empty() {
            let first = (tail_cap - pos).min(data.len());
            ring[pos..pos + first].copy_from_slice(&data[..first]);
            let rest = &data[first..];
            ring[..rest.len()].copy_from_slice(rest);
            pos = (pos + data.len()) % tail_cap;
        }
    }
    if pos != 0 {
        ring.rotate_left(pos);
    }
    Captured { head, tail: ring, total }
}

/// Length of the UTF-8 character starting at `b[i]`; an invalid or
/// truncated sequence counts as one byte (one U+FFFD, as lossy decoding
/// shows it).
fn utf8_char_len(b: &[u8], i: usize) -> usize {
    let x = b[i];
    let n = match x {
        0x00..=0x7F => 1,
        0xC0..=0xDF => 2,
        0xE0..=0xEF => 3,
        0xF0..=0xF7 => 4,
        _ => 1,
    };
    if i + n <= b.len() && b[i + 1..i + n].iter().all(|c| c & 0xC0 == 0x80) {
        n
    } else {
        1
    }
}

/// Byte offset after the first `chars` characters of `b`: a char boundary.
fn head_cut(b: &[u8], chars: usize) -> usize {
    let (mut i, mut c) = (0usize, 0usize);
    while c < chars && i < b.len() {
        i += utf8_char_len(b, i);
        c += 1;
    }
    i
}

/// Byte offset where the last `chars` characters of `b` begin: a char
/// boundary (it steps back over continuation bytes to the lead byte).
/// The lead byte is taken only if the character it starts ends exactly
/// where the step began; otherwise the byte is a stray continuation byte
/// (invalid UTF-8) and counts as one character on its own, so the cut
/// never lands inside a valid character before it.
fn tail_cut(b: &[u8], chars: usize) -> usize {
    let (mut j, mut c) = (b.len(), 0usize);
    while c < chars && j > 0 {
        j -= 1;
        let end = j + 1;
        let mut lead = j;
        let mut k = 0;
        while lead > 0 && k < 3 && b[lead] & 0xC0 == 0x80 {
            lead -= 1;
            k += 1;
        }
        if lead + utf8_char_len(b, lead) == end {
            j = lead;
        }
        c += 1;
    }
    j
}

/// Move a head cut back to the start of any `key` occurrence that crosses
/// it, so the head never ends in part of the key.
fn head_cut_off_key(b: &[u8], mut h: usize, key: &[u8]) -> usize {
    let k = key.len();
    if k == 0 {
        return h;
    }
    loop {
        let lo = (h + 1).saturating_sub(k);
        match (lo..h).find(|&s| s + k <= b.len() && &b[s..s + k] == key) {
            Some(s) => h = s,
            None => return h,
        }
    }
}

/// Move a tail cut forward to the end of any `key` occurrence that crosses
/// it, so the tail never begins with part of the key.
fn tail_cut_off_key(b: &[u8], mut t: usize, key: &[u8]) -> usize {
    let k = key.len();
    if k == 0 {
        return t;
    }
    loop {
        let lo = (t + 1).saturating_sub(k);
        match (lo..t).rev().find(|&s| s + k > t && s + k <= b.len() && &b[s..s + k] == key) {
            Some(s) => t = s + k,
            None => return t,
        }
    }
}

/// The text of one stream. At or under the keep (8 MiB) it is exactly
/// `from_utf8_lossy` of everything the stream wrote, as before v046. Over
/// it: the first and last `keep_chars` characters of the kept bytes, with
/// one marker line between them naming the bytes not shown (u64).
///
/// Why `keep_chars` and not the whole 4 MiB head and tail: the registry
/// cuts any result over its cap (`ctx.output_cap` chars) to a head and tail
/// of half the cap each, so a marker 4 MiB in would itself be cut away and
/// the model never told. With `keep_chars` = cap / 4 a stream's text is at
/// most half the cap plus the marker, so the marker survives the
/// registry's cut even when both streams are over the keep.
///
/// Key redaction (T18) is not done here: the registry redacts the whole
/// result after this returns, which is after the cut. What this does is
/// keep the cut off the key: a key occurrence that crosses the head cut
/// moves the cut back to the key's start, and one that crosses the tail cut
/// moves it forward to the key's end, so a key is either kept whole (and
/// the registry redacts it) or dropped whole with the middle, never half
/// shown.
fn stream_text(c: &Captured, keep_chars: usize, key: Option<&str>, what: &str) -> String {
    let kept = c.head.len() as u64 + c.tail.len() as u64;
    if c.total <= kept {
        if c.tail.is_empty() {
            return String::from_utf8_lossy(&c.head).into_owned();
        }
        let mut all = Vec::with_capacity(c.head.len() + c.tail.len());
        all.extend_from_slice(&c.head);
        all.extend_from_slice(&c.tail);
        return String::from_utf8_lossy(&all).into_owned();
    }
    let key = key.map(str::as_bytes).unwrap_or(&[]);
    let h = head_cut_off_key(&c.head, head_cut(&c.head, keep_chars), key);
    let t = tail_cut_off_key(&c.tail, tail_cut(&c.tail, keep_chars), key);
    let shown = h as u64 + (c.tail.len() - t) as u64;
    let omitted = c.total - shown;
    let mut out = String::from_utf8_lossy(&c.head[..h]).into_owned();
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(&format!("[... {omitted} bytes of {what} omitted ...]\n"));
    out.push_str(&String::from_utf8_lossy(&c.tail[t..]));
    out
}

pub struct BashTool;

impl Tool for BashTool {
    /// T46: bash asks for ITSELF. Its T21 no-key-sandbox question is
    /// decided below after `decide_sandbox`, and asking the mutation
    /// question at the registry would put two prompts in front of one
    /// command.
    fn approval_site(&self) -> crate::tools::ApprovalSite {
        crate::tools::ApprovalSite::Tool
    }

    fn name(&self) -> &'static str {
        "bash"
    }
    fn description(&self) -> &'static str {
        include_str!("prompts/bash.txt")
    }
    fn description_compact(&self) -> &'static str {
        include_str!("prompts/compact/bash.txt")
    }
    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "command": {"type": "string", "description": "The command to execute"},
                "timeout": {"type": "number", "description": "Optional timeout in milliseconds (0 means the default)"},
                "workdir": {"type": "string", "description": "The working directory to run the command in. Use this instead of 'cd' commands."}
            },
            "required": ["command"]
        })
    }

    fn execute(&self, input: Value, ctx: &mut ToolCtx) -> Result<ToolOutput, ToolError> {
        // orig-shell-p1: after any command that was spawned, whatever its
        // outcome (exit, timeout, interrupt, a wait error), say whether an
        // original temur saved a copy beside has changed. Nothing is checked
        // when nothing ran (refusal, denial, bad input, spawn failure): no
        // command, no change. With no pair recorded the result is exactly
        // what it was before this check existed.
        let mut spawned = false;
        let result = self.run(input, ctx, &mut spawned);
        if !spawned {
            return result;
        }
        let notes = ctx.check_originals();
        if notes.is_empty() {
            return result;
        }
        let append = |text: &mut String| {
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            text.push('\n');
            text.push_str(&notes.join("\n"));
        };
        match result {
            Ok(mut out) => {
                append(&mut out.output);
                Ok(out)
            }
            Err(ToolError::Failed(mut text)) => {
                append(&mut text);
                Err(ToolError::Failed(text))
            }
            Err(other) => Err(other),
        }
    }
}

impl BashTool {
    /// The command itself; [`BashTool::execute`] adds the orig-shell-p1
    /// check. `spawned` is set once the shell has started.
    fn run(&self, input: Value, ctx: &mut ToolCtx, spawned: &mut bool) -> Result<ToolOutput, ToolError> {
        let p: Params = parse_input(input)?;
        // U2 (v043, F phase 2026-11-28): a timeout of 0 means "not given".
        // Llama-3.1-8B sent "timeout": 0 and every such command was killed
        // at once ("timed out after 0 ms"). Negatives are rejected by the
        // u64 parse and never get here.
        let timeout = Duration::from_millis(
            p.timeout.filter(|&n| n > 0).unwrap_or(DEFAULT_TIMEOUT_MS).min(MAX_TIMEOUT_MS),
        );
        // An empty or whitespace-only workdir means "not specified", not
        // "the empty path". T31 (H2, operator dogfood 2026-08-14, eval task
        // 6): Qwen2.5-Coder-1.5B filled the optional field in with "",
        // which reached Command::current_dir verbatim and failed the spawn
        // with "No such file or directory (os error 2)". The model then
        // parroted that error text back into the next call's arguments and
        // got nowhere. Treating it as absent costs nothing: no real
        // directory is named by an empty string.
        //
        // v044 W: resolve_workdir decides the directory before
        // decide_sandbox and the approval prompt, so the user is asked about
        // the directory that is actually used, and a missing one is named
        // before anything is asked or spawned.
        let (workdir, redirect_note) =
            match resolve_workdir(p.workdir.as_deref(), &ctx.cwd).map_err(ToolError::Failed)? {
                Workdir::Run(dir) => (dir, None),
                Workdir::Redirect(note) => (ctx.cwd.clone(), Some(note)),
            };

        let mut cmd = Command::new("sh");
        cmd.arg("-c")
            .arg(&p.command)
            .current_dir(&workdir)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // Own process group (leader = the sh itself): sh usually FORKS the
        // command, so killing sh alone orphans it — and the orphan holds the
        // output pipes open, blocking the drain threads below until it exits
        // on its own. Kill/timeout paths kill the whole group instead.
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        // T18 layer 2: with key files guarded, bash MUST run sandboxed (or
        // refuse; or run plain when the config explicitly accepts the
        // risk; or, T21, ask the user per command in an interactive
        // session). A keyless guard takes the Plain arm without probing:
        // byte-identical spawn to pre-T18.
        match decide_sandbox(
            !ctx.guard.is_empty(),
            ctx.allow_unsandboxed_bash,
            // Mutations approved up front means this user is not asked the
            // sandbox question either: it refuses, as it always has.
            ctx.approver.is_some() && !ctx.mutations_preapproved,
            sandbox_available,
        ) {
            SandboxDecision::Plain => {
                // T46: no sandbox question, but bash still mutates, so the
                // mutation question is asked here rather than at the
                // registry. Same site as the composed case below, which is
                // what guarantees ONE prompt per command.
                if let Some(denied) = ask_bash(&p.command, false, ctx) {
                    return Err(denied);
                }
            }
            SandboxDecision::Refuse => return Err(ToolError::failed(SANDBOX_REFUSAL)),
            SandboxDecision::Ask => {
                // T21 default is DENY and T46 does not change it: an
                // interrupt already requested denies without prompting, and
                // anything but an explicit allow denies. An approved
                // command runs PLAIN, this one time only; the decision is
                // never cached.
                //
                // T46 COMPOSITION: this command needs BOTH the no-key-
                // sandbox approval and the mutation approval, so ONE prompt
                // carries both facts and offers y/N only. The T21 wording is
                // pinned by tests and is composed with, never reworded.
                if let Some(denied) = ask_bash(&p.command, true, ctx) {
                    return Err(denied);
                }
            }
            SandboxDecision::Sandboxed => {
                // A working sandbox answers T21's question, not T46's:
                // bash still mutates, so it asks here as the Plain arm does.
                if let Some(denied) = ask_bash(&p.command, false, ctx) {
                    return Err(denied);
                }
                // Mask what exists; a configured-but-missing key file has
                // nothing to mask (and layer 1 still guards its path).
                let masks: Vec<std::path::PathBuf> = ctx
                    .guard
                    .protected_files()
                    .iter()
                    .filter(|p| p.exists())
                    .cloned()
                    .collect();
                install_sandbox(&mut cmd, &masks)
                    .map_err(|e| ToolError::failed(format!("key sandbox setup failed: {e}")))?;
            }
        }
        // orig-shell-p1: an original changed outside bash since the last
        // look is taken as it now is, so only this command's changes are
        // reported after it.
        ctx.refresh_originals_before_spawn();
        // T60 P2b: the nudge below compares file mtimes against this.
        let started = std::time::SystemTime::now();
        let mut child = cmd
            .spawn()
            .map_err(|e| ToolError::failed(format!("failed to spawn shell: {e}")))?;
        *spawned = true;

        // Drain pipes on threads so a chatty child can't deadlock the wait.
        // v046 K: each to EOF, keeping a bounded head and tail.
        let stdout_pipe = child.stdout.take().expect("stdout piped");
        let stderr_pipe = child.stderr.take().expect("stderr piped");
        let out_thread = std::thread::spawn(move || {
            drain_bounded(stdout_pipe, STREAM_HEAD_BYTES, STREAM_TAIL_BYTES)
        });
        let err_thread = std::thread::spawn(move || {
            drain_bounded(stderr_pipe, STREAM_HEAD_BYTES, STREAM_TAIL_BYTES)
        });

        // Sliced wait (T6): poll the cancel token every ≤200 ms so an Esc
        // reaches a long-running command promptly. Deadline math in u64
        // millis, never usize (32-bit target). The timeout semantics are
        // unchanged: slices sum to exactly the configured deadline.
        let deadline_ms: u64 = timeout.as_millis() as u64;
        let mut waited_ms: u64 = 0;
        let mut interrupted = false;
        let (timed_out, exit_code) = loop {
            if ctx.cancel.is_set() {
                kill_group(&mut child);
                interrupted = true;
                break (false, None);
            }
            let slice = Duration::from_millis((deadline_ms - waited_ms).min(200));
            match child
                .wait_timeout(slice)
                .map_err(|e| ToolError::failed(e.to_string()))?
            {
                Some(status) => break (false, status.code()),
                None => {
                    waited_ms += slice.as_millis() as u64;
                    if waited_ms >= deadline_ms {
                        kill_group(&mut child);
                        break (true, None);
                    }
                }
            }
        };

        let empty = || Captured { head: Vec::new(), tail: Vec::new(), total: 0 };
        let keep_chars = ctx.output_cap / 4;
        let key = ctx.redact_key.as_deref();
        let stdout = stream_text(&out_thread.join().unwrap_or_else(|_| empty()), keep_chars, key, "output");
        let stderr = stream_text(&err_thread.join().unwrap_or_else(|_| empty()), keep_chars, key, "error output");

        let mut output = String::new();
        if !stdout.is_empty() {
            output.push_str(&stdout);
        }
        if !stderr.is_empty() {
            if !output.is_empty() && !output.ends_with('\n') {
                output.push('\n');
            }
            output.push_str(&stderr);
        }
        if interrupted {
            if !output.is_empty() && !output.ends_with('\n') {
                output.push('\n');
            }
            output.push_str("(interrupted by user)");
            if let Some(note) = &redirect_note {
                output.insert(0, '\n');
                output.insert_str(0, note);
            }
            // An interrupted command is an error result: the model must not
            // treat whatever partial output exists as the command's outcome.
            return Err(ToolError::Failed(output));
        }
        if timed_out {
            if !output.is_empty() && !output.ends_with('\n') {
                output.push('\n');
            }
            output.push_str(&format!("(command timed out after {} ms)", timeout.as_millis()));
        } else if let Some(code) = exit_code {
            if code != 0 {
                if !output.is_empty() && !output.ends_with('\n') {
                    output.push('\n');
                }
                output.push_str(&format!("(exit code {code})"));
            }
            // T60 P2b: once per call, after the exit code, never on a
            // timeout or an interrupt.
            if let Some(nudge) = converter_nudge(&p.command, code, &output, &workdir, started) {
                if !output.is_empty() && !output.ends_with('\n') {
                    output.push('\n');
                }
                output.push_str(&nudge);
            }
        }
        if output.is_empty() {
            output.push_str("(no output)");
        }
        if let Some(note) = redirect_note {
            output.insert(0, '\n');
            output.insert_str(0, &note);
        }

        Ok(ToolOutput {
            title: p.command,
            output,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The full T18+T21 decision table with an injected probe. The probe
    /// must not even RUN for keyless configs (the invariant is "no unshare
    /// at all"), asserted via a panicking probe, with and without an
    /// approver.
    #[test]
    fn sandbox_decision_table() {
        let no_probe = || -> bool { panic!("keyless configs must never probe") };
        assert_eq!(decide_sandbox(false, false, false, no_probe), SandboxDecision::Plain);
        assert_eq!(decide_sandbox(false, true, false, no_probe), SandboxDecision::Plain);
        assert_eq!(decide_sandbox(false, false, true, no_probe), SandboxDecision::Plain);
        assert_eq!(decide_sandbox(false, true, true, no_probe), SandboxDecision::Plain);

        // A working sandbox always wins: neither the override nor an
        // approver ever preempts or disables it.
        assert_eq!(decide_sandbox(true, false, false, || true), SandboxDecision::Sandboxed);
        assert_eq!(decide_sandbox(true, true, false, || true), SandboxDecision::Sandboxed);
        assert_eq!(decide_sandbox(true, false, true, || true), SandboxDecision::Sandboxed);
        assert_eq!(decide_sandbox(true, true, true, || true), SandboxDecision::Sandboxed);

        // Probe failed: the override silences the ask entirely; without it
        // an approver gets the Ask arm; without either, refuse.
        assert_eq!(decide_sandbox(true, true, false, || false), SandboxDecision::Plain);
        assert_eq!(decide_sandbox(true, true, true, || false), SandboxDecision::Plain);
        assert_eq!(decide_sandbox(true, false, true, || false), SandboxDecision::Ask);
        assert_eq!(decide_sandbox(true, false, false, || false), SandboxDecision::Refuse);
    }

    /// v046 B4: every converter name fires on a failed lookup, a failed
    /// install and the shell's 127; never on success; never for a failed
    /// command that names no converter or does not look one up.
    #[test]
    fn converter_hunt_table() {
        let dir = tempfile::tempdir().unwrap();
        let t = std::time::SystemTime::now();
        // v057 A2: the exit-0 rows below are lookups that FOUND the tool,
        // so they get the output a found lookup prints; a failed command's
        // output does not matter to the exit != 0 rule.
        let nudge = |cmd: &str, code: i32| {
            let out = if code == 0 { "/usr/bin/found\n" } else { "" };
            converter_nudge(cmd, code, out, dir.path(), t)
        };
        let fires = Some(CONVERTER_NUDGE.to_string());
        for w in CONVERTER_NAMES {
            for cmd in [
                format!("which {w}"),
                format!("command -v {w} || echo none"),
                format!("apt-cache search {w}"),
                format!("dpkg -l | grep -i {w}"),
                format!("apt-get install -y {w}"),
                format!("pip3 install {w}"),
                format!("python3 -c 'import {w}'"),
            ] {
                assert_eq!(nudge(&cmd, 1), fires, "{cmd}");
                assert_eq!(nudge(&cmd, 0), None, "succeeded: {cmd}");
            }
            assert_eq!(nudge(&format!("{w} in.md -o out"), 127), fires, "{w} 127");
        }
        // The v0.42.1 and v0.43.0 hunts, verbatim shapes.
        assert_eq!(nudge("which pdflatmk || which pdflatmk", 1), fires);
        assert_eq!(nudge("apt-get install -y texlive-latex-base texlive-latex-extra 2>&1 | tail -30", 100), fires);
        // Failed, but no converter named: unchanged (no nudge).
        for cmd in ["which nosuchtool", "pip3 install fpdf2", "make", "apt-get install -y curl"] {
            assert_eq!(nudge(cmd, 1), None, "{cmd}");
        }
        // A converter named, failed, but not a lookup, install or 127.
        for cmd in ["grep latex notes.txt", "cat main.latex", "ls reportlab/"] {
            assert_eq!(nudge(cmd, 1), None, "{cmd}");
        }
    }

    /// v057 A2: a lookup piped or `|| true`'d to exit 0 still gets the
    /// nudge when its output shows the miss, and not when it found the tool,
    /// threw its output away, or was no lookup at all. A2b: a lookup inside
    /// a `for` loop counts, at exit 0 and at exit != 0.
    ///
    /// The must-fire outputs are what dash (i386 Debian), busybox or the
    /// host printed for these shapes in the v057 survey, some shortened;
    /// the `| head` loop row was not in the survey, and gets the empty
    /// output `which` gave there for a missing name. The found-the-tool
    /// outputs are written for the test: no converter was installed on
    /// any runner.
    #[test]
    fn converter_lookup_missed_at_exit_zero() {
        let dir = tempfile::tempdir().unwrap();
        let t = std::time::SystemTime::now();
        let nudge = |cmd: &str, code: i32, out: &str| converter_nudge(cmd, code, out, dir.path(), t);
        let fires = Some(CONVERTER_NUDGE.to_string());
        for (cmd, out) in [
            ("which pdflatmk | head", ""),
            ("which pdflatmk | head -1", ""),
            ("which pdflatmk | tail -1", ""),
            ("which pdflatmk | cat", ""),
            ("which pdflatmk || true", ""),
            ("command -v pandoc | head", ""),
            ("type pandoc | head", "pandoc: not found\n"),
            ("whereis pandoc | head", "sh: line 0: whereis: not found\n"),
            ("dpkg -l | grep texlive | head", ""),
            ("dpkg -l texlive 2>&1 | head", "dpkg-query: no packages found matching texlive\n"),
            ("apt-cache policy pandoc | head", "pandoc:\n  Installed: (none)\n  Candidate: 3.7\n"),
            ("apt-cache policy pandoc | head", ""),
            ("pip show reportlab | head", "sh: 1: pip: not found\n"),
            ("python3 -c \"import reportlab\" 2>&1 | head", "ModuleNotFoundError: No module named 'reportlab'\n"),
            ("which pdflatmk 2>/dev/null || echo \"not found\"", "not found\n"),
            ("which pdflatex pandoc libreoffice | head", ""),
            ("for c in pandoc pdflatex; do which $c; done | head", ""),
        ] {
            assert_eq!(nudge(cmd, 0, out), fires, "should fire: {cmd} / {out:?}");
        }
        // A2b at exit != 0: the loop's last lookup failed.
        assert_eq!(nudge("for c in pandoc pdflatex; do which $c; done", 1, ""), fires);
        assert_eq!(nudge("if true; then which pandoc; fi", 1, ""), fires);
        for (cmd, out) in [
            // Found the tool.
            ("which pandoc | head", "/usr/bin/pandoc\n"),
            ("command -v pandoc", "/usr/bin/pandoc\n"),
            ("pip show reportlab | head", "Name: reportlab\nVersion: 4.2\n"),
            ("for c in pandoc pdflatex; do which $c; done", "/usr/bin/pandoc\n/usr/bin/pdflatex\n"),
            // Found, output thrown away.
            ("which pandoc >/dev/null && echo ok", "ok\n"),
            ("which pandoc >/dev/null", ""),
            ("which pandoc > /dev/null 2>&1", ""),
            ("which pandoc &>/dev/null", ""),
            ("dpkg -l | grep -q texlive", ""),
            // A successful import check prints nothing.
            ("python3 -c \"import reportlab\"", ""),
            // A pipe that only filters: no lookup word.
            ("ls /usr/bin | grep -i latex", ""),
            ("cat notes.txt | grep pandoc", "pandoc\n"),
            ("pandoc --version | head", "sh: 1: pandoc: not found\n"),
            // No converter named.
            ("which python3 | head", ""),
            ("which nosuchtool | head", ""),
            // The model's own words are not read.
            ("which pandoc && echo yes || echo no", "no\n"),
            ("which pdflatmk; echo done", "done\n"),
            ("for c in pandoc pdflatex; do which $c || echo \"$c missing\"; done", "pandoc missing\npdflatex missing\n"),
        ] {
            assert_eq!(nudge(cmd, 0, out), None, "should not fire: {cmd} / {out:?}");
        }
    }

    /// v044 W, design (c): the resolve_workdir table. Layout under one
    /// temp root: root/proj is the project dir (cwd), root/other an
    /// unrelated directory, root/projlink a symlink to proj.
    #[test]
    fn workdir_design_c_table() {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let cwd = root.join("proj");
        let other = root.join("other");
        std::fs::create_dir_all(cwd.join("sub")).unwrap();
        std::fs::create_dir(&other).unwrap();
        std::fs::write(cwd.join("f.txt"), "x").unwrap();
        symlink(&other, cwd.join("to-other")).unwrap();
        symlink(&root, cwd.join("to-root")).unwrap();
        symlink(&cwd, root.join("projlink")).unwrap();
        let s = |p: &std::path::Path| p.to_str().unwrap().to_string();
        let redirect = |given: &str, cwd: &std::path::Path| {
            Workdir::Redirect(format!(
                "(workdir \"{given}\" is outside the project directory {c}; the command ran in {c} instead)",
                c = cwd.display()
            ))
        };
        let missing = |given: &str| {
            format!("workdir \"{given}\" does not exist or is not a directory. Leave workdir out to run the command in the current directory.")
        };

        // Absent and blank (T31): cwd.
        assert_eq!(resolve_workdir(None, &cwd), Ok(Workdir::Run(cwd.clone())));
        for blank in ["", "   ", "\t\n"] {
            assert_eq!(resolve_workdir(Some(blank), &cwd), Ok(Workdir::Run(cwd.clone())), "{blank:?}");
        }
        // "." and relative inside: run there.
        assert_eq!(resolve_workdir(Some("."), &cwd), Ok(Workdir::Run(cwd.join("."))));
        assert_eq!(resolve_workdir(Some("sub"), &cwd), Ok(Workdir::Run(cwd.join("sub"))));
        // Absolute inside: the given path, byte for byte (Llama-8B's case).
        let abs_sub = s(&cwd.join("sub"));
        assert_eq!(
            resolve_workdir(Some(&abs_sub), &cwd),
            Ok(Workdir::Run(std::path::PathBuf::from(&abs_sub)))
        );
        let abs_cwd = s(&cwd);
        assert_eq!(resolve_workdir(Some(&abs_cwd), &cwd), Ok(Workdir::Run(cwd.clone())));
        // Root and ancestors: redirected to cwd with the note.
        for given in ["/", "..", "../..", &s(&root), &s(root.parent().unwrap())] {
            assert_eq!(resolve_workdir(Some(given), &cwd), Ok(redirect(given, &cwd)), "{given}");
        }
        // An existing non-ancestor outside: unchanged.
        let abs_other = s(&other);
        assert_eq!(
            resolve_workdir(Some(&abs_other), &cwd),
            Ok(Workdir::Run(std::path::PathBuf::from(&abs_other)))
        );
        assert_eq!(resolve_workdir(Some("../other"), &cwd), Ok(Workdir::Run(cwd.join("../other"))));
        // Missing, inside and outside: refused, named as given.
        for given in ["nope", "sub/nope", "/no/such/dir/anywhere", "../nope"] {
            assert_eq!(resolve_workdir(Some(given), &cwd), Err(missing(given)), "{given}");
        }
        // A path through a file (ENOTDIR): refused the same way, relative
        // and absolute.
        // A trailing slash on a file asks for a directory: ENOTDIR, refused.
        let abs_through_file = s(&cwd.join("f.txt/x"));
        let abs_file_slash = format!("{}/", s(&cwd.join("f.txt")));
        for given in ["f.txt/x", "f.txt/x/y", "sub/../f.txt/x", &abs_through_file, "f.txt/", &abs_file_slash] {
            assert_eq!(resolve_workdir(Some(given), &cwd), Err(missing(given)), "{given}");
        }
        // Symlink inside pointing out to a non-ancestor: runs there, as today.
        assert_eq!(
            resolve_workdir(Some("to-other"), &cwd),
            Ok(Workdir::Run(cwd.join("to-other")))
        );
        // Symlink inside pointing at an ancestor: redirected.
        assert_eq!(resolve_workdir(Some("to-root"), &cwd), Ok(redirect("to-root", &cwd)));
        // Symlinked cwd: inside stays inside, ancestors are still ancestors,
        // and the note names cwd as the session has it.
        let lcwd = root.join("projlink");
        let abs_in = s(&cwd.join("sub"));
        assert_eq!(
            resolve_workdir(Some(&abs_in), &lcwd),
            Ok(Workdir::Run(std::path::PathBuf::from(&abs_in)))
        );
        assert_eq!(resolve_workdir(Some("sub"), &lcwd), Ok(Workdir::Run(lcwd.join("sub"))));
        assert_eq!(resolve_workdir(Some("/"), &lcwd), Ok(redirect("/", &lcwd)));
        assert_eq!(resolve_workdir(Some(".."), &lcwd), Ok(redirect("..", &lcwd)));
        // A file, not a directory: passed through as today (the spawn fails
        // with the OS error).
        assert_eq!(resolve_workdir(Some("f.txt"), &cwd), Ok(Workdir::Run(cwd.join("f.txt"))));
    }

    #[test]
    fn refusal_names_cause_interactive_ask_and_override() {
        assert!(SANDBOX_REFUSAL.contains("user namespace"));
        assert!(SANDBOX_REFUSAL.contains("allow_bash_without_key_sandbox"));
        assert!(SANDBOX_REFUSAL.contains("other tools stay guarded"));
        // T21: the wording leads with the interactive per-command ask and
        // keeps the config override as the final, non-interactive answer.
        assert!(SANDBOX_REFUSAL.contains("asks for per-command approval"));
        let ask = SANDBOX_REFUSAL.find("per-command approval").unwrap();
        let override_pos = SANDBOX_REFUSAL.find("allow_bash_without_key_sandbox").unwrap();
        assert!(ask < override_pos, "the ask must come before the override");
    }

    /// A reader that yields `total` bytes of a repeating pattern in chunks
    /// of a varying size, so the ring's wrap and the head's fill are hit at
    /// many offsets. Generated in memory: no large file in the tree.
    struct Gen {
        pattern: Vec<u8>,
        at: u64,
        total: u64,
        step: usize,
    }
    impl Read for Gen {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let left = self.total - self.at;
            if left == 0 {
                return Ok(0);
            }
            self.step = self.step % 70_001 + 977;
            let n = (buf.len() as u64).min(left).min(self.step as u64) as usize;
            for b in buf.iter_mut().take(n) {
                *b = self.pattern[(self.at % self.pattern.len() as u64) as usize];
                self.at += 1;
            }
            Ok(n)
        }
    }
    fn gen(pattern: &[u8], total: u64) -> Gen {
        Gen { pattern: pattern.to_vec(), at: 0, total, step: 0 }
    }
    fn expected(pattern: &[u8], total: u64) -> Vec<u8> {
        (0..total).map(|i| pattern[(i % pattern.len() as u64) as usize]).collect()
    }

    /// K: at and under the keep, the text is byte-identical to the old
    /// `from_utf8_lossy(read_to_end)`; small caps exercise every branch.
    #[test]
    fn stream_at_or_under_the_keep_is_byte_identical() {
        let pat = b"line of output \xc3\xa9\xe2\x82\xac\xf0\x9f\x98\x80\n";
        for total in [0u64, 1, 99, 100, 101, 250, 299, 300] {
            let c = drain_bounded(gen(pat, total), 100, 200);
            assert_eq!(c.total, total);
            let old = String::from_utf8_lossy(&expected(pat, total)).into_owned();
            assert_eq!(stream_text(&c, 10, None, "output"), old, "total {total}");
        }
        // The shipped caps: exactly 8 MiB of mixed-width text.
        let total = (STREAM_HEAD_BYTES + STREAM_TAIL_BYTES) as u64;
        let c = drain_bounded(gen(pat, total), STREAM_HEAD_BYTES, STREAM_TAIL_BYTES);
        let old = String::from_utf8_lossy(&expected(pat, total)).into_owned();
        assert!(stream_text(&c, 7_500, None, "output") == old);
    }

    /// K: over the keep the head and tail are the stream's true first and
    /// last bytes (the ring wraps at many offsets), and one marker line
    /// names the bytes not shown.
    #[test]
    fn stream_over_the_keep_keeps_true_head_and_tail_and_names_the_rest() {
        let pat: Vec<u8> = (0u8..=250).map(|b| b % 26 + b'a').chain(*b"\n").collect();
        for total in [301u64, 302, 1_000, 77_777, 1_000_003] {
            let c = drain_bounded(gen(&pat, total), 100, 200);
            let all = expected(&pat, total);
            assert_eq!(c.total, total);
            assert_eq!(c.head, all[..100]);
            assert_eq!(c.tail, all[all.len() - 200..], "total {total}");
            let text = stream_text(&c, 40, None, "output");
            let omitted = total - 80;
            let marker = format!("[... {omitted} bytes of output omitted ...]\n");
            assert_eq!(text.matches("omitted ...]").count(), 1);
            let (head, tail) = text.split_once(&marker).expect("marker line");
            let head = head.strip_suffix('\n').unwrap_or(head);
            assert_eq!(head.as_bytes(), &all[..40]);
            assert_eq!(tail.as_bytes(), &all[all.len() - 40..]);
        }
        // The shipped caps, one byte over: head and tail come from the 4 MiB
        // buffers, the marker counts the rest.
        let total = (STREAM_HEAD_BYTES + STREAM_TAIL_BYTES) as u64 + 1;
        let c = drain_bounded(gen(b"x", total), STREAM_HEAD_BYTES, STREAM_TAIL_BYTES);
        assert_eq!(c.head.len(), STREAM_HEAD_BYTES);
        assert_eq!(c.tail.len(), STREAM_TAIL_BYTES);
        let text = stream_text(&c, 7_500, None, "output");
        assert!(text.contains(&format!("[... {} bytes of output omitted ...]", total - 15_000)));
        assert_eq!(text.len(), 15_000 + 1 + "[... 8373609 bytes of output omitted ...]\n".len());
    }

    /// K: the count is u64. 5 GiB passes through the 32-bit usize range;
    /// a zero-filled reader keeps the test quick.
    #[test]
    fn stream_total_counts_past_four_gib() {
        struct Zeros(u64);
        impl Read for Zeros {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                let n = (buf.len() as u64).min(self.0) as usize;
                self.0 -= n as u64;
                buf[..n].fill(b'0');
                Ok(n)
            }
        }
        let total: u64 = 5 * 1024 * 1024 * 1024;
        let c = drain_bounded(Zeros(total), 1024, 1024);
        assert_eq!(c.total, total);
        let text = stream_text(&c, 10, None, "output");
        assert!(text.contains(&format!("[... {} bytes of output omitted ...]", total - 20)));
    }

    /// K: a cut never splits a character, so no U+FFFD appears that the
    /// stream did not have, at every alignment of 2-, 3- and 4-byte text.
    #[test]
    fn stream_cut_is_on_a_char_boundary() {
        for ch in ["\u{e9}", "\u{20ac}", "\u{1f600}"] {
            for lead in 0..4usize {
                let mut pat = "a".repeat(lead).into_bytes();
                pat.extend(ch.repeat(50).as_bytes());
                for total in [1_001u64, 1_002, 1_003, 4_321] {
                    let c = drain_bounded(gen(&pat, total), 101, 203);
                    let text = stream_text(&c, 17, None, "output");
                    let (h, t) = text.split_once("[...").unwrap();
                    let t = t.split_once("...]\n").unwrap().1;
                    assert!(!h.contains('\u{fffd}'), "{ch} lead {lead} total {total}: {h:?}");
                    // The stream's own last char may be split by `total`;
                    // only the cut side is ours.
                    assert!(!t.trim_end_matches('\u{fffd}').contains('\u{fffd}'), "{t:?}");
                    assert!(t.chars().count() <= 17 && h.trim_end().chars().count() <= 17);
                }
            }
        }
    }

    /// K follow-up (independent check): stray continuation bytes after a
    /// valid character are single characters; the cut never steps back into
    /// the valid character before them.
    #[test]
    fn tail_cut_does_not_step_into_a_char_before_stray_bytes() {
        let b = b"\xe2\x82\xac\x80\x80A";
        assert_eq!(tail_cut(b, 1), 5);
        assert_eq!(tail_cut(b, 2), 4);
        assert_eq!(tail_cut(b, 3), 3);
        assert_eq!(tail_cut(b, 4), 0);
        assert_eq!(tail_cut("a\u{20ac}".as_bytes(), 1), 1);
        assert_eq!(tail_cut("\u{1f600}".as_bytes(), 1), 0);
        // Through stream_text: the tail is always a suffix of the decode of
        // the whole stream, so the cut adds no U+FFFD of its own.
        let units: [&[u8]; 6] = [
            b"\xe2\x82\xac\x80\x80",
            b"\xf0\x9f\x98\x80\x80",
            b"\xc3\xa9\xbf\xbf\xbf",
            b"\xe2\x82\xac\x80\x80\x80",
            b"x\x80",
            b"\xf0\x9f\x98\x80\x9f\x98\x80",
        ];
        for unit in units {
            for lead in 0..5usize {
                let mut pat = b"y".repeat(lead);
                pat.extend(unit.repeat(1_000));
                // The ring (1,000 bytes) holds far more than `keep` chars
                // reach, as 4 MiB does in use (keep <= 7,500 chars), so the
                // ring's own first bytes are never shown.
                for keep in 1..30 {
                    let total = pat.len() as u64;
                    let c = drain_bounded(gen(&pat, total), 16, 1_000);
                    let text = stream_text(&c, keep, None, "output");
                    let tail = text.split_once("...]\n").unwrap().1;
                    let whole = String::from_utf8_lossy(&pat);
                    assert!(whole.ends_with(tail), "{unit:?} lead {lead} keep {keep}: {tail:?}");
                }
            }
        }
    }

    /// K follow-up: the head and the ring never grow past their caps.
    #[test]
    fn drain_buffers_stay_at_their_caps() {
        let c = drain_bounded(gen(b"abc", 10_000_000), 4_096, 8_192);
        assert_eq!(c.head.capacity(), 4_096);
        assert_eq!(c.tail.capacity(), 8_192);
    }

    /// K: a key that crosses either cut is dropped whole with the middle,
    /// never half shown; a key wholly inside the head or tail is kept whole
    /// for the registry's redaction to replace.
    #[test]
    fn stream_cut_never_splits_the_key() {
        let key = "sk-test-0123456789abcdef";
        let k = key.len();
        for off in 1..k {
            // Head cut at 40 chars: the key starts `off` before it.
            let mut s = "a".repeat(40 - off);
            s.push_str(key);
            s.push_str(&"b".repeat(5_000));
            // Tail cut 40 chars from the end: the key ends `off` after it.
            s.push_str(key);
            s.push_str(&"c".repeat(40 - off));
            let c = drain_bounded(gen(s.as_bytes(), s.len() as u64), 1_000, 1_000);
            let text = stream_text(&c, 40, Some(key), "output");
            for frag_len in 3..k {
                assert!(!text.contains(&key[..frag_len]), "off {off}: prefix in {text:?}");
                assert!(!text.contains(&key[k - frag_len..]), "off {off}: suffix in {text:?}");
            }
            let (h, _) = text.split_once("[...").unwrap();
            assert_eq!(h, format!("{}\n", "a".repeat(40 - off)));
            assert!(text.ends_with(&format!("...]\n{}", "c".repeat(40 - off))));
        }
        // Wholly inside: kept whole.
        let mut s = String::from("aa");
        s.push_str(key);
        s.push_str(&"b".repeat(5_000));
        let c = drain_bounded(gen(s.as_bytes(), s.len() as u64), 1_000, 1_000);
        assert!(stream_text(&c, 40, Some(key), "output").starts_with(&format!("aa{key}")));
    }
}
