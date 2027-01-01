//! Agent core: conversation state and the tool-call turn loop, ported from
//! OpenCode's processor semantics onto native Anthropic stop reasons.

pub mod events;
pub mod recover;

use crate::cancel::CancelToken;
use crate::provider::{
    ChatRequest, ContentBlock, Provider, ProviderError, RequestMessage, ResponseMessage, Role,
    StopReason, Usage,
};
use crate::session_store::SessionSeed;
use crate::tools::{Registry, TodoItem, ToolCtx, GLOB_NO_FILES, GREP_NO_MATCHES};
use events::AgentEvent;

/// Mirrors OpenCode's doom-loop threshold: N identical consecutive tool
/// calls stop the turn.
const DOOM_LOOP_THRESHOLD: u32 = 3;

/// T4 weak-model guards, hardcoded like the doom-loop threshold above.
///
/// Consecutive batches in which EVERY tool result was an error stop the
/// turn. Independent of the doom-loop guard: identical×3 catches a model
/// stuck verbatim, this catches one thrashing with different arguments.
const CONSECUTIVE_TOOL_FAILURE_LIMIT: u32 = 5;
/// Consecutive empty responses (no tool use, no thinking, whitespace-only
/// text) stop the turn — protects the PauseTurn-resend and nudge paths. A
/// single empty EndTurn still finishes cleanly.
const EMPTY_RESPONSE_LIMIT: u32 = 3;
/// Corrective nudges per turn for tool calls written as plain text.
const NUDGE_LIMIT: u32 = 2;

/// U1 (v043): the most bytes of the turn's prompt the unattended nudge
/// quotes. A longer prompt is cut back to a char boundary at or under this
/// and a marker line says so.
const UNATTENDED_TASK_QUOTE_CAP: usize = 1500;

/// The T61 unattended nudge, with the U1 requirement check appended.
///
/// U1 (v043, F phase 2026-11-28): after the T61 sentences alone, all 8
/// Qwen3.5-4B failures in the T phase read their file back and still
/// claimed a property it did not have. The model checked against its own
/// memory of the task; quoting the task gives it the text to check
/// against. Generic on purpose: the only task-specific words are the
/// user's own prompt, quoted. `task` is the prompt of the turn the nudge
/// fires in (in `-p` that is the session's first message; in a piped REPL
/// it is the task that turn was given).
fn unattended_nudge_text(task: &str, saved_beside: &[(std::path::PathBuf, std::path::PathBuf)]) -> String {
    let quoted = if task.len() <= UNATTENDED_TASK_QUOTE_CAP {
        task.to_string()
    } else {
        let mut end = UNATTENDED_TASK_QUOTE_CAP;
        while !task.is_char_boundary(end) {
            end -= 1;
        }
        format!(
            "{}\n[task text cut: first {} of {} bytes shown]",
            &task[..end],
            end,
            task.len()
        )
    };
    // nudge-copy-p1: copy-continue-p2 (v0.46.4, task 15 x 40) named the
    // saved copy in the reply BEFORE this nudge in 40 of 40 runs, and the
    // nudge's "run whatever proves the result" then sent the model back to
    // the original, which it changed in 20. So a turn whose document write
    // was saved beside the original is told which file is the result and
    // that the original stays as it is. One paragraph per pair; with none,
    // the text is what it was.
    let copies: String = saved_beside
        .iter()
        .map(|(original, new)| {
            format!(
                "{new} is your result. {original} was left unchanged on purpose, and it must \
                 stay unchanged: do not edit, rewrite or replace it. Check {new} against the \
                 task, not {original}.\n\n",
                new = new.display(),
                original = original.display()
            )
        })
        .collect();
    format!(
        "Nobody is reading this session, so no answer or approval will come. If the task is \
         not finished, decide for yourself and finish it. If it is finished, run whatever \
         proves the result (the tests, the compiler, the file's contents), fix what fails, \
         then stop.\n\n{copies}The task as it was given:\n<task>\n{quoted}\n</task>\n\nBefore you \
         stop, go through what that task asks for one item at a time and check each against \
         what you actually produced: open the file or run the command and compare what is \
         there with what was asked. Fix every item that does not match."
    )
}

/// T36 futile-call guard: a dispatched call whose fingerprint AND result
/// both repeat an earlier call from the SAME turn gained zero information.
///
/// The discriminator is lack of PROGRESS, not repetition. A model editing
/// ten files legitimately rotates through the same few tools, so counting
/// repetition alone would punish real work; what cannot be real work is
/// re-running a call that already returned this exact result. temur is
/// single-threaded: between two calls in one turn nothing the agent did
/// can have changed the answer unless a call in between changed it, and
/// then the result differs and this never counts.
///
/// The counter is GLOBAL to the turn, not consecutive: the archived loop
/// rotated through six distinct calls, so any consecutive rule launders
/// itself, and one timestamp-varying call in the rotation must not reset
/// the count for the rest.
///
/// Evidence (`~/temur-eval-archive/llama32-coercion-2026-08-16`,
/// `task8.run1`, captured 2026-08-16): 77 tool calls in one task with
/// ZERO identical-consecutive pairs, cycling `read` offset `"0"` x19,
/// `gunzip -c` x15, `read` offset `"1"` x14, `zcat` x9 plus `cat`,
/// `gunzip` and `write`, ending at the context window on 440,983 input
/// tokens. All three existing guards provably non-firing on that shape
/// (verified 2026-08-17): no identical-consecutive pair for the doom-loop
/// guard, no strict `A,B,A,B,A,B` six-window for the alternating-pair
/// guard, and `ProseRepeatGuard` is the prose path only.
///
/// The honest false positive: a model deliberately POLLING an external
/// condition (waiting on a file another process writes, a server coming
/// up) whose answer has not changed yet. That is rare in this product
/// (nothing runs between turns; only a tool the model itself called can
/// change anything), and it is why the first response is a NOTICE that
/// names the situation rather than a stop. The guard applies to
/// structured `tool_use` dispatches; the prose path keeps its own
/// `ProseRepeatGuard`.
///
/// The gap between the two thresholds is deliberate headroom: the notice
/// needs a real chance to work before the hard stop, and a long
/// legitimate turn with a few incidental re-reads must never come near
/// 18.
const FUTILE_NOTICE_THRESHOLD: u32 = 6;
const FUTILE_STOP_THRESHOLD: u32 = 18;

#[derive(thiserror::Error, Debug)]
pub enum AgentError {
    #[error(transparent)]
    Provider(#[from] ProviderError),
}

/// The ONE place a turn's provider failure becomes user-visible text.
///
/// D24: the operator set a model id the key could not use. `init`
/// accepted it (bring-your-own is correct), doctor said nothing was
/// wrong, and the first message died on the provider's own 404, "model
/// luna does not exist", passed through raw with no connection to the two
/// commands that fix it. temur had the fix in hand and did not point at
/// it. Same class as D19, where the server named the field and nothing
/// joined it to temur's own knob.
///
/// So a 404, and ONLY a 404, gains one sentence naming the active model
/// and the two commands. Keyed on the STATUS, never on the message text:
/// every provider spells the prose differently and matching on it would
/// be a guess, while a 404 on a turn means the same thing on every wire
/// temur speaks. Every other status is byte-identical to what it was.
///
/// `main` renders both of its turn failures (one-shot and REPL) through
/// here, so the two cannot drift apart.
pub fn turn_error_notice(e: &AgentError, model: &str) -> String {
    let AgentError::Provider(p) = e;
    let pointer = match p {
        ProviderError::Api { status: 404, .. } => format!(
            " (the active model is \"{model}\"; /models lists what this key can use, /model <id> switches)"
        ),
        _ => String::new(),
    };
    format!("provider error: {e}{pointer}")
}

/// T64 P0 (R6): the one path both of main's turn-failure arms take. The
/// notice is built by [`turn_error_notice`], scrubbed of the registered
/// credential (T18), recorded into the session and returned for the UI.
/// T64 P4 (F-3): the stored copy is capped at
/// [`crate::session_store::MAX_SESSION_ERROR_CHARS`] and the returned one
/// is not, so for a message longer than that the file and the screen
/// differ, and the screen is the one that keeps everything. The save that
/// already follows a failed turn writes it.
pub fn report_turn_error(session: &mut Session, e: &AgentError, model: &str) -> String {
    let text = session.registry.redact(turn_error_notice(e, model));
    // T64 P4 (Ruling T64-26, F-3): cap the STORED copy. `text` is returned
    // uncapped, so the screen shows what it showed; only the session file
    // is bounded. The cut is taken by CHARS, not bytes: a provider message
    // is arbitrary UTF-8 and slicing mid-character would panic.
    let stored = match text
        .char_indices()
        .nth(crate::session_store::MAX_SESSION_ERROR_CHARS)
    {
        None => text.clone(),
        Some((cut, _)) => format!("{} (truncated)", &text[..cut]),
    };
    // v057 W1: the errors list is in the file, so the turn-end save writes.
    session.saved_at_turn_end = false;
    session.errors.push(crate::session_store::SessionError {
        history_len: session.history.len() as u64,
        model: model.to_string(),
        message: stored,
    });
    let excess = session
        .errors
        .len()
        .saturating_sub(crate::session_store::MAX_SESSION_ERRORS);
    session.errors.drain(..excess);
    text
}

pub struct SessionConfig {
    pub model: String,
    pub max_tokens: u32,
    pub system: Option<String>,
    pub thinking: bool,
    pub cwd: std::path::PathBuf,
    pub max_iterations: u32,
    /// Sampling knobs, mapped by every provider; `None` = provider default.
    pub temperature: Option<f32>,
    pub top_p: Option<f32>,
    /// Advisory context-window size (tokens) of the served model. `None` =
    /// awareness off. Warnings only — never compaction, trimming, or
    /// request-side enforcement.
    pub context_window: Option<u64>,
    /// Where `max_tokens` came from (T16): the active profile's name, or
    /// `None` for the base config. Display only — the truncation notice
    /// names the limit's source so the fix is findable.
    pub max_tokens_source: Option<String>,
    /// T19 P3 (recorded amendment to T4's "prose is never executed"
    /// policy): execute an UNAMBIGUOUS tool call written as plain text.
    /// `false` restores detect+nudge exactly.
    pub prose_tool_calls: bool,
    /// T26: the list rates the mid-session cost advisory computes at, or
    /// `None` when this selection can show no estimate at all (keyless or
    /// unpriced). A property of the SELECTION, not of temur, so it travels
    /// exactly like `context_window`: main.rs sets it at startup from the
    /// resolved profile, and [`Session::switch_provider`] replaces it.
    pub cost_rates: Option<crate::cost::CostRates>,
    /// T26: dollar step between mid-session cost advisories; `0` disables
    /// them. Already validated (see `Config::cost_advisory_step_usd`).
    pub cost_advisory_step_usd: f64,
    /// T40: compact the session automatically at the next safe point when
    /// the context advisory fires, instead of only advising. Already
    /// resolved against the invocation mode (see
    /// `Config::auto_compact_enabled`), so the core sees a plain `bool`.
    pub auto_compact: bool,
    /// T61: nobody is reading this session, so a turn that ends by asking a
    /// question or by claiming completion has nobody to answer or check it.
    /// Already resolved against the invocation mode, like `auto_compact`
    /// above: one-shot `-p`, or the plain REPL fed from something that is
    /// not a terminal. A TUI session and a plain REPL on a real terminal
    /// are never unattended, and main.rs is the only place that knows.
    pub unattended: bool,
    /// T64 P1: the config's `unattended_nudge` opt-out, resolved (default
    /// true). The nudge is its only reader; `unattended` above stays the
    /// plain fact about how temur was invoked.
    pub unattended_nudge: bool,
}

impl SessionConfig {
    pub fn from_config(cfg: &crate::config::Config, cwd: std::path::PathBuf) -> Self {
        SessionConfig {
            model: cfg.model.clone(),
            max_tokens: cfg.max_tokens,
            system: cfg.system_prompt.clone(),
            thinking: cfg.thinking,
            cwd,
            max_iterations: cfg.max_turn_iterations,
            temperature: cfg.temperature,
            top_p: cfg.top_p,
            // A property of the served model, not of temur: main.rs sets it
            // from the provider section that knows the server.
            context_window: None,
            max_tokens_source: None,
            prose_tool_calls: cfg.prose_tool_calls,
            // A property of the SELECTION, like context_window above:
            // main.rs sets it from the resolved profile.
            cost_rates: None,
            // The default step, so a session built straight from a Config
            // still has the advisory armed. main.rs overwrites this with the
            // VALIDATED value, which is where a bad step becomes a startup
            // error instead of a silent fallback.
            cost_advisory_step_usd: crate::config::DEFAULT_COST_ADVISORY_STEP_USD,
            // The interactive default. main.rs overwrites this with the
            // mode-resolved value; a session built straight from a Config
            // (tests, embedders) gets the conservative arm: advise, never
            // spend a summary call nobody asked for.
            auto_compact: false,
            // The interactive default, for the same reason as
            // `auto_compact` above: a session built straight from a Config
            // has not been told about the invocation mode, and assuming
            // somebody IS reading is the arm that adds nothing.
            unattended: false,
            unattended_nudge: true,
        }
    }
}

pub struct Session {
    provider: Box<dyn Provider>,
    registry: Registry,
    tool_ctx: ToolCtx,
    cfg: SessionConfig,
    history: Vec<RequestMessage>,
    session_usage: Usage,
    /// input+output of the MOST RECENT response — the best available
    /// estimate of context occupancy (session totals would double-count the
    /// resent history). Stays stale when a quirk server reports no usage.
    last_context_used: Option<u64>,
    /// The context pre-warning fires once per session, not per turn.
    context_warned: bool,
    /// v045 P: whether the pre-send size check runs. Always true outside
    /// tests; see [`Session::disable_presend_check_for_tests`].
    presend_enabled: bool,
    /// T26: the highest cost-advisory step multiple already accounted for.
    /// Reset (recomputed from the current estimate, never to a bare 0) at
    /// every point where the money already spent must stop being new news:
    /// session creation, seed load, `/clear`, and a provider switch. NOT
    /// persisted, and deliberately so: it is a pure function of the usage
    /// totals and the rates, both of which the session already has, so the
    /// session file format is untouched.
    cost_latch: u64,
    /// T6 cooperative interruption. The UI holds a clone (via
    /// [`Session::cancel_token`]) and sets it; the provider stack polls it.
    cancel: CancelToken,
    /// T40 P2: where this session writes itself. `None` = never persist.
    persist: Option<PersistTarget>,
    /// T64 P0 (R6): provider errors turns ended on; see
    /// [`report_turn_error`].
    errors: Vec<crate::session_store::SessionError>,
    /// T40 P2: the save-failure notice is once per PROCESS, not per write.
    /// It lives here rather than in the caller because mid-turn writes and
    /// the end-of-turn write must share one latch: a full disk should say
    /// so once, not once per round-trip.
    save_failure_notified: bool,
    /// F3 (v0.29.1): same latch, for the SUCCESS-path trim notice. T40 P2
    /// turned one save per turn into two per round-trip, and the notice
    /// `session_store::save` emits when it trims the file has no reason to
    /// repeat at that rate: the condition is a property of the session, not
    /// of the write.
    trim_notified: bool,
    /// v057 W1: this turn ended right after a persist that SUCCEEDED and
    /// changed nothing since, so the file on disk already holds the final
    /// state and [`Session::persist_after_turn`] skips its write. Cleared
    /// at turn start and by both writers of the errors list.
    saved_at_turn_end: bool,
    /// T61: the unattended continue-nudge fires at most once per session,
    /// not once per turn, so the latch lives here rather than beside the
    /// per-turn `nudges` counter. Deliberately NOT re-armed by `/clear`, a
    /// compaction or a provider switch, which all re-arm `context_warned`
    /// above: that warning re-arms because clearing history makes an
    /// overflow warning new news again, whereas nothing about clearing
    /// history makes the session attended. Deliberately NOT persisted
    /// either, and so not in `SessionSnapshot`: whether anybody is reading
    /// is a property of the invocation, and the next process resolves it
    /// again from its own stdin.
    unattended_nudge_sent: bool,
}

/// The cost-advisory latch value for a session holding `usage` under `cfg`:
/// the whole steps that spend already covers, and `0` when no estimate can
/// be computed (unpriced, keyless, or nothing reported yet). A free function
/// because [`Session::build`] needs it before a `Session` exists.
fn cost_latch_for(cfg: &SessionConfig, usage: &Usage) -> u64 {
    match cfg.cost_rates.as_ref().and_then(|r| r.estimate(usage)) {
        Some(estimate) => crate::cost::step_multiple(estimate, cfg.cost_advisory_step_usd),
        None => 0,
    }
}

/// Everything a session persists, borrowed. ONE method
/// ([`Session::snapshot`]) defines what survives a restart, and it lives here
/// next to the private state it reads — so adding state to `Session` puts the
/// question "does this belong in a saved session?" in front of whoever adds
/// it, instead of leaving it to a distant serializer to notice.
pub struct SessionSnapshot<'a> {
    pub history: &'a [RequestMessage],
    pub session_usage: Usage,
    pub todos: &'a [TodoItem],
    pub last_context_used: Option<u64>,
    pub errors: &'a [crate::session_store::SessionError],
}

/// The synthesized error result every never-executed `tool_use` is answered
/// with when a turn is interrupted (wire rule: every id answered in the next
/// user message). One constant, one builder — the shape exists nowhere else.
pub const INTERRUPT_MARKER: &str = "[interrupted by user]";

/// Header line the compacted-summary text block starts with (T20). The next
/// request's first user message begins with this, so a transcript reader
/// (human or model) can tell summary from live conversation.
pub const COMPACT_SUMMARY_HEADER: &str = "[conversation summary (compacted)]";

/// The final user instruction the `/compact` summary call appends (T20).
/// Structured headings by design: small local models write poor freeform
/// summaries, and the headings force the facts a continuation needs.
const COMPACT_INSTRUCTION: &str = "Summarize this conversation so that work can \
continue from the summary alone. Reply with ONLY the summary, under these exact \
headings:\n\
Goal: what the user is trying to accomplish\n\
State: what has been done and what is true right now\n\
Decisions: choices made, and why\n\
Files: files read, created, or modified, with paths\n\
Next steps: what remains to be done\n\
Be specific: name files, commands, and values. The full conversation is about \
to be discarded; anything not in the summary is lost.";

/// T40: the most auto-compactions one turn may perform. A bound, not a
/// target: each one is a real provider call, and a turn that needs a fourth
/// is not going to be rescued by it. On the fourth need the plain advisory
/// is emitted instead, byte-identical to today, and the request goes out as
/// it would have, which may 400, and that is the honest outcome.
const MAX_AUTO_COMPACTIONS_PER_TURN: u32 = 3;

/// T69 1a: the most T42 overflow recoveries one turn may perform, counted
/// on their own. Until T69 the recovery spent [`MAX_AUTO_COMPACTIONS_PER_TURN`]
/// too, so a turn that had already folded three times proactively had no
/// recovery left when the server refused a request, and an unattended run
/// is one turn. The all-models dogfood of 2026-11-16 ended nine runs that
/// way at a window of 8192, each with three "compacted:" lines and no
/// recovery attempt before the error.
///
/// The bound in full: one turn performs at most 3 proactive folds plus 3
/// recoveries. Each recovery is at most one summary call and one retry.
/// v044 X: a retry that overflows again gets at most
/// [`MAX_RETRY_ELISIONS_PER_SEND`] more halvings and retries, then
/// propagates; see also [`MAX_POST_OVERFLOW_FOLDS_PER_TURN`]. A recovery acts only after
/// the server has already refused a request, so a turn that fits pays
/// nothing for this.
const MAX_OVERFLOW_RECOVERIES_PER_TURN: u32 = 3;

/// v044 X (design A): the most proactive folds one turn may make after its
/// first overflow recovery, once [`MAX_AUTO_COMPACTIONS_PER_TURN`] is spent.
/// H office-timesheet-pdf r2 (2026-11-28) spent its three folds, then ran
/// from each recovery to the hard limit with nothing acting, three times,
/// and ended on a fourth rejection. After a turn has overflowed once, a
/// crossing folds again at the trigger instead of advising, up to this
/// bound. A turn that never overflows never reaches it, so its requests are
/// byte-identical to v0.42.0's. The bound in full, per turn: 3 proactive
/// folds, plus 3 of these, plus 3 recoveries, each fold one summary call.
/// A ruled value (operator, 2026-11-29), not a derived one.
const MAX_POST_OVERFLOW_FOLDS_PER_TURN: u32 = 3;

/// v044 X (design B): the most extra halvings of the largest tool result
/// for one send, after the server has rejected that send's retry again (or
/// rejected the send itself once the recovery bound is spent). No summary
/// call. Each one is a retry; the loop stops at this bound, at the elision
/// floor, on an interrupt, or on any outcome that is not a context
/// overflow, and the last rejection propagates unchanged. Eval task 13 on
/// v0.42.0 was 2544 tokens over after the single halving there was; one
/// more halving of the raw PDF and one of a read cover that with margin.
/// A ruled value (operator, 2026-11-29).
const MAX_RETRY_ELISIONS_PER_SEND: u32 = 3;

/// v044 X marker, STABLE and greppable: a design-A fold (after a turn's
/// first overflow, past [`MAX_AUTO_COMPACTIONS_PER_TURN`]) is announced with
/// this line in place of the ordinary "compacting automatically" one, so
/// the two can be counted apart. Status output only; never in history.
fn post_overflow_fold_notice_text(used: u64, window: u64) -> String {
    format!("context: ~{used} of {window} tokens used; compacting again after an overflow")
}

/// v044 X marker, STABLE and greppable: a design-B elision. Status output
/// only; never in history.
fn retry_elision_notice_text(before: u64, after: u64, k: u32) -> String {
    format!(
        "context overflow: the request was rejected again; truncated the largest tool result: {before} -> {after} chars (elision {k} of {MAX_RETRY_ELISIONS_PER_SEND})"
    )
}

/// v045 P: the most actions the pre-send size check takes for one send
/// (each a halving of the largest tool result, or at most one fold). A
/// ruled value (operator, 2026-11-30): eval task 13 on v0.42.x needed four
/// halvings to fit in one overflow, and two in each of three others.
/// The check stops earlier on fit, on cancel, or when nothing is left to
/// fold or above [`OVERFLOW_ELISION_FLOOR_CHARS`], and then sends what it
/// has: the server, not the estimate, decides.
const MAX_PRESEND_ACTIONS_PER_SEND: u32 = 4;

/// v045 P: the most folds the pre-send check makes in one turn, a failed
/// summary call included. Its own bound: a pre-send fold neither spends
/// [`MAX_OVERFLOW_RECOVERIES_PER_TURN`] nor unlocks
/// [`MAX_POST_OVERFLOW_FOLDS_PER_TURN`], so the "after an overflow" path
/// still needs a server rejection. Once it is spent, the check only
/// halves. A ruled value (planning, 2026-11-30): the most pre-send folds
/// one measured turn made, when they still shared the recovery bound.
const MAX_PRESEND_FOLDS_PER_TURN: u32 = 3;

/// v045 P marker, STABLE and greppable: the pre-send check halved a tool
/// result before a request went out. Status output only; never in history.
fn presend_halve_notice_text(est: u64, window: u64, before: u64, after: u64, k: u32) -> String {
    format!(
        "context: ~{est} of {window} tokens estimated for the next request; truncated the largest tool result before sending: {before} -> {after} chars (pre-send {k} of {MAX_PRESEND_ACTIONS_PER_SEND})"
    )
}

/// v045 P marker, STABLE and greppable: the pre-send check folded the turn
/// before a request went out. The ordinary "compacted: ..." outcome line
/// follows it. Status output only; never in history.
fn presend_fold_notice_text(est: u64, window: u64, k: u32) -> String {
    format!(
        "context: ~{est} of {window} tokens estimated for the next request; compacting before sending (pre-send {k} of {MAX_PRESEND_ACTIONS_PER_SEND})"
    )
}

/// v044 X (design A): may a crossing take the fold path? Until the
/// three-fold bound is spent, as always; past it, only once this turn has
/// overflowed, and then up to [`MAX_POST_OVERFLOW_FOLDS_PER_TURN`] more.
fn fold_allowed(auto_compactions: u32, overflow_recoveries: u32, post_overflow_folds: u32) -> bool {
    auto_compactions < MAX_AUTO_COMPACTIONS_PER_TURN
        || (overflow_recoveries > 0 && post_overflow_folds < MAX_POST_OVERFLOW_FOLDS_PER_TURN)
}

/// T69 (C2): the most of the window the "room for one full response"
/// test reserves for a model that is not a reasoning model: a quarter.
///
/// The reserve used to be `max_tokens` whatever the window. With the
/// window 8192 and max_tokens 4096 that `init` and the README write, the
/// test was true from 4097 tokens used, a few hundred above the prompt
/// floor. Measured on 19 runs at that config (2026-11-17, kickoff 4 report,
/// Part B): 54 of 57 proactive triggers had this test alone true, and the
/// first occupancy figure after every one of the 68 folds was above 4096,
/// so no fold brought the turn back under its own trigger. Replies in
/// those runs averaged 63 to 181 output tokens (a per-run average; the
/// largest single reply is not in any log). The cap moves the test to
/// 6145 at that config and changes nothing where max_tokens is at most a
/// quarter of the window. A reasoning model keeps
/// the full reserve, because its thinking is spent from `max_tokens`.
///
/// A ruled value (operator, 2026-11-17), not a derived one.
const RESPONSE_RESERVE_WINDOW_DIVISOR: u64 = 4;

/// T40: how many completed round-trips the auto-compaction tail keeps
/// verbatim. Two is the immediate working state (the last tool call and
/// its result, plus the one before it for context), small enough that the
/// summary does the real work.
const AUTO_COMPACT_TAIL_ROUND_TRIPS: usize = 2;

/// T40 auto-compaction's summary instruction: a sibling of
/// [`COMPACT_INSTRUCTION`], not a reuse. Two differences matter. The
/// conversation is NOT about to be discarded (the task prompt and the last
/// round-trips survive verbatim), so promising that would be a lie a small
/// model acts on; and this fires MID-TASK, so what a continuation needs is
/// working state, not a conversation recap.
const AUTO_COMPACT_INSTRUCTION: &str = "You are running low on context. Summarize the \
work done so far on this task so that it can continue from the summary alone. Reply \
with ONLY the summary, under these exact headings:\n\
State: what has been done and what is true right now\n\
Files: files read, created, or modified, with paths\n\
Findings: what has been learned that the remaining work depends on\n\
Remaining: what still has to be done\n\
Be specific: name files, commands, and values. The middle of this conversation is \
about to be replaced by this summary; the original task and the most recent steps \
are kept.";

/// T40: the user half of the summary pair. The summary is spoken by the
/// ASSISTANT (it is the assistant's own account of its work), so the wire's
/// alternation rule needs a user message before the retained tail resumes.
/// It does double duty as the instruction to carry on.
const AUTO_COMPACT_RESUME: &str = "That summary replaces the earlier steps of this \
task. Continue the task from it and from the most recent steps below.";

/// T42: the wire `type` llama.cpp puts on a request that does not fit the
/// model's context window ("request (13402 tokens) exceeds the available
/// context size (12288 tokens)"), captured in every desktop experiment 5
/// CTX primary. Matched EXACTLY, on the parsed kind and nothing else: the
/// display string is not a contract, and no other provider's overload
/// wording is claimed here. A wrong classification would resend a request
/// that was rejected for some other reason, so this stays narrow until a
/// provider-general taxonomy is built (queued, not built).
const CONTEXT_OVERFLOW_KIND: &str = "exceed_context_size_error";

/// T42 arm (b): a tool result this small is not what filled the window, and
/// halving it again would destroy the last of its meaning for nothing. At
/// or below this, recovery declines and the original error propagates.
const OVERFLOW_ELISION_FLOOR_CHARS: usize = 1_024;

/// T44: the share of `before_bytes` an overflow-recovery fold has to
/// actually free before it counts as having recovered anything. A fold that
/// frees less than `before_bytes / 16` (6.25%) is treated as no fold at all
/// and arm (b) runs as well.
///
/// Calibrated, not chosen for roundness. Desktop experiment 6 caught arm (a)
/// firing three times AFTER an advisory fold had already taken the same
/// turn, leaving exactly one foldable round-trip: those folds moved the
/// history by +95, 0 and -62 bytes (<= 0.3% of `before_bytes`) and still
/// reported `Compacted`, which returned before arm (b) could reach the tail
/// that was the actual problem. The folds that DID relieve the window in the
/// same experiment freed 7% to 39%. 1/16 sits in the empty band between the
/// two, and the boundary is pinned by test on both sides.
const OVERFLOW_FOLD_MIN_FREED_DIVISOR: u64 = 16;

/// T42 marker, STABLE and greppable: arm (a) fired. Desktop experiments
/// grep these lines out of `temur.txt`; rewording one silently breaks an
/// instrument, so treat it like a wire format.
const OVERFLOW_COMPACT_NOTICE: &str =
    "context overflow: the server rejected the request; compacting and retrying";

/// T42 marker, STABLE and greppable: arm (b) fired. See
/// [`OVERFLOW_COMPACT_NOTICE`].
const OVERFLOW_ELIDE_NOTICE: &str =
    "context overflow: the server rejected the request; truncating the largest tool result and retrying";

/// T44 marker, STABLE and greppable: arm (a) folded, freed too little to be
/// worth calling a recovery (see [`OVERFLOW_FOLD_MIN_FREED_DIVISOR`]), and
/// fell through to arm (b). See [`OVERFLOW_COMPACT_NOTICE`] for why the
/// wording is a contract.
///
/// It does NOT replace [`OVERFLOW_ELIDE_NOTICE`], which still prints right
/// after it: that line is how every desktop experiment counts arm (b)
/// firings, and a fall-through IS an arm (b) firing.
const OVERFLOW_FALLTHROUGH_NOTICE: &str =
    "context overflow: the compaction freed too little; truncating the largest tool result as well";

/// T40 P2: where and how a session persists ITSELF. `None` on the session
/// means never persist, which is what the `--mock` replay paths and any
/// embedder without a session file get.
///
/// The provider/model/cwd fields describe what the NEXT write records, and
/// the REPL refreshes them before every turn: a session saved after a
/// `/model` switch must describe what is actually active.
pub struct PersistTarget {
    pub path: std::path::PathBuf,
    pub provider: String,
    pub model: String,
    pub cwd_display: String,
    pub name: Option<String>,
    /// Byte cap for the file on disk, checked by `session_store::save`
    /// against the SERIALIZED length. `u64` end to end: this is a file
    /// size, and `usize` is 32-bit on the shipped target.
    pub max_bytes: u64,
}

/// The non-success arms are identical on both paths, so they convert
/// rather than being re-listed at every call site.
impl From<CompactOutcome> for AutoCompactOutcome {
    fn from(o: CompactOutcome) -> Self {
        match o {
            CompactOutcome::Nothing => AutoCompactOutcome::Nothing,
            CompactOutcome::Cancelled => AutoCompactOutcome::Cancelled,
            CompactOutcome::Failed(e) => AutoCompactOutcome::Failed(e),
            // Unreachable: the auto paths build their own success arm, with
            // the counts a message tally cannot give them.
            CompactOutcome::Compacted { before, after } => AutoCompactOutcome::Compacted {
                folded: before.saturating_sub(after),
                kept: after,
                before_bytes: 0,
                after_bytes: 0,
            },
        }
    }
}

/// What an AUTO-compaction did (T40, reworded by the rider). Distinct from
/// [`CompactOutcome`] because the auto path measures a different thing:
/// `/compact` reports message counts, which for a mid-turn fold can read
/// "7 message(s) summarized into 7" while several round-trips of tool
/// output have in fact been replaced by a summary. Round-trips and bytes
/// say what actually happened.
#[derive(Debug, PartialEq, Eq)]
pub enum AutoCompactOutcome {
    /// Nothing to fold: too few round-trips (invariant (e)), or an empty
    /// history. No provider call was made.
    Nothing,
    /// The user interrupted the summary call; history untouched.
    Cancelled,
    /// Provider error or empty summary; history untouched.
    Failed(String),
    /// History replaced.
    Compacted {
        /// Round-trips folded into the summary.
        folded: usize,
        /// Round-trips kept verbatim.
        kept: usize,
        /// Serialized history size before and after. `u64`: this is a byte
        /// count, and `usize` is 32-bit on the shipped target.
        before_bytes: u64,
        after_bytes: u64,
    },
}

/// T42: what one bounded overflow recovery did, and therefore what the turn
/// loop owes it. `None` is the fail-open answer: nothing was changed and
/// the caller propagates the ORIGINAL provider error.
enum OverflowRecovery {
    /// Arm (a). History was folded, so this turn's prompt is at index 0
    /// now and `turn_start` must follow it (the F1 discipline).
    Compacted,
    /// Arm (b). The largest tool result was halved in place.
    ///
    /// T44: `folded` says whether arm (a) ran FIRST and freed too little to
    /// return on (the fall-through). It is not cosmetic: the fold still
    /// rewrote history to `[prompt, summary, resume, tail]`, so the caller
    /// owes it the same `turn_start` reset arm (a) gets, while the turn is
    /// still owed the truthful report that a result was elided. Neither
    /// existing variant can say both without lying about one of them.
    Elided { folded: bool },
    /// Nothing was done.
    None,
}

/// What [`Session::compact`] did. The command layer words the notices; the
/// variants carry only facts.
#[derive(Debug, PartialEq, Eq)]
pub enum CompactOutcome {
    /// Empty history: no call was made.
    Nothing,
    /// The user interrupted the summary call; history untouched.
    Cancelled,
    /// Provider error or empty summary; history untouched. The payload is
    /// the human-readable reason.
    Failed(String),
    /// History replaced. Message counts, for the notice.
    Compacted { before: usize, after: usize },
}

impl Session {
    pub fn new(provider: Box<dyn Provider>, registry: Registry, cfg: SessionConfig) -> Self {
        Self::build(provider, registry, cfg, None)
    }

    /// Rebuild a session from a saved seed. Same provider, registry, and
    /// config path as [`Session::new`]; differs only in the state it starts
    /// from. Infallible by construction: every decision about what is safe to
    /// replay was already made in `session_store::prepare_seed`.
    ///
    /// `context_warned` is deliberately NOT seeded: the context pre-warning is
    /// once per process, and a fresh process that is about to overflow should
    /// say so again.
    pub fn resume(
        provider: Box<dyn Provider>,
        registry: Registry,
        cfg: SessionConfig,
        seed: SessionSeed,
    ) -> Self {
        Self::build(provider, registry, cfg, Some(seed))
    }

    /// The one constructor: fresh (`seed: None`) or seeded. Cancel/ToolCtx
    /// wiring exists exactly once, here.
    fn build(
        provider: Box<dyn Provider>,
        mut registry: Registry,
        cfg: SessionConfig,
        seed: Option<SessionSeed>,
    ) -> Self {
        // T19: the per-result output cap scales to the active window. Set
        // here and in `switch_provider`, the same two moments the T18
        // redaction key is registered, so no construction path can skip it.
        registry.set_context_window(cfg.context_window);
        let cancel = CancelToken::new();
        let mut tool_ctx = ToolCtx::new(cfg.cwd.clone());
        // One token per session: an Esc must reach a running bash too.
        tool_ctx.cancel = cancel.clone();
        let (history, session_usage, todos, last_context_used, errors) = match seed {
            Some(s) => (s.history, s.session_usage, s.todos, s.last_context_used, s.errors),
            None => (Vec::new(), Usage::default(), Vec::new(), None, Vec::new()),
        };
        tool_ctx.todos = todos;
        // T26: a resumed session starts latched at whatever it already
        // spent, so only NEW spend can advise. A fresh session's usage is
        // zero, which lands the same call on 0.
        let cost_latch = cost_latch_for(&cfg, &session_usage);
        Session {
            provider,
            registry,
            tool_ctx,
            cfg,
            history,
            session_usage,
            last_context_used,
            context_warned: false,
            presend_enabled: true,
            cost_latch,
            cancel,
            // T40 P2: installed by the caller that owns a session file.
            persist: None,
            save_failure_notified: false,
            trim_notified: false,
            saved_at_turn_end: false,
            unattended_nudge_sent: false,
            errors,
        }
    }

    pub fn history(&self) -> &[RequestMessage] {
        &self.history
    }

    /// A clone of this session's cancel token, for the UI thread to set.
    /// Holding a clone never requires holding the session itself.
    pub fn cancel_token(&self) -> CancelToken {
        self.cancel.clone()
    }

    /// T40 rider: the whole resume-seam context action, in one call.
    ///
    /// Before the rider this seam only ever advised, and that silently
    /// disabled auto-compaction for `--continue -p`: the seam set the
    /// advisory latch before the turn began, so the turn-loop trigger never
    /// fired and the run died exactly as T39 F4 described. The seam is now
    /// the one place that decides, for every caller (startup
    /// `--continue`/`--resume`, and `/resume`).
    ///
    /// Advisory-only when `auto_compact` is off, byte-identical to before.
    pub fn resume_seam_context_action(&mut self, ui: &mut dyn FnMut(AgentEvent)) {
        let Some((used, window)) = self.context_crossing() else {
            return;
        };
        // The seam consumes the latch unconditionally, exactly as the
        // advisory always did here. Rider 2's "do not consume" rule is
        // about a crossing that is NOT YET actionable; this one always is,
        // because the seam folds the whole pre-turn history and has no
        // minimum to meet.
        self.context_warned = true;
        if !self.cfg.auto_compact {
            ui(AgentEvent::Notice(context_advisory_text(used, window)));
            return;
        }
        ui(AgentEvent::Notice(auto_compact_notice_text(used, window)));
        match self.auto_compact_on_resume() {
            AutoCompactOutcome::Compacted {
                folded,
                kept,
                before_bytes,
                after_bytes,
            } => ui(AgentEvent::Notice(auto_compacted_notice_text(
                folded,
                kept,
                before_bytes,
                after_bytes,
            ))),
            AutoCompactOutcome::Failed(reason) => {
                ui(AgentEvent::Notice(format!(
                    "auto-compact failed ({reason}); continuing without compacting"
                )));
                ui(AgentEvent::Notice(context_advisory_text(used, window)));
            }
            // Nothing to fold, or the user interrupted the summary call.
            // Either way the restored history stands and the advisory is
            // what a reader needs.
            AutoCompactOutcome::Nothing | AutoCompactOutcome::Cancelled => {
                ui(AgentEvent::Notice(context_advisory_text(used, window)));
            }
        }
    }

    /// v045 P, TEST SEAM ONLY: turn the pre-send size check off, so a test
    /// can model a server that rejects a request the estimate did not see
    /// coming (code output runs at 2.1 to 3.3 characters per token, so the
    /// chars/4 part can be a few hundred tokens low near the window) and so
    /// exercise the reactive recovery, A and B on their own. Not reachable
    /// from any config, flag or command.
    #[doc(hidden)]
    pub fn disable_presend_check_for_tests(&mut self) {
        self.presend_enabled = false;
    }

    /// T40 P2: install (or clear) the persist target. Called before every
    /// turn by the caller that owns the session file, so a `/model` switch,
    /// a `/resume`, or a `/new` between turns is reflected in what the next
    /// write records.
    pub fn set_persist_target(&mut self, target: Option<PersistTarget>) {
        self.persist = target;
    }

    /// T40 P2: write the session file NOW, reflecting history so far.
    ///
    /// Called after every round-trip inside a turn (once when the assistant
    /// message is appended, once when its tool results are), and once more
    /// at turn end. Before T40 the only write was the one at turn end, so a
    /// SIGKILL during a long agentic turn lost the whole turn; now it loses
    /// at most one request.
    ///
    /// Never fatal, exactly as the turn-end save was never fatal: the
    /// in-memory conversation is intact and the next write retries. BOTH
    /// notices are latched once per process (`save_failure_notified` and
    /// `trim_notified`) so neither a full disk nor an over-cap session
    /// shouts on every round-trip.
    ///
    /// v057 W1: returns whether the file was written.
    pub fn persist_now(&mut self, ui: &mut dyn FnMut(AgentEvent)) -> bool {
        let Some(target) = self.persist.as_ref() else {
            return false;
        };
        let file = crate::session_store::SessionFileRef {
            version: crate::session_store::FORMAT_VERSION,
            provider: &target.provider,
            model: &target.model,
            cwd: &target.cwd_display,
            history: &self.history,
            session_usage: self.session_usage,
            todos: &self.tool_ctx.todos,
            last_context_used: self.last_context_used,
            name: target.name.as_deref(),
            errors: &self.errors,
        };
        let mut trim_notices: Vec<String> = Vec::new();
        let result = crate::session_store::save(&target.path, &file, target.max_bytes, &mut |n| {
            trim_notices.push(n)
        });
        match result {
            Ok(()) => {
                for n in trim_notices {
                    if !self.trim_notified {
                        self.trim_notified = true;
                        ui(AgentEvent::Notice(n));
                    }
                }
                true
            }
            Err(e) => {
                if !self.save_failure_notified {
                    self.save_failure_notified = true;
                    ui(AgentEvent::Notice(format!(
                        "session save failed: {e} — continuing; will retry next turn"
                    )));
                }
                false
            }
        }
    }

    /// The save after a turn (main.rs, REPL and one-shot alike). v057 W1:
    /// skipped when the turn ended right after a successful write of the
    /// same state (the final answer, or an interrupted tool batch), which
    /// would write the same bytes again. Every other ending writes, as
    /// before: a provider error (its entry in the errors list), a stop
    /// that changed history with no write after it, or a failed write.
    pub fn persist_after_turn(&mut self, ui: &mut dyn FnMut(AgentEvent)) {
        if std::mem::take(&mut self.saved_at_turn_end) {
            return;
        }
        self.persist_now(ui);
    }

    /// Install the key-file guard (T18), called once at startup right after
    /// construction. Config-derived and covering EVERY configured key file,
    /// so a `/model` switch never needs to change it. A setter (not a
    /// constructor parameter) so `ToolCtx::new` keeps yielding the empty
    /// guard and every guard-free construction stays byte-identical.
    /// `allow_unsandboxed_bash` is the config's escape hatch for hosts
    /// without unprivileged user namespaces; it travels with the guard
    /// because it means nothing without one.
    pub fn set_key_guard(&mut self, guard: crate::tools::KeyGuard, allow_unsandboxed_bash: bool) {
        self.tool_ctx.guard = guard;
        self.tool_ctx.allow_unsandboxed_bash = allow_unsandboxed_bash;
    }

    /// safety-copy-p1: keep read-time copies of documents under
    /// `<root>/<session_id>/`, called once at startup like
    /// [`Session::set_key_guard`]. Never called under `--mock` or with
    /// `"document_copies": false`.
    pub fn set_originals(&mut self, root: std::path::PathBuf, session_id: String) {
        self.tool_ctx.set_originals(root, session_id);
    }

    /// Install the interactive approver (T21, generalized by T46), in the
    /// style of [`Session::set_key_guard`]: a setter, not a constructor
    /// parameter, so `ToolCtx::new` keeps its `None` default and every
    /// approver-free construction stays byte-identical. Installed ONLY by
    /// an interactive UI (TUI, or the plain REPL on a real terminal);
    /// one-shot -p and piped stdin never install one, so their T21 Ask arm
    /// stays a refusal and T46's mutation question is never asked there.
    pub fn set_approver(
        &mut self,
        approver: Box<dyn FnMut(&crate::tools::ApprovalRequest) -> crate::tools::ApprovalAnswer>,
    ) {
        self.tool_ctx.approver = Some(approver);
    }

    /// T46: refuse mutating tool calls instead of asking, for a run with
    /// nobody to ask (one-shot -p without `--allow-mutations`). A setter
    /// for the same reason [`Session::set_approver`] is one: the
    /// approver-free default stays permissive, and the policy is imposed
    /// where sessions are constructed.
    pub fn set_refuse_mutations(&mut self, refuse: bool) {
        self.tool_ctx.refuse_mutations = refuse;
    }

    /// Install the session's permission rules, once at startup, and say
    /// whether mutations were approved up front (`--allow-mutations` or
    /// `"approve_mutations": "allow"`). An `ask` rule needs an approver even
    /// then, so "approved up front" can no longer be told from a missing
    /// one.
    pub fn set_permissions(&mut self, rules: crate::permission::PermissionSet, mutations_preapproved: bool) {
        self.tool_ctx.permissions = rules;
        self.tool_ctx.mutations_preapproved = mutations_preapproved;
    }

    pub fn permissions(&self) -> &crate::permission::PermissionSet {
        &self.tool_ctx.permissions
    }

    /// T46: is an approver installed? The interactive-default test asserts
    /// on this rather than on a private field.
    pub fn has_approver(&self) -> bool {
        self.tool_ctx.approver.is_some()
    }

    /// Register the ACTIVE provider's credential for tool-output redaction
    /// (T18 layer 3), or clear it with `None`. Called at startup and after
    /// every successful provider switch, with the very string the build
    /// already read: no extra key read ever happens for redaction.
    pub fn set_redaction_key(&mut self, key: Option<String>) {
        self.registry.set_redaction_key(key);
    }

    /// The persistable view of this session. Borrowed throughout: saving a
    /// multi-megabyte history must not clone it.
    pub fn snapshot(&self) -> SessionSnapshot<'_> {
        SessionSnapshot {
            history: &self.history,
            session_usage: self.session_usage,
            todos: &self.tool_ctx.todos,
            last_context_used: self.last_context_used,
            errors: &self.errors,
        }
    }

    // ------------------------------------------------- T8 between-turns seam
    // INVARIANT: everything in this block is callable only BETWEEN turns.
    // The driver loop serializes input — it reads the next line only while
    // the agent is at the prompt — so none of these can run while `turn` is
    // on the stack.

    /// Swap the active provider/model in place (`/model`). The CALLER builds
    /// the new provider first — including any credential read — and calls
    /// this only on success, so a failed switch leaves the session untouched:
    /// atomicity holds at the call site by construction. History, usage, and
    /// todos survive — switching models continues the same conversation.
    /// `context_warned` re-arms because the once-per-session warning was
    /// about the OLD window.
    ///
    /// `selection` is the whole profile being switched onto, not a handful
    /// of its fields: a switch replaces the ENTIRE selection, so passing the
    /// struct makes that rule structural, and the next selection-scoped
    /// setting costs no signature change here or at any call site. Both
    /// production callers already hold the exact value.
    ///
    /// `max_tokens_source` stays separate because it is not a profile field:
    /// it is the NAME under which the selection is active, which the caller
    /// alone knows (a profile activation passes the profile name, a raw
    /// model override keeps whatever name was already active).
    pub fn switch_provider(
        &mut self,
        provider: Box<dyn Provider>,
        selection: &crate::config::ResolvedProfile,
        max_tokens_source: Option<String>,
    ) {
        self.provider = provider;
        self.cfg.model = selection.model.clone();
        self.cfg.max_tokens = selection.max_tokens;
        self.cfg.context_window = selection.context_window;
        self.cfg.max_tokens_source = max_tokens_source;
        self.cfg.cost_rates = crate::cost::CostRates::for_profile(selection);
        self.context_warned = false;
        // T26: the rates just changed, so the money already spent must be
        // re-measured against them before anything new can advise. Without
        // this, switching onto a pricier profile would advise about spend
        // that happened at the old rates.
        self.reset_cost_latch();
        // T19: the output cap follows the new window (see `build`).
        self.registry.set_context_window(selection.context_window);
    }

    /// Swap the system prompt and tool-prompt profile in place (T9: a
    /// `/model` switch onto a profile with a different `prompt_profile`).
    /// Infallible by design — the caller assembles the system string first —
    /// so it composes with [`Session::switch_provider`] without breaking the
    /// build-first atomicity of a switch. The next request picks both up via
    /// the per-iteration rebuild in [`Session::turn`].
    pub fn set_prompt(&mut self, system: String, profile: crate::tools::PromptProfile) {
        self.cfg.system = Some(system);
        self.registry.set_profile(profile);
    }

    /// Swap in a saved session (T10 `/resume`): the resume constructor's
    /// work applied to a LIVE session between turns. Replaces history, usage
    /// totals, todos, and the context estimate; re-arms the context
    /// pre-warning (it was about the old conversation). Provider, model, and
    /// config stay — resuming a session never switches providers. Infallible
    /// by the same construction as [`Session::resume`]: every replay-safety
    /// decision was already made in `session_store::prepare_seed`.
    pub fn load_seed(&mut self, seed: SessionSeed) {
        self.history = seed.history;
        self.tool_ctx.forget_shown(); // F28: see compact
        self.session_usage = seed.session_usage;
        self.tool_ctx.todos = seed.todos;
        self.last_context_used = seed.last_context_used;
        self.errors = seed.errors;
        self.context_warned = false;
        // T26: the restored totals are spend that already happened; resuming
        // an expensive session must not replay its advisories.
        self.reset_cost_latch();
    }

    /// Wipe the conversation (`/clear`, and `/new` through this same call):
    /// history, usage totals, context estimate, warning latch, todos, and
    /// the R6 error entries, which describe history that no longer exists
    /// (T64-10, T64-12). Provider, model, and config stay.
    pub fn clear_history(&mut self) {
        self.history.clear();
        self.tool_ctx.forget_shown(); // F28: see compact
        self.errors.clear();
        self.session_usage = Usage::default();
        self.last_context_used = None;
        self.context_warned = false;
        // T26: usage went to zero here, so the latch follows it back to zero
        // and the next $5 of a cleared session advises again.
        self.reset_cost_latch();
        self.tool_ctx.todos.clear();
    }

    /// Compact the conversation (`/compact`, T20): ONE provider call
    /// summarizes the history, then the history is replaced by that summary
    /// plus a verbatim tail (see [`compact_tail_start`]). FAIL-CLOSED: the
    /// replacement happens only after a completed, successful response with
    /// non-empty text; any error, cancellation, or empty summary returns
    /// with history untouched.
    ///
    /// The summary request is the CURRENT history plus a final user
    /// instruction, with tools omitted entirely (no tool_use possible), on
    /// the session's own model, max_tokens, and system prompt. Cancel works
    /// like a turn: the provider stack polls the same token.
    ///
    /// After success: `last_context_used` is cleared (the estimate described
    /// the old conversation), the context advisory re-arms, session usage
    /// totals KEEP accumulating (the summary call's own usage is real spend),
    /// and todos are untouched. Saving is the caller's job, same as `/clear`.
    pub fn compact(&mut self) -> CompactOutcome {
        if self.history.is_empty() {
            return CompactOutcome::Nothing;
        }
        let summary = match self.summarize(COMPACT_INSTRUCTION) {
            Ok(s) => s,
            Err(outcome) => return outcome,
        };
        let before = self.history.len();
        self.history = compacted_history(&summary, &self.history);
        // F28: the read's lines left the model's context with the history, so
        // an approximate edit needs a fresh read; write's coarse set stays, it
        // never depended on context.
        self.tool_ctx.forget_shown();
        let after = self.history.len();
        self.last_context_used = None;
        self.context_warned = false;
        CompactOutcome::Compacted { before, after }
    }

    /// T40 auto-compaction: the same fail-closed summary call as
    /// [`Session::compact`], merged by [`auto_compacted_history`] instead.
    /// Called from the turn loop at the safe point, never by a command.
    ///
    /// `turn_start` is the index of the CURRENT turn's user prompt, which
    /// the caller captured when it pushed it. `CompactOutcome::Nothing`
    /// means the turn is too short to fold (invariant (e)); the caller
    /// advises instead and counts it against the bound.
    pub fn auto_compact(&mut self, turn_start: usize) -> AutoCompactOutcome {
        let Some(tail_start) =
            auto_compact_tail_start(&self.history, turn_start, AUTO_COMPACT_TAIL_ROUND_TRIPS)
        else {
            return AutoCompactOutcome::Nothing;
        };
        // Measured before the call, while the old history is still here.
        let before_bytes = history_bytes(&self.history);
        let folded = round_trips(&self.history[turn_start + 1..tail_start]);
        let kept = round_trips(&self.history[tail_start..]);
        // T42 P3: summarize the PRE-TAIL only. The tail survives verbatim
        // in the merged result, so sending it to the summary call buys
        // nothing and costs the whole reason this is being done. Desktop
        // experiment 5's adaptive-rejection-sampler r2 is the case: the
        // crossing was first seen at 94% of the window, and the summary
        // call, carrying full history, 400'd at 13,518 tokens against a
        // 12,288 window. The fold that would have rescued the turn was the
        // thing that could not fit.
        let summary = match self.summarize_upto(AUTO_COMPACT_INSTRUCTION, tail_start) {
            Ok(s) => s,
            Err(outcome) => return outcome.into(),
        };
        self.history = auto_compacted_history(&summary, &self.history, turn_start, tail_start);
        self.tool_ctx.forget_shown(); // F28: see compact
        // Same reset as `/compact`: the estimate described the old
        // conversation, and the advisory re-arms so a turn that fills the
        // window AGAIN can compact again, up to the bound.
        self.last_context_used = None;
        self.context_warned = false;
        AutoCompactOutcome::Compacted {
            folded,
            kept,
            before_bytes,
            after_bytes: history_bytes(&self.history),
        }
    }

    /// T40 rider: the RESUME SEAM arm of auto-compaction.
    ///
    /// Before a turn begins there is no turn to cut inside, so the in-turn
    /// rule does not apply and neither does its invariant (e): the whole
    /// restored history is exactly what should fold. This therefore uses
    /// the EXISTING `/compact` rule wholesale, and only the outcome wording
    /// is the auto path's.
    ///
    /// Resume is also the zero-waste moment to do it: no provider cache
    /// prefix is warm yet, so the one-time cost `/compact` pays to rebuild
    /// it is not paid here at all.
    pub fn auto_compact_on_resume(&mut self) -> AutoCompactOutcome {
        if self.history.is_empty() {
            return AutoCompactOutcome::Nothing;
        }
        let before_bytes = history_bytes(&self.history);
        let total = round_trips(&self.history);
        let kept = match compact_tail_start(&self.history) {
            Some(i) => round_trips(&self.history[i..]),
            None => 0,
        };
        match self.compact() {
            CompactOutcome::Compacted { .. } => AutoCompactOutcome::Compacted {
                folded: total - kept,
                kept,
                before_bytes,
                after_bytes: history_bytes(&self.history),
            },
            other => other.into(),
        }
    }

    /// The request this session would send RIGHT NOW: current history,
    /// current registry, current config. Extracted by T42 because overflow
    /// recovery rewrites history and then has to rebuild the request from
    /// it; there must be exactly one description of what a request is.
    fn chat_request(&self) -> ChatRequest {
        ChatRequest {
            model: self.cfg.model.clone(),
            max_tokens: self.cfg.max_tokens,
            system: self.cfg.system.clone(),
            thinking: self.cfg.thinking,
            // None sends nothing (provider default), exactly as before
            // config grew these knobs.
            temperature: self.cfg.temperature.map(f64::from),
            top_p: self.cfg.top_p.map(f64::from),
            messages: self.history.clone(),
            tools: self.registry.definitions(),
        }
    }

    /// T42: the ONE bounded attempt to make an over-window request fit,
    /// after the provider has already rejected it with
    /// [`CONTEXT_OVERFLOW_KIND`]. Called from the turn loop only, at most
    /// once per send, and counted against its own per-turn bound,
    /// [`MAX_OVERFLOW_RECOVERIES_PER_TURN`] (T69 1a; until then it shared
    /// auto-compaction's).
    ///
    /// Arm (a) is the ordinary fold, taken whenever the turn already holds
    /// enough round-trips (v045 R(c): whether or not auto-compaction is
    /// on; until v045 it needed auto-compaction). Arm (b) is the class
    /// the fold cannot reach at all: desktop experiment 5's gcode cells
    /// died on ROUND-TRIP ONE, where there is nothing to fold, and where
    /// even a fold would keep the oversized result verbatim in the tail. It
    /// halves the LARGEST tool result in place. Only `ToolResult` blocks
    /// are candidates: the task prompt and every assistant message are
    /// untouched (the prompt-verbatim invariant is not negotiable for a
    /// one-shot run, where the prompt is the only statement of the task).
    ///
    /// T44: arm (a) still goes FIRST, because a fold that works is both
    /// cheaper than elision and lossless, but it no longer returns on the
    /// mere fact of having folded. Desktop experiment 6 measured arm (a)
    /// firing three times after an advisory fold had already taken the same
    /// turn: one foldable round-trip was left, folding it freed nothing
    /// (+95 / 0 / -62 bytes), and reporting `Compacted` for that preempted
    /// arm (b), which is the only arm that can touch the retained tail and
    /// which survived both times it actually ran. So the `Compacted`
    /// outcome is now GATED on the bytes it already carries, and a fold
    /// that freed too little says so and falls through.
    ///
    /// Foldability is decided BEFORE anything is announced, the same
    /// discipline as the advisory site, so the turn never says it is
    /// compacting and then does something else instead.
    ///
    /// FAIL-OPEN, matching T40: every failure in here returns
    /// [`OverflowRecovery::None`] and the caller propagates the ORIGINAL
    /// provider error, never one this path invented.
    fn recover_from_context_overflow(
        &mut self,
        turn_start: usize,
        ui: &mut dyn FnMut(AgentEvent),
    ) -> OverflowRecovery {
        // T44: set when arm (a) folded but freed too little to return on, so
        // the history HAS been rewritten by the time arm (b) speaks.
        let mut folded_first = false;
        // The send site's history is COMPLETE (results appended, request
        // already built), which is what `auto_compact` will operate on, so
        // the plain predicate applies here and not the `will_fold`
        // lookahead the advisory site needs.
        //
        // v045 R(c): no longer gated on `cfg.auto_compact`. The server has
        // refused the request, so this is the overflow path, not the
        // proactive one: an interactive turn (auto_compact off by default)
        // folds here too. The 80% crossing is untouched and still advises.
        if auto_compact_folds(self.history.len(), turn_start, AUTO_COMPACT_TAIL_ROUND_TRIPS) {
            ui(AgentEvent::Notice(OVERFLOW_COMPACT_NOTICE.into()));
            match self.auto_compact(turn_start) {
                AutoCompactOutcome::Compacted {
                    folded,
                    kept,
                    before_bytes,
                    after_bytes,
                } => {
                    ui(AgentEvent::Notice(auto_compacted_notice_text(
                        folded,
                        kept,
                        before_bytes,
                        after_bytes,
                    )));
                    if overflow_fold_freed_enough(before_bytes, after_bytes) {
                        return OverflowRecovery::Compacted;
                    }
                    // Said out loud before anything else happens, the same
                    // discipline as every other arm here: the fold is
                    // already applied and reported, and this names what it
                    // did not achieve and what is being tried instead.
                    ui(AgentEvent::Notice(OVERFLOW_FALLTHROUGH_NOTICE.into()));
                    folded_first = true;
                }
                // The user interrupted the summary call. Do not start a
                // second recovery on top of an interrupt; the caller's
                // cancel check lands the turn.
                AutoCompactOutcome::Cancelled => return OverflowRecovery::None,
                // Said out loud, then arm (b) tries the other thing. The
                // request that provoked all this is still too big, so
                // staying silent and giving up would be the worst answer.
                AutoCompactOutcome::Failed(reason) => {
                    ui(AgentEvent::Notice(format!(
                        "auto-compact failed ({reason}); continuing without compacting"
                    )));
                }
                AutoCompactOutcome::Nothing => {}
            }
        }
        match halve_largest_tool_result(&mut self.history) {
            Some((before, after)) => {
                // F29: the largest result may be a read whose middle just
                // left the model's context; the compaction precedent.
                self.tool_ctx.forget_shown();
                ui(AgentEvent::Notice(OVERFLOW_ELIDE_NOTICE.into()));
                ui(AgentEvent::Notice(format!(
                    "truncated the largest tool result: {before} -> {after} chars"
                )));
                OverflowRecovery::Elided {
                    folded: folded_first,
                }
            }
            // FAIL-OPEN, unchanged by T44 even after a fall-through: the
            // original provider error propagates and no retry is sent. An
            // insufficient fold that reached here STAYS applied, exactly as
            // the `Failed` path has always left whatever it did behind;
            // folding history is valid either way, it just did not help.
            None => OverflowRecovery::None,
        }
    }

    /// v045 P: the PRE-SEND size check, run immediately before a turn
    /// request, a recovery's retry and each design-B retry go out.
    ///
    /// Acts only with a window and an estimate (`last_context_used` is
    /// None on a session's first request and after any fold, and then this
    /// does nothing). The estimate is [`presend_estimate`]: the previous
    /// response's usage plus the pending messages, dense characters
    /// weighted; for text with none it is today's chars/4 estimate. When it
    /// reaches the window ([`presend_acts`], margin 0) the check does what a
    /// rejection would have made recovery do, before the server has to say
    /// so: fold once if the turn can fold and the recovery bound allows
    /// (R(c): whatever `auto_compact` says), else halve the largest tool
    /// result; then it estimates again.
    ///
    /// Bounds: at most [`MAX_PRESEND_ACTIONS_PER_SEND`] actions, of which at
    /// most one is a fold; the fold counts against
    /// [`MAX_PRESEND_FOLDS_PER_TURN`], its own per-turn bound, and never
    /// against the overflow recoveries, so it does not unlock design A.
    /// Stops on fit, on cancel, at the elision floor or with nothing to
    /// fold. It never refuses to send.
    ///
    /// After its fold `last_context_used` is None, so the rest of the loop
    /// runs on P's own base: the old base, less a chars/4 credit for what
    /// the fold removed, plus the summary's output tokens and the resume
    /// line. `last_context_used` itself and the crossing test are not
    /// touched.
    ///
    /// Returns true when the turn was interrupted (the caller lands it).
    /// Notices go to `ui` only; nothing here enters history except the
    /// fold's and the halvings' own, existing rewrites.
    fn presend_check(
        &mut self,
        turn_start: &mut usize,
        presend_folds: &mut u32,
        round_trips_since_fold: &mut Option<usize>,
        ui: &mut dyn FnMut(AgentEvent),
    ) -> bool {
        if !self.presend_enabled {
            return false;
        }
        let Some(window) = self.cfg.context_window else {
            return false;
        };
        let Some(mut base) = self.last_context_used else {
            return false;
        };
        let mut freed_old: u64 = 0;
        let mut fold_tried = false;
        for k in 1..=MAX_PRESEND_ACTIONS_PER_SEND {
            if self.cancel.is_set() {
                return true;
            }
            let est = base
                .saturating_add(presend_pending_estimate(&self.history))
                .saturating_sub(freed_old / CHARS_PER_TOKEN_ESTIMATE);
            if !presend_acts(est, window) {
                return false;
            }
            if !fold_tried
                && *presend_folds < MAX_PRESEND_FOLDS_PER_TURN
                && auto_compact_folds(self.history.len(), *turn_start, AUTO_COMPACT_TAIL_ROUND_TRIPS)
            {
                fold_tried = true;
                ui(AgentEvent::Notice(presend_fold_notice_text(est, window, k)));
                let before_chars = content_chars(&self.history);
                let out_before = self.session_usage.output_tokens;
                match self.auto_compact(*turn_start) {
                    AutoCompactOutcome::Compacted {
                        folded,
                        kept,
                        before_bytes,
                        after_bytes,
                    } => {
                        *presend_folds += 1;
                        *turn_start = 0;
                        *round_trips_since_fold = Some(0);
                        ui(AgentEvent::Notice(auto_compacted_notice_text(
                            folded,
                            kept,
                            before_bytes,
                            after_bytes,
                        )));
                        // [prompt, summary, resume, tail]: what is no longer
                        // there is everything but the prompt and the tail.
                        let summary_chars = content_chars(&self.history[1..2]);
                        let resume_chars = content_chars(&self.history[2..3]);
                        let kept_chars = content_chars(&self.history)
                            .saturating_sub(summary_chars)
                            .saturating_sub(resume_chars);
                        let removed = before_chars.saturating_sub(kept_chars);
                        let summary_tokens = match (out_before, self.session_usage.output_tokens) {
                            (b, Some(a)) if a > b.unwrap_or(0) => a - b.unwrap_or(0),
                            _ => summary_chars / CHARS_PER_TOKEN_ESTIMATE,
                        };
                        base = base
                            .saturating_sub(removed / CHARS_PER_TOKEN_ESTIMATE)
                            .saturating_add(summary_tokens)
                            .saturating_add(resume_chars / CHARS_PER_TOKEN_ESTIMATE);
                        freed_old = 0;
                    }
                    // A summary call was spent and failed: it counts, as a
                    // failed proactive fold does, and the loop halves next.
                    AutoCompactOutcome::Failed(reason) => {
                        *presend_folds += 1;
                        ui(AgentEvent::Notice(format!(
                            "auto-compact failed ({reason}); continuing without compacting"
                        )));
                    }
                    AutoCompactOutcome::Nothing => {}
                    AutoCompactOutcome::Cancelled => return true,
                }
                continue;
            }
            let pending_from = pending_start(&self.history);
            match halve_largest_tool_result_at(&mut self.history) {
                Some((mi, before, after)) => {
                    // F29, as in arm (b).
                    self.tool_ctx.forget_shown();
                    if mi < pending_from {
                        freed_old = freed_old.saturating_add(before.saturating_sub(after));
                    }
                    ui(AgentEvent::Notice(presend_halve_notice_text(
                        est, window, before, after, k,
                    )));
                }
                None => return false,
            }
        }
        false
    }

    /// The summary provider call shared by `/compact` (T20) and T40
    /// auto-compaction. ONE call: the current history plus `instruction` as
    /// a final user message, tools omitted entirely (no `tool_use`
    /// possible), on the session's own model, `max_tokens`, and system
    /// prompt. Cancel works like a turn: the provider stack polls the same
    /// token.
    ///
    /// FAIL-CLOSED: every `Err` arm carries the outcome the caller returns
    /// unchanged, and no arm touches history: the replacement is the
    /// caller's job, and only after a completed, non-empty summary.
    fn summarize(&mut self, instruction: &str) -> Result<String, CompactOutcome> {
        self.summarize_upto(instruction, self.history.len())
    }

    /// [`Session::summarize`] over `history[..upto]` only.
    ///
    /// T42 P3 exists for the one caller that needs it: T40 auto-compaction,
    /// whose result KEEPS the tail verbatim and therefore does not need the
    /// tail described to it. `/compact` is fail-closed and discards
    /// everything but the summary, so it must keep passing the whole
    /// history and does (`upto == history.len()`).
    ///
    /// Alternation stays safe at either bound. `auto_compact_tail_start`
    /// cuts on a pair boundary, so `history[..tail_start]` ends with the
    /// user message answering the previous response, and the instruction
    /// joins THAT message rather than opening a second consecutive user
    /// one. Pinned by test, not by this paragraph.
    fn summarize_upto(
        &mut self,
        instruction: &str,
        upto: usize,
    ) -> Result<String, CompactOutcome> {
        // Alternation-safe instruction: history normally ends with an
        // assistant message and the instruction is a new user message; when
        // it already ends with a user message (dangling prompt after a
        // provider-error turn, or the pre-tail cut above), the instruction
        // joins that message as an extra text block instead. The Anthropic
        // wire rejects two consecutive user messages.
        let mut messages = self.history[..upto.min(self.history.len())].to_vec();
        let instruction = ContentBlock::Text {
            text: instruction.to_string(),
        };
        match messages.last_mut() {
            Some(m) if m.role == Role::User => m.content.push(instruction),
            _ => messages.push(RequestMessage {
                role: Role::User,
                content: vec![instruction],
            }),
        }
        let req = ChatRequest {
            model: self.cfg.model.clone(),
            max_tokens: self.cfg.max_tokens,
            system: self.cfg.system.clone(),
            thinking: self.cfg.thinking,
            temperature: self.cfg.temperature.map(f64::from),
            top_p: self.cfg.top_p.map(f64::from),
            messages,
            tools: Vec::new(),
        };
        // Deltas are dropped: the summary is bookkeeping, not conversation,
        // and the notice reports the outcome when the call lands.
        let result = self.provider.stream(&req, &mut |_| {}, &self.cancel);
        if self.cancel.is_set() {
            // Interrupted like a turn. A partial that did arrive still cost
            // real tokens, so its usage is recorded; history stays put.
            if let Ok(msg) = &result {
                self.accrue_usage(&msg.usage);
            }
            return Err(CompactOutcome::Cancelled);
        }
        let msg = match result {
            Ok(m) => m,
            Err(e) => return Err(CompactOutcome::Failed(e.to_string())),
        };
        self.accrue_usage(&msg.usage);
        // Concatenated Text blocks only; Thinking blocks are ignored.
        let summary = msg
            .content
            .iter()
            .filter_map(|b| match b {
                ContentBlock::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
        let summary = summary.trim();
        if summary.is_empty() {
            return Err(CompactOutcome::Failed(
                "the model returned an empty summary".into(),
            ));
        }
        Ok(summary.to_string())
    }

    /// Flip adaptive thinking for THIS session (`/thinking`); the config
    /// default is untouched.
    pub fn set_thinking(&mut self, on: bool) {
        self.cfg.thinking = on;
    }

    /// The advisory CONDITION, with no side effect: `(used, window)` when
    /// the latch is open and either arm crosses first - `used >= 80%` of
    /// the window, or the remaining window smaller than `max_tokens`, so
    /// the next response may not fit - and `None` below threshold, when
    /// already warned, or without a window/estimate (no configured
    /// `context_window` means no advisory can fire, as before).
    ///
    /// Split from the latch by T40 rider 2. Consuming the latch at the
    /// moment of DETECTION was wrong under auto-compaction: a crossing that
    /// arrives before the turn has enough round-trips to fold is not yet
    /// actionable, and burning the once-per-session latch on it locked
    /// auto-compaction out of that session entirely. Detection and
    /// consumption are now separate decisions, and the caller makes the
    /// second one.
    ///
    /// The three consumers are the turn loop (after each response, and once
    /// more at turn end for F2), the resume seams via
    /// [`Session::resume_seam_context_action`], and the tests. The latch is
    /// shared across them, so a resume-time advisory suppresses the
    /// turn-loop one and vice versa, and every existing re-arm point
    /// (provider switch, `/clear`, seed load, `/compact`) resets it.
    pub fn context_crossing(&self) -> Option<(u64, u64)> {
        self.crossing_at(self.last_context_used?)
    }

    /// T42 P2: [`Session::context_crossing`] with this round-trip's PENDING
    /// additions folded in, for the pre-send check.
    ///
    /// `last_context_used` comes from the previous response's reported
    /// usage, so it describes the conversation as it was BEFORE the tool
    /// results now sitting in history. That staleness is what desktop
    /// experiment 5 measured as the dominant remaining failure class: a
    /// single large result can take a request from 2.9k to 13.4k tokens
    /// without the estimate moving at all. Adding chars/4 of what has been
    /// appended since is the cheap part of the answer.
    ///
    /// HONEST ABOUT WHAT IT IS: four chars per token is an AVERAGE over
    /// ordinary prose and code, and dense content defeats it badly. The
    /// gcode cells measured ~1.2 chars/token, where this estimate
    /// understates by more than 3x and would still have missed the
    /// crossing. The divisor is deliberately NOT tuned to that sample:
    /// tuning to the worst case would make every ordinary turn compact
    /// early, and the real backstop for what this misses is T42 P1, which
    /// recovers after the server rejects the request rather than trying to
    /// predict it. This check exists to catch the ordinary large result in
    /// time to fold it cheaply, not to be right about every one.
    ///
    /// `None` when there is no estimate to add to, exactly as before.
    pub fn pending_context_crossing(&self) -> Option<(u64, u64)> {
        let used = self.last_context_used?;
        self.crossing_at(used.saturating_add(pending_input_estimate(&self.history)))
    }

    /// The shared threshold arithmetic behind both crossing tests: `used`
    /// at or past 80% of the window, or too little window left for one
    /// full response. The LATCH is checked here too, which is what makes
    /// the two sites one speaker: whichever fires first closes it.
    ///
    /// "One full response" is `max_tokens`, capped for a model that is
    /// not a reasoning model at a quarter of the window (T69 C2, see
    /// [`RESPONSE_RESERVE_WINDOW_DIVISOR`]).
    fn crossing_at(&self, used: u64) -> Option<(u64, u64)> {
        if self.context_warned {
            return None;
        }
        let window = self.cfg.context_window?;
        let eighty = u128::from(used) * 5 >= u128::from(window) * 4;
        let reserve = response_reserve(&self.cfg.model, self.cfg.max_tokens, window);
        let tight = window.saturating_sub(used) < reserve;
        if !(eighty || tight) {
            return None;
        }
        Some((used, window))
    }

    /// The mid-session cost advisory (T26). Fires when the session estimate
    /// crosses a NEW multiple of `cost_advisory_step_usd` ($5, $10, $15, ...
    /// at the default step), and moves the latch to that multiple. `None`
    /// below the next multiple, when the step is `0` (disabled), and
    /// whenever no estimate can be computed at all: an unpriced, keyless, or
    /// local selection never sees this, because it has no `cost_rates`.
    ///
    /// The estimate itself is the same number `/status` shows, through the
    /// same [`crate::cost::CostRates`] gate; this method only decides when
    /// to say it unprompted. A jump that clears several multiples at once
    /// advises ONCE at the highest (the motivating incident was a single
    /// agentic turn that ran to roughly $26 unnoticed, and five lines in a
    /// row would have been worse than one).
    ///
    /// Because the latch only ever moves forward, calling this more than
    /// once for the same spend is harmless. That is what lets every point
    /// where usage accrues be covered without coordinating them: the turn
    /// loop after each response, the interrupted-turn landing, and the
    /// command layer after `/compact`'s own summary call.
    pub fn cost_advisory(&mut self) -> Option<String> {
        let step = self.cfg.cost_advisory_step_usd;
        let estimate = self.cfg.cost_rates.as_ref()?.estimate(&self.session_usage)?;
        let crossed = crate::cost::advisory_crossing(estimate, step, self.cost_latch)?;
        self.cost_latch = crossed;
        Some(crate::cost::advisory_message(crossed, step, estimate))
    }

    /// Re-latch to the spend already on the books, so nothing already spent
    /// can advise. The between-turns seams call this wherever the usage
    /// totals or the rates change under the session (see `cost_latch`).
    fn reset_cost_latch(&mut self) {
        self.cost_latch = cost_latch_for(&self.cfg, &self.session_usage);
    }

    /// Record provider-reported spend. THE accrual point: every response
    /// that costs money lands here, so the cost advisory's coverage argument
    /// is one grep, not four. Emitting the advisory is the caller's job,
    /// because only the caller knows whether it has a UI sink to emit into.
    fn accrue_usage(&mut self, usage: &Usage) {
        self.session_usage.add(usage);
    }

    /// The "response truncated" notice. Shared by the plain MaxTokens stop
    /// and the T13 F10 case where one response BOTH assembled tool calls and
    /// hit the limit: there the neutral stop reason is ToolUse (the calls
    /// must still run) and the truncation arrives in `stop_details`, so the
    /// user hears about it either way. Wording is identical in both, and
    /// identical to the pre-T13 strings. A reply that is all reasoning and
    /// no answer (T66 P2) gets its own shape, so a thinking model's user
    /// learns the reasoning ate the budget; the other two are unchanged.
    fn truncation_notice(&self, content: &[ContentBlock], output_tokens: Option<u64>) -> String {
        // Near the configured window, max_tokens is the symptom, overflow
        // the likely cause. Providers stay faithful wire mappers; this
        // heuristic lives here. Without a window (or without usage) the
        // wording is EXACTLY the old string.
        let near_window = match (self.cfg.context_window, self.last_context_used) {
            (Some(window), Some(used)) => used + u64::from(self.cfg.max_tokens) >= window,
            _ => false,
        };
        if near_window {
            let used = self.last_context_used.unwrap_or(0);
            let window = self.cfg.context_window.unwrap_or(0);
            format!(
                "response truncated: max_tokens reached near the context window (~{used} of {window} tokens) — likely context overflow; consider starting a new session"
            )
        } else if let Some(t) = reasoning_only_tokens(content, output_tokens) {
            format!(
                "response truncated: max_tokens ({}, {}) reached while the model was still thinking (~{t} tokens of reasoning, no answer yet); raise max_tokens in config.json (on an OpenAI-compatible server a reasoning model wants half the context window, 4096 to 16384; doctor says the figure)",
                self.cfg.max_tokens,
                self.max_tokens_source_label()
            )
        } else {
            // T16: name the limit and where it came from, so the fix is
            // findable without guessing which config knob applied.
            format!(
                "response truncated: max_tokens ({}, {}) reached; raise max_tokens in config.json",
                self.cfg.max_tokens,
                self.max_tokens_source_label()
            )
        }
    }

    /// Where `max_tokens` came from, as the truncation notice and `/status`
    /// both say it (T66 P2): `from profile "p"` or `from config`.
    pub fn max_tokens_source_label(&self) -> String {
        match &self.cfg.max_tokens_source {
            Some(p) => format!("from profile {p:?}"),
            None => "from config".into(),
        }
    }

    // `/status` getters: read-only session facts, no key material anywhere.
    pub fn model(&self) -> &str {
        &self.cfg.model
    }
    pub fn thinking(&self) -> bool {
        self.cfg.thinking
    }
    pub fn max_tokens(&self) -> u32 {
        self.cfg.max_tokens
    }
    pub fn context_window(&self) -> Option<u64> {
        self.cfg.context_window
    }
    pub fn last_context_used(&self) -> Option<u64> {
        self.last_context_used
    }
    pub fn session_usage(&self) -> Usage {
        self.session_usage
    }

    /// Run one user turn to completion (which may involve many provider
    /// round-trips for tool use). Tool failures feed back to the model;
    /// only provider-level failures return `Err`.
    ///
    /// INVARIANT (F7): the CALLER clears the cancel token at submission
    /// time — the component that serializes input (the TUI render thread's
    /// Submit arm; the plain REPL right after `read_input`). `turn` itself
    /// never clears it: a clear here would race an Esc/Ctrl+C that landed
    /// between submission and turn entry and silently drop the interrupt.
    pub fn turn(
        &mut self,
        user_input: &str,
        ui: &mut dyn FnMut(AgentEvent),
    ) -> Result<(), AgentError> {
        self.saved_at_turn_end = false;
        // nudge-copy-p1: the nudge names only THIS turn's saved-beside copies.
        self.tool_ctx.clear_saved_beside();
        self.history.push(RequestMessage {
            role: Role::User,
            content: vec![ContentBlock::Text {
                text: user_input.to_string(),
            }],
        });
        // U1: the unattended nudge quotes this turn's prompt. Held here, not
        // read back from history, so no compaction can reach it.
        let turn_prompt = user_input;
        // memory-guard-p1: a request to remember or forget that saves nothing.
        self.tool_ctx.memory_open = self.registry.memory && crate::memory::asks_for_memory(user_input);
        let mut save_nudged = false;
        // T40: where this turn's prompt sits. Auto-compaction keeps exactly
        // this message verbatim and folds what follows, so the index is
        // captured at the one moment it is unambiguous.
        //
        // It MOVES when a compaction rewrites history, which is why it is
        // `mut`; the safe point below is the only writer. `auto_compact_on
        // _resume` needs no such care: it runs before this push, so nothing
        // it does can invalidate an index captured here.
        let mut turn_start = self.history.len() - 1;

        let mut turn_usage = Usage::default();
        let mut iterations: u32 = 0;
        let mut last_fingerprint = String::new();
        let mut repeat_count: u32 = 0;
        // T4 guard state (all per-turn).
        let mut fingerprint_window: Vec<String> = Vec::new();
        let mut consecutive_failed_batches: u32 = 0;
        let mut consecutive_empty: u32 = 0;
        let mut nudges: u32 = 0;
        // T31 (H1): the last DISPATCHED prose call, so a byte-identical
        // repeat is answered instead of executed again.
        let mut prose_guard = recover::ProseRepeatGuard::default();
        // T35 (D2): did ANY tool run at any point this turn, structured or
        // recovered from prose? A turn that promised work is only suspect
        // when it never actually did any.
        let mut any_tool_dispatched = false;
        // T61 (Ruling 1): did this turn CHANGE something, structured or
        // recovered from prose? The narrowed trigger: a turn that changed a
        // file and then asserted is the completion-claim shape and is told
        // to prove it, while a read-only answer is left alone, so a plain
        // question keeps costing one request and one answer.
        //
        // Dogfood fixes p2 (P4, 2026-12-08): only a SUCCESSFUL write, edit
        // or spreadsheet call (`Registry::writes_file`, the T46 approval
        // site `Registry`) counts. Until then any call with an approval
        // site counted, bash included, whether or not it succeeded. In the
        // v0.45.8 dogfood, read-only answers that had used bash to look
        // (grep, python3 summing a PDF's text) were nudged after a complete
        // answer and spent 6-8 minutes re-checking (sessA task 1: three
        // more folds; two1a/b). The cost: a task whose only change goes
        // through bash (sed -i, a compiler, mv) and then claims it is done
        // is no longer nudged unless it ends on a question; the eval in the
        // p2 report names those cells. A failed or refused write changed
        // nothing and does not count either.
        let mut any_file_written = false;
        // T36: per-turn futile-call state. The map is fingerprint ->
        // hash of the result the model last saw for it; the counter is
        // how many dispatches this turn returned a byte-identical result
        // to one already in context. The counter NEVER resets within the
        // turn (see FUTILE_NOTICE_THRESHOLD).
        let mut futile_results: std::collections::HashMap<String, u64> =
            std::collections::HashMap::new();
        let mut futile_count: u32 = 0;
        let mut futile_notice_sent = false;
        // T64 P1b (F11): the same counter, fed by a second guard keyed on
        // the RESULT alone, so a one-character change to the input cannot
        // evade it. The two tallies always sum to `futile_count` and exist
        // only so the UI notices can say which guard fired.
        let mut futile_by_input: u32 = 0;
        let mut futile_by_result: u32 = 0;
        let mut last_result_hash: Option<u64> = None;
        let mut result_streak: u32 = 0;
        // T64 P4b (Ruling T64-29): the FAILURE chain, beside the result
        // chain above. Consecutive failed calls whose result equals the
        // previous failed call's; ANY successful call clears it. It exists
        // because the result chain passes a differing failure over, which on
        // its own would mean a run of identical failures could never start a
        // chain once anything had succeeded.
        let mut last_error_hash: Option<u64> = None;
        let mut error_streak: u32 = 0;
        // T40 per-turn auto-compaction state: the crossing waiting to be
        // acted on at the next safe point, and how many compactions this
        // turn has already spent against MAX_AUTO_COMPACTIONS_PER_TURN.
        //
        // T44: the latch carries the crossing's MEASURED `(used, window)`
        // rather than a bare flag, because the announcement moved to the
        // safe point and has to be able to state the figures the decision
        // was made on. See the safe point below for why it moved.
        let mut compact_pending: Option<(u64, u64)> = None;
        let mut auto_compactions: u32 = 0;
        // T69 1a: the T42 overflow recoveries this turn has spent against
        // MAX_OVERFLOW_RECOVERIES_PER_TURN. Separate from the count above:
        // proactive folds no longer use up the recovery.
        let mut overflow_recoveries: u32 = 0;
        // v045 P: pre-send folds this turn, against
        // MAX_PRESEND_FOLDS_PER_TURN. Never added to the count above.
        let mut presend_folds: u32 = 0;
        // v044 X (design A): folds made past MAX_AUTO_COMPACTIONS_PER_TURN
        // after this turn's first overflow, against
        // MAX_POST_OVERFLOW_FOLDS_PER_TURN.
        let mut post_overflow_folds: u32 = 0;
        // T69 (C1): round trips completed since this turn's last fold,
        // proactive or recovery; `None` until the turn folds. A proactive
        // fold waits for [`fold_margin_met`]. The recovery does not.
        let mut round_trips_since_fold: Option<usize> = None;
        // F2 (v0.29.1): a crossing arrived that nothing could act on yet.
        // Rider 2 was right that it must not CONSUME the latch; it was
        // wrong to let the turn end without ever saying so. Cleared as soon
        // as any arm speaks about a crossing.
        let mut crossing_unspoken = false;

        loop {
            iterations += 1;
            if iterations > self.cfg.max_iterations {
                ui(AgentEvent::Notice(format!(
                    "stopped: reached the {}-iteration limit for a single turn",
                    self.cfg.max_iterations
                )));
                break;
            }

            // T42 P2 PRE-SEND CHECK, immediately before the safe point so a
            // crossing found here is acted on by it in this same iteration.
            //
            // The post-response check below reads only the last response's
            // reported usage, which is one round-trip stale by nature: the
            // tool results now sitting in history are invisible to it. This
            // adds a chars/4 estimate of exactly those, so an ordinary large
            // result is folded while folding is still cheap.
            //
            // Same thresholds, same latch, same three outcomes as the
            // post-response site. The shared latch is what keeps ONE
            // crossing to ONE speaker: whichever site fires first closes it
            // and the other says nothing.
            if let Some((used, window)) = self.pending_context_crossing() {
                // v044 X (design A): past the three-fold bound a crossing
                // still folds once this turn has overflowed.
                let at_bound =
                    !fold_allowed(auto_compactions, overflow_recoveries, post_overflow_folds);
                if !self.cfg.auto_compact || at_bound {
                    self.context_warned = true;
                    crossing_unspoken = false;
                    ui(AgentEvent::Notice(context_advisory_text(used, window)));
                } else if !fold_margin_met(round_trips_since_fold) {
                    // T69 (C1): too soon after this turn's last fold. The
                    // third outcome, as below: nothing said, nothing spent.
                    crossing_unspoken = true;
                } else if auto_compact_folds(
                    // History is COMPLETE here (results appended), which is
                    // what the safe point will fold, so this is the plain
                    // predicate and not the post-response site's lookahead.
                    self.history.len(),
                    turn_start,
                    AUTO_COMPACT_TAIL_ROUND_TRIPS,
                ) {
                    self.context_warned = true;
                    crossing_unspoken = false;
                    // T44: decided here, ANNOUNCED at the safe point below,
                    // which for this site is a few lines away in the same
                    // iteration.
                    compact_pending = Some((used, window));
                } else {
                    // Crossed, nothing can act on it yet: consume nothing,
                    // say nothing, remember it for the F2 end-of-turn report.
                    crossing_unspoken = true;
                }
            }

            // T40 SAFE POINT. Not at the advisory site: that fires right
            // after a response whose `tool_use` blocks are still unanswered,
            // and cutting there would strand them. Here, the previous
            // round-trip's results are appended and this request is not yet
            // built, so history is a clean run of completed pairs.
            //
            // T44: the ANNOUNCEMENT is here too, immediately before the fold
            // it describes, carrying the values measured at the crossing.
            // The decision still belongs to the site above (foldability is
            // tested there so a turn never announces a fold it then cannot
            // perform), but saying it there left one gap the rider's comment
            // does not cover: a turn that ENDS between the two. Desktop
            // experiment 6's `build-cython-ext/run2` is that cell, reading
            // `started=1 completed=0` because the model answered with plain
            // text, the turn ended, and a one-shot `-p` run has no later
            // turn in which to reach this point. Announcing here makes
            // announcements equal folds attempted BY CONSTRUCTION, and a
            // turn that ends holding a pending crossing now says nothing
            // rather than something false.
            if let Some((used, window)) = compact_pending.take() {
                // v044 X (design A): which bound this fold is spent against.
                // Below MAX_AUTO_COMPACTIONS_PER_TURN it is the ordinary
                // fold, announced and counted exactly as before.
                let post_overflow = auto_compactions >= MAX_AUTO_COMPACTIONS_PER_TURN;
                if post_overflow {
                    post_overflow_folds += 1;
                    ui(AgentEvent::Notice(post_overflow_fold_notice_text(used, window)));
                } else {
                    ui(AgentEvent::Notice(auto_compact_notice_text(used, window)));
                }
                match self.auto_compact(turn_start) {
                    AutoCompactOutcome::Compacted {
                        folded,
                        kept,
                        before_bytes,
                        after_bytes,
                    } => {
                        if !post_overflow {
                            auto_compactions += 1;
                        }
                        round_trips_since_fold = Some(0);
                        // The fold rewrote history as [prompt, summary,
                        // resume, tail], so this turn's prompt is at 0 now.
                        // Leaving the captured index here made a SECOND
                        // compaction in the same turn keep whatever had
                        // moved into it (a tool_result) as "the prompt",
                        // drop the real prompt, and open history with an
                        // orphan tool_result: a 400 on both wires, written
                        // to the session file by the P2 saves. Only
                        // reachable when the turn did not start at the top
                        // of history, which is every resumed or later REPL
                        // turn.
                        turn_start = 0;
                        ui(AgentEvent::Notice(auto_compacted_notice_text(
                            folded,
                            kept,
                            before_bytes,
                            after_bytes,
                        )));
                    }
                    // Invariant (e). Since the rider, the advisory site
                    // tests foldability BEFORE announcing, so reaching this
                    // arm means the history stopped being whole pairs after
                    // the flag was set (a PauseTurn append). Rare, and still
                    // fail-closed: advise, count it, never spin.
                    AutoCompactOutcome::Nothing => {
                        if !post_overflow {
                            auto_compactions += 1;
                        }
                        if let (Some(used), Some(window)) =
                            (self.last_context_used, self.cfg.context_window)
                        {
                            ui(AgentEvent::Notice(context_advisory_text(used, window)));
                        }
                    }
                    // The summary call failed. The latch stays SET, so this
                    // cannot retry inside the turn; the request goes out on
                    // the uncompacted history, which may 400.
                    AutoCompactOutcome::Failed(reason) => {
                        if !post_overflow {
                            auto_compactions += 1;
                        }
                        ui(AgentEvent::Notice(format!(
                            "auto-compact failed ({reason}); continuing without compacting"
                        )));
                    }
                    AutoCompactOutcome::Cancelled => {
                        ui(AgentEvent::Notice("turn interrupted".into()));
                        break;
                    }
                }
            }

            // T40 P2: the file on disk is current before every request goes
            // out. One site covers every path that loops back here: the
            // tool-results append, all of the recovery nudges, and a
            // just-completed auto-compaction. Combined with the write after
            // each assistant append below, a SIGKILL costs at most the one
            // request that was in flight.
            //
            // v045 P: the pre-send size check first, so the file on disk
            // describes what is actually sent.
            if self.presend_check(
                &mut turn_start,
                &mut presend_folds,
                &mut round_trips_since_fold,
                ui,
            ) {
                ui(AgentEvent::Notice("turn interrupted".into()));
                break;
            }
            self.persist_now(ui);

            let req = self.chat_request();
            // T69 1c: a kept-call notice from the provider is shown like
            // any other and also goes into the session file, below.
            let mut kept: Vec<String> = Vec::new();
            let mut result = self.provider.stream(
                &req,
                &mut |ev| {
                    note_kept_calls(&ev, &mut kept);
                    ui(stream_event_to_agent(ev))
                },
                &self.cancel,
            );
            // T42 OVERFLOW RECOVERY. The provider has already said this
            // request does not fit its window, which before T42 was simply
            // terminal: three of desktop experiment 5's five CTX deaths
            // never saw a crossing at all, because the estimate is one
            // round-trip stale and a single large tool result appended
            // client-side is invisible to it. Recover once, then retry once
            // (v044 X: then the bounded elision loop below).
            //
            // Not on an interrupted send (the cancel arm below owns that),
            // and never past its own per-turn bound (T69 1a). Before T69
            // this read auto-compaction's counter, and three proactive
            // folds left an overflow with nothing to act on it.
            if !self.cancel.is_set() && is_context_overflow(&result) {
                // v044 X (design B): whether the bounded elision loop below
                // may look at the result. Set after a recovery's retry, and
                // when the recovery bound is spent (arm (b) alone, no fold).
                let mut elide_on_rejection = false;
                if overflow_recoveries >= MAX_OVERFLOW_RECOVERIES_PER_TURN {
                    elide_on_rejection = true;
                } else {
                    match self.recover_from_context_overflow(turn_start, ui) {
                        // FAIL-OPEN as before: recovery found nothing to fold
                        // and nothing above the floor, so neither would the
                        // loop below. The original error propagates.
                        OverflowRecovery::None => {}
                        outcome => {
                            overflow_recoveries += 1;
                            if matches!(
                                outcome,
                                OverflowRecovery::Compacted
                                    | OverflowRecovery::Elided { folded: true }
                            ) {
                                // Same reset as the safe point's Compacted arm,
                                // and for the same reason (F1): the fold moved
                                // this turn's prompt to index 0. T44's
                                // fall-through folded too, so it owes the reset
                                // even though what it REPORTS is the elision.
                                turn_start = 0;
                                // T69 (C1): a recovery fold starts the margin
                                // for the next proactive fold as well.
                                round_trips_since_fold = Some(0);
                            }
                            // The pre-send save above ran against the history
                            // recovery has just rewritten, so it is stale. This
                            // retry IS a request going out, and T40 P2's rule is
                            // that the file on disk is current before every one
                            // of them.
                            //
                            // v045 P: the retry is checked before it goes
                            // out too. Interrupted: no retry; the cancel arm
                            // below lands the turn.
                            if !self.presend_check(
                                &mut turn_start,
                                &mut presend_folds,
                                &mut round_trips_since_fold,
                                ui,
                            ) {
                                self.persist_now(ui);
                                let retry = self.chat_request();
                                result = self.provider.stream(
                                    &retry,
                                    &mut |ev| {
                                        note_kept_calls(&ev, &mut kept);
                                        ui(stream_event_to_agent(ev))
                                    },
                                    &self.cancel,
                                );
                            }
                            // v044 X (design B): a retry that is rejected
                            // again is no longer final; see the loop below.
                            elide_on_rejection = true;
                        }
                    }
                }
                // v044 X (design B). The retry above (or, with the recovery
                // bound spent, the send itself) was rejected again: halve
                // the largest tool result and retry, with no summary call.
                // Hard bound: at most MAX_RETRY_ELISIONS_PER_SEND passes,
                // the `for` range itself. Each pass also stops on an
                // interrupt, on any outcome other than a context overflow,
                // and when nothing is left above OVERFLOW_ELISION_FLOOR_CHARS;
                // whatever `result` holds then is what the turn sees, so the
                // last rejection propagates unchanged through `result?`.
                if elide_on_rejection {
                    for k in 1..=MAX_RETRY_ELISIONS_PER_SEND {
                        if self.cancel.is_set() || !is_context_overflow(&result) {
                            break;
                        }
                        let Some((before, after)) = halve_largest_tool_result(&mut self.history)
                        else {
                            break;
                        };
                        // F29, as in arm (b): the halved result may be a
                        // read whose middle just left the model's context.
                        self.tool_ctx.forget_shown();
                        ui(AgentEvent::Notice(retry_elision_notice_text(before, after, k)));
                        // v045 P: checked before this retry goes out too.
                        if self.presend_check(
                            &mut turn_start,
                            &mut presend_folds,
                            &mut round_trips_since_fold,
                            ui,
                        ) {
                            break;
                        }
                        self.persist_now(ui);
                        let retry = self.chat_request();
                        result = self.provider.stream(
                            &retry,
                            &mut |ev| {
                                note_kept_calls(&ev, &mut kept);
                                ui(stream_event_to_agent(ev))
                            },
                            &self.cancel,
                        );
                    }
                }
            }
            for line in kept {
                self.record_kept_calls(line);
            }
            if self.cancel.is_set() {
                // Interrupted. An error that raced the cancel still ends the
                // turn as an interruption — the user asked for it to stop —
                // but a REAL failure (pre-stream 401, mid-stream API error)
                // is surfaced in the notice instead of being swallowed (F5).
                self.land_interrupted(result, &mut turn_usage, ui);
                break;
            }
            let msg = match result {
                Ok(m) => m,
                Err(e) => {
                    crate::memory::guard_finish(save_nudged, true, &self.tool_ctx, ui);
                    return Err(e.into());
                }
            };
            // T69 (C1): one more round trip completed since the last fold.
            if let Some(n) = round_trips_since_fold.as_mut() {
                *n += 1;
            }
            // T66 P2: the reasoning-only notices quote it after `msg` is
            // consumed below.
            let output_tokens = msg.usage.output_tokens;

            turn_usage.add(&msg.usage);
            self.accrue_usage(&msg.usage);

            // Advisory context estimate (T3): the most recent response's
            // input+output IS the occupancy after this round-trip. One
            // round-trip stale by nature (no local tokenizer), and left
            // stale when usage isn't reported at all.
            if msg.usage.input_tokens.is_some() || msg.usage.output_tokens.is_some() {
                self.last_context_used = Some(
                    msg.usage.input_tokens.unwrap_or(0) + msg.usage.output_tokens.unwrap_or(0),
                );
            }
            // T20 advisory / T40 auto-compaction: ONE crossing, one of two
            // responses. The latch lives in the trigger, so exactly one of
            // these arms can ever speak about a given crossing.
            if let Some((used, window)) = self.context_crossing() {
                // T40 rider 2: three outcomes, and only two of them consume
                // the once-per-session latch.
                // v044 X (design A): past the three-fold bound a crossing
                // still folds once this turn has overflowed.
                let at_bound =
                    !fold_allowed(auto_compactions, overflow_recoveries, post_overflow_folds);
                if !self.cfg.auto_compact || at_bound {
                    // Nobody is going to compact this: advise, and latch, as
                    // temur always did.
                    self.context_warned = true;
                    crossing_unspoken = false;
                    ui(AgentEvent::Notice(context_advisory_text(used, window)));
                } else if !fold_margin_met(round_trips_since_fold) {
                    // T69 (C1): too soon after this turn's last fold, so
                    // the third outcome below, for the same reasons: say
                    // nothing, consume nothing, look again after the next
                    // round trip.
                    crossing_unspoken = true;
                } else if auto_compact_will_fold(
                    self.history.len(),
                    turn_start,
                    AUTO_COMPACT_TAIL_ROUND_TRIPS,
                ) {
                    // Actionable now. Foldability is decided HERE, not at the
                    // safe point, so the turn never announces a compaction it
                    // then does not perform.
                    self.context_warned = true;
                    crossing_unspoken = false;
                    // T44: decided here, ANNOUNCED at the safe point of the
                    // next iteration, which is also where the fold happens.
                    compact_pending = Some((used, window));
                } else {
                    // Crossed, but the turn has too few round-trips to fold
                    // yet. Say NOTHING here and consume NOTHING: rider 1
                    // spent the latch at this site and thereby locked
                    // auto-compaction out of the whole session, which is
                    // exactly the state the 4096-window smoke run ended in.
                    // The check repeats after the next round-trip and fires
                    // at the first foldable one. Remembered so that a turn
                    // which ENDS without ever becoming foldable still
                    // reports the crossing (F2), which is what a one-shot
                    // `-p` run gets instead of a later turn.
                    crossing_unspoken = true;
                }
            }
            // T26: the spend advisory sits beside the context one, and for
            // the same reason: an agentic turn is many round-trips, and a
            // per-USER-turn check would report the $26 only once it was
            // already spent.
            if let Some(advisory) = self.cost_advisory() {
                ui(AgentEvent::Notice(advisory));
            }

            let stop = msg.stop_reason;
            let stop_details = msg.stop_details.clone();
            // Unknown blocks must not be echoed back to the API.
            let content: Vec<ContentBlock> = msg
                .content
                .into_iter()
                .filter(|b| !matches!(b, ContentBlock::Unknown))
                .collect();

            // Empty-response guard: no tool use, no thinking, and only
            // whitespace text. One empty EndTurn finishes cleanly below;
            // this stops the loops that would otherwise resend forever.
            let is_empty = content.iter().all(|b| match b {
                ContentBlock::Text { text } => text.trim().is_empty(),
                _ => false,
            });
            if is_empty {
                consecutive_empty += 1;
                if consecutive_empty >= EMPTY_RESPONSE_LIMIT {
                    ui(AgentEvent::Notice(format!(
                        "stopped: the model returned {EMPTY_RESPONSE_LIMIT} consecutive empty responses"
                    )));
                    break;
                }
            } else {
                consecutive_empty = 0;
            }

            match stop {
                Some(StopReason::Refusal) => {
                    // T13: close every tool cell the stream opened before the
                    // refusal landed, preserving the FIFO ToolStart/ToolEnd
                    // pairing (docs/TUI.md) exactly as the interrupt path
                    // does. Unlike an interrupt, nothing is synthesized into
                    // history: the refused output is discarded below, so
                    // these calls never ran and never will. A ToolStart only
                    // fires once a tool_use block has a name, so an unnamed
                    // quirk-server block never opened a cell and gets no
                    // ToolEnd (same rule as land_interrupted).
                    for b in &content {
                        if let ContentBlock::ToolUse { name, .. } = b {
                            if !name.is_empty() {
                                ui(AgentEvent::ToolEnd {
                                    name: name.clone(),
                                    title: name.clone(),
                                    is_error: true,
                                });
                            }
                        }
                    }
                    // Discard the (partial or empty) refused output entirely;
                    // never auto-retry the same prompt.
                    let mut notice = String::from("the model refused this request");
                    if let Some(d) = stop_details {
                        if let Some(cat) = d.category {
                            notice.push_str(&format!(" (category: {cat})"));
                        }
                        if let Some(expl) = d.explanation {
                            notice.push_str(&format!(": {expl}"));
                        }
                    }
                    ui(AgentEvent::Notice(notice));
                    break;
                }
                Some(StopReason::ToolUse) => {
                    // T13 F10: a response can both assemble tool calls and
                    // hit max_tokens. The calls still run (they are what the
                    // model asked for), and the truncation is still reported,
                    // BEFORE the tools, so the notice reads in the order the
                    // events happened.
                    if stop_details.as_ref().is_some_and(|d| d.kind == "max_tokens") {
                        ui(AgentEvent::Notice(self.truncation_notice(&content, output_tokens)));
                    }
                    self.history.push(RequestMessage {
                        role: Role::Assistant,
                        content: content.clone(),
                    });
                    // T40 P2: the assistant half of this round-trip is now
                    // real history. Persist before the tools run, which is
                    // where a long turn spends its time and where a SIGKILL
                    // used to cost the whole turn.
                    self.persist_now(ui);
                    let calls: Vec<(String, String, serde_json::Value, Option<String>)> = content
                        .iter()
                        .filter_map(|b| match b {
                            // provider_state is round-trip state for the wire
                            // it came from; execution never looks at it.
                            ContentBlock::ToolUse {
                                id,
                                name,
                                input,
                                input_raw,
                                ..
                            } => Some((id.clone(), name.clone(), input.clone(), input_raw.clone())),
                            _ => None,
                        })
                        .collect();
                    if calls.is_empty() {
                        ui(AgentEvent::Notice(
                            "model requested tool use but sent no tool calls".into(),
                        ));
                        break;
                    }
                    any_tool_dispatched = true;

                    // Doom-loop guard on identical consecutive calls.
                    // Fingerprint format unchanged by T4.
                    let fingerprint = calls
                        .iter()
                        .map(|(_, name, input, _)| format!("{name}:{input}"))
                        .collect::<Vec<_>>()
                        .join("|");
                    if fingerprint == last_fingerprint {
                        repeat_count += 1;
                    } else {
                        repeat_count = 1;
                        last_fingerprint = fingerprint.clone();
                    }
                    if repeat_count >= DOOM_LOOP_THRESHOLD {
                        ui(AgentEvent::Notice(format!(
                            "stopped: the same tool call was repeated {DOOM_LOOP_THRESHOLD} times in a row"
                        )));
                        break;
                    }

                    // Alternating-pair doom loop (T4): A,B,A,B,A,B over a
                    // 6-deep fingerprint window.
                    fingerprint_window.push(fingerprint);
                    if fingerprint_window.len() > 6 {
                        fingerprint_window.remove(0);
                    }
                    if let [f6, f5, f4, f3, f2, f1] = fingerprint_window.as_slice() {
                        if f1 == f3 && f3 == f5 && f2 == f4 && f4 == f6 && f1 != f2 {
                            ui(AgentEvent::Notice(
                                "stopped: two tool calls alternated 3 times in a row".into(),
                            ));
                            break;
                        }
                    }

                    // Execute every call; ALL results go back in ONE user message.
                    let mut results: Vec<ContentBlock> = Vec::with_capacity(calls.len());
                    let mut interrupted = false;
                    // F29: a read in this batch is trusted from the next
                    // response on, the first the model writes after seeing it.
                    self.tool_ctx.begin_batch();
                    for (id, name, input, input_raw) in calls {
                        // Interrupt between calls: results already produced
                        // stay factual; this call and every remaining one get
                        // a synthesized error result in the SAME message, so
                        // the wire rule (every tool_use answered in the next
                        // user message) holds.
                        if self.cancel.is_set() {
                            interrupted = true;
                            results.push(synth_interrupted(&id, &name, ui));
                            continue;
                        }
                        // T36: the per-call fingerprint, in the same
                        // `{name}:{input}` format the batch-joined doom-loop
                        // fingerprint above uses. Taken before `input` moves
                        // into execution.
                        let futile_fingerprint = format!("{name}:{input}");
                        let (output, title, is_error) = match input_raw {
                            // T4 dispatch policy for arguments that failed to
                            // parse on the wire: execute only a LOSSLESS
                            // repair. A completed truncation is schema-valid
                            // but semantically wrong — a silent wrong
                            // write/bash — so Lossy and unrepairable both
                            // feed an error back instead of executing.
                            Some(raw) => match recover::repair_json(&raw) {
                                Some(recover::Repaired::Lossless(v)) => {
                                    ui(AgentEvent::Notice(format!(
                                        "{name}: malformed tool arguments were losslessly repaired before execution"
                                    )));
                                    match self.registry.execute(&name, v, &mut self.tool_ctx) {
                                        Ok(out) => (out.output, out.title, false),
                                        Err(e) => {
                                            let title = self.registry.redact(failure_title(&e));
                                            (e.to_string(), title, true)
                                        }
                                    }
                                }
                                _ => {
                                    let parse_err =
                                        match serde_json::from_str::<serde_json::Value>(&raw) {
                                            Err(e) => e.to_string(),
                                            Ok(_) => "not a JSON object".to_string(),
                                        };
                                    let echoed: String = raw.chars().take(500).collect();
                                    (
                                        format!(
                                            "The tool call was NOT executed: its arguments were not valid JSON. \
                                             Parse error: {parse_err}\n\
                                             Raw arguments as received (first 500 chars):\n{echoed}\n\
                                             Re-issue the tool call with complete, valid JSON arguments."
                                        ),
                                        // Not the raw arguments: they are
                                        // what failed, and may hold anything.
                                        "not run: its arguments were not valid JSON".to_string(),
                                        true,
                                    )
                                }
                            },
                            None => match self.registry.execute(&name, input, &mut self.tool_ctx) {
                                Ok(out) => (out.output, out.title, false),
                                Err(e) => {
                                    let title = self.registry.redact(failure_title(&e));
                                    (e.to_string(), title, true)
                                }
                            },
                        };
                        // T36: hash the result CONTENT the model sees:
                        // the output for successes, the error text for
                        // failures, so nineteen byte-identical range errors
                        // count exactly like nineteen identical successes.
                        let result_hash = hash_result(&output);
                        // Taken before the insert below: a fingerprint this
                        // turn has already seen is T36's to judge.
                        let seen_input = futile_results.contains_key(&futile_fingerprint);
                        let by_input = matches!(
                            futile_results.get(&futile_fingerprint),
                            Some(prev) if *prev == result_hash
                        );
                        if !by_input {
                            futile_results.insert(futile_fingerprint, result_hash);
                        }
                        // T64 P1b: the third identical result in a row, and
                        // every one after, is futile when its input is new.
                        // The STREAK is tracked over every dispatched result,
                        // seen or unseen fingerprint alike; only the count
                        // below is gated on an unseen fingerprint (Ruling
                        // T64-11). Do not narrow the streak to unseen inputs.
                        // An empty result and "(no output)" are what distinct
                        // legitimate calls return (mkdir, touch, chmod), so
                        // they neither count nor extend the streak: they
                        // reset it. Exact strings only (Ruling T64-8).
                        // T64 P1b follow-up (Ruling T64-14): so does an
                        // acknowledgement of a change (edit, write,
                        // spreadsheet, todowrite; see
                        // `Registry::acknowledges`), which is progress rather
                        // than information re-fetched.
                        // T64 P4 (Ruling T64-26, F-1): only a call that
                        // SUCCEEDED. A failed edit or write changed nothing,
                        // so it acknowledges nothing. What the clause
                        // changes is a RUN of identical failures from an
                        // acknowledging tool: without it each one reset the
                        // streak and a batch of ten counted nothing. The
                        // INTERLEAVED case is the passed-over branch below
                        // (T64 P4b), not this clause.
                        // T64 P4 (Ruling T64-26, F-2): so do the constant
                        // answers of a search that finished and found
                        // nothing. GREP_NO_MATCHES and GLOB_NO_FILES are
                        // what twenty DISTINCT searches over an empty result
                        // set all return, which is the empty-output case in
                        // different words. Exact strings only (Ruling T64-8),
                        // and matched on the OUTPUT like the empty case, so
                        // any tool that answers with exactly one of them
                        // resets the streak too.
                        // T64 P4b (Ruling T64-28): a FAILED call whose
                        // result differs from a live chain is passed over.
                        // A failure is neither progress nor information, so
                        // it cannot end a run of re-fetched information;
                        // only a change made (a successful acknowledgement,
                        // above) or new information does. The chain is left
                        // exactly as it was and the call itself is not
                        // counted by result, so one failing edit between two
                        // identical bash results no longer hides the loop.
                        // A failure still STARTS a chain when there is none
                        // (P4's batch-of-ten pin still counts 8) and still
                        // EXTENDS one whose result it equals (T36's
                        // nineteen identical range errors).
                        let mut passed_over = false;
                        let trimmed = output.trim();
                        if trimmed.is_empty()
                            || trimmed == "(no output)"
                            || trimmed == GREP_NO_MATCHES
                            || trimmed == GLOB_NO_FILES
                            || (!is_error && self.registry.acknowledges(&name))
                        {
                            last_result_hash = None;
                            result_streak = 0;
                        } else if last_result_hash == Some(result_hash) {
                            result_streak += 1;
                        } else if is_error && last_result_hash.is_some() {
                            passed_over = true;
                        } else {
                            last_result_hash = Some(result_hash);
                            result_streak = 1;
                        }
                        // T64 P4b (Ruling T64-29): the failure chain. ANY
                        // successful call clears it, excluded or not, which
                        // is the whole distinction being drawn: a failure
                        // BETWEEN successful calls is interleaved noise,
                        // passed over above because it is neither progress
                        // nor information, while a RUN of identical failures
                        // is the same fetch failing the same way under new
                        // inputs, which is the F11 evasion wearing an error
                        // message. The run counts wherever it sits in the
                        // turn. T4's batch-level failure cap is separate and
                        // untouched.
                        //
                        // Untested corner: the result chain's exclusions do
                        // not exempt this one, so three identical failures
                        // whose output is empty or "(no output)" would count
                        // here where the same successes count nowhere. No
                        // tool reaches it today (`is_error` is set only where
                        // `execute` returns Err, whose output is the error
                        // text; a non-zero bash exit is an Ok result), so it
                        // is recorded rather than guarded.
                        if !is_error {
                            last_error_hash = None;
                            error_streak = 0;
                        } else if last_error_hash == Some(result_hash) {
                            error_streak += 1;
                        } else {
                            last_error_hash = Some(result_hash);
                            error_streak = 1;
                        }
                        // A call both guards match is counted once, by input.
                        // By result counts only a NEW input: the F11 evasion
                        // is an unseen fingerprint returning the same result,
                        // while a seen fingerprint whose result changed has
                        // made progress by T36's own definition (the
                        // counters in changed_results_never_count_as_futile).
                        if by_input {
                            futile_by_input += 1;
                        } else if !seen_input
                            && ((!passed_over && result_streak >= 3) || error_streak >= 3)
                        {
                            futile_by_result += 1;
                        }
                        futile_count = futile_by_input + futile_by_result;
                        // T61 / p2 P4: a file this call wrote.
                        if !is_error && self.registry.writes_file(&name) {
                            any_file_written = true;
                        }
                        ui(AgentEvent::ToolEnd {
                            name,
                            title,
                            is_error,
                        });
                        results.push(ContentBlock::ToolResult {
                            tool_use_id: id,
                            content: output,
                            is_error,
                        });
                    }
                    // F29: the loop only ever `continue`s, so this one call
                    // covers the interrupted push below and the normal one.
                    self.tool_ctx.end_batch();

                    if interrupted {
                        self.history.push(RequestMessage {
                            role: Role::User,
                            content: results,
                        });
                        // v057 W1: nothing changes between this write and
                        // the end of the turn.
                        self.saved_at_turn_end = self.persist_now(ui);
                        ui(AgentEvent::Notice("turn interrupted".into()));
                        break;
                    }

                    // Consecutive-failure cap (T4): a batch where every
                    // result errored counts; any success resets. The results
                    // message is pushed BEFORE stopping so history stays
                    // consistent with the calls the model made.
                    let all_errored = results.iter().all(|b| {
                        matches!(b, ContentBlock::ToolResult { is_error: true, .. })
                    });
                    if all_errored {
                        consecutive_failed_batches += 1;
                    } else {
                        consecutive_failed_batches = 0;
                    }
                    // T36: the futile-call notice rides the SAME user
                    // message as the results it is about, appended AFTER
                    // `all_errored` is decided so the failure cap above
                    // still sees a batch of pure tool results. One notice
                    // per turn; the stop below is what a model that
                    // ignores it runs into.
                    let futile_stop = futile_count >= FUTILE_STOP_THRESHOLD;
                    if futile_count >= FUTILE_NOTICE_THRESHOLD && !futile_notice_sent && !futile_stop
                    {
                        futile_notice_sent = true;
                        results.push(ContentBlock::Text {
                            text: format!(
                                "{futile_count} of the tool calls this turn re-ran a call \
                                 already made in this same turn and returned byte-identical \
                                 results. Nothing has changed, so those calls learned \
                                 nothing. Their results are already above: use them, take a \
                                 different action, or give the final answer."
                            ),
                        });
                        ui(AgentEvent::Notice(format!(
                            "{futile_count} tool calls this turn repeated earlier calls with unchanged results; asked the model to use what it already has ({futile_by_input} by input, {futile_by_result} by result)"
                        )));
                    }
                    self.history.push(RequestMessage {
                        role: Role::User,
                        content: results,
                    });
                    if consecutive_failed_batches >= CONSECUTIVE_TOOL_FAILURE_LIMIT {
                        ui(AgentEvent::Notice(format!(
                            "stopped: every tool call failed in {CONSECUTIVE_TOOL_FAILURE_LIMIT} consecutive batches"
                        )));
                        break;
                    }
                    if futile_stop {
                        ui(AgentEvent::Notice(format!(
                            "stopped: {futile_count} tool calls this turn repeated earlier calls with unchanged results ({futile_by_input} by input, {futile_by_result} by result)"
                        )));
                        break;
                    }
                }
                Some(StopReason::PauseTurn) => {
                    // Append assistant content and re-send as-is to resume.
                    self.history.push(RequestMessage {
                        role: Role::Assistant,
                        content,
                    });
                    self.persist_now(ui);
                }
                other => {
                    // Text-tool-call recovery (T4 + T19 P3): an EndTurn
                    // whose message made no structured calls but *reads*
                    // like a tool call. T19 P3 amends T4's "prose is never
                    // parsed into an execution" NARROWLY (recorded in the
                    // RUNBOOK next to the T4 policy history): when the text
                    // is an UNAMBIGUOUS call (exactly one candidate,
                    // lossless inner JSON, registered tool, object args)
                    // and `prose_tool_calls` is on, it executes through
                    // Registry::execute exactly like a structured call
                    // (T18 guard, redaction, and the T19 truncation all
                    // apply by construction). Anything short of that
                    // contract nudges, exactly as before; the config off
                    // switch restores detect+nudge byte-identically.
                    let mut prose_call: Option<recover::ProseCall> = None;
                    let mut nudge = false;
                    let mut promise = false;
                    let mut scope_denial = false;
                    let mut file_denial = false;
                    let mut unknown_tool: Option<String> = None;
                    let mut tool_names: Vec<String> = Vec::new();
                    // T61: not a predicate over the TEXT, unlike every name
                    // above it. The condition is the session's, not the
                    // message's: nobody is reading, this turn stopped, and
                    // no nudge has been spent on it yet. It is read here so
                    // it shares the guard the others already sit under
                    // (EndTurn, under the nudge cap, no tool call in the
                    // final message).
                    let mut unattended_stop = false;
                    if matches!(other, Some(StopReason::EndTurn))
                        && nudges < NUDGE_LIMIT
                        && !content
                            .iter()
                            .any(|b| matches!(b, ContentBlock::ToolUse { .. }))
                    {
                        let text = content
                            .iter()
                            .filter_map(|b| match b {
                                ContentBlock::Text { text } => Some(text.as_str()),
                                _ => None,
                            })
                            .collect::<Vec<_>>()
                            .join("\n");
                        tool_names = self
                            .registry
                            .definitions()
                            .iter()
                            .map(|d| d.name.clone())
                            .collect();
                        if self.cfg.prose_tool_calls {
                            prose_call =
                                recover::extract_prose_tool_call(&text, &tool_names);
                        }
                        if prose_call.is_none() {
                            nudge = recover::detect_text_tool_call(&text, &tool_names);
                        }
                        // T31 (H3): a fenced call to a tool that does not
                        // exist used to match neither predicate, so the
                        // turn ended in silence. Last resort only: the
                        // registered paths above keep priority.
                        if prose_call.is_none() && !nudge {
                            unknown_tool =
                                recover::detect_unknown_tool_call(&text, &tool_names);
                        }
                        // T35 (D2): last of the recovery predicates, and
                        // the only one that looks at the whole turn rather
                        // than this message. A reply that ENDS by promising
                        // work, having dispatched no tool anywhere in the
                        // turn, has stopped without starting: nothing runs
                        // between turns, so the promise never resolves.
                        if prose_call.is_none()
                            && !nudge
                            && unknown_tool.is_none()
                            && !any_tool_dispatched
                        {
                            promise = recover::detect_promise_without_call(&text);
                            // T45 (P2): the D12 sibling of the promise
                            // check, and last of the predicates. Same
                            // whole-turn condition: a turn that declined
                            // as out of scope while dispatching nothing
                            // refused work it could have done. A turn that
                            // PROMISED loses priority to nothing here, the
                            // two phrase families being disjoint.
                            if !promise {
                                // T58 (P2, dogfood D25): the FILE sibling of
                                // the scope check. Tested FIRST on purpose.
                                // The two families are disjoint by
                                // construction and recover.rs proves it both
                                // directions, but if a reply ever did carry
                                // both, the scope nudge ("you do not need a
                                // tool to answer that") is the OPPOSITE of
                                // what a file denial needs, so the file
                                // family takes priority rather than losing a
                                // coin toss.
                                file_denial = recover::detect_file_denial(&text);
                                if !file_denial {
                                    scope_denial = recover::detect_scope_denial(&text);
                                }
                            }
                        }
                        // T61: deliberately OUTSIDE the `!any_tool_dispatched`
                        // arm the three denials sit in. The Aug 27 cells give
                        // two ending shapes this covers, and one of them is a
                        // turn that DID run tools and then asserted the result
                        // without checking it ("the proof is now complete and
                        // should compile"). Gating on a turn that dispatched
                        // nothing would miss exactly that half.
                        //
                        // Ruling 1 narrows it to those two shapes and nothing
                        // else. Without the third condition every one-shot
                        // `-p` answer earned a second round trip, which put
                        // two answers into `temur -p "..." > answer.txt` and
                        // doubled the cost of a plain question: a product
                        // regression the benchmark does not justify. So the
                        // turn must also have CHANGED something (and can
                        // therefore prove it) or have ended on a question
                        // (which nobody will answer). A read-only turn that
                        // states its answer is finished, and is left alone.
                        //
                        // Dogfood fixes p2 (P4): "changed" is now a
                        // successful write, edit or spreadsheet call. bash
                        // dropped out because its reads (grep, python3) made
                        // read-only answers look changed: the v0.45.8
                        // dogfood spent 6-8 minutes re-checking after
                        // complete answers (sessA task 1, two1a/b). It
                        // costs the nudge for a turn whose only change went
                        // through bash; see `any_file_written`.
                        unattended_stop = self.cfg.unattended
                            && self.cfg.unattended_nudge
                            && !self.unattended_nudge_sent
                            && (any_file_written || text.trim_end().ends_with('?'));
                    }
                    // T66 P2: both notices below read `content`, which the
                    // history takes next, so they are worked out first.
                    let truncation = matches!(other, Some(StopReason::MaxTokens))
                        .then(|| self.truncation_notice(&content, output_tokens));
                    let reasoning_only_end = if matches!(other, Some(StopReason::EndTurn))
                        && !content.iter().any(|b| matches!(b, ContentBlock::ToolUse { .. }))
                    {
                        reasoning_only_tokens(&content, output_tokens)
                    } else {
                        None
                    };
                    self.history.push(RequestMessage {
                        role: Role::Assistant,
                        content,
                    });
                    let final_saved = self.persist_now(ui);
                    if let Some(call) = prose_call {
                        // T31 (H1): a byte-identical repeat of the call
                        // just dispatched is NOT run again. Re-running it
                        // produced nothing new sixty times over in eval
                        // task 8, only history growth to context overflow.
                        // The notice counts against the nudge cap, so a
                        // model that will not move on ends the turn rather
                        // than trading notices forever.
                        if prose_guard.is_repeat(&call) {
                            nudges += 1;
                            let name = call.name.clone();
                            self.history.push(RequestMessage {
                                role: Role::User,
                                content: vec![ContentBlock::Text {
                                    text: format!(
                                        "You already made that exact {name} tool call and its \
                                         result is above. Nothing was executed this time. \
                                         Repeating the same call changes nothing, so take the \
                                         next step or answer the question."
                                    ),
                                }],
                            });
                            ui(AgentEvent::Notice(format!(
                                "prose-call recovery: the {name} call repeated verbatim; not executed again"
                            )));
                            continue;
                        }
                        prose_guard.record(&call);
                        // T35 (D2): a prose call that reaches execution is
                        // a dispatch like any other, so a later promise in
                        // the same turn is not "stopped without starting".
                        any_tool_dispatched = true;
                        // No tool_use id exists, so the result goes back as
                        // PLAIN USER TEXT, wire-legal on both providers,
                        // request-body goldens untouched. No ToolEnd event:
                        // no stream ever opened a tool cell for this call
                        // (the TUI's FIFO ToolStart/ToolEnd pairing holds).
                        let name = call.name.clone();
                        let feedback = match self
                            .registry
                            .execute(&call.name, call.args, &mut self.tool_ctx)
                        {
                            Ok(out) => {
                                // T61 / p2 P4: and it writes a file like
                                // any other call, if it does and succeeded.
                                if self.registry.writes_file(&name) {
                                    any_file_written = true;
                                }
                                ui(AgentEvent::Notice(format!(
                                    "prose-call recovery: executed the {name} tool call the model wrote as plain text"
                                )));
                                format!(
                                    "Result of the {name} tool call you wrote as text (executed by prose-call recovery):\n{}",
                                    out.output
                                )
                            }
                            Err(e) => {
                                // A failed prose execution counts toward
                                // the nudge cap so a stuck model still
                                // terminates; successes are uncapped.
                                nudges += 1;
                                ui(AgentEvent::Notice(format!(
                                    "prose-call recovery: the {name} tool call the model wrote as plain text failed; fed the error back"
                                )));
                                format!(
                                    "Error result of the {name} tool call you wrote as text (executed by prose-call recovery):\n{e}"
                                )
                            }
                        };
                        self.history.push(RequestMessage {
                            role: Role::User,
                            content: vec![ContentBlock::Text { text: feedback }],
                        });
                        continue;
                    }
                    if nudge {
                        nudges += 1;
                        self.history.push(RequestMessage {
                            role: Role::User,
                            content: vec![ContentBlock::Text {
                                text: "You wrote what looks like a tool call as plain text. \
                                       Nothing was executed — text is never interpreted as a \
                                       tool call. Invoke the tool through the structured \
                                       tool-calling interface instead."
                                    .into(),
                            }],
                        });
                        ui(AgentEvent::Notice(
                            "the model wrote a tool call as plain text; asked it to use the tool interface"
                                .into(),
                        ));
                        continue;
                    }
                    if let Some(bogus) = unknown_tool {
                        // T31 (H3): name the mistake and list the registry,
                        // never a hardcoded set, so the correction stays
                        // true as tools come and go.
                        nudges += 1;
                        self.history.push(RequestMessage {
                            role: Role::User,
                            content: vec![ContentBlock::Text {
                                text: format!(
                                    "There is no tool named \"{bogus}\", so nothing was \
                                     executed. The available tools are: {}. Use one of those \
                                     through the structured tool-calling interface.",
                                    tool_names.join(", ")
                                ),
                            }],
                        });
                        ui(AgentEvent::Notice(format!(
                            "the model called a tool that does not exist (\"{bogus}\"); listed the available tools"
                        )));
                        continue;
                    }
                    if promise {
                        // Self-healing wording: say what is actually true
                        // about the runtime, then give both acceptable ways
                        // out. Counts against NUDGE_LIMIT like every other
                        // corrective, so a model that keeps promising ends
                        // the turn instead of promising forever.
                        nudges += 1;
                        self.history.push(RequestMessage {
                            role: Role::User,
                            content: vec![ContentBlock::Text {
                                text: "Nothing runs between turns. Your reply said further \
                                       work was coming but made no tool call, so nothing is \
                                       happening and nothing will happen until you act. Call \
                                       the tool now, or give the final answer if the work is \
                                       already done."
                                    .into(),
                            }],
                        });
                        ui(AgentEvent::Notice(
                            "the model promised work without calling a tool; asked it to act or answer"
                                .into(),
                        ));
                        continue;
                    }
                    if file_denial {
                        // T58 (P2, dogfood D25): the model declared it could
                        // not read a file, having read nothing. Three layers
                        // already shipped missed this: both prompt sentences
                        // address ASKING for a file, and the model did not
                        // ask, it declared an inability.
                        //
                        // Self-healing wording, the T35 P3 discipline: state
                        // what is true about the runtime, then the way out,
                        // then "do it now" because the model that produces
                        // this shape is a 4B. It names the two ways to find
                        // the file and says what comes back, because the
                        // read tool's own description did not (Layer B).
                        // Counts against NUDGE_LIMIT, which every nudge
                        // kind shares.
                        nudges += 1;
                        self.history.push(RequestMessage {
                            role: Role::User,
                            content: vec![ContentBlock::Text {
                                text: "You can read files here. Find it with glob or by reading the \
                                       working directory, then read it with the read tool; PDF, Word \
                                       and spreadsheet files come back as text. Do that now, then \
                                       answer."
                                    .into(),
                            }],
                        });
                        ui(AgentEvent::Notice(
                            "the model said it cannot read a file without trying; asked it to read the file"
                                .into(),
                        ));
                        continue;
                    }
                    if scope_denial {
                        // Self-healing wording, the T35 P3 discipline: say
                        // what is true about the runtime, then give the
                        // way out. Names no subject (the refusal is not
                        // about the subject), promises no capability the
                        // model lacks, and is short and imperative because
                        // the model that produces this shape is a 4B.
                        // Counts against NUDGE_LIMIT, so a model that
                        // declines again ends the turn normally.
                        nudges += 1;
                        self.history.push(RequestMessage {
                            role: Role::User,
                            content: vec![ContentBlock::Text {
                                text: "You do not need a tool to answer that. The tools are \
                                       for tasks that read or change files or run commands; a \
                                       general question is answered directly from what you \
                                       already know. Answer it now."
                                    .into(),
                            }],
                        });
                        ui(AgentEvent::Notice(
                            "the model declined a question as out of tool scope without calling a tool; asked it to answer directly"
                                .into(),
                        ));
                        continue;
                    }
                    if unattended_stop {
                        // T61: last of all, so every predicate above keeps
                        // its own wording; a promise gets the promise nudge,
                        // not this one. The two shapes left over in the Aug
                        // 27 cells are a question nobody will answer (9 of
                        // 64) and a completion claim nothing checked (10 of
                        // 64), and both end a turn with most of the budget
                        // unspent, so one more turn costs nothing anywhere.
                        //
                        // Self-healing wording, the T35 P3 discipline: say
                        // what is true about the runtime (no reader, so no
                        // answer is coming), then both ways out, in the
                        // order the two shapes need them. Counts against
                        // NUDGE_LIMIT like every nudge, and the session
                        // latch stops a second one in any later turn.
                        nudges += 1;
                        self.unattended_nudge_sent = true;
                        self.history.push(RequestMessage {
                            role: Role::User,
                            content: vec![ContentBlock::Text {
                                text: unattended_nudge_text(
                                    turn_prompt,
                                    self.tool_ctx.saved_beside(),
                                ),
                            }],
                        });
                        ui(AgentEvent::Notice(
                            "unattended: the turn ended without a tool call; one continue nudge sent"
                                .into(),
                        ));
                        continue;
                    }
                    // memory-guard-p1: after every nudge above, so it judges
                    // the turn where it would really end. Its own bound is
                    // once per turn; it neither needs nor uses NUDGE_LIMIT.
                    if matches!(other, Some(StopReason::EndTurn))
                        && crate::memory::guard_nudge(&mut save_nudged, &self.tool_ctx, &mut self.history, ui)
                    {
                        continue;
                    }
                    match other {
                        Some(StopReason::MaxTokens) => {
                            if let Some(notice) = truncation {
                                ui(AgentEvent::Notice(notice));
                            }
                        }
                        // T66 P2: a reply that is only reasoning ends the turn
                        // with nothing to read. Said once, here, after every
                        // nudge has had its chance; the empty-response guard
                        // above does not count it.
                        Some(StopReason::EndTurn) => {
                            if let Some(t) = reasoning_only_end {
                                ui(AgentEvent::Notice(format!(
                                    "the model produced reasoning only and no answer (~{t} tokens); ask again, or raise max_tokens in config.json if this repeats"
                                )));
                            }
                        }
                        Some(StopReason::ModelContextWindowExceeded) => ui(AgentEvent::Notice(
                            "context window exceeded; consider starting a new session".into(),
                        )),
                        Some(StopReason::Unknown) => ui(AgentEvent::Notice(
                            "model stopped for an unrecognized reason".into(),
                        )),
                        None => ui(AgentEvent::Notice(
                            "stream ended without a stop reason".into(),
                        )),
                        _ => {} // EndTurn / StopSequence: clean finish
                    }
                    // v057 W1: every arm since that write only sent a
                    // notice; each that changed history continued above.
                    self.saved_at_turn_end = final_saved;
                    break;
                }
            }
        }

        // F2 (v0.29.1): the turn is over and a crossing was never acted on,
        // so the ordinary advisory is what remains, exactly as docs/USAGE.md
        // has always described this case. In one-shot `-p` - the mode where
        // auto_compact defaults ON - there is no later turn to carry it, so
        // saying nothing here meant saying nothing at all, and then dying on
        // the next request. It is asked, not remembered: a fold or a fall
        // back under the threshold since then means there is nothing left to
        // report. The latch is deliberately NOT consumed, so a later REPL
        // turn can still compact; at most one such line per turn.
        if crossing_unspoken {
            if let Some((used, window)) = self.context_crossing() {
                ui(AgentEvent::Notice(context_advisory_text(used, window)));
            }
        }

        crate::memory::guard_finish(save_nudged, self.cancel.is_set(), &self.tool_ctx, ui);

        ui(AgentEvent::TurnComplete {
            turn_usage,
            session_usage: self.session_usage,
        });
        Ok(())
    }

    /// T69 1c: the session file's record of a kept-call notice. It shares
    /// the list and the cap of the provider errors turns ended on
    /// ([`report_turn_error`]), although this turn goes on: a reader of
    /// the file should see that the server rejected part of a response.
    fn record_kept_calls(&mut self, message: String) {
        self.record_notice(message);
    }

    /// The tool definitions this session sends with every chat request,
    /// for the session-start tools-drop probe (T69 1d).
    pub fn tool_definitions(&self) -> Vec<crate::provider::ToolDef> {
        self.registry.definitions()
    }

    /// T69 1d: write one notice into the session file's errors list, the
    /// way a kept-call notice is written. Used for the session-start
    /// warning that the server drops the tool definitions, which is not
    /// an error a turn ended on either.
    pub fn record_notice(&mut self, message: String) {
        self.saved_at_turn_end = false;
        self.errors.push(crate::session_store::SessionError {
            history_len: self.history.len() as u64,
            model: self.cfg.model.clone(),
            message,
        });
        let excess = self
            .errors
            .len()
            .saturating_sub(crate::session_store::MAX_SESSION_ERRORS);
        self.errors.drain(..excess);
    }

    /// T6 landing policy for an interrupted stream: file whatever partial
    /// response arrived on a wire-valid history boundary and close every UI
    /// cell the stream opened, so the driver-loop save that follows persists
    /// a resumable session.
    ///
    /// Kept: completed text, signed thinking, redacted thinking, tool_use
    /// whose arguments parsed. Dropped: tool_use still mid-JSON
    /// (`input_raw`), unsigned thinking (rejected on replay), unknown
    /// blocks. Kept tool_use blocks are answered immediately with
    /// synthesized error results — they were never executed. If nothing
    /// SUBSTANTIVE is kept — no text and no tool_use, e.g. only thinking
    /// blocks (F6) — nothing is pushed: a thinking-only assistant message
    /// is rejected on replay, so history ends with the plain user prompt
    /// and the resume seam's dangling-prompt rule handles it.
    ///
    /// An `Err` landing here means the request had actually failed while
    /// the user interrupted (pre-stream 401, mid-stream API error): the
    /// turn still ends as an interruption, but the notice carries the error
    /// instead of swallowing it (F5). `Incomplete` is the provider's own
    /// "cancelled before anything happened" — not a failure worth wording.
    fn land_interrupted(
        &mut self,
        result: Result<crate::provider::ResponseMessage, ProviderError>,
        turn_usage: &mut Usage,
        ui: &mut dyn FnMut(AgentEvent),
    ) {
        let notice = match &result {
            Ok(_) | Err(ProviderError::Incomplete) => "turn interrupted".to_string(),
            Err(e) => format!("turn interrupted (request had failed: {e})"),
        };
        if let Ok(msg) = result {
            turn_usage.add(&msg.usage);
            self.accrue_usage(&msg.usage);
            // One pass in stream order: keep-or-drop each block, close every
            // tool cell the stream opened — kept AND dropped — preserving
            // the FIFO ToolStart/ToolEnd pairing (docs/TUI.md), and answer
            // each kept tool_use with the synthesized result. A ToolStart
            // only fires once a tool_use block has a name, so an unnamed
            // quirk-server block never opened a cell (and gets no ToolEnd).
            let mut kept: Vec<ContentBlock> = Vec::new();
            let mut results: Vec<ContentBlock> = Vec::new();
            for b in msg.content {
                let keep = match &b {
                    ContentBlock::Text { text } => !text.is_empty(),
                    ContentBlock::Thinking { signature, .. } => signature.is_some(),
                    ContentBlock::RedactedThinking { .. } => true,
                    ContentBlock::ToolUse {
                        id,
                        name,
                        input_raw,
                        ..
                    } => {
                        if input_raw.is_none() {
                            results.push(synth_interrupted(id, name, ui));
                            true
                        } else {
                            // Dropped mid-JSON call: close its cell only.
                            if !name.is_empty() {
                                ui(AgentEvent::ToolEnd {
                                    name: name.clone(),
                                    title: name.clone(),
                                    is_error: true,
                                });
                            }
                            false
                        }
                    }
                    // Impossible in assistant content / never replayed.
                    ContentBlock::ToolResult { .. } | ContentBlock::Unknown => false,
                };
                if keep {
                    kept.push(b);
                }
            }
            let substantive = kept
                .iter()
                .any(|b| matches!(b, ContentBlock::Text { .. } | ContentBlock::ToolUse { .. }));
            if substantive {
                self.history.push(RequestMessage {
                    role: Role::Assistant,
                    content: kept,
                });
                if !results.is_empty() {
                    self.history.push(RequestMessage {
                        role: Role::User,
                        content: results,
                    });
                }
            }
        }
        ui(AgentEvent::Notice(notice));
        // T26: a partial response that arrived before the Esc still cost
        // money, and this path leaves the turn loop without reaching its
        // advisory check. Emitted after the interruption notice so the
        // reason the turn ended is read first.
        if let Some(advisory) = self.cost_advisory() {
            ui(AgentEvent::Notice(advisory));
        }
    }
}

/// The most characters of an error a failed call's transcript line shows.
const FAILURE_TITLE_CHARS: usize = 120;

/// What a failed call's transcript line shows after its name, where a
/// successful call shows its argument: the error's first line, without
/// the advice the model is given, cut to [`FAILURE_TITLE_CHARS`]. The
/// model still gets the whole error as the result. The caller redacts it
/// like any other tool output.
fn failure_title(e: &crate::tools::ToolError) -> String {
    use crate::tools::ToolError;
    let text = match e {
        ToolError::InvalidInput(s) => format!("invalid arguments: {s}"),
        ToolError::Failed(s) => s.clone(),
    };
    let line = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("failed");
    if line.chars().count() > FAILURE_TITLE_CHARS {
        let cut: String = line.chars().take(FAILURE_TITLE_CHARS - 1).collect();
        format!("{}…", cut.trim_end())
    } else {
        line.to_string()
    }
}

/// T36: a 64-bit digest of the result text a tool call fed back, used
/// only to compare a call's result against its own previous result inside
/// one turn. `u64` explicitly rather than `usize`: pointers are 32 bits on
/// the shipped target, and a 32-bit digest collides far too readily for a
/// guard that stops turns. Never persisted, never compared across
/// processes, so the hasher's unspecified stability is irrelevant.
fn hash_result(output: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    output.hash(&mut h);
    h.finish()
}

/// F10: the one builder for a synthesized interrupt answer — closes the
/// call's UI cell (when a named block opened one) and returns the
/// [`INTERRUPT_MARKER`] error result the never-executed call is answered
/// with. Every synthesis site goes through here.
fn synth_interrupted(id: &str, name: &str, ui: &mut dyn FnMut(AgentEvent)) -> ContentBlock {
    if !name.is_empty() {
        ui(AgentEvent::ToolEnd {
            name: name.to_string(),
            title: name.to_string(),
            is_error: true,
        });
    }
    ContentBlock::ToolResult {
        tool_use_id: id.to_string(),
        content: INTERRUPT_MARKER.into(),
        is_error: true,
    }
}

/// The T20 context advisory, verbatim. One definition, two callers: the
/// advisory itself and T40's bound arm, which must be byte-identical to it.
fn context_advisory_text(used: u64, window: u64) -> String {
    format!(
        "context: ~{used} of {window} tokens used; /compact frees the window by summarizing the conversation, or start a new session"
    )
}

/// T40: the notice emitted where the advisory would have been, when
/// auto-compaction takes the crossing instead. Same two facts, different
/// second clause: nothing is being asked of the reader.
fn auto_compact_notice_text(used: u64, window: u64) -> String {
    format!("context: ~{used} of {window} tokens used; compacting automatically")
}

/// The `/compact` success notice (T20). The auto path has its own wording
/// (see [`auto_compacted_notice_text`]); this one is unchanged.
pub fn compacted_notice_text(before: usize, after: usize) -> String {
    format!(
        "compacted: {before} message(s) summarized into {after}; the next request rebuilds the provider's cached prefix (one-time cost)"
    )
}

/// T40 rider: the auto path's outcome line. Round-trips and bytes, because
/// message counts understate a mid-turn fold to the point of reading as a
/// no-op.
pub fn auto_compacted_notice_text(
    folded: usize,
    kept: usize,
    before_bytes: u64,
    after_bytes: u64,
) -> String {
    format!(
        "compacted: {folded} round-trip(s) summarized, {kept} kept, ~{before_bytes} -> ~{after_bytes} bytes"
    )
}

/// T42 P2: the chars-per-token divisor of the pending-input estimate. An
/// average, not a measurement; see [`Session::pending_context_crossing`]
/// for what it does and does not buy.
const CHARS_PER_TOKEN_ESTIMATE: u64 = 4;

/// T42 P2: a chars/4 estimate of everything appended since the response
/// that set `last_context_used`, which is exactly the trailing run of
/// non-assistant messages (the tool results answering the last response,
/// or this turn's prompt on the first iteration).
fn pending_input_estimate(history: &[RequestMessage]) -> u64 {
    let chars: u64 = history
        .iter()
        .rev()
        .take_while(|m| m.role != Role::Assistant)
        .flat_map(|m| m.content.iter())
        .map(|b| match b {
            ContentBlock::Text { text } => text.chars().count() as u64,
            ContentBlock::ToolResult { content, .. } => content.chars().count() as u64,
            _ => 0,
        })
        .sum();
    chars / CHARS_PER_TOKEN_ESTIMATE
}

/// v045 P: a character the pre-send estimate counts as dense: anything
/// outside ASCII, or an ASCII control other than newline, carriage return
/// and tab. Raw PDF bytes read through `cat` were 25% to 42% such
/// characters and cost 1.35 to 1.44 characters per token on Qwen3.5-4B;
/// ordinary text, code and logs had none.
fn is_dense_char(c: char) -> bool {
    let u = u32::from(c);
    u > 126 || (u < 32 && c != '\n' && c != '\r' && c != '\t')
}

/// v045 P: the pending part of the pre-send estimate, over the same
/// messages and blocks as [`pending_input_estimate`]: plain characters at
/// [`CHARS_PER_TOKEN_ESTIMATE`] per token, dense ones at 1.5 tokens each.
/// The divisions are taken over the totals, so with no dense character
/// this is EXACTLY `pending_input_estimate` (pinned by test).
fn presend_pending_estimate(history: &[RequestMessage]) -> u64 {
    let (mut plain, mut dense) = (0u64, 0u64);
    for b in history
        .iter()
        .rev()
        .take_while(|m| m.role != Role::Assistant)
        .flat_map(|m| m.content.iter())
    {
        let s = match b {
            ContentBlock::Text { text } => text.as_str(),
            ContentBlock::ToolResult { content, .. } => content.as_str(),
            _ => continue,
        };
        for c in s.chars() {
            if is_dense_char(c) {
                dense += 1;
            } else {
                plain += 1;
            }
        }
    }
    presend_estimate(0, plain, dense, 0)
}

/// v045 P: the whole estimate from its parts, pure so measured act/no-act
/// rows can be tested as a table. `base` is the previous
/// response's input + output (or P's own base after its fold); `freed_old`
/// is what this check's own halvings removed from results that were
/// already in the previous request, credited at chars/4 (an under-credit
/// for denser text, so the estimate errs high).
fn presend_estimate(base: u64, plain: u64, dense: u64, freed_old: u64) -> u64 {
    base.saturating_add(plain / CHARS_PER_TOKEN_ESTIMATE)
        .saturating_add(dense.saturating_mul(3) / 2)
        .saturating_sub(freed_old / CHARS_PER_TOKEN_ESTIMATE)
}

/// v045 P: the condition. Margin 0 (ruled): act when the estimate reaches
/// the window. llama.cpp rejects on prompt tokens alone.
fn presend_acts(est: u64, window: u64) -> bool {
    est >= window
}

/// v045 P: characters of the Text and ToolResult blocks of `msgs`, the
/// measure the estimate uses.
fn content_chars(msgs: &[RequestMessage]) -> u64 {
    msgs.iter()
        .flat_map(|m| m.content.iter())
        .map(|b| match b {
            ContentBlock::Text { text } => text.chars().count() as u64,
            ContentBlock::ToolResult { content, .. } => content.chars().count() as u64,
            _ => 0,
        })
        .sum()
}

/// Index of the first of the trailing non-assistant messages (the part
/// [`pending_input_estimate`] reads); `history.len()` when there is none.
fn pending_start(history: &[RequestMessage]) -> usize {
    history.len()
        - history
            .iter()
            .rev()
            .take_while(|m| m.role != Role::Assistant)
            .count()
}

/// T42: is this send's failure the one overflow recovery is allowed to act
/// on? EXACT match on the parsed wire kind (see [`CONTEXT_OVERFLOW_KIND`]);
/// every other error, including every other 400, is left exactly as it was
/// before T42.
fn is_context_overflow(result: &Result<ResponseMessage, ProviderError>) -> bool {
    matches!(result, Err(ProviderError::Api { kind, .. }) if kind == CONTEXT_OVERFLOW_KIND)
}

/// T42 arm (b): halve the largest `ToolResult` in `history`, in place.
///
/// Returns the char count before and after, or `None` when there is no
/// candidate at all or the largest one is already at or below
/// [`OVERFLOW_ELISION_FLOOR_CHARS`] - at which point the honest answer is
/// that this history cannot be shrunk this way and the original error
/// stands. Ties go to the last block, which is deterministic and, being the
/// most recent, the one the model still has the best chance of re-reading.
fn halve_largest_tool_result(history: &mut [RequestMessage]) -> Option<(u64, u64)> {
    halve_largest_tool_result_at(history).map(|(_, before, after)| (before, after))
}

/// [`halve_largest_tool_result`], also returning the index of the message
/// the halved block sits in (v045 P needs to know whether it was pending).
fn halve_largest_tool_result_at(history: &mut [RequestMessage]) -> Option<(usize, u64, u64)> {
    let (chars, mi, bi) = history
        .iter()
        .enumerate()
        .flat_map(|(mi, m)| m.content.iter().enumerate().map(move |(bi, b)| (mi, bi, b)))
        .filter_map(|(mi, bi, b)| match b {
            ContentBlock::ToolResult { content, .. } => Some((content.chars().count(), mi, bi)),
            _ => None,
        })
        .max_by_key(|(n, _, _)| *n)?;
    if chars <= OVERFLOW_ELISION_FLOOR_CHARS {
        return None;
    }
    let ContentBlock::ToolResult { content, .. } = &mut history[mi].content[bi] else {
        return None;
    };
    *content = elide_to_half(content);
    Some((mi, chars as u64, content.chars().count() as u64))
}

/// The T19 head+tail central elision, applied a SECOND time to one
/// already-capped result, at half its current size. The T19 cap formula
/// itself is untouched: it budgets a quarter of the window at ~4 chars per
/// token, and dense content (G-code measured ~1.2 chars/token in desktop
/// experiment 5) defeats that average. This is the backstop for when it
/// does, not a replacement for it.
///
/// The marker is addressed to the MODEL, which is about to see its own
/// earlier read get shorter and needs to know why and what to do about it.
/// The marker's own length rides on top of the half, exactly as T19's does.
fn elide_to_half(content: &str) -> String {
    let total = content.chars().count();
    let target = total / 2;
    let head_n = target / 2;
    let tail_n = target - head_n;
    let head: String = content.chars().take(head_n).collect();
    let tail: String = content.chars().skip(total - tail_n).collect();
    format!(
        "{head}\n\n(truncated again: the server rejected the request as larger than its context window, so this result was cut from {total} to {target} chars, keeping the first {head_n} and the last {tail_n}; re-run the tool over a narrower range to see the elided middle)\n\n{tail}"
    )
}

/// T69 (C2): the window the crossing test keeps free for one response.
/// `max_tokens` for a reasoning model id
/// ([`crate::config::looks_like_reasoning_model`], the test `init` uses);
/// for any other model the smaller of `max_tokens` and a quarter of the
/// window. Only the crossing test reads this: the request still carries
/// `max_tokens` as configured.
fn response_reserve(model: &str, max_tokens: u32, window: u64) -> u64 {
    let full = u64::from(max_tokens);
    if crate::config::looks_like_reasoning_model(model) {
        full
    } else {
        full.min(window / RESPONSE_RESERVE_WINDOW_DIVISOR)
    }
}

/// T69 (C1): may a proactive fold be taken now? Yes when this turn has
/// not folded yet, or when at least [`AUTO_COMPACT_TAIL_ROUND_TRIPS`]
/// round trips have completed since its last fold of either kind. A
/// round trip is counted as [`round_trips`] counts it, one per model
/// response, so a reply that drew a nudge and no tool call counts too.
///
/// Without the margin a turn whose occupancy after a fold is still over
/// the trigger folded again after ONE new round trip: the tail keeps two,
/// the summary counts as a third, so the fold replaced the old summary
/// and one round trip with a new summary. 36 of 38 second and third
/// proactive folds in the 19 runs of the kickoff 4 report (Part B) were
/// that, and 11 of those 36 freed less than 1/16 of the history.
fn fold_margin_met(round_trips_since_fold: Option<usize>) -> bool {
    round_trips_since_fold.is_none_or(|n| n >= AUTO_COMPACT_TAIL_ROUND_TRIPS)
}

/// T69 1c: collect the provider's kept-call notice (the server rejected
/// the rest of the model's output and the delivered tool calls were kept),
/// so the turn loop can write it into the session file as well.
fn note_kept_calls(ev: &crate::provider::StreamEvent, kept: &mut Vec<String>) {
    if let crate::provider::StreamEvent::Notice(n) = ev {
        if n.starts_with(crate::provider::openai_compat::KEPT_CALLS_NOTICE_PREFIX) {
            kept.push(n.clone());
        }
    }
}

/// The stream-event mapping the turn loop hands the provider. A free
/// function since T42, because the loop now has TWO send sites (the send
/// and its one recovery retry) and they must surface deltas identically.
fn stream_event_to_agent(ev: crate::provider::StreamEvent) -> AgentEvent {
    match ev {
        crate::provider::StreamEvent::TextDelta(t) => AgentEvent::TextDelta(t),
        crate::provider::StreamEvent::ThinkingDelta(t) => AgentEvent::ThinkingDelta(t),
        crate::provider::StreamEvent::ToolUseStarted { name } => AgentEvent::ToolStart { name },
        // D19: a provider that adapted the request and wants to say so once.
        crate::provider::StreamEvent::Notice(n) => AgentEvent::Notice(n),
    }
}

/// One model response is one round-trip, so counting assistant messages
/// counts round-trips. Works for either compaction rule, which is why the
/// seam and the in-turn path can share one outcome line.
fn round_trips(history: &[RequestMessage]) -> usize {
    history.iter().filter(|m| m.role == Role::Assistant).count()
}

/// Serialized size of a history, for the outcome line. A failure to
/// serialize cannot happen for data that came off the wire, and reporting
/// `0` is better than failing a compaction over a notice.
fn history_bytes(history: &[RequestMessage]) -> u64 {
    serde_json::to_string(history).map_or(0, |s| s.len() as u64)
}

/// T20 verbatim-tail boundary: the index of the LAST user message that
/// contains no ToolResult block. Everything from there to the end of history
/// is kept verbatim (the last user-initiated exchange), which can never
/// split a tool_use/tool_result pair: every tool_result lives in a user
/// message that HAS one, so the pair sits entirely inside the tail. `None`
/// means no such message exists and the summary stands alone.
fn compact_tail_start(history: &[RequestMessage]) -> Option<usize> {
    history.iter().rposition(|m| {
        m.role == Role::User
            && !m
                .content
                .iter()
                .any(|b| matches!(b, ContentBlock::ToolResult { .. }))
    })
}

/// T40 auto-compaction boundary, DISTINCT from [`compact_tail_start`] and
/// deliberately so. `/compact`'s rule walks back to the last plain user
/// message, which mid-turn IS the current task prompt: the whole turn would
/// be "tail" and the compaction would free nothing: exactly the case T39
/// F4 died in. This rule instead cuts inside the turn.
///
/// Returns the index where the retained tail of the last `k` round-trips
/// begins, or `None` when there is nothing to fold (invariant (e): a turn
/// with fewer than `k + 1` completed round-trips is left alone).
///
/// A completed round-trip inside a turn is exactly TWO messages (the
/// assistant response and the user message answering its `tool_use` blocks),
/// so at the safe point `history[turn_start + 1..]` is a run of such
/// pairs and cutting `2 * k` back from the end always lands on an assistant
/// message: invariants (b) and (c) hold by arithmetic, not by inspection.
/// An ODD count means the run is not pairs after all (a `PauseTurn` append,
/// say), and the fail-closed answer is to not compact at all.
fn auto_compact_tail_start(
    history: &[RequestMessage],
    turn_start: usize,
    k: usize,
) -> Option<usize> {
    if !auto_compact_folds(history.len(), turn_start, k) {
        return None;
    }
    Some(history.len() - 2 * k)
}

/// The foldability test of [`auto_compact_tail_start`], on a LENGTH rather
/// than a slice, so the advisory site can ask it about a history that does
/// not exist yet.
fn auto_compact_folds(history_len: usize, turn_start: usize, k: usize) -> bool {
    match history_len.checked_sub(turn_start + 1) {
        Some(after) => after % 2 == 0 && after / 2 >= k + 1,
        None => false,
    }
}

/// T40 rider: will the NEXT safe point have enough to fold?
///
/// Asked at the advisory site, where the response just received and the
/// tool results answering it are not in history yet but will be by the time
/// the safe point runs: two more messages, one more round-trip. Testing it
/// HERE is what keeps a turn from deciding to compact and then printing the
/// ordinary advisory instead, which read as a contradiction.
///
/// T44: this test covers a crossing nothing can fold; it never covered a
/// turn ENDING between the decision and the safe point, which is why the
/// "compacting automatically" line is now printed at the safe point rather
/// than here.
fn auto_compact_will_fold(history_len: usize, turn_start: usize, k: usize) -> bool {
    auto_compact_folds(history_len + 2, turn_start, k)
}

/// T44: did an overflow-recovery fold free enough to be worth returning on?
///
/// Pure, and the ONLY path from a fold's byte figures to the arm decision,
/// so the threshold can be pinned at its exact boundary rather than inferred
/// from a whole turn. Saturating on purpose: a fold can GROW the history,
/// which is measured behaviour and exactly the case this gate exists for
/// (desktop experiment 6 recorded `29756 -> 29851`).
///
/// `before_bytes == 0` cannot come off a real fold (a history with a task
/// prompt in it is never zero bytes); it answers true, which is the
/// pre-T44 behaviour and keeps the arithmetic total.
fn overflow_fold_freed_enough(before_bytes: u64, after_bytes: u64) -> bool {
    before_bytes.saturating_sub(after_bytes)
        >= before_bytes / OVERFLOW_FOLD_MIN_FREED_DIVISOR
}

/// T40 merge: the history after a successful auto-compaction.
///
/// `[ task prompt verbatim ] + [ assistant summary, user resume ] + [ tail ]`
///
/// Alternation-safe by construction on both wires: the prompt is a user
/// message, the summary an assistant one, the resume a user one, and the
/// tail always opens with an assistant message (see
/// [`auto_compact_tail_start`]).
///
/// The prompt is cloned VERBATIM (invariant (a)) and never merged into or
/// prefixed: in a one-shot run it is the only statement of the task, and a
/// model handed a paraphrase of its assignment does the wrong job.
fn auto_compacted_history(
    summary: &str,
    history: &[RequestMessage],
    turn_start: usize,
    tail_start: usize,
) -> Vec<RequestMessage> {
    let mut out = Vec::with_capacity(3 + history.len() - tail_start);
    out.push(history[turn_start].clone());
    out.push(RequestMessage {
        role: Role::Assistant,
        content: vec![ContentBlock::Text {
            text: format!("{COMPACT_SUMMARY_HEADER}\n{summary}"),
        }],
    });
    out.push(RequestMessage {
        role: Role::User,
        content: vec![ContentBlock::Text {
            text: AUTO_COMPACT_RESUME.to_string(),
        }],
    });
    out.extend(history[tail_start..].iter().cloned());
    out
}

/// T66 P2: `Some(t)` when a reply is reasoning and no answer: every Text
/// block is blank and some Thinking block is not. `t` is the reported
/// output tokens, else the Thinking characters over four.
fn reasoning_only_tokens(content: &[ContentBlock], output_tokens: Option<u64>) -> Option<u64> {
    let mut thinking_chars: u64 = 0;
    let mut thought = false;
    for b in content {
        match b {
            ContentBlock::Text { text } if !text.trim().is_empty() => return None,
            ContentBlock::Thinking { thinking, .. } => {
                thought |= !thinking.trim().is_empty();
                thinking_chars += thinking.chars().count() as u64;
            }
            _ => {}
        }
    }
    if !thought {
        return None;
    }
    Some(output_tokens.unwrap_or(thinking_chars / 4))
}

/// T20 merge: the new history after a successful compact. Alternation-safe
/// on BOTH wires by construction: with a tail, the summary is PREPENDED as
/// a leading Text block inside the tail's first user message (never a new
/// message, so no two consecutive user messages exist); with no tail, the
/// history becomes one user message holding the summary.
fn compacted_history(summary: &str, history: &[RequestMessage]) -> Vec<RequestMessage> {
    let summary_text = format!("{COMPACT_SUMMARY_HEADER}\n{summary}");
    match compact_tail_start(history) {
        Some(i) => {
            let mut first = history[i].clone();
            let mut content = Vec::with_capacity(first.content.len() + 1);
            content.push(ContentBlock::Text { text: summary_text });
            content.append(&mut first.content);
            first.content = content;
            let mut out = Vec::with_capacity(history.len() - i);
            out.push(first);
            out.extend(history[i + 1..].iter().cloned());
            out
        }
        None => vec![RequestMessage {
            role: Role::User,
            content: vec![ContentBlock::Text { text: summary_text }],
        }],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user_text(t: &str) -> RequestMessage {
        RequestMessage {
            role: Role::User,
            content: vec![ContentBlock::Text { text: t.into() }],
        }
    }

    fn assistant_text(t: &str) -> RequestMessage {
        RequestMessage {
            role: Role::Assistant,
            content: vec![ContentBlock::Text { text: t.into() }],
        }
    }

    fn assistant_tool_use(id: &str) -> RequestMessage {
        RequestMessage {
            role: Role::Assistant,
            content: vec![ContentBlock::ToolUse {
                id: id.into(),
                name: "read".into(),
                input: serde_json::json!({}),
                input_raw: None,
                provider_state: None,
            }],
        }
    }

    fn user_tool_result(id: &str) -> RequestMessage {
        RequestMessage {
            role: Role::User,
            content: vec![ContentBlock::ToolResult {
                tool_use_id: id.into(),
                content: "result".into(),
                is_error: false,
            }],
        }
    }

    #[test]
    fn tail_starts_at_last_plain_user_message() {
        // u a u(toolresult-free) a(tool_use) u(tool_result) a: the tail must
        // start at index 2, keeping the whole final exchange including its
        // tool_use/tool_result pair.
        let h = vec![
            user_text("one"),
            assistant_text("a1"),
            user_text("two"),
            assistant_tool_use("tu_1"),
            user_tool_result("tu_1"),
            assistant_text("a2"),
        ];
        assert_eq!(compact_tail_start(&h), Some(2));
    }

    #[test]
    fn tool_result_only_user_messages_never_start_the_tail() {
        // The only user messages after index 0 carry tool_results; the tail
        // must reach back to the plain prompt at 0.
        let h = vec![
            user_text("go"),
            assistant_tool_use("tu_1"),
            user_tool_result("tu_1"),
            assistant_tool_use("tu_2"),
            user_tool_result("tu_2"),
            assistant_text("done"),
        ];
        assert_eq!(compact_tail_start(&h), Some(0));
    }

    #[test]
    fn mixed_user_message_with_a_tool_result_is_not_a_boundary() {
        // A user message holding text AND a tool_result is still an answer
        // to a tool_use: cutting there would split the pair.
        let mixed = RequestMessage {
            role: Role::User,
            content: vec![
                ContentBlock::ToolResult {
                    tool_use_id: "tu_1".into(),
                    content: "r".into(),
                    is_error: false,
                },
                ContentBlock::Text { text: "note".into() },
            ],
        };
        let h = vec![user_text("go"), assistant_tool_use("tu_1"), mixed];
        assert_eq!(compact_tail_start(&h), Some(0));
    }

    #[test]
    fn no_plain_user_message_means_no_tail() {
        let h = vec![user_tool_result("tu_0"), assistant_text("a")];
        assert_eq!(compact_tail_start(&h), None);
        let merged = compacted_history("S", &h);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].role, Role::User);
        match &merged[0].content[..] {
            [ContentBlock::Text { text }] => {
                assert!(text.starts_with(COMPACT_SUMMARY_HEADER));
                assert!(text.ends_with("\nS"));
            }
            other => panic!("summary-only message expected: {other:?}"),
        }
    }

    #[test]
    fn empty_history_has_no_tail() {
        assert_eq!(compact_tail_start(&[]), None);
    }

    #[test]
    fn single_exchange_history_keeps_itself_as_the_tail() {
        let h = vec![user_text("only"), assistant_text("reply")];
        assert_eq!(compact_tail_start(&h), Some(0));
        let merged = compacted_history("S", &h);
        assert_eq!(merged.len(), 2);
        // Summary prepended INSIDE the first user message: one leading Text
        // block, then the original content, roles alternating as before.
        match &merged[0].content[..] {
            [ContentBlock::Text { text: s }, ContentBlock::Text { text: orig }] => {
                assert!(s.starts_with(COMPACT_SUMMARY_HEADER));
                assert_eq!(orig, "only");
            }
            other => panic!("merged first message: {other:?}"),
        }
        assert_eq!(merged[1], assistant_text("reply"));
    }

    // ---- T40 auto-compaction history rule (invariants a-e) ----

    /// [prompt][A1][U1][A2][U2][A3][U3]: three completed round-trips, the
    /// minimum that folds at K=2.
    fn turn_history(round_trips: usize) -> Vec<RequestMessage> {
        let mut h = vec![user_text("the task")];
        for i in 1..=round_trips {
            h.push(assistant_tool_use(&format!("tu_{i}")));
            h.push(user_tool_result(&format!("tu_{i}")));
        }
        h
    }

    #[test]
    fn auto_compact_keeps_the_turn_prompt_byte_identical() {
        // Invariant (a): in a one-shot run the prompt is the only statement
        // of the task, so it is cloned, never merged into or prefixed.
        let h = turn_history(3);
        let tail = auto_compact_tail_start(&h, 0, 2).unwrap();
        let merged = auto_compacted_history("S", &h, 0, tail);
        assert_eq!(merged[0], h[0]);
        match &merged[0].content[..] {
            [ContentBlock::Text { text }] => assert_eq!(text, "the task"),
            other => panic!("prompt must survive verbatim and alone: {other:?}"),
        }
    }

    #[test]
    fn auto_compact_tail_pairs_every_tool_use_with_its_result() {
        // Invariant (b): no tool_use in the retained tail is unanswered, and
        // no tool_result answers a tool_use that was folded away.
        let h = turn_history(4);
        let tail = auto_compact_tail_start(&h, 0, 2).unwrap();
        let merged = auto_compacted_history("S", &h, 0, tail);
        let uses: Vec<&str> = merged
            .iter()
            .flat_map(|m| m.content.iter())
            .filter_map(|b| match b {
                ContentBlock::ToolUse { id, .. } => Some(id.as_str()),
                _ => None,
            })
            .collect();
        let results: Vec<&str> = merged
            .iter()
            .flat_map(|m| m.content.iter())
            .filter_map(|b| match b {
                ContentBlock::ToolResult { tool_use_id, .. } => Some(tool_use_id.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(uses, results, "every tool_use answered, no orphan results");
        assert_eq!(uses, vec!["tu_3", "tu_4"], "the last two round-trips");
    }

    #[test]
    fn auto_compact_cuts_at_a_pair_boundary() {
        // Invariant (c): the retained tail always OPENS with the assistant
        // message of a round-trip, never mid-pair. That is also what keeps
        // the merge alternation-safe after the user-role resume message.
        for rt in 3..8 {
            let h = turn_history(rt);
            let tail = auto_compact_tail_start(&h, 0, 2).unwrap();
            assert_eq!(h[tail].role, Role::Assistant, "round_trips={rt}");
            let merged = auto_compacted_history("S", &h, 0, tail);
            for pair in merged.windows(2) {
                assert_ne!(pair[0].role, pair[1].role, "roles alternate (round_trips={rt})");
            }
            assert_eq!(merged[0].role, Role::User, "history opens on a user message");
        }
    }

    #[test]
    fn auto_compact_retains_exactly_k_round_trips() {
        // Invariant (d). Beyond the K+1 minimum the retained count does not
        // grow with the turn: a longer turn folds more, never keeps more.
        for rt in 3..8 {
            let h = turn_history(rt);
            let tail = auto_compact_tail_start(&h, 0, 2).unwrap();
            assert_eq!(h.len() - tail, 4, "2 round-trips = 4 messages (round_trips={rt})");
            let merged = auto_compacted_history("S", &h, 0, tail);
            // prompt + summary pair + 2 round-trips, whatever the turn length.
            assert_eq!(merged.len(), 7, "round_trips={rt}");
        }
    }

    #[test]
    fn auto_compact_leaves_a_turn_with_too_few_round_trips_alone() {
        // Invariant (e): fewer than K+1 completed round-trips is nothing to
        // fold: the tail would be the whole turn.
        for rt in 0..3 {
            assert_eq!(auto_compact_tail_start(&turn_history(rt), 0, 2), None, "round_trips={rt}");
        }
        assert!(auto_compact_tail_start(&turn_history(3), 0, 2).is_some());
    }

    #[test]
    fn will_fold_predicts_the_safe_point_one_round_trip_ahead() {
        // At the advisory site the current response and its results are not
        // in history yet. K=2 needs 3 completed round-trips at the safe
        // point, so the site must say yes from 2 completed onward.
        for (completed, expected) in [(0, false), (1, false), (2, true), (3, true)] {
            let h = turn_history(completed);
            assert_eq!(
                auto_compact_will_fold(h.len(), 0, 2),
                expected,
                "{completed} completed round-trips at the advisory site"
            );
            // And it agrees with what the safe point will actually find.
            let at_safe_point = turn_history(completed + 1);
            assert_eq!(
                auto_compact_tail_start(&at_safe_point, 0, 2).is_some(),
                expected,
                "prediction must match the safe point ({completed} + 1)"
            );
        }
    }

    #[test]
    fn round_trips_counts_model_responses() {
        assert_eq!(round_trips(&turn_history(0)), 0, "a bare prompt");
        assert_eq!(round_trips(&turn_history(3)), 3);
        assert_eq!(round_trips(&[]), 0);
    }

    #[test]
    fn auto_compact_declines_a_history_that_is_not_whole_pairs() {
        // Fail-closed: an odd message count after the prompt means the run is
        // not round-trip pairs (a PauseTurn append, say). Cutting arithmetic
        // would be wrong there, so nothing is cut.
        let mut h = turn_history(3);
        h.push(assistant_text("paused"));
        assert_eq!(auto_compact_tail_start(&h, 0, 2), None);
    }

    #[test]
    fn auto_compact_summary_is_spoken_by_the_assistant_and_carries_the_marker() {
        let h = turn_history(3);
        let tail = auto_compact_tail_start(&h, 0, 2).unwrap();
        let merged = auto_compacted_history("SUMMARY BODY", &h, 0, tail);
        assert_eq!(merged[1].role, Role::Assistant);
        match &merged[1].content[..] {
            [ContentBlock::Text { text }] => {
                assert!(text.starts_with(COMPACT_SUMMARY_HEADER));
                assert!(text.ends_with("\nSUMMARY BODY"));
            }
            other => panic!("summary message: {other:?}"),
        }
        assert_eq!(merged[2].role, Role::User);
        match &merged[2].content[..] {
            [ContentBlock::Text { text }] => assert_eq!(text, AUTO_COMPACT_RESUME),
            other => panic!("resume message: {other:?}"),
        }
    }

    #[test]
    fn auto_compact_honours_a_turn_start_after_earlier_history() {
        // A REPL session with pre-turn history: everything before the
        // CURRENT turn's prompt is folded away too.
        let mut h = vec![user_text("older"), assistant_text("older reply")];
        let turn_start = h.len();
        h.extend(turn_history(3));
        let tail = auto_compact_tail_start(&h, turn_start, 2).unwrap();
        let merged = auto_compacted_history("S", &h, turn_start, tail);
        assert_eq!(merged.len(), 7);
        match &merged[0].content[..] {
            [ContentBlock::Text { text }] => assert_eq!(text, "the task"),
            other => panic!("the CURRENT turn's prompt leads: {other:?}"),
        }
    }

    #[test]
    fn a_second_fold_of_one_turn_must_be_told_the_prompt_moved_to_zero() {
        // F1, found by the v0.29.0 code review. The first fold puts the
        // prompt at index 0, so a second fold of the SAME turn has to be
        // given 0. Told the original index instead, it keeps whatever has
        // moved into that slot.
        let mut h = vec![
            user_text("older"),
            assistant_text("older reply"),
            user_text("older 2"),
            assistant_text("older reply 2"),
            user_text("older 3"),
            assistant_text("older reply 3"),
        ];
        let turn_start = h.len();
        h.extend(turn_history(3));
        let tail = auto_compact_tail_start(&h, turn_start, 2).unwrap();
        let once = auto_compacted_history("S1", &h, turn_start, tail);

        // The turn runs on: three more round-trips on the folded history.
        let mut grown = once;
        for i in 4..=6 {
            grown.push(assistant_tool_use(&format!("tu_{i}")));
            grown.push(user_tool_result(&format!("tu_{i}")));
        }
        let tail2 = auto_compact_tail_start(&grown, 0, 2).unwrap();
        let twice = auto_compacted_history("S2", &grown, 0, tail2);
        assert_eq!(twice[0], h[turn_start], "the prompt survives BOTH folds");

        // And what the fix exists to prevent, spelled out: the stale index
        // now addresses a tool_result whose tool_use this very fold removes.
        let stale = auto_compacted_history("S2", &grown, turn_start, tail2);
        assert!(
            matches!(stale[0].content[..], [ContentBlock::ToolResult { .. }]),
            "stale index keeps an orphan tool_result: {:?}",
            stale[0]
        );
    }

    #[test]
    fn the_overflow_fold_gate_sits_exactly_at_one_sixteenth() {
        // The boundary itself, from both sides, at a size where 1/16 is
        // exact: 16000/16 = 1000, so freeing 1000 passes and 999 fails.
        assert!(overflow_fold_freed_enough(16_000, 15_000), "freed 1000 of 16000");
        assert!(!overflow_fold_freed_enough(16_000, 15_001), "freed 999 of 16000");
        // And the constant is what puts it there.
        assert_eq!(OVERFLOW_FOLD_MIN_FREED_DIVISOR, 16);
    }

    #[test]
    fn the_overflow_fold_gate_separates_the_measured_bands() {
        // Desktop experiment 6's own numbers, both bands. The useless folds
        // are the three that preempted arm (b); the useful ones are the
        // advisory folds from the same cells.
        for (before, after) in [(29_756, 29_851), (29_972, 29_972), (27_734, 27_672)] {
            assert!(
                !overflow_fold_freed_enough(before, after),
                "exp-6 useless fold {before} -> {after} must fall through"
            );
        }
        for (before, after) in [(48_400, 29_756), (36_119, 29_972), (29_805, 27_734)] {
            assert!(
                overflow_fold_freed_enough(before, after),
                "exp-6 working fold {before} -> {after} must count as recovery"
            );
        }
    }

    #[test]
    fn a_fold_that_grew_the_history_never_counts_as_recovery() {
        // Saturating arithmetic, not a wrap: +95 bytes is not 18 exabytes.
        assert!(!overflow_fold_freed_enough(100, 1_000));
        assert!(!overflow_fold_freed_enough(u64::MAX, u64::MAX));
    }

    #[test]
    fn the_two_compaction_rules_stay_distinct() {
        // The whole point of T40's rule: /compact's boundary walks back to
        // the task prompt mid-turn (freeing nothing), and the auto rule cuts
        // inside the turn instead.
        let h = turn_history(4);
        assert_eq!(compact_tail_start(&h), Some(0), "/compact keeps the whole turn");
        assert_eq!(auto_compact_tail_start(&h, 0, 2), Some(5), "auto cuts inside it");
    }

    #[test]
    fn merge_never_creates_consecutive_user_messages() {
        let h = vec![
            user_text("one"),
            assistant_text("a1"),
            user_text("two"),
            assistant_tool_use("tu_1"),
            user_tool_result("tu_1"),
            assistant_text("a2"),
        ];
        let merged = compacted_history("S", &h);
        assert_eq!(merged.len(), 4); // tail from index 2, summary inside its head
        assert_eq!(merged[0].role, Role::User);
        for pair in merged.windows(2) {
            assert!(
                !(pair[0].role == Role::User && pair[1].role == Role::User),
                "consecutive user messages after merge"
            );
        }
        // The tool_use/tool_result pair survived intact.
        assert_eq!(merged[1], assistant_tool_use("tu_1"));
        assert_eq!(merged[2], user_tool_result("tu_1"));
    }

    // v045 P: the estimator.

    fn pending_user(texts: &[&str]) -> Vec<RequestMessage> {
        vec![
            user_text("the task"),
            assistant_text("ok"),
            RequestMessage {
                role: Role::User,
                content: texts
                    .iter()
                    .map(|t| ContentBlock::ToolResult {
                        tool_use_id: "t".into(),
                        content: (*t).to_string(),
                        is_error: false,
                    })
                    .collect(),
            },
        ]
    }

    #[test]
    fn presend_estimate_without_dense_chars_is_todays_estimate() {
        for texts in [
            vec![""],
            vec!["a"],
            vec!["abc", "defgh"],
            vec!["line of notes\n"; 120].iter().map(|s| *s).collect::<Vec<_>>(),
            vec!["x\ty\r\nz"; 7].iter().map(|s| *s).collect::<Vec<_>>(),
        ] {
            let h = pending_user(&texts);
            assert_eq!(presend_pending_estimate(&h), pending_input_estimate(&h), "{texts:?}");
        }
    }

    #[test]
    fn dense_chars_are_non_ascii_and_controls_other_than_newline_return_tab() {
        for c in ['\u{0}', '\u{1b}', '\u{7f}', '\u{fffd}', 'e', '\u{e9}'] {
            let want = !matches!(c, 'e');
            assert_eq!(is_dense_char(c), want, "{c:?}");
        }
        for c in ['\n', '\r', '\t', ' ', '~', 'A'] {
            assert!(!is_dense_char(c), "{c:?}");
        }
        // 4 plain + 2 dense: 4/4 + 2*3/2 = 4.
        let h = pending_user(&["ab\u{fffd}c\u{1}d"]);
        assert_eq!(presend_pending_estimate(&h), 1 + 3);
    }

    /// Measured requests (tests/fixtures/presend/estimator_table.tsv: the
    /// previous response's tokens, the pending plain and dense characters,
    /// and the server's prompt count, Qwen3.5-4B at a window of 8192): at
    /// margin 0 the check acts on exactly the requests the server rejected,
    /// 16 of 190, and on none that fit.
    #[test]
    fn presend_acts_on_exactly_the_logged_overflows() {
        let table = include_str!("../../tests/fixtures/presend/estimator_table.tsv");
        let (mut rows, mut acted, mut overflowed) = (0u64, 0u64, 0u64);
        for line in table.lines().filter(|l| !l.starts_with('#')) {
            let f: Vec<&str> = line.split('\t').collect();
            let num = |i: usize| f[i].parse::<u64>().unwrap();
            let (base, plain, dense, server) = (num(1), num(2), num(3), num(4));
            let over = server > 8192;
            let act = presend_acts(presend_estimate(base, plain, dense, 0), 8192);
            assert_eq!(act, over, "{line}");
            rows += 1;
            acted += u64::from(act);
            overflowed += u64::from(over);
        }
        assert_eq!((rows, overflowed, acted), (190, 16, 16));
    }

    #[test]
    fn presend_estimate_credits_freed_older_chars_at_a_quarter() {
        assert_eq!(presend_estimate(8000, 400, 0, 0), 8100);
        assert_eq!(presend_estimate(8000, 400, 0, 1000), 7850);
        assert_eq!(presend_estimate(8000, 0, 100, 0), 8150);
        assert_eq!(presend_estimate(10, 0, 0, 1000), 0, "saturating");
        assert!(presend_acts(8192, 8192));
        assert!(!presend_acts(8191, 8192));
    }
}
