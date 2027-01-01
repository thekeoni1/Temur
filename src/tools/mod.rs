//! Tool trait + registry. Prompts under `prompts/` are ported near-verbatim
//! from sst/opencode v1.2.25 (MIT), per the project brief.

mod bash;
mod coerce;
mod edit;
mod glob;
// `pub(crate)` since T65 P2: the LaTeX pass asks `winansi_byte`
// whether a substitution fits a PDF's page.
pub(crate) mod office;
mod grep;
pub mod guard;
mod memory;
mod read;
pub(crate) mod safe_write;
mod skill;
mod spreadsheet;
#[cfg(test)]
mod swap_tests;
mod todo;
mod write;
pub(crate) use write::replace_error;

use crate::cancel::CancelToken;
use crate::permission::{PermissionSet, Rule, Verdict};
use crate::provider::ToolDef;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;

pub use bash::{sandbox_available, APPROVAL_DENIED, SANDBOX_REFUSAL};
pub use glob::GLOB_NO_FILES;
pub use grep::GREP_NO_MATCHES;
pub use guard::KeyGuard;
/// v0.45.5: the .xls pre-scan's text and work figures, for tests only.
#[doc(hidden)]
pub use office::{xls_text_figure, xls_work_figures};
/// T54 P3: A1 range parsing, public so the tool tests can pin the shapes
/// a model actually writes without going through a whole workbook.
pub mod office_a1 {
    pub use super::office::{parse_a1_cell as cell, parse_a1_range as range};
}
pub use skill::SkillTool;
pub use todo::TodoItem;

/// fold-head-p1 (operator ruling on fold-levers-p0 R1, 2026-12-20): the
/// tools the compact profile does not offer. Below a 20480 window the
/// profile is compact by default, and these two cost 562 prompt tokens
/// (counted at the 2026-12-22 re-measure) while 6 of 95 measured runs
/// called todowrite and none called todoread. This reverses T54's "the
/// compact profile trims descriptions, it does not drop tools" for these
/// two only.
pub const COMPACT_PROFILE_DROPS: &[&str] = &["todowrite", "todoread"];

/// Central output cap applied by the registry (chars), mirroring OpenCode's
/// centralized truncation. This is the ceiling; with a configured
/// context_window the cap scales down (T19), see [`Registry::set_context_window`].
const MAX_OUTPUT_CHARS: usize = 30_000;
/// Floor for the context-scaled cap (T19): below this a tool result cannot
/// carry enough of a build log or grep sweep to act on.
const MIN_OUTPUT_CHARS: usize = 4_000;

/// Below this a registered redaction key is never matched (T18): replacing
/// tiny strings would mangle ordinary output, and no real API key is this
/// short.
pub const MIN_REDACTABLE_KEY_CHARS: usize = 8;

/// T46: where a tool's mutation approval is asked.
///
/// `Tool` asks for itself. Only `bash` does, and it must: its T21 no-key-
/// sandbox question is decided inside `bash.rs` after `decide_sandbox`, and
/// asking the mutation question anywhere else would put TWO prompts in front
/// of one command, which is exactly what the composition rule forbids.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalSite {
    /// Changes nothing, so it never asks this question (read, glob, grep,
    /// skill, the todo pair). An `ask` permission rule can still ask.
    None,
    /// The registry asks before dispatch (write, edit).
    Registry,
    /// The tool asks for itself, composing its own questions (bash).
    Tool,
}

/// T46: one approval question, carrying every fact the prompt must state.
pub struct ApprovalRequest {
    /// The tool being approved. Session allows are PER TOOL, keyed on this.
    pub tool: String,
    /// One line: the bash command, or the write/edit path with its size or
    /// change description.
    pub summary: String,
    /// T46 COMPOSITION: this bash command ALSO needs the T21 no-key-sandbox
    /// approval, so one prompt carries both facts.
    ///
    /// It also fixes the ANSWER SET. A composed prompt offers y/N only and
    /// never a session allow, which is a design decision and not a
    /// concession to the tests that happen to enforce it: sandbox-needing
    /// AND mutating is the highest-risk combination this product has, and a
    /// session-wide allow is the wrong shape of answer for it. A session
    /// allow already held for bash answers the MUTATION question only; the
    /// T21 question still gets asked.
    pub no_key_sandbox: bool,
    /// Display-only emphasis (T46 / D13). `Some` names the matched pattern
    /// class. A miss is cosmetic BY DESIGN: the base rule already asked, so
    /// this is never a gate and never a bypass.
    pub danger: Option<&'static str>,
    /// The `ask` permission rules behind this question, in words. When set
    /// the prompt offers y/N only, for the composed prompt's reason: the
    /// rule asks every time, so there is no session answer to give.
    pub rule: Option<String>,
}

/// T46: the answer to an [`ApprovalRequest`]. Default on anything that is
/// not an explicit allow is `Deny`, as T21.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalAnswer {
    Deny,
    AllowOnce,
    /// Allow this TOOL for the rest of the session. Never offered when
    /// `no_key_sandbox` or `rule` is set.
    AllowSession,
}

/// T46 (D13) destructive-command emphasis: a short FIXED list, display only.
///
/// Enumeration cannot be complete, which is why the sound base is
/// all-mutations-ask and this is only a highlighted line on a prompt that
/// was already going to appear. A miss costs nothing; a false positive
/// costs a scarier prompt on a command the user was being asked about
/// anyway.
pub fn danger_class(command: &str) -> Option<&'static str> {
    let c = command.to_lowercase();
    let rm_recursive = c.contains("rm ")
        && (c.contains(" -r") || c.contains(" -fr") || c.contains(" -rf"));
    if rm_recursive {
        return Some("recursive delete");
    }
    if c.contains("mkfs") {
        return Some("filesystem format");
    }
    if c.contains("dd ") && c.contains("of=/dev/") {
        return Some("raw write to a device");
    }
    if c.contains("git reset --hard") || c.contains("git clean -f") {
        return Some("discards uncommitted work");
    }
    Some("shred").filter(|_| c.contains("shred "))
}

/// T53/D21: bounds on the WALK ITSELF, as distinct from the output caps
/// (`MAX_RESULTS`, `MAX_MATCHES`) that only trim what is shown. A search
/// over a huge or slow tree used to run to completion no matter how long
/// that took, and could not be interrupted; the operator hit this on a
/// drvfs mount, where Esc sat for about five minutes. These bound the
/// traversal so the tool returns on its own with a note.
///
/// The shipped values live beside each tool's own output cap. Tests inject
/// their own through [`ToolCtx::walk_limits`] instead of lowering them.
#[derive(Clone, Copy, Debug)]
pub struct WalkLimits {
    pub max_entries: u64,
    pub deadline: std::time::Duration,
}

/// Why a bounded walk stopped early, for the closing line the model reads.
#[derive(Clone, Copy, Debug)]
pub enum WalkStop {
    Entries,
    Deadline(std::time::Duration),
}

/// Tracks one walk against its [`WalkLimits`]. Counts EVERY visited entry,
/// directories included: the traversal is the cost being bounded, not the
/// subset that happens to match.
pub struct WalkBudget {
    limits: WalkLimits,
    visited: u64,
    started: std::time::Instant,
}

impl WalkBudget {
    /// Starts the clock. Called immediately before the walk loop, so the
    /// deadline covers the traversal and nothing else.
    pub fn start(limits: WalkLimits) -> Self {
        WalkBudget {
            limits,
            visited: 0,
            started: std::time::Instant::now(),
        }
    }

    /// Counts one visited entry. `Err` means the walk must stop now.
    pub fn tick(&mut self) -> Result<(), WalkStop> {
        self.visited += 1;
        if self.visited > self.limits.max_entries {
            return Err(WalkStop::Entries);
        }
        // One monotonic read per entry, against a loop that already does a
        // stat syscall per entry; the check is not what makes a walk slow.
        if self.started.elapsed() >= self.limits.deadline {
            return Err(WalkStop::Deadline(self.limits.deadline));
        }
        Ok(())
    }

    /// Entries visited so far, for the closing line.
    pub fn visited(&self) -> u64 {
        self.visited
    }
}

impl WalkStop {
    /// The one closing line appended to a search cut short by a limit. It
    /// names what was reached and what the model can do about it, so a
    /// truncated search is never silently mistaken for an exhaustive one.
    pub fn closing_line(&self, root: &std::path::Path, visited: u64) -> String {
        let reached = match self {
            WalkStop::Entries => format!("{visited} entries"),
            WalkStop::Deadline(d) => format!("{} s and {visited} entries", d.as_secs()),
        };
        format!(
            "(search stopped after {reached} under {} (limit); narrow the path or pattern)",
            root.display()
        )
    }
}

/// The permission rules' answer for one dispatch, set by
/// [`Registry::execute`] before the tool runs.
#[derive(Debug, Default)]
struct CallPermission {
    tool: &'static str,
    verdict: Verdict,
    /// The `ask` rules the user approved for this call.
    approved: Vec<usize>,
    /// The question the user was asked, if any. A tool that has its own
    /// ([`Tool::question`]) then does what the user read, or nothing.
    asked: Option<String>,
}

/// Mutable per-session state tools may use.
pub struct ToolCtx {
    pub cwd: PathBuf,
    pub todos: Vec<TodoItem>,
    /// T6 cooperative interruption. Long-running tools (bash) poll it; the
    /// default is an inert token that is never set, so tools outside a
    /// session behave exactly as before. The session wires its own token in.
    pub cancel: CancelToken,
    /// T18 key isolation: file-identity guard over the configured key
    /// files. `ToolCtx::new` yields an EMPTY guard (checks nothing), so
    /// keyless configs and tools outside a keyed session behave exactly as
    /// before. Startup installs the real one via `Session::set_key_guard`.
    pub guard: KeyGuard,
    /// T18 escape hatch (config `allow_bash_without_key_sandbox`): with
    /// keys guarded but no working sandbox, bash refuses unless this is
    /// set. Meaningless while the guard is empty.
    pub allow_unsandboxed_bash: bool,
    /// T21 bash approval, GENERALIZED by T46 into one mutation approver.
    ///
    /// An interactive UI's approver, called with a structured
    /// [`ApprovalRequest`]. `None` (the default everywhere) means no UI can
    /// ask: the T21 Ask arm still refuses as it always did, and T46's
    /// mutation question is simply not asked, so every non-interactive
    /// construction site is untouched and PERMISSIVE exactly as before.
    /// T65 P0 rider: that permissiveness is the DEFAULT, not what a user
    /// meets. `main.rs` sets `refuse_mutations` instead of an approver for
    /// both shapes that cannot ask, one-shot `-p` and a plain REPL whose
    /// stdin or stdout is a pipe, so "no approver" only stays permissive
    /// for construction sites no user reaches.
    ///
    /// The ask-by-default flip lives at session construction in `main.rs`, not
    /// here: moving it into this default would break every MockProvider
    /// test for no safety gain, since the only entry points a user reaches
    /// go through `main`.
    pub approver: Option<Box<dyn FnMut(&ApprovalRequest) -> ApprovalAnswer>>,
    /// T46: tools the user has allowed for the rest of the session, keyed by
    /// tool name. Per tool by design: allowing bash does not allow write.
    pub session_allows: std::collections::HashSet<String>,
    /// T46: refuse mutating calls outright instead of asking.
    ///
    /// One-shot `-p` has nobody to ask, and the operator's decision is that
    /// silence there means DENY, not allow. Set at session construction in
    /// `main.rs` (never here: the default stays permissive so every
    /// approver-free construction is byte-identical), and cleared by
    /// `--allow-mutations` or `"approve_mutations": "allow"`. When set, a
    /// mutating call fails loud with [`mutation_refusal_text`], the sibling
    /// of `SANDBOX_REFUSAL`.
    pub refuse_mutations: bool,
    /// This turn's message asks for a memory change that was neither made nor
    /// declined yet (the save guard, [`crate::memory::guard_nudge`]).
    pub memory_open: bool,
    /// The user approved mutations up front (`--allow-mutations` or
    /// `"approve_mutations": "allow"`), so only an `ask` permission rule
    /// uses the approver. Kept apart from `approver` because the key
    /// sandbox question must still see "nobody to ask" here, as it did when
    /// such a session installed no approver.
    pub mutations_preapproved: bool,
    /// Pattern permissions. Empty here, built-in rules included; `main.rs`
    /// installs the session's set.
    pub permissions: PermissionSet,
    /// What the rules said about the call being dispatched.
    call: CallPermission,
    /// T28: the per-result output cap in force for THIS dispatch, which
    /// [`Registry::execute`] sets from its own (context-scaled, T19) cap
    /// before calling the tool. A tool that can produce a smaller answer
    /// instead of being cut in half reads it and decides for itself; every
    /// other tool ignores it and is truncated centrally as before. The
    /// default here is the ceiling, so a `ToolCtx` built outside a session
    /// behaves exactly as it did before this field existed.
    pub output_cap: usize,
    /// F30: the key [`Registry::execute`] will redact from THIS dispatch's
    /// output, set beside `output_cap` and only when the key is long enough
    /// to be matched ([`MIN_REDACTABLE_KEY_CHARS`]). `read` withholds from
    /// its shown lines any line the redaction will alter, since the model
    /// receives that line as "[redacted]", not as it is in the file. `None`
    /// outside a registry dispatch and when nothing would be redacted.
    pub(crate) redact_key: Option<String>,
    /// T53/D21 test seam: per-dispatch override of the walk bounds used by
    /// `glob` and `grep`. `None` (the default everywhere) means each tool
    /// uses its own shipped constants, so every construction site outside a
    /// test behaves exactly as it did before this field existed.
    pub walk_limits: Option<WalkLimits>,
    /// T19 read-first enforcement: canonicalized paths whose content this
    /// session has seen (read tool, edit reads its file, a successful write
    /// knows what it wrote). `write` refuses to overwrite an EXISTING file
    /// not in this set. Starts empty on `--continue`/`--resume`
    /// DELIBERATELY: the file may have changed on disk since the saved
    /// session read it, so a resumed session must re-read before
    /// overwriting. This set answers write's "may overwrite"; edit's
    /// approximate match asks `shown` instead (F28).
    /// write-ident-p1: with each path, which file was there, so a different
    /// file put there since is not taken for the one read.
    read_paths: std::collections::HashMap<PathBuf, safe_write::FileId>,
    /// T63 P2b: per canonical path, the identity of the last successful file
    /// read ([`ReadKey`]), so an identical read of an unchanged file can say
    /// so. Starts empty, like `read_paths`, and for the same reason.
    last_reads: std::collections::HashMap<PathBuf, ReadKey>,
    /// T65 P1 (review finding 1, Ruling T65-4): per canonical path, the file
    /// as temur's last successful document write left it. It answers one
    /// question, [`ToolCtx::is_own_document_write`]: are the bytes on disk
    /// temur's own output, or a version somebody else wrote? temur writes
    /// over only the first; for the second the write goes to a new path
    /// beside the document and the document stays as it is (overwrite-p1,
    /// [`ToolCtx::document_write_target`]), so a session of iterating on a
    /// document never touches the user's original.
    /// Starts empty, like `read_paths`, and for the same reason: after
    /// `--continue` nothing on disk is known to be temur's.
    own_document_writes: std::collections::HashMap<PathBuf, DocumentStamp>,
    /// overwrite-p1 (option a): per canonical requested path, the new path
    /// a document write over somebody else's document was saved to
    /// ([`ToolCtx::document_write_target`]), so a later write in the session
    /// to the same requested path lands on the same new file. Starts empty,
    /// like `own_document_writes`, and for the same reason.
    document_redirects: std::collections::HashMap<PathBuf, PathBuf>,
    /// F28: per canonical path, the line ranges a `read` showed this
    /// session, keyed to the file's length and modification time at that
    /// read. Edit's block-anchor match splices only inside them. Three
    /// rules: only `read` grants (an applied edit or a write does not), a
    /// file whose length or mtime has changed since is not trusted, and
    /// every compaction, /clear and /resume forget the lot, since the
    /// read's content left the model's context with the history. Starts
    /// empty, like `read_paths`, and for the same reason. F29: the overflow
    /// backstop forgets the lot too, and inside an agent batch a read's
    /// lines wait in `pending_shown` until the batch's results go back, so a
    /// read grants nothing to an edit in the same response.
    shown: std::collections::HashMap<PathBuf, ShownFile>,
    /// F29: what reads in the running batch showed, applied in order by
    /// [`ToolCtx::end_batch`]. F30: each path is canonicalized when it is
    /// recorded, so a later call in the batch that moves a symlink cannot
    /// file the record under another file.
    pending_shown: Vec<PendingShown>,
    /// F29: set between [`ToolCtx::begin_batch`] and [`ToolCtx::end_batch`].
    deferring_shown: bool,
    /// nudge-copy-p1: each document write this turn that was saved beside
    /// the original instead of over it, as (original, new) in the order they
    /// happened, one entry per distinct pair. Set by the write and
    /// spreadsheet tools where they build the save-beside result, so the
    /// agent reads a fact, not the result's wording. The session clears it at
    /// the start of every turn ([`ToolCtx::clear_saved_beside`]); the
    /// unattended nudge names each pair.
    saved_beside: Vec<(PathBuf, PathBuf)>,
    /// orig-shell-p1: per canonical original of a save-beside pair, what
    /// that original was when temur last looked at it
    /// ([`ToolCtx::record_saved_beside`], [`ToolCtx::check_originals`]).
    /// Session-long, unlike `saved_beside`: the fact it guards ("temur left
    /// this file as it was and saved the edit beside it") stays true across
    /// turns, compactions and /clear, and orig-shell-p0 showed a model that
    /// lost the nudge to compaction still going back to the original.
    original_stamps: std::collections::HashMap<PathBuf, OriginalStamp>,
    /// safety-copy-p1: where the read tool keeps a copy of each document it
    /// shows, and the copies kept this run. `None` (the default, `--mock`,
    /// `"document_copies": false`, no state dir) keeps no copy, and every
    /// note reads as it did in v0.46.11. Set once at startup
    /// ([`ToolCtx::set_originals`]).
    originals: Option<OriginalsStore>,
}

impl ToolCtx {
    pub fn new(cwd: PathBuf) -> Self {
        ToolCtx {
            cwd,
            todos: vec![],
            cancel: CancelToken::new(),
            guard: KeyGuard::empty(),
            allow_unsandboxed_bash: false,
            approver: None,
            session_allows: std::collections::HashSet::new(),
            refuse_mutations: false,
            memory_open: false,
            mutations_preapproved: false,
            permissions: PermissionSet::default(),
            call: CallPermission::default(),
            output_cap: MAX_OUTPUT_CHARS,
            redact_key: None,
            walk_limits: None,
            read_paths: std::collections::HashMap::new(),
            last_reads: std::collections::HashMap::new(),
            own_document_writes: std::collections::HashMap::new(),
            document_redirects: std::collections::HashMap::new(),
            shown: std::collections::HashMap::new(),
            pending_shown: Vec::new(),
            deferring_shown: false,
            saved_beside: Vec::new(),
            original_stamps: std::collections::HashMap::new(),
            originals: None,
        }
    }

    /// Whether the plain mutation question is already answered for `tool`,
    /// or cannot be put. Says nothing about an `ask` rule.
    fn mutation_needs_no_question(&self, tool: &str) -> bool {
        self.approver.is_none()
            || self.mutations_preapproved
            || self.call.verdict == Verdict::Allow
            || self.session_allows.contains(tool)
    }

    /// The `ask` rules behind the current call, in words for the prompt.
    /// `None` when no rule asks.
    fn asking_rules(&self) -> Option<String> {
        let Verdict::Ask(rules) = &self.call.verdict else {
            return None;
        };
        let named: Vec<String> = rules
            .iter()
            .filter_map(|&r| self.permissions.rule(r))
            .map(|r| format!("{} ({})", r.owner(), r.label()))
            .collect();
        Some(named.join(" and "))
    }

    /// The refusal a verdict means for the current tool when the user
    /// cannot be asked (again): a deny, or an ask by a rule they have not
    /// approved for this call. `None` when the call may go on.
    fn rule_refusal(&self, verdict: &Verdict) -> Option<ToolError> {
        let (r, denied) = match verdict {
            Verdict::Deny(r) => (r, true),
            Verdict::Ask(rules) => (rules.iter().find(|r| !self.call.approved.contains(r))?, false),
            Verdict::NoMatch | Verdict::Allow => return None,
        };
        let rule = self.permissions.rule(*r)?;
        Some(ToolError::failed(if denied {
            rule_denied_text(self.call.tool, rule)
        } else {
            rule_ask_refused_text(self.call.tool, rule)
        }))
    }

    /// Whether the rules let the current call use `path`, a file other than
    /// the one it named.
    fn rules_permit(&self, path: &std::path::Path) -> bool {
        self.permissions
            .judge_path(self.call.tool, path)
            .permits(&self.call.approved)
    }

    /// safety-copy-p1: keep copies of read documents under
    /// `<root>/<session_id>/`. The directory is made at the first copy, so a
    /// run that reads no document leaves nothing behind.
    pub fn set_originals(&mut self, root: PathBuf, session_id: String) {
        self.originals = Some(OriginalsStore {
            root,
            id: session_id,
            dir: None,
            failed: false,
            seq: 0,
            total: 0,
            cap: COPY_SESSION_CAP,
            copies: Vec::new(),
        });
    }

    /// safety-copy-p1: the read tool has shown the model `path`, a document.
    /// The first time it is seen with these bytes (length and SHA-256), copy
    /// it into the session's originals dir. Silent: any failure leaves no
    /// copy, and the bash note's wording says so. Called just before
    /// [`ToolCtx::watch_read_document`]; a path not yet watched is stamped
    /// here from the same fingerprint, which saves a second hash pass.
    pub(crate) fn keep_read_copy(&mut self, path: &std::path::Path) {
        if self.originals.is_none() || self.guard.check(path).is_err() {
            return;
        }
        let canon = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let state = fingerprint(&canon);
        let OriginalState::Present(fp) = &state else {
            return;
        };
        let fp = fp.clone();
        if !self.original_stamps.contains_key(&canon) {
            self.original_stamps
                .insert(canon.clone(), OriginalStamp { original: path.to_path_buf(), new: None, state });
        }
        let (Some(sha), true) = (fp.sha256, fp.len <= ORIGINAL_HASH_CAP) else {
            return;
        };
        let stamps = &self.original_stamps;
        let Some(store) = self.originals.as_mut() else {
            return;
        };
        if store.copies.iter().any(|c| c.canon == canon && c.len == fp.len && c.sha256 == sha) {
            return;
        }
        if !store.make_room(fp.len, stamps) {
            return;
        }
        let Some(dir) = store.session_dir() else {
            return;
        };
        store.seq += 1;
        let dest = dir.join(copy_file_name(store.seq, &canon));
        if copy_document(&canon, &dest, fp.len, &sha).is_ok() {
            store.total = store.total.saturating_add(fp.len);
            store.copies.push(KeptCopy { canon, len: fp.len, sha256: sha, path: dest });
        }
    }
    /// nudge-copy-p1: a document write left `original` as it was and saved
    /// the content as `new`. A repeat of a pair already recorded (a second
    /// write to the same requested path lands on the same new file) adds
    /// nothing.
    pub(crate) fn record_saved_beside(&mut self, original: &std::path::Path, new: &std::path::Path) {
        let pair = (original.to_path_buf(), new.to_path_buf());
        if !self.saved_beside.contains(&pair) {
            self.saved_beside.push(pair);
        }
        // orig-shell-p1: the write has gone to `new`, so `original` is still
        // exactly what was on disk; that is the state later bash calls are
        // compared against. A repeat record takes a fresh fingerprint, since
        // temur has just left the file as it is again.
        let canon = std::fs::canonicalize(original).unwrap_or_else(|_| original.to_path_buf());
        let state = fingerprint(&canon);
        self.original_stamps.insert(
            canon,
            OriginalStamp { original: original.to_path_buf(), new: Some(new.to_path_buf()), state },
        );
    }

    /// redirect-wipe-p1: the read tool has shown the model a document
    /// (`office::is_document`), so later bash calls watch it the way they
    /// watch a saved-beside original, and say so when a command empties,
    /// changes or removes it. Canonicalized as [`ToolCtx::record_saved_beside`]
    /// does. A path already watched keeps its stamp: a saved-beside pair
    /// keeps its own wording, and a repeat read changes nothing (a change
    /// made outside bash is taken before the next spawn anyway, by
    /// [`ToolCtx::refresh_originals_before_spawn`]).
    pub(crate) fn watch_read_document(&mut self, path: &std::path::Path) {
        let canon = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if self.original_stamps.contains_key(&canon) {
            return;
        }
        let state = fingerprint(&canon);
        self.original_stamps
            .insert(canon, OriginalStamp { original: path.to_path_buf(), new: None, state });
    }

    /// orig-shell-p1: called by bash just before it spawns a command. A
    /// stamped original whose length or modification time no longer match
    /// was changed outside bash (the user in Word between turns, say), so it
    /// is fingerprinted again without a word; only what changes while the
    /// command runs is reported. Stat only, unless something moved. With no
    /// pair recorded this does nothing at all.
    pub(crate) fn refresh_originals_before_spawn(&mut self) {
        for (canon, stamp) in self.original_stamps.iter_mut() {
            let now = match std::fs::metadata(canon) {
                Ok(m) => Some((m.len(), m.modified().ok())),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(_) => continue,
            };
            let same = match (&stamp.state, now) {
                (OriginalState::Missing, None) => true,
                (OriginalState::Present(f), Some((len, mtime))) => f.len == len && f.mtime == mtime,
                _ => false,
            };
            if !same {
                stamp.state = fingerprint(canon);
            }
        }
    }

    /// orig-shell-p1: called by bash after a command it spawned has ended,
    /// whatever the outcome. One note per stamped original that changed or
    /// went missing since the last look, in path order; the stamp then takes
    /// the new state, so the same change is reported once. A file whose bytes
    /// are unchanged (only its modification time moved, as `touch` does)
    /// gets no note. With no pair recorded this returns nothing and touches
    /// no file.
    pub(crate) fn check_originals(&mut self) -> Vec<String> {
        let mut keys: Vec<PathBuf> = self.original_stamps.keys().cloned().collect();
        keys.sort();
        let mut notes = Vec::new();
        for canon in keys {
            let Some(stamp) = self.original_stamps.get_mut(&canon) else {
                continue;
            };
            let now = fingerprint(&canon);
            // safety-copy-p1: what temur kept of the state before the command.
            // Looked up only when there is a note to write.
            let originals = self.originals.as_ref();
            let copy = |stamp: &OriginalStamp| copy_note(originals, &canon, stamp);
            let note = match (&stamp.state, &now) {
                (_, OriginalState::Unreadable) => None,
                (OriginalState::Missing, OriginalState::Missing) => None,
                (_, OriginalState::Missing) => Some(original_note(stamp, Change::Missing, copy(stamp), None)),
                (OriginalState::Present(before), OriginalState::Present(after)) if before.same_bytes(after) => None,
                // redirect-wipe-p1: a watched read document (no copy) that
                // had bytes and has none now: B22's shape.
                (OriginalState::Present(before), OriginalState::Present(after))
                    if stamp.new.is_none() && before.len > 0 && after.len == 0 =>
                {
                    Some(original_note(stamp, Change::Emptied { was: before.len }, copy(stamp), None))
                }
                (_, OriginalState::Present(_)) => {
                    let problem = document_open_problem(&canon);
                    Some(original_note(stamp, Change::Changed, copy(stamp), problem))
                }
            };
            if !matches!(now, OriginalState::Unreadable) {
                stamp.state = now;
            }
            if let Some(n) = note {
                notes.push(n);
            }
        }
        notes
    }
    /// nudge-copy-p1: the save-beside pairs recorded since the last
    /// [`ToolCtx::clear_saved_beside`], oldest first.
    pub fn saved_beside(&self) -> &[(PathBuf, PathBuf)] {
        &self.saved_beside
    }
    /// nudge-copy-p1: forget the recorded pairs. The session calls it at the
    /// start of every turn, so a nudge names only that turn's copies.
    pub fn clear_saved_beside(&mut self) {
        self.saved_beside.clear();
    }

    /// Record that this session has seen `path`'s current content.
    /// Canonicalized so `./a.txt`, `a.txt`, and a symlinked spelling agree;
    /// the fallback (path as resolved) only matters in a delete race. `id`
    /// is the file `read` opened at that path. A text's content came from
    /// it. A document's did not (its text is extracted by path, before), and
    /// nothing asks about a document's `id`.
    pub(crate) fn record_read(&mut self, path: &std::path::Path, id: safe_write::FileId) {
        self.read_paths
            .insert(std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()), id);
    }

    /// Whether [`ToolCtx::record_read`] has seen this path, whichever file
    /// is there now.
    pub fn was_read(&self, path: &std::path::Path) -> bool {
        self.read_paths
            .contains_key(&std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()))
    }

    /// T63 P2b: record this file read and say whether it repeats the
    /// previous read of the same file exactly: same window, same length,
    /// same modification time and, since T65 P3, the same rendered body. A
    /// read with no known mtime is never called identical, since nothing
    /// would show the file had changed. The body test is what catches a
    /// same-length edit whose mtime was put back (review finding 6); the
    /// other three are unchanged, so an identical re-read still says so.
    pub fn note_read(&mut self, path: &std::path::Path, key: ReadKey) -> bool {
        let canon = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        self.last_reads
            .insert(canon, key)
            .is_some_and(|prev| prev == key && key.mtime.is_some())
    }

    /// T65 P1: whether the file at `path` is exactly what temur's last
    /// document write left there, so replacing it destroys nothing but
    /// temur's own output. False for a file this session never wrote, for
    /// one whose length or modification time has changed since (a save from
    /// Excel or Word is the case that matters), and for one with no
    /// modification time at all, where nothing would show that it had
    /// changed. Those are all left as they are, and the write goes beside
    /// them ([`ToolCtx::document_write_target`]).
    pub fn is_own_document_write(&self, path: &std::path::Path) -> bool {
        let canon = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        std::fs::metadata(path).is_ok_and(|m| self.is_own(&canon, &m))
    }

    fn is_own(&self, real: &std::path::Path, m: &std::fs::Metadata) -> bool {
        let now = DocumentStamp::of(m);
        now.mtime.is_some() && self.own_document_writes.get(real) == Some(&now)
    }

    /// overwrite-p1 (option a): where a document write to the existing
    /// document `path` goes. `None` when `path` is temur's own last write
    /// of it in this session, which is replaced directly (T65 P1).
    /// Otherwise the file at `path` is left alone and the write goes to a
    /// new path beside it: the one an earlier write to `path` in this
    /// session went to, if that file is still temur's own or is gone;
    /// else the first of `<stem>.edited.<ext>`, `<stem>.edited-2.<ext>`,
    /// ... that nothing occupies (a dangling link occupies its name) or
    /// that is temur's own write. The new path is guard-checked here, and
    /// checked against the permission rules: the user approved the path the
    /// call named, not this one.
    pub fn document_write_target(&mut self, path: &std::path::Path) -> Result<Option<PathBuf>, ToolError> {
        if self.is_own_document_write(path) {
            return Ok(None);
        }
        let canon = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let free = |p: &std::path::Path| std::fs::symlink_metadata(p).is_err();
        if let Some(earlier) = self.document_redirects.get(&canon) {
            if free(earlier) || self.is_own_document_write(earlier) {
                let earlier = earlier.clone();
                self.check_new_path(&earlier)?;
                return Ok(Some(earlier));
            }
        }
        for n in 1u32..=999 {
            let candidate = office::edited_copy_path(path, n);
            if free(&candidate) || self.is_own_document_write(&candidate) {
                self.check_new_path(&candidate)?;
                self.document_redirects.insert(canon, candidate.clone());
                return Ok(Some(candidate));
            }
        }
        Err(ToolError::failed(format!(
            "Nothing was written: {} is an existing document, and every name for a new copy beside it is taken; write to a new path instead.",
            path.display()
        )))
    }

    fn check_new_path(&self, path: &std::path::Path) -> Result<(), ToolError> {
        self.guard.check(path)?;
        let verdict = self.permissions.judge_path(self.call.tool, path);
        self.rule_refusal(&verdict).map_or(Ok(()), Err)
    }

    /// text-swap-p1: the existing file `path` leads to, found once and held
    /// for a `what` (`write` or `edit`), after the key guard and the
    /// permission rules were asked about that file. The checks before went
    /// by name, and a link switched since may lead somewhere else.
    pub(crate) fn hold(&self, path: &std::path::Path, what: &str) -> Result<safe_write::Target, ToolError> {
        use safe_write::WriteError;
        let target = safe_write::Target::find(path).map_err(|e| match e {
            WriteError::Untouched(r) => ToolError::failed(r),
            _ => changed_text(path, what),
        })?;
        let meta = target.metadata().map_err(|e| ToolError::failed(e.to_string()))?;
        self.guard.check_held(&target.real, &meta)?;
        let verdict = self.permissions.judge_resolved(self.call.tool, &target.real);
        self.rule_refusal(&verdict).map_or(Ok(target), Err)
    }

    /// Whether the held file may be overwritten: it is the one this session
    /// last read or wrote at that path, or, for a document, temur's own last
    /// write there.
    pub(crate) fn may_replace_held(&self, target: &safe_write::Target, is_document: bool) -> bool {
        self.read_paths.get(&target.real).is_some_and(|id| {
            if is_document { target.metadata().is_ok_and(|m| self.is_own(&target.real, &m)) } else { *id == target.id() }
        })
    }

    /// Record the file temur has just written at `real`, a path with no link
    /// in it, as read, and as temur's own document when given `own`, its
    /// metadata. `id` is the file as it is after temur's own rename.
    pub(crate) fn record_held(&mut self, real: &std::path::Path, id: safe_write::FileId, own: Option<std::fs::Metadata>) {
        if let Some(m) = own {
            self.own_document_writes.insert(real.to_path_buf(), DocumentStamp::of(&m));
        }
        self.read_paths.insert(real.to_path_buf(), id);
    }

    /// F28: record that a read showed lines `first..=last` of `path`, which
    /// had length `len` and modification time `mtime` when the read began.
    /// Ranges accumulate while the file stays the same; a read that finds a
    /// different length or mtime replaces the file's ranges with its own.
    /// F29: inside a batch the record waits for [`ToolCtx::end_batch`].
    pub fn record_shown(
        &mut self,
        path: &std::path::Path,
        first: u64,
        last: u64,
        len: u64,
        mtime: Option<std::time::SystemTime>,
    ) {
        self.record(path, ShownRecord::Lines(ShownLines { first, last }), len, mtime);
    }

    /// F30: record that a read rendered line `line` of `path` but the model
    /// does not receive it whole: it was cut at 2000 characters, or it
    /// carries the session key the registry redacts. Same version rule and
    /// same batch deferral as [`ToolCtx::record_shown`].
    pub fn record_withheld(
        &mut self,
        path: &std::path::Path,
        line: u64,
        len: u64,
        mtime: Option<std::time::SystemTime>,
    ) {
        self.record(path, ShownRecord::Withheld(line), len, mtime);
    }

    /// F30 (review finding 4): canonicalize once, when the read records,
    /// then defer or apply.
    fn record(
        &mut self,
        path: &std::path::Path,
        what: ShownRecord,
        len: u64,
        mtime: Option<std::time::SystemTime>,
    ) {
        let canon = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if self.deferring_shown {
            self.pending_shown.push(PendingShown { canon, what, len, mtime });
        } else {
            self.apply_shown(canon, what, len, mtime);
        }
    }

    /// F28's write-through for [`ToolCtx::record_shown`]; `canon` is
    /// already canonical. F30: a shown range clears the withheld lines it
    /// covers and a withheld line stays out of trust until then, so the
    /// latest read of a line decides.
    fn apply_shown(
        &mut self,
        canon: PathBuf,
        what: ShownRecord,
        len: u64,
        mtime: Option<std::time::SystemTime>,
    ) {
        let fresh = || ShownFile { len, mtime, ranges: Vec::new(), withheld: Vec::new() };
        let f = self.shown.entry(canon).or_insert_with(fresh);
        if f.len != len || f.mtime != mtime {
            *f = fresh();
        }
        // Capped: paging a huge file must not grow these without bound on 32-bit.
        match what {
            ShownRecord::Lines(range) => {
                f.withheld.retain(|&n| n < range.first || range.last < n);
                if f.ranges.len() >= MAX_SHOWN_RANGES {
                    f.ranges.remove(0);
                }
                f.ranges.push(range);
            }
            ShownRecord::Withheld(line) => {
                if !f.withheld.contains(&line) {
                    if f.withheld.len() >= MAX_SHOWN_RANGES {
                        f.withheld.remove(0);
                    }
                    f.withheld.push(line);
                }
            }
        }
    }

    /// F28: whether lines `first..=last` of `path`, which now has length
    /// `len` and modification time `mtime`, were shown by a read of this
    /// version of the file. A file with no known mtime is never trusted,
    /// since nothing would show it had changed (the T63 P2b rule).
    pub fn shown_state(
        &self,
        path: &std::path::Path,
        first: u64,
        last: u64,
        len: u64,
        mtime: Option<std::time::SystemTime>,
    ) -> ShownState {
        let canon = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let Some(f) = self.shown.get(&canon) else {
            return ShownState::NeverShown;
        };
        if f.len != len || f.mtime != mtime || mtime.is_none() {
            return ShownState::Changed;
        }
        // F30: a withheld line answers first, even beside a line no read
        // visited, since no read can make the range trusted.
        if let Some(&line) = f.withheld.iter().filter(|&&n| first <= n && n <= last).min() {
            return ShownState::Withheld { line };
        }
        let covered = (first..=last).all(|n| f.ranges.iter().any(|r| r.first <= n && n <= r.last));
        if covered {
            ShownState::Trusted
        } else {
            ShownState::NotCovered { first, last }
        }
    }

    /// F28: whether `path` has any shown range that is still current: the
    /// file's length and mtime equal the recorded ones, and the mtime is
    /// known. F30: a current read whose every line was withheld counts too.
    /// Reading again cannot show those lines, so the question this answers
    /// is whether this version was read, not whether a range survived.
    pub fn has_trusted_shown(
        &self,
        path: &std::path::Path,
        len: u64,
        mtime: Option<std::time::SystemTime>,
    ) -> bool {
        let canon = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        self.shown
            .get(&canon)
            .is_some_and(|f| f.len == len && f.mtime == mtime && mtime.is_some())
    }

    /// F28: forget every shown range. Called at every compaction, /clear,
    /// /resume and (F29) the overflow backstop: the read's lines left the
    /// model's context with the history.
    pub fn forget_shown(&mut self) {
        self.shown.clear();
        self.pending_shown.clear();
    }

    /// F29: the agent is about to run one response's tool calls. Reads in
    /// it record nothing until [`ToolCtx::end_batch`], since the model sees
    /// their results only with the next request.
    pub fn begin_batch(&mut self) {
        self.deferring_shown = true;
    }

    /// F29: the batch's results are going back to the model; apply what its
    /// reads showed, in order, through the write-through path.
    pub fn end_batch(&mut self) {
        self.deferring_shown = false;
        for p in std::mem::take(&mut self.pending_shown) {
            self.apply_shown(p.canon, p.what, p.len, p.mtime);
        }
    }

    /// F30 (review finding 3): whether a read in the running batch recorded
    /// something for `path` that the next response will see. False outside
    /// a batch, and false for a read that recorded nothing (an output over
    /// the cap), whose lines the next response will not trust either.
    pub fn shown_pending(&self, path: &std::path::Path) -> bool {
        let canon = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        self.deferring_shown && self.pending_shown.iter().any(|p| p.canon == canon)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolOutput {
    /// Short human-readable label for the UI (e.g. relative path).
    pub title: String,
    /// Full text fed back to the model as the tool_result.
    pub output: String,
}

/// All tool failures become `tool_result` blocks with `is_error: true` —
/// they are model-facing feedback, never crashes.
#[derive(thiserror::Error, Debug)]
pub enum ToolError {
    #[error("The tool was called with invalid arguments: {0}. Please rewrite the input so it satisfies the expected schema.")]
    InvalidInput(String),
    #[error("{0}")]
    Failed(String),
}

impl ToolError {
    pub fn failed(msg: impl Into<String>) -> Self {
        ToolError::Failed(msg.into())
    }
}

/// Which description set [`Registry::definitions`] serves (T4). `Full` is
/// the OpenCode-ported prompts (Claude-sized); `Compact` is hand-trimmed
/// for small-context local models.
///
/// T41 CHANGED how one is selected. Through v0.29.1 this was
/// explicit-only: config named the profile and nothing else could pick
/// it. It is now selected by `prompt_profile`, whose default spelling is
/// `"auto"`; see [`crate::config::PromptProfileSpec`] and
/// [`crate::config::auto_prompt_profile`] for the rule. An explicit
/// `"full"` / `"compact"` still wins and is never second-guessed, and the
/// only inference is the documented window threshold.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PromptProfile {
    #[default]
    Full,
    Compact,
}

pub trait Tool {
    fn name(&self) -> &'static str;
    /// The model-facing prompt (ported .txt), used as the tool description.
    fn description(&self) -> &'static str;
    /// Trimmed description for the compact profile. Defaults to the full
    /// description, so tools without a hand-written compact prompt need no
    /// changes.
    fn description_compact(&self) -> &'static str {
        self.description()
    }
    /// The advice the central truncation marker gives when THIS tool's
    /// output is cut (T28). The default is grep/head-tail narrowing, which
    /// is right for a command or a file read and nonsense for a tool whose
    /// output is one indivisible document: those override it.
    fn truncation_hint(&self) -> &'static str {
        "narrow the command, e.g. grep or head/tail, to see the elided middle"
    }
    /// T46: does this tool mutate, and who asks about it? Default `None`
    /// keeps every read-only tool (read, glob, grep, skill, the todo pair)
    /// out of the mutation question by construction rather than by a name
    /// list that could drift from the registry. An `ask` permission rule
    /// can still ask about one.
    fn approval_site(&self) -> ApprovalSite {
        ApprovalSite::None
    }
    fn input_schema(&self) -> Value;
    fn execute(&self, input: Value, ctx: &mut ToolCtx) -> Result<ToolOutput, ToolError>;
    /// v056 (K3 A1): a refusal this call would meet before it changes
    /// anything, decided BEFORE the registry asks, so the user is not asked
    /// about a call that is then refused. Called only on the interactive
    /// path of [`approve_or_deny`], after every return that does not ask,
    /// so a run that never asks never reaches it. Default: none.
    fn refusal_before_ask(&self, _input: &Value, _ctx: &mut ToolCtx) -> Option<ToolError> {
        None
    }
    /// The approval question's one line, for a tool whose input alone does
    /// not say what would change. Default: [`summarize`]'s.
    fn question(&self, _input: &Value, _ctx: &mut ToolCtx) -> Option<String> {
        None
    }
}

/// Parse a tool's input `Value` into its typed params, mapping serde errors
/// to model-facing `InvalidInput`.
fn parse_input<T: serde::de::DeserializeOwned>(input: Value) -> Result<T, ToolError> {
    serde_json::from_value(input).map_err(|e| ToolError::InvalidInput(e.to_string()))
}

/// T46: ask the registry-sited mutation question for one call, or the
/// question an `ask` permission rule puts, which a read-only tool can meet
/// too.
///
/// Returns `Some(error)` when the call must NOT run. `None` means proceed,
/// which covers every path that does not ask at all: no approver installed
/// (non-interactive, and the permissive default every MockProvider test
/// constructs), mutations approved up front, an `allow` rule, or a session
/// allow already held for this tool. None of those answers an `ask` rule.
fn approve_or_deny(tool: &dyn Tool, input: &Value, ctx: &mut ToolCtx) -> Option<ToolError> {
    let name = tool.name();
    let mutates = tool.approval_site() == ApprovalSite::Registry;
    // T46: a run that cannot ask refuses BEFORE it consults anything else,
    // so no session allow and no missing approver can turn the refusal into
    // silent permission.
    if mutates && ctx.refuse_mutations {
        return Some(ToolError::failed(mutation_refusal_text(name)));
    }
    let rule = ctx.asking_rules();
    if rule.is_none() && (!mutates || ctx.mutation_needs_no_question(name)) {
        return None;
    }
    if ctx.approver.is_none() {
        return ctx.rule_refusal(&ctx.call.verdict);
    }
    // An interrupt already requested denies without prompting, as T21.
    if ctx.cancel.is_set() {
        return Some(ToolError::failed(approval_denied_text(name)));
    }
    // v056 (K3 A1): a call the tool would refuse anyway is refused here,
    // with the tool's own text, and the user is not asked about it.
    if let Some(refused) = tool.refusal_before_ask(input, ctx) {
        return Some(refused);
    }
    let summary = match name {
        // Without a path these search the working directory.
        "glob" | "grep" if !input.get("path").is_some_and(Value::is_string) => {
            format!("{name} {}", ctx.cwd.display())
        }
        _ => tool.question(input, ctx).unwrap_or_else(|| summarize(name, input)),
    };
    ctx.call.asked = Some(summary.clone());
    let req = ApprovalRequest {
        tool: name.to_string(),
        summary,
        no_key_sandbox: false,
        danger: None,
        rule,
    };
    let answer = ctx
        .approver
        .as_mut()
        .map(|ask| ask(&req))
        .unwrap_or(ApprovalAnswer::Deny);
    if answer == ApprovalAnswer::Deny {
        ctx.memory_open &= name != "memory";
        return Some(ToolError::failed(approval_denied_text(name)));
    }
    match &ctx.call.verdict {
        // Never offered on a rule's prompt; a UI that answers it anyway
        // gets a one-time allow, so the rule still asks next time.
        Verdict::Ask(rules) => ctx.call.approved = rules.clone(),
        _ if answer == ApprovalAnswer::AllowSession => {
            ctx.session_allows.insert(name.to_string());
        }
        _ => {}
    }
    None
}

/// The refusal for a call a `deny` permission rule covers. It names the
/// rule, not the config key, so it does not invite the model to edit it.
pub fn rule_denied_text(tool: &str, rule: &Rule) -> String {
    format!(
        "this {tool} call was not run: {} denies it ({}); do not retry it unchanged - adjust the approach or finish the turn",
        rule.owner(),
        rule.label()
    )
}

/// The refusal for a call an `ask` permission rule covers when nobody can
/// be asked.
pub fn rule_ask_refused_text(tool: &str, rule: &Rule) -> String {
    format!(
        "this {tool} call was not run: {} needs the user's approval for it ({}), and this session cannot ask; do not retry it unchanged - adjust the approach or finish the turn",
        rule.owner(),
        rule.label()
    )
}

/// The closing line of a glob or grep that left files out because of a
/// rule, appended on its own line. A search that skipped files must not
/// read as one that found nothing.
fn push_skipped_by_rule(output: &mut String, skipped: u64) {
    if skipped == 0 {
        return;
    }
    if !output.is_empty() && !output.ends_with('\n') {
        output.push('\n');
    }
    let noun = if skipped == 1 { "file" } else { "files" };
    output.push_str(&format!("({skipped} {noun} skipped by a permission rule)"));
}

/// T46: the denied-call tool result, one fixed sentence class for every
/// tool. NO guard exemption rides with it: an identical resend produces an
/// identical result, and T36's futile-call guard and the doom-loop guard
/// ending that turn is the DESIGNED backstop. This wording's job is to make
/// round one count.
pub fn approval_denied_text(tool: &str) -> String {
    format!(
        "the user declined this {tool} call; do not retry it unchanged - adjust the approach or finish the turn"
    )
}

/// T46: the refusal a NON-interactive run gives instead of asking, and the
/// deliberate sibling of [`SANDBOX_REFUSAL`]: same shape, same job,
/// same promise that the way out is named in the message itself.
///
/// The operator's decision for one-shot `-p` is DENY-unless-told, because a
/// new user's first `-p` is exactly the moment the protection pays. Every
/// in-repo script that drives temur non-interactively gets the flag in the
/// same milestone.
pub fn mutation_refusal_text(tool: &str) -> String {
    format!(
        "{tool} is disabled: this call would change your system, and mutating tool calls need approval. In an interactive session temur asks per call; this non-interactive session cannot ask. Read-only tools are unaffected. For non-interactive use, pass --allow-mutations, or set \"approve_mutations\": \"allow\" in config.json, to accept mutating tool calls WITHOUT approval."
    )
}

/// T46: the one summary line a prompt shows for a registry-sited tool.
/// bash builds its own (the command itself).
fn summarize(tool: &str, input: &Value) -> String {
    let path = input
        .get("filePath")
        .or_else(|| input.get("file_path"))
        .or_else(|| input.get("path"))
        .and_then(|v| v.as_str())
        .unwrap_or("(unnamed path)");
    match tool {
        "write" => {
            let n = input
                .get("content")
                .and_then(|v| v.as_str())
                .map(|c| c.len())
                .unwrap_or(0);
            format!("write {path} ({n} bytes)")
        }
        "edit" => {
            let old = input
                .get("oldString")
                .or_else(|| input.get("old_string"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let one = old.lines().next().unwrap_or("").trim();
            let shown: String = one.chars().take(48).collect();
            if shown.is_empty() {
                format!("edit {path}")
            } else {
                format!("edit {path} (replaces \"{shown}\"...)")
            }
        }
        other => format!("{other} {path}"),
    }
}

pub struct Registry {
    /// The memory tool is among them. No profile drops it.
    pub(crate) memory: bool,
    tools: Vec<Box<dyn Tool>>,
    profile: PromptProfile,
    /// T18 layer 3: the ACTIVE provider's credential, registered so every
    /// tool result is scrubbed of it. `None` = nothing to redact (keyless,
    /// mock). Only the active key can be registered honestly: inactive
    /// profiles' keys are never read, so they are never redactable.
    redact_key: Option<String>,
    /// T19 context-scaled per-result output cap (chars). Defaults to
    /// [`MAX_OUTPUT_CHARS`]; [`Registry::set_context_window`] scales it to
    /// the active model's window.
    cap_chars: usize,
}

impl Registry {
    pub fn standard() -> Self {
        Registry {
            memory: false,
            tools: vec![
                Box::new(read::ReadTool),
                Box::new(write::WriteTool),
                Box::new(edit::EditTool),
                Box::new(bash::BashTool),
                Box::new(glob::GlobTool),
                Box::new(grep::GrepTool),
                Box::new(spreadsheet::SpreadsheetTool),
                Box::new(todo::TodoWriteTool),
                Box::new(todo::TodoReadTool),
            ],
            profile: PromptProfile::Full,
            redact_key: None,
            cap_chars: MAX_OUTPUT_CHARS,
        }
    }

    pub fn with_tools(tools: Vec<Box<dyn Tool>>) -> Self {
        Registry {
            memory: false,
            tools,
            profile: PromptProfile::Full,
            redact_key: None,
            cap_chars: MAX_OUTPUT_CHARS,
        }
    }

    /// Register (or clear, with `None`) the active provider's key for
    /// output redaction (T18). Keys shorter than
    /// [`MIN_REDACTABLE_KEY_CHARS`] are stored but never matched: replacing
    /// tiny strings would mangle ordinary output, and a 7-char credential
    /// is not a real API key.
    pub fn set_redaction_key(&mut self, key: Option<String>) {
        self.redact_key = key;
    }

    /// Scale the per-result output cap to the active model's context window
    /// (T19). Derivation: budget a quarter of the window in tokens for one
    /// tool result, at ~4 chars/token that is `context_window` chars, clamped
    /// to [`MIN_OUTPUT_CHARS`]..=[`MAX_OUTPUT_CHARS`]. `None` (no window
    /// configured) keeps the [`MAX_OUTPUT_CHARS`] ceiling, exactly the
    /// pre-T19 cap. Same lifecycle as the T18 redaction key: set at startup
    /// and on every successful provider switch.
    pub fn set_context_window(&mut self, window: Option<u64>) {
        self.cap_chars = match window {
            Some(w) => w.clamp(MIN_OUTPUT_CHARS as u64, MAX_OUTPUT_CHARS as u64) as usize,
            None => MAX_OUTPUT_CHARS,
        };
    }

    /// Builder: select the prompt profile. The full profile serves every
    /// registered tool with its full description. The compact profile
    /// serves the compact descriptions and, since fold-head-p1, does not
    /// offer the tools in [`COMPACT_PROFILE_DROPS`]: they are left out of
    /// `definitions()` and `execute` answers them as unknown. ORDER of the
    /// tools that remain, and every schema, are untouched.
    pub fn with_profile(mut self, profile: PromptProfile) -> Self {
        self.profile = profile;
        self
    }

    /// In-place profile switch (T9 `/model` across profiles with different
    /// prompt profiles). Same contract as [`Registry::with_profile`]. The
    /// dropped tools stay in the registry's list and are only not OFFERED
    /// under compact, so a switch back to full serves them again with no
    /// rebuild, and a switch to compact withdraws them from the next
    /// request on.
    pub fn set_profile(&mut self, profile: PromptProfile) {
        self.profile = profile;
    }

    /// The standard set plus the `skill` tool, which loads instruction files
    /// from the given resolved skill directories. Registered last so the
    /// stable prompt-cache prefix (standard tools) is unaffected.
    ///
    /// This builder registers the tool whatever the directories hold. A
    /// session is built with [`Registry::for_session`], which applies the
    /// installed-skills rule.
    pub fn standard_with_skills(skill_dirs: Vec<PathBuf>) -> Self {
        let mut r = Self::standard();
        r.tools.push(Box::new(skill::SkillTool::new(skill_dirs)));
        r
    }

    /// The registry a session sends: the standard set, plus the `skill`
    /// tool (last) if and only if at least one skill is installed.
    /// `installed` is the enumeration of `skill_dirs` that also feeds
    /// `skills::system_prompt_section`, so the tool and the
    /// `<available_skills>` list it points at appear together or not at
    /// all. With no skills, a `skill` tool only invites calls with made-up
    /// names (D22).
    pub fn for_session(skill_dirs: Vec<PathBuf>, installed: &[crate::skills::SkillInfo]) -> Self {
        if installed.is_empty() {
            Self::standard()
        } else {
            Self::standard_with_skills(skill_dirs)
        }
    }

    /// Adds the `memory` tool, editing the files in `dir`. After the skill
    /// tool, so nothing before it in the request moves.
    #[inline(never)]
    pub fn with_memory(mut self, dir: PathBuf) -> Self {
        self.tools.push(Box::new(memory::MemoryTool(dir)));
        self.memory = true;
        self
    }

    /// Does the active profile offer this tool? Every registered tool,
    /// except [`COMPACT_PROFILE_DROPS`] under the compact profile.
    pub fn offers(&self, name: &str) -> bool {
        !(self.profile == PromptProfile::Compact && COMPACT_PROFILE_DROPS.contains(&name))
    }

    /// The offered tool of this name, if any. Every lookup by name goes
    /// through here, so a dropped tool is unknown everywhere at once.
    fn offered(&self, name: &str) -> Option<&dyn Tool> {
        self.tools
            .iter()
            .find(|t| t.name() == name && self.offers(name))
            .map(|t| t.as_ref())
    }

    /// Tool definitions in deterministic (registration) order — stable order
    /// keeps the prompt cache prefix stable. Only offered tools.
    pub fn definitions(&self) -> Vec<ToolDef> {
        self.tools
            .iter()
            .filter(|t| self.offers(t.name()))
            .map(|t| ToolDef {
                name: t.name().to_string(),
                description: match self.profile {
                    PromptProfile::Full => t.description(),
                    PromptProfile::Compact => t.description_compact(),
                }
                .to_string(),
                input_schema: t.input_schema(),
            })
            .collect()
    }

    /// T61, narrowed in dogfood fixes p2 (P4, 2026-12-08): does the named
    /// tool write a file? Every tool the REGISTRY asks about (write, edit,
    /// spreadsheet) does, so the approval site is the discriminator, never
    /// a name list, as in [`Registry::acknowledges`]. Read by the agent
    /// loop, for successful calls only, to tell a turn that CHANGED
    /// something from a turn that only looked. bash (`ApprovalSite::Tool`)
    /// is not counted: it cannot be told apart from a read (grep, python3
    /// summing a file) without parsing the command. An unregistered name
    /// writes nothing, having run nothing. The memory tool asks here too,
    /// but there is no work in a saved fact to go back and verify.
    pub fn writes_file(&self, name: &str) -> bool {
        self.offered(name)
            .filter(|t| t.name() != "memory")
            .is_some_and(|t| t.approval_site() == ApprovalSite::Registry)
    }

    /// T64 P1b follow-up (Ruling T64-14): does this tool's result only
    /// acknowledge a change? The result guard must not count those as
    /// repeats: three different edits to one file all come back "Edited
    /// <path> (1 replacement(s))", and that is progress, not information
    /// fetched again.
    ///
    /// The discriminator is the approval site, not a list of names: every
    /// tool the REGISTRY asks about (write, edit, spreadsheet) writes a file
    /// and answers with an acknowledgement, so a future file-writing tool
    /// inherits the exclusion with no edit here. `todowrite` has no approval
    /// site to hang on, and its result is an acknowledgement too, so it is
    /// named. bash (`ApprovalSite::Tool`) is deliberately NOT excluded: its
    /// output is exactly the information the F11 evasion re-fetches.
    /// A tool the profile does not offer acknowledges nothing (fold-head-p1),
    /// so this answer agrees with `definitions()` and `execute`. (The agent
    /// asks only about successful results, so an unknown-tool error counts
    /// as a repeat either way.)
    pub fn acknowledges(&self, name: &str) -> bool {
        self.offered(name).is_some_and(|t| {
            t.name() == "todowrite" || t.approval_site() == ApprovalSite::Registry
        })
    }

    /// Execute by name with central key redaction and output truncation.
    /// Redaction runs FIRST, on success and failure alike, so a key can
    /// never leak split across the truncation cut or ride an error message.
    pub fn execute(
        &self,
        name: &str,
        input: Value,
        ctx: &mut ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let tool = self
            .offered(name)
            .ok_or_else(|| ToolError::InvalidInput(format!("unknown tool: {name}")))?;
        // The rules and the prompts look arguments up by name, but serde
        // also fills a struct from an array, by position. Such a call would
        // run without either having seen its path or command.
        if !input.is_object() {
            return Err(ToolError::InvalidInput("expected a JSON object".into()));
        }
        // The permission rules, for every tool at this one place. A deny
        // ends the call here, before any prompt, session allow or flag is
        // looked at; the rest travels in `ctx` to whoever asks.
        let verdict = ctx.permissions.judge(name, &input, &ctx.cwd);
        ctx.call = CallPermission { tool: tool.name(), verdict, approved: Vec::new(), asked: None };
        if let Verdict::Deny(_) = ctx.call.verdict {
            if let Some(denied) = ctx.rule_refusal(&ctx.call.verdict) {
                return Err(denied);
            }
        }
        // T46: the mutation question, for the tools the REGISTRY asks about
        // (write, edit), and a rule's question for the read-only ones. bash
        // asks for itself, composing this question with its T21 sandbox
        // question so one command never draws two prompts.
        if tool.approval_site() != ApprovalSite::Tool {
            if let Some(denied) = approve_or_deny(tool, &input, ctx) {
                return Err(denied);
            }
        }
        // T28: tell the tool what it has to fit in, before it runs.
        ctx.output_cap = self.cap_chars;
        // F30: and what the redaction below will alter, by the same rule.
        ctx.redact_key = self
            .redact_key
            .clone()
            .filter(|k| k.chars().count() >= MIN_REDACTABLE_KEY_CHARS);
        let mut out = tool.execute(input, ctx).map_err(|e| match e {
            ToolError::InvalidInput(s) => ToolError::InvalidInput(self.redact(s)),
            ToolError::Failed(s) => ToolError::Failed(self.redact(s)),
        })?;
        out.output = self.redact(out.output);
        out.title = self.redact(out.title);
        // T19 head+tail keep: build output puts errors at the END, so a
        // head-only cut discards exactly the informative part. Keep the true
        // head and true tail, elide the middle, and say how to narrow.
        let total = out.output.chars().count();
        if total > self.cap_chars {
            let head_n = self.cap_chars / 2;
            let tail_n = self.cap_chars - head_n;
            let head: String = out.output.chars().take(head_n).collect();
            let tail: String = out.output.chars().skip(total - tail_n).collect();
            let hint = tool.truncation_hint();
            out.output = format!(
                "{head}\n\n(output truncated: showing the first {head_n} and last {tail_n} of {total} chars; {hint})\n\n{tail}"
            );
        }
        Ok(out)
    }

    /// Scrub every occurrence of the registered key from one string (T18).
    /// No-op without a registered key of redactable length.
    pub(crate) fn redact(&self, s: String) -> String {
        match &self.redact_key {
            Some(key)
                if key.chars().count() >= MIN_REDACTABLE_KEY_CHARS
                    && s.contains(key.as_str()) =>
            {
                s.replace(key.as_str(), "[redacted]")
            }
            _ => s,
        }
    }
}

/// Resolve a possibly-relative path against the session cwd. The one place
/// where read, write, edit, spreadsheet, glob and grep turn an argument into
/// a path.
///
/// path-guard-p1: a `..` whose directory does not exist is refused. Such a
/// path names nothing until a tool creates that directory for the file's
/// parent, and then it names a file the key guard, the read-first check and
/// the existing-document rule never saw. With every `..` after an existing
/// directory, the path is judged as the kernel opens it: `link/..` is the
/// parent of the link's target. `..` is never folded as text.
fn resolve_path(ctx: &ToolCtx, p: &str) -> Result<PathBuf, ToolError> {
    let path = PathBuf::from(p);
    let path = if path.is_absolute() { path } else { ctx.cwd.join(path) };
    let mut before = PathBuf::new();
    for part in path.components() {
        if part == std::path::Component::ParentDir && !before.is_dir() {
            // The guard first: which directories exist under a key's own
            // is not for the model to learn.
            ctx.guard.check(&before)?;
            return Err(ToolError::failed(format!(
                "{} has a `..` after {}, which is not an existing directory; nothing was read or written. Give a path without `..` through a missing directory.",
                path.display(),
                before.display()
            )));
        }
        before.push(part);
    }
    Ok(path)
}

/// The refusal when the file a `what` checked is no longer the one its path
/// leads to.
fn changed_text(path: &std::path::Path, what: &str) -> ToolError {
    ToolError::failed(format!(
        "{} was changed by something else while this {what} ran; nothing was written. Read it, then {what} again.",
        path.display()
    ))
}

/// T63 P2b: what makes two reads of a file identical: the same window
/// (`offset`, `limit`) over the same bytes, judged by length, modification
/// time and, since T65 P3, the rendered body itself.
///
/// Why the body too (review finding 6). Length and mtime are metadata, and
/// an edit that keeps the length while a tool restores the mtime (a build
/// step, a checkout, `touch -r`) passes both tests while the content
/// differs, so the marker told the model the file was unchanged when it was
/// not. The hash closes that without a new dependency or a second read: it
/// is taken over the text the read is about to return.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadKey {
    pub offset: u64,
    pub limit: u64,
    pub len: u64,
    pub mtime: Option<std::time::SystemTime>,
    /// `DefaultHasher` over the rendered body, as built and before the
    /// marker line is inserted. Deterministic within a run, which is all
    /// this needs: the map it keys lives in one session's `ToolCtx` and is
    /// never persisted or compared across processes.
    pub hash: u64,
}

/// T65 P1: what identifies a document as temur's last write left it: its
/// length and its modification time. Its own struct rather than a
/// [`ReadKey`] with a zero offset and limit, because a write has no window
/// and two dead fields would have to be explained at every use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DocumentStamp {
    len: u64,
    mtime: Option<std::time::SystemTime>,
}

impl DocumentStamp {
    fn of(m: &std::fs::Metadata) -> Self {
        DocumentStamp { len: m.len(), mtime: m.modified().ok() }
    }
}

/// orig-shell-p1: above this an original is compared by length and
/// modification time only. Measured on the i686 musl build: about 430 MiB/s,
/// so 16 MiB costs about 37 ms per original per bash call (DESIGN.txt 1e).
const ORIGINAL_HASH_CAP: u64 = 16 * 1024 * 1024;

/// orig-shell-p1: one original of a save-beside pair, as last seen.
/// redirect-wipe-p1: or a document the read tool showed, with no copy.
#[derive(Debug, Clone)]
struct OriginalStamp {
    /// The original as the write (or the read) named it, for the note.
    original: PathBuf,
    /// Where temur saved the edit instead; `None` for a document that was
    /// only read ([`ToolCtx::watch_read_document`]), of which temur kept no
    /// copy.
    new: Option<PathBuf>,
    state: OriginalState,
}

/// What a bash command did to a watched file, for [`original_note`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Change {
    Changed,
    Missing,
    /// Now 0 bytes; `was` is the length last seen before the command.
    /// Only for a read document: a saved-beside original says "changed".
    Emptied { was: u64 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum OriginalState {
    Present(Fingerprint),
    Missing,
    /// Could not be looked at (permission, read error): no note, and the
    /// last good state is kept so the next call tries again.
    Unreadable,
}

/// Length and modification time always; the SHA-256 of the bytes when the
/// file is at most [`ORIGINAL_HASH_CAP`]. u64 lengths: 32-bit target.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Fingerprint {
    len: u64,
    mtime: Option<std::time::SystemTime>,
    sha256: Option<[u8; 32]>,
}

impl Fingerprint {
    /// Whether the bytes are the same. With both hashes, the hashes decide,
    /// so a file whose modification time alone moved counts as unchanged.
    /// Over the cap there is no hash, and length plus modification time
    /// decide.
    fn same_bytes(&self, other: &Fingerprint) -> bool {
        match (&self.sha256, &other.sha256) {
            (Some(a), Some(b)) => self.len == other.len && a == b,
            _ => self.len == other.len && self.mtime == other.mtime,
        }
    }
}

/// Stat, then stream the file through SHA-256 in 64 KiB pieces when it is
/// under the cap; never read whole into memory.
fn fingerprint(path: &std::path::Path) -> OriginalState {
    use sha2::Digest;
    use std::io::Read;
    let meta = match std::fs::metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return OriginalState::Missing,
        Err(_) => return OriginalState::Unreadable,
    };
    let len = meta.len();
    let mtime = meta.modified().ok();
    let sha256 = if len <= ORIGINAL_HASH_CAP {
        let mut f = match std::fs::File::open(path) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return OriginalState::Missing,
            Err(_) => return OriginalState::Unreadable,
        };
        let mut h = sha2::Sha256::new();
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            match f.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => h.update(&buf[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => return OriginalState::Unreadable,
            }
        }
        Some(h.finalize().into())
    } else {
        None
    };
    OriginalState::Present(Fingerprint { len, mtime, sha256 })
}

fn original_note(stamp: &OriginalStamp, change: Change, copy: CopyNote, problem: Option<String>) -> String {
    let path = stamp.original.display();
    // safety-copy-p1: the last sentence of a read-only note. `CopyNote::None`
    // is redirect-wipe-p1's sentence, byte for byte.
    let kept = match &copy {
        CopyNote::None => "temur kept no copy of it.".to_string(),
        CopyNote::Kept(p) => format!("temur kept a copy of it as it was before the command: {}.", p.display()),
        CopyNote::TooLarge(n) => format!("temur kept no copy of it: it is too large ({n} bytes)."),
    };
    let mut note = match (&stamp.new, change) {
        // orig-shell-p1's wording, byte for byte.
        (Some(new), Change::Changed | Change::Emptied { .. }) => format!(
            "Note: {path} changed while this command ran. temur had left it as it was and saved your edit as {}.",
            new.display()
        ),
        (Some(new), Change::Missing) => format!(
            "Note: {path} no longer exists after this command. temur had left it as it was and saved your edit as {}.",
            new.display()
        ),
        // redirect-wipe-p1: a document that was only read.
        (None, Change::Changed) => format!("Note: {path} changed while this command ran. {kept}"),
        (None, Change::Missing) => format!("Note: {path} no longer exists after this command. {kept}"),
        (None, Change::Emptied { was }) => format!(
            "Note: {path} was emptied by this command (0 bytes; it was {was} bytes before it ran). {kept}"
        ),
    };
    // safety-copy-p1: a saved-beside original gets the copy sentence only
    // when a copy of its state before the command exists.
    if let (Some(_), CopyNote::Kept(_)) = (&stamp.new, &copy) {
        note.push(' ');
        note.push_str(&kept);
    }
    if let Some(p) = problem {
        note.push(' ');
        note.push_str(&p);
    }
    note
}

/// safety-copy-p1: per-session cap on the bytes of kept copies. u64: the
/// 32-bit target.
const COPY_SESSION_CAP: u64 = 64 * 1024 * 1024;

/// safety-copy-p1: a session's copies dir whose newest file is older than
/// this is deleted at startup ([`prune_originals`]).
const COPY_KEEP_SECS: u64 = 7 * 24 * 60 * 60;

/// safety-copy-p1: the copies a run has kept, and where.
#[derive(Debug)]
struct OriginalsStore {
    /// `<state>/temur/originals`.
    root: PathBuf,
    /// `<archive_stamp>-<pid>`; the dir may carry a `-2`..`-9` suffix.
    id: String,
    /// The session's dir, once made.
    dir: Option<PathBuf>,
    /// Making the dir failed: no copies for the rest of the run.
    failed: bool,
    /// The `<n>` of the last copy's name.
    seq: u64,
    /// Bytes of the copies in `copies`.
    total: u64,
    /// [`COPY_SESSION_CAP`]; a field so a unit test can use a small one.
    cap: u64,
    /// Oldest first.
    copies: Vec<KeptCopy>,
}

#[derive(Debug)]
struct KeptCopy {
    /// The document, canonical, as `original_stamps` keys it.
    canon: PathBuf,
    len: u64,
    sha256: [u8; 32],
    path: PathBuf,
}

/// safety-copy-p1: what the note says about a copy.
#[derive(Debug, Clone, PartialEq, Eq)]
enum CopyNote {
    /// redirect-wipe-p1's wording.
    None,
    Kept(PathBuf),
    /// Over the per-file cap ([`ORIGINAL_HASH_CAP`]); the length before.
    TooLarge(u64),
}

impl OriginalsStore {
    /// The session's dir, made on first use with mode 0700. The root is made
    /// (0700) if absent and must be a real directory owned by this user, not
    /// a symlink. A clash on the id tries `-2`..`-9`, then gives up for the
    /// run.
    fn session_dir(&mut self) -> Option<PathBuf> {
        use std::os::unix::fs::DirBuilderExt;
        if let Some(d) = &self.dir {
            return Some(d.clone());
        }
        if self.failed {
            return None;
        }
        self.failed = true;
        let _ = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&self.root);
        if !own_real_dir(&self.root) {
            return None;
        }
        for n in 1..=crate::session_store::ARCHIVE_NAME_TRIES {
            let name = if n == 1 { self.id.clone() } else { format!("{}-{n}", self.id) };
            let dir = self.root.join(name);
            match std::fs::DirBuilder::new().mode(0o700).create(&dir) {
                Ok(()) => {
                    if !own_real_dir(&dir) {
                        return None;
                    }
                    self.failed = false;
                    self.dir = Some(dir.clone());
                    return Some(dir);
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(_) => return None,
            }
        }
        None
    }

    /// Room for `len` more bytes under [`COPY_SESSION_CAP`]. When there is
    /// none, delete the oldest copies of documents that have not changed
    /// since (their stamp still has the copy's length and hash), but only if
    /// that makes room; otherwise delete nothing and answer false.
    fn make_room(&mut self, len: u64, stamps: &std::collections::HashMap<PathBuf, OriginalStamp>) -> bool {
        if self.total.saturating_add(len) <= self.cap {
            return true;
        }
        let unchanged = |c: &KeptCopy| {
            matches!(stamps.get(&c.canon), Some(OriginalStamp { state: OriginalState::Present(f), .. })
                if f.len == c.len && f.sha256 == Some(c.sha256))
        };
        let mut freed = 0u64;
        let mut evict = Vec::new();
        for (i, c) in self.copies.iter().enumerate() {
            if self.total.saturating_sub(freed).saturating_add(len) <= self.cap {
                break;
            }
            if unchanged(c) {
                freed = freed.saturating_add(c.len);
                evict.push(i);
            }
        }
        if self.total.saturating_sub(freed).saturating_add(len) > self.cap {
            return false;
        }
        for &i in evict.iter().rev() {
            let c = &self.copies[i];
            match std::fs::remove_file(&c.path) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => continue,
            }
            self.total = self.total.saturating_sub(c.len);
            self.copies.remove(i);
        }
        self.total.saturating_add(len) <= self.cap
    }

    /// The kept copy of `canon` with these bytes, if its file is still there
    /// as it was written.
    fn find(&self, canon: &std::path::Path, len: u64, sha: &[u8; 32]) -> Option<&PathBuf> {
        let c = self.copies.iter().rev().find(|c| c.canon == canon && c.len == len && &c.sha256 == sha)?;
        let meta = std::fs::symlink_metadata(&c.path).ok()?;
        (meta.is_file() && meta.len() == c.len).then_some(&c.path)
    }
}

/// safety-copy-p1: what to say about a copy of `stamp`'s state before the
/// command. Only a stamp that had bytes can have a copy; a stale copy (other
/// bytes) is never named.
fn copy_note(store: Option<&OriginalsStore>, canon: &std::path::Path, stamp: &OriginalStamp) -> CopyNote {
    let (Some(store), OriginalState::Present(before)) = (store, &stamp.state) else {
        return CopyNote::None;
    };
    if stamp.new.is_none() && before.len > ORIGINAL_HASH_CAP {
        return CopyNote::TooLarge(before.len);
    }
    match &before.sha256 {
        Some(sha) => store.find(canon, before.len, sha).map_or(CopyNote::None, |p| CopyNote::Kept(p.clone())),
        None => CopyNote::None,
    }
}

/// A real directory (not a symlink) owned by this process's user.
fn own_real_dir(path: &std::path::Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match std::fs::symlink_metadata(path) {
        // SAFETY: geteuid has no preconditions and cannot fail.
        Ok(m) => m.file_type().is_dir() && m.uid() == unsafe { libc::geteuid() },
        Err(_) => false,
    }
}

/// `<n>-<file name>`, trimmed to 255 bytes with the extension kept.
fn copy_file_name(n: u64, canon: &std::path::Path) -> std::ffi::OsString {
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    let name = canon.file_name().map(|f| f.as_bytes().to_vec()).unwrap_or_else(|| b"document".to_vec());
    let mut out = format!("{n}-").into_bytes();
    let room = 255usize.saturating_sub(out.len());
    if name.len() <= room {
        out.extend_from_slice(&name);
    } else {
        let ext = canon.extension().map(|e| e.as_bytes()).unwrap_or_default();
        let keep_ext = ext.len() + 1 <= room;
        let stem_room = if keep_ext { room - ext.len() - 1 } else { room };
        out.extend_from_slice(&name[..stem_room.min(name.len())]);
        if keep_ext && !ext.is_empty() {
            out.push(b'.');
            out.extend_from_slice(ext);
        }
    }
    std::ffi::OsString::from_vec(out)
}

/// safety-copy-p1: stream `src` into a new file `dest` (create_new,
/// O_NOFOLLOW, mode 0600), hashing as it goes. Kept only when what was
/// copied is exactly `len` bytes with hash `sha`, and the source's length
/// and modification time did not move while it was copied; otherwise the
/// partial file is removed.
fn copy_document(src: &std::path::Path, dest: &std::path::Path, len: u64, sha: &[u8; 32]) -> std::io::Result<()> {
    use sha2::Digest;
    use std::io::{Read, Write};
    use std::os::unix::fs::OpenOptionsExt;
    let mut from = std::fs::File::open(src)?;
    let before = from.metadata()?;
    let mut to = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(dest)?;
    let result = (|| -> std::io::Result<()> {
        let mut h = sha2::Sha256::new();
        let mut buf = vec![0u8; 64 * 1024];
        let mut copied = 0u64;
        loop {
            let n = match from.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            };
            h.update(&buf[..n]);
            to.write_all(&buf[..n])?;
            copied = copied.saturating_add(n as u64);
        }
        let after = std::fs::metadata(src)?;
        let got: [u8; 32] = h.finalize().into();
        let steady = after.len() == before.len() && after.modified().ok() == before.modified().ok();
        if copied != len || &got != sha || !steady {
            return Err(std::io::Error::other("the document changed while it was copied"));
        }
        Ok(())
    })();
    if result.is_err() {
        drop(to);
        let _ = std::fs::remove_file(dest);
    }
    result
}

/// safety-copy-p1: the originals root, by the sessions dir's rule without
/// its override: `$XDG_STATE_HOME/temur/originals`, else
/// `$HOME/.local/state/temur/originals`. Only absolute paths count; with
/// neither, `None` (no copies).
pub fn originals_root(xdg_state: Option<&std::path::Path>, home: Option<&std::path::Path>) -> Option<PathBuf> {
    if let Some(x) = xdg_state.filter(|x| x.is_absolute()) {
        return Some(x.join("temur").join("originals"));
    }
    home.filter(|h| h.is_absolute())
        .map(|h| h.join(".local").join("state").join("temur").join("originals"))
}

/// safety-copy-p1: at startup, delete each session dir under `root` whose
/// newest entry is more than 7 days older than `now`. Only real
/// directories directly under a root that is itself a real directory owned
/// by this user; never `current_id` (or its `-N` clash names); never
/// following a symlink: a symlink inside is unlinked as a link, a
/// sub-directory is left (and with it the dir). Nothing is deleted
/// recursively, and no path is built from anything but `root` and names
/// read from it. Errors are silent. Returns how many dirs were removed.
pub fn prune_originals(root: &std::path::Path, current_id: &str, now: std::time::SystemTime) -> u32 {
    let Some(cutoff) = now.checked_sub(std::time::Duration::from_secs(COPY_KEEP_SECS)) else {
        return 0;
    };
    if cutoff < std::time::UNIX_EPOCH || !own_real_dir(root) {
        return 0;
    }
    let Ok(entries) = std::fs::read_dir(root) else {
        return 0;
    };
    let mine = format!("{current_id}-");
    let mut removed = 0;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str == current_id || name_str.starts_with(&mine) {
            continue;
        }
        let dir = root.join(&name);
        let Ok(meta) = std::fs::symlink_metadata(&dir) else { continue };
        if !meta.file_type().is_dir() {
            continue;
        }
        let Ok(inner) = std::fs::read_dir(&dir) else { continue };
        let mut newest = meta.modified().ok();
        let mut files = Vec::new();
        let mut keep = false;
        for e in inner.flatten() {
            let p = dir.join(e.file_name());
            let Ok(m) = std::fs::symlink_metadata(&p) else {
                keep = true;
                continue;
            };
            if m.file_type().is_dir() {
                keep = true;
            }
            let t = m.modified().ok();
            if t.is_none() || t > newest {
                newest = t;
            }
            files.push(p);
        }
        let old = matches!(newest, Some(t) if t < cutoff);
        if !old || keep {
            continue;
        }
        for f in files {
            let _ = std::fs::remove_file(f);
        }
        if std::fs::remove_dir(&dir).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// orig-shell-p1 (Q3): for a changed .docx or .xlsx at most
/// [`ORIGINAL_HASH_CAP`] long, whether it still opens. Checked in this
/// order, and the first failure is the one named: the archive opens; its
/// main part is listed; then each part, in entry order, reads to its end
/// (the zip crate checks the part's CRC as it does). `None` when it opens,
/// for any other kind of file, and over the cap.
fn document_open_problem(path: &std::path::Path) -> Option<String> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    let main = match ext.as_str() {
        "docx" => "word/document.xml",
        "xlsx" => "xl/workbook.xml",
        _ => return None,
    };
    if std::fs::metadata(path).ok()?.len() > ORIGINAL_HASH_CAP {
        return None;
    }
    let file = std::fs::File::open(path).ok()?;
    let reason = document_open_reason(file, main)?;
    Some(format!("It no longer opens as a .{ext} file: {reason}."))
}

fn document_open_reason(file: std::fs::File, main: &str) -> Option<String> {
    let mut archive = match zip::ZipArchive::new(file) {
        Ok(a) => a,
        Err(_) => return Some("it is not a zip archive".to_string()),
    };
    if !archive.file_names().any(|n| n == main) {
        return Some(format!("it has no {main} part"));
    }
    for i in 0..archive.len() {
        let read = archive
            .by_index(i)
            .map_err(PartError::Zip)
            .and_then(|mut part| std::io::copy(&mut part, &mut std::io::sink()).map_err(PartError::Io));
        if let Err(e) = read {
            return Some(part_error_reason(&e));
        }
    }
    None
}

enum PartError {
    Zip(zip::result::ZipError),
    Io(std::io::Error),
}

/// The zip crate's CRC failure is an `InvalidData` I/O error whose text is
/// "Invalid checksum" (zip 8.6.0, crc32.rs), raised when a part is read to
/// its end. Anything else on a part (a bad local header, an unsupported
/// method, a short read) is a format error. orig-shell-p1: a sed or perl
/// substitution that changes the length of a stored part shifts every offset
/// after it, and the crate reports "Invalid local file header", not a
/// checksum failure (step2-zipprobe.log); a same-length change keeps the
/// offsets and fails the CRC.
fn part_error_reason(e: &PartError) -> String {
    let checksum = match e {
        PartError::Io(io) => io.to_string().contains("Invalid checksum"),
        PartError::Zip(zip::result::ZipError::Io(io)) => io.to_string().contains("Invalid checksum"),
        PartError::Zip(_) => false,
    };
    if checksum {
        "a part of it fails its checksum".to_string()
    } else {
        "a part of it cannot be read".to_string()
    }
}

/// F28: lines `first..=last` (1-based, inclusive) that a read showed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShownLines {
    pub first: u64,
    pub last: u64,
}

/// F28: what reads showed of one file, and the file's length and
/// modification time when they did. F30: `withheld` holds the lines a read
/// rendered but the model did not receive whole.
#[derive(Debug, Clone)]
struct ShownFile {
    len: u64,
    mtime: Option<std::time::SystemTime>,
    ranges: Vec<ShownLines>,
    withheld: Vec<u64>,
}

/// F30: one read's record, a shown range or a withheld line.
#[derive(Debug, Clone, Copy)]
enum ShownRecord {
    Lines(ShownLines),
    Withheld(u64),
}

/// F29: a record waiting for [`ToolCtx::end_batch`]; F30: under its
/// canonical path.
#[derive(Debug, Clone)]
struct PendingShown {
    canon: PathBuf,
    what: ShownRecord,
    len: u64,
    mtime: Option<std::time::SystemTime>,
}

/// F28: the most ranges kept per file, and F30 the most withheld lines;
/// the oldest goes first.
const MAX_SHOWN_RANGES: usize = 256;

/// F28: the answer [`ToolCtx::shown_state`] gives for a line range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShownState {
    /// No read of this file is recorded.
    NeverShown,
    /// The file's length or modification time differs from the recorded
    /// read's, or the modification time is unknown.
    Changed,
    /// The file is unchanged, but some line of `first..=last` was not shown.
    NotCovered { first: u64, last: u64 },
    /// F30: the file is unchanged, and line `line` of the range is one a
    /// read rendered but the model did not receive whole (cut at 2000
    /// characters, or carrying the session key). No read can show it.
    Withheld { line: u64 },
    /// Every line of the range was shown by a read of this version.
    Trusted,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// T65 P1 (7): the ownership stamp itself. A file this session never
    /// wrote is not temur's own; the file as recorded is; the same file
    /// after anything else changes its length is not.
    #[test]
    fn own_document_write_follows_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("book.xlsx");
        std::fs::write(&p, "one").unwrap();
        let mut ctx = ToolCtx::new(dir.path().to_path_buf());
        assert!(!ctx.is_own_document_write(&p));
        ctx.record_held(&p.canonicalize().unwrap(), Default::default(), std::fs::metadata(&p).ok());
        assert!(ctx.is_own_document_write(&p));
        std::fs::write(&p, "one and more").unwrap();
        assert!(!ctx.is_own_document_write(&p));
    }

    /// redirect-wipe-p1: the three no-copy notes, exactly as DESIGN.txt
    /// words them, and orig-shell-p1's two notes unchanged.
    #[test]
    fn original_note_wording() {
        let read_only = OriginalStamp {
            original: PathBuf::from("/work/harbour.pdf"),
            new: None,
            state: OriginalState::Missing,
        };
        assert_eq!(
            original_note(&read_only, Change::Emptied { was: 1045 }, CopyNote::None, None),
            "Note: /work/harbour.pdf was emptied by this command (0 bytes; it was 1045 bytes before it ran). temur kept no copy of it."
        );
        assert_eq!(
            original_note(&read_only, Change::Changed, CopyNote::None, None),
            "Note: /work/harbour.pdf changed while this command ran. temur kept no copy of it."
        );
        assert_eq!(
            original_note(&read_only, Change::Changed, CopyNote::None, Some("It no longer opens as a .docx file: it is not a zip archive.".into())),
            "Note: /work/harbour.pdf changed while this command ran. temur kept no copy of it. It no longer opens as a .docx file: it is not a zip archive."
        );
        assert_eq!(
            original_note(&read_only, Change::Missing, CopyNote::None, None),
            "Note: /work/harbour.pdf no longer exists after this command. temur kept no copy of it."
        );
        let beside = OriginalStamp { new: Some(PathBuf::from("/work/harbour.edited.pdf")), ..read_only };
        let changed = "Note: /work/harbour.pdf changed while this command ran. temur had left it as it was and saved your edit as /work/harbour.edited.pdf.";
        assert_eq!(original_note(&beside, Change::Changed, CopyNote::None, None), changed);
        assert_eq!(original_note(&beside, Change::Emptied { was: 1045 }, CopyNote::None, None), changed);
        assert_eq!(
            original_note(&beside, Change::Missing, CopyNote::None, None),
            "Note: /work/harbour.pdf no longer exists after this command. temur had left it as it was and saved your edit as /work/harbour.edited.pdf."
        );
    }

    /// A read keeps an existing stamp (a saved-beside pair keeps its copy
    /// path), and a save beside replaces a read's stamp.
    #[test]
    fn watch_read_document_never_replaces_a_stamp() {
        let dir = tempfile::tempdir().unwrap();
        let doc = dir.path().join("a.pdf");
        let new = dir.path().join("a.edited.pdf");
        std::fs::write(&doc, "one").unwrap();
        let canon = std::fs::canonicalize(&doc).unwrap();

        let mut ctx = ToolCtx::new(dir.path().to_path_buf());
        ctx.watch_read_document(&doc);
        assert_eq!(ctx.original_stamps[&canon].new, None);
        ctx.record_saved_beside(&doc, &new);
        assert_eq!(ctx.original_stamps[&canon].new.as_deref(), Some(new.as_path()));
        ctx.watch_read_document(&doc);
        assert_eq!(ctx.original_stamps[&canon].new.as_deref(), Some(new.as_path()));
        assert_eq!(ctx.original_stamps.len(), 1);

        // A repeat read keeps the first fingerprint; the refresh before the
        // next spawn is what takes an outside change.
        let mut ctx = ToolCtx::new(dir.path().to_path_buf());
        ctx.watch_read_document(&doc);
        let first = ctx.original_stamps[&canon].state.clone();
        std::fs::write(&doc, "two and more").unwrap();
        ctx.watch_read_document(&doc);
        assert_eq!(ctx.original_stamps[&canon].state, first);
        ctx.refresh_originals_before_spawn();
        assert_ne!(ctx.original_stamps[&canon].state, first);
        assert!(ctx.check_originals().is_empty());
    }

    /// Emptied is reported only from a non-empty state; a file that was
    /// already empty and is still empty has no note.
    #[test]
    fn check_originals_emptied_needs_bytes_before() {
        let dir = tempfile::tempdir().unwrap();
        let doc = dir.path().join("a.pdf");
        std::fs::write(&doc, "four").unwrap();
        let mut ctx = ToolCtx::new(dir.path().to_path_buf());
        ctx.watch_read_document(&doc);
        std::fs::write(&doc, "").unwrap();
        assert_eq!(
            ctx.check_originals(),
            vec![format!(
                "Note: {} was emptied by this command (0 bytes; it was 4 bytes before it ran). temur kept no copy of it.",
                doc.display()
            )]
        );
        assert!(ctx.check_originals().is_empty());
        std::fs::write(&doc, "").unwrap();
        assert!(ctx.check_originals().is_empty());
    }

    /// No document read, no save beside: nothing is stamped, and the check
    /// returns nothing.
    #[test]
    fn a_fresh_context_watches_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let mut ctx = ToolCtx::new(dir.path().to_path_buf());
        assert!(ctx.original_stamps.is_empty());
        ctx.refresh_originals_before_spawn();
        assert!(ctx.check_originals().is_empty());
    }

    // ------------------------------------------------ safety-copy-p1

    fn store_in(root: &std::path::Path) -> ToolCtx {
        let mut ctx = ToolCtx::new(root.to_path_buf());
        ctx.set_originals(root.join("originals"), "20261218-000000-1".into());
        ctx
    }

    /// Every note form with a kept copy, the too-large form, and the
    /// saved-beside form with the sentence appended.
    #[test]
    fn original_note_copy_wording() {
        let read_only = OriginalStamp {
            original: PathBuf::from("/work/harbour.pdf"),
            new: None,
            state: OriginalState::Missing,
        };
        let kept = || CopyNote::Kept(PathBuf::from("/s/originals/id/1-harbour.pdf"));
        assert_eq!(
            original_note(&read_only, Change::Emptied { was: 1045 }, kept(), None),
            "Note: /work/harbour.pdf was emptied by this command (0 bytes; it was 1045 bytes before it ran). temur kept a copy of it as it was before the command: /s/originals/id/1-harbour.pdf."
        );
        assert_eq!(
            original_note(&read_only, Change::Changed, kept(), Some("It no longer opens as a .docx file: it is not a zip archive.".into())),
            "Note: /work/harbour.pdf changed while this command ran. temur kept a copy of it as it was before the command: /s/originals/id/1-harbour.pdf. It no longer opens as a .docx file: it is not a zip archive."
        );
        assert_eq!(
            original_note(&read_only, Change::Missing, kept(), None),
            "Note: /work/harbour.pdf no longer exists after this command. temur kept a copy of it as it was before the command: /s/originals/id/1-harbour.pdf."
        );
        assert_eq!(
            original_note(&read_only, Change::Missing, CopyNote::TooLarge(17_000_000), None),
            "Note: /work/harbour.pdf no longer exists after this command. temur kept no copy of it: it is too large (17000000 bytes)."
        );
        let beside = OriginalStamp { new: Some(PathBuf::from("/work/harbour.edited.pdf")), ..read_only };
        assert_eq!(
            original_note(&beside, Change::Changed, kept(), None),
            "Note: /work/harbour.pdf changed while this command ran. temur had left it as it was and saved your edit as /work/harbour.edited.pdf. temur kept a copy of it as it was before the command: /s/originals/id/1-harbour.pdf."
        );
        assert_eq!(
            original_note(&beside, Change::Missing, kept(), None),
            "Note: /work/harbour.pdf no longer exists after this command. temur had left it as it was and saved your edit as /work/harbour.edited.pdf. temur kept a copy of it as it was before the command: /s/originals/id/1-harbour.pdf."
        );
        // A saved-beside original never says "too large".
        assert_eq!(
            original_note(&beside, Change::Missing, CopyNote::TooLarge(17_000_000), None),
            original_note(&beside, Change::Missing, CopyNote::None, None)
        );
    }

    /// The copy's modes: dirs 0700, file 0600; and its bytes.
    #[test]
    fn keep_read_copy_modes_and_bytes() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let doc = dir.path().join("a.pdf");
        std::fs::write(&doc, b"%PDF one").unwrap();
        let mut ctx = store_in(dir.path());
        ctx.keep_read_copy(&doc);
        let store = ctx.originals.as_ref().unwrap();
        assert_eq!(store.copies.len(), 1);
        let copy = &store.copies[0].path;
        assert_eq!(copy, &dir.path().join("originals/20261218-000000-1/1-a.pdf"));
        assert_eq!(std::fs::read(copy).unwrap(), b"%PDF one");
        let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(copy), 0o600);
        assert_eq!(mode(copy.parent().unwrap()), 0o700);
        assert_eq!(mode(&dir.path().join("originals")), 0o700);
    }

    /// A clash on the id takes -2; a symlink planted at the session dir's
    /// name is never followed.
    #[test]
    fn session_dir_clash_and_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("originals");
        let elsewhere = dir.path().join("elsewhere");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir(&elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, root.join("20261218-000000-1")).unwrap();
        let doc = dir.path().join("a.pdf");
        std::fs::write(&doc, b"%PDF one").unwrap();
        let mut ctx = store_in(dir.path());
        ctx.keep_read_copy(&doc);
        let copy = ctx.originals.as_ref().unwrap().copies[0].path.clone();
        assert_eq!(copy, root.join("20261218-000000-1-2/1-a.pdf"));
        assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 0);
    }

    /// Session cap: the oldest copy of an unchanged document goes first; a
    /// copy of a changed document is never evicted; with no room, no copy.
    #[test]
    fn session_cap_evicts_oldest_unchanged_first() {
        let dir = tempfile::tempdir().unwrap();
        let mut ctx = store_in(dir.path());
        ctx.originals.as_mut().unwrap().cap = 25;
        let docs: Vec<PathBuf> = ["a", "b", "c"].iter().map(|n| dir.path().join(format!("{n}.pdf"))).collect();
        for d in &docs {
            std::fs::write(d, b"0123456789").unwrap();
            ctx.keep_read_copy(d);
        }
        // a and b kept (20 bytes); c needed room: a (oldest, unchanged) went.
        let names = |ctx: &ToolCtx| -> Vec<String> {
            ctx.originals.as_ref().unwrap().copies.iter().map(|c| c.path.file_name().unwrap().to_string_lossy().into_owned()).collect()
        };
        assert_eq!(names(&ctx), ["2-b.pdf", "3-c.pdf"]);
        assert!(!dir.path().join("originals/20261218-000000-1/1-a.pdf").exists());
        // b and c change (their stamps take the new state): nothing is
        // evictable, so a new 10-byte document keeps no copy.
        for d in &docs[1..] {
            std::fs::write(d, b"changed!!!").unwrap();
        }
        ctx.refresh_originals_before_spawn();
        let e = dir.path().join("e.pdf");
        std::fs::write(&e, b"9876543210").unwrap();
        ctx.keep_read_copy(&e);
        assert_eq!(names(&ctx), ["2-b.pdf", "3-c.pdf"]);
        assert_eq!(ctx.originals.as_ref().unwrap().total, 20);
    }

    #[test]
    fn copy_file_name_fits_255_bytes_and_keeps_the_extension() {
        let long = format!("/w/{}.docx", "x".repeat(300));
        let n = copy_file_name(12, std::path::Path::new(&long));
        assert_eq!(n.len(), 255);
        assert!(n.to_string_lossy().starts_with("12-xxx"));
        assert!(n.to_string_lossy().ends_with("x.docx"));
        assert_eq!(copy_file_name(1, std::path::Path::new("/w/a b.pdf")), "1-a b.pdf");
    }

    #[test]
    fn originals_root_rule() {
        let p = |s: &str| PathBuf::from(s);
        assert_eq!(originals_root(Some(&p("/x")), Some(&p("/h"))), Some(p("/x/temur/originals")));
        assert_eq!(originals_root(None, Some(&p("/h"))), Some(p("/h/.local/state/temur/originals")));
        assert_eq!(originals_root(Some(&p("rel")), Some(&p("/h"))), Some(p("/h/.local/state/temur/originals")));
        assert_eq!(originals_root(None, Some(&p("rel"))), None);
        assert_eq!(originals_root(None, None), None);
    }

    /// Set a path's mtime without following a symlink.
    fn age(path: &std::path::Path, secs_ago: u64) {
        use std::os::unix::ffi::OsStrExt;
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
            .saturating_sub(secs_ago);
        let ts = libc::timespec { tv_sec: t as _, tv_nsec: 0 };
        let c = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
        // SAFETY: a valid NUL-terminated path and two valid timespecs.
        let rc = unsafe { libc::utimensat(libc::AT_FDCWD, c.as_ptr(), [ts, ts].as_ptr(), libc::AT_SYMLINK_NOFOLLOW) };
        assert_eq!(rc, 0, "utimensat {}", path.display());
    }

    /// Prune: an old dir goes; a newer one, the current session's, and a
    /// symlinked dir stay; a symlink inside an old dir is unlinked as a link
    /// and its target is untouched; a dir holding a sub-directory stays.
    #[test]
    fn prune_originals_guards() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("originals");
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir(&outside).unwrap();
        let target = outside.join("keep.pdf");
        std::fs::write(&target, b"user file").unwrap();
        let week = 7 * 24 * 3600;
        let mk = |name: &str, secs_ago: u64| {
            let d = root.join(name);
            std::fs::create_dir(&d).unwrap();
            std::fs::write(d.join("1-a.pdf"), b"x").unwrap();
            age(&d.join("1-a.pdf"), secs_ago);
            age(&d, secs_ago);
            d
        };
        let old = mk("old", week + 3600);
        std::os::unix::fs::symlink(&target, old.join("2-link.pdf")).unwrap();
        age(&old.join("2-link.pdf"), week + 3600);
        age(&old, week + 3600);
        let newer = mk("newer", week - 3600);
        let current = mk("cur", week * 2);
        let current2 = mk("cur-2", week * 2);
        let nested = mk("nested", week * 2);
        std::fs::create_dir(nested.join("sub")).unwrap();
        age(&nested.join("sub"), week * 2);
        age(&nested, week * 2);
        // A symlink at root level pointing at an old dir outside.
        let old_outside = dir.path().join("old-outside");
        std::fs::create_dir(&old_outside).unwrap();
        std::fs::write(old_outside.join("f"), b"user").unwrap();
        age(&old_outside.join("f"), week * 3);
        age(&old_outside, week * 3);
        std::os::unix::fs::symlink(&old_outside, root.join("linked")).unwrap();

        assert_eq!(prune_originals(&root, "cur", std::time::SystemTime::now()), 1);
        assert!(!old.exists(), "old dir pruned");
        assert_eq!(std::fs::read(&target).unwrap(), b"user file", "link target untouched");
        assert!(newer.exists() && current.exists() && current2.exists() && nested.exists());
        assert!(old_outside.join("f").exists(), "symlinked dir not followed");
        assert!(std::fs::symlink_metadata(root.join("linked")).is_ok(), "the link itself stays");
        // A root that is a symlink is not pruned at all.
        let root_link = dir.path().join("root-link");
        std::os::unix::fs::symlink(&root, &root_link).unwrap();
        age(&newer.join("1-a.pdf"), week * 2);
        age(&newer, week * 2);
        assert_eq!(prune_originals(&root_link, "cur", std::time::SystemTime::now()), 0);
        assert!(newer.exists());
    }
}
