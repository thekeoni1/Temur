# Using temur day to day

This guide assumes temur is installed (README "Install" and
"Quickstart"). It walks one real interactive session, then the full
command, session, context, and configuration reference, the one-shot
scripting recipes, skills, and the key-isolation model.

> **Capture note.** Every transcript below is from a real run, captured
> 2026-07-28 against a local llama.cpp server (image `server-b10068`)
> serving Qwen3-4B-Instruct-2507 Q4_K_M with the compact prompt profile,
> in a scratch directory `/home/dev/demo` (sections that state their own
> capture setup inline, like "/compact", differ only as stated). Input was piped, where a
> terminal would echo the typed line after `>`; the transcripts show the
> input inline exactly as a terminal session displays it. The startup
> version banner (`temur <version> (model=..., thinking=...)`, followed
> for an openai-compat profile by its endpoint label) is
> omitted so this document does not go stale on version bumps.
>
> These transcripts predate the approval default. They were captured
> before mutating tool calls started asking first, so no `write`, `edit`
> or `bash` call in them shows an approval step. In an interactive
> session today each of those calls is preceded by one approval
> exchange, shown once under "Approval mode" below; nothing else about
> the transcripts changes. The `-p` examples differ by more than a
> prompt: a one-shot run refuses mutating calls outright unless
> `--allow-mutations` is passed, so reproducing the `-p` transcripts
> that call bash needs that flag. See "Approval mode" for both rules.

## A worked interactive session

Start temur with no arguments. On a terminal you get the TUI (markdown
rendering, Tab completion, a status row; see [TUI.md](TUI.md)); when
stdin or stdout is piped you get the plain line REPL shown here. Both
render the same underlying events, so everything below applies to both.
`--tui` and `--plain` force the choice, with one limit: the TUI needs a
real terminal on both stdin and stdout, so `--tui` against a pipe is a
usage error naming the two alternatives. Use `-p "..."` for piped
one-shot input, or `--plain` for the line REPL.

A small real task, followed by `/status`. The transcript predates
v0.36.0, so its `/status` block lacks the `endpoint:` line that an
openai-compat profile has printed since then.

```
> Create a script greet.sh that prints a greeting to the current user, then run it to show it works.
  → write
  ✓ write: /home/dev/demo/greet.sh
  → bash
  ✓ bash: chmod +x greet.sh && ./greet.sh
The script `greet.sh` has been created and successfully executed. It prints a greeting to the current user, "Hello, dev!".
  (turn: 8372 in / 101 out, cache read 8328 write — — session: 8372 in / 101 out, cache read 8328 write —)
> /status
  [!] profile: (none — base config)
  [!] provider: openai-compat · model: qwen3-4b
  [!] thinking: off · max_tokens: 1024 (from config) · prompt: compact
  [!] context: ~2872 of 8192 tokens used
  [!] session file: /home/dev/.local/state/temur/sessions/demo-9bc590dd6def5c8d.json · session: (default)
> bye
```

What each kind of line means:

- `> ` is the input prompt. Lines starting with `/` are commands
  (`/help` lists them all); they never reach the model.
- `  → write` announces a tool call starting.
- `  ✓ write: /home/dev/demo/greet.sh` is that tool call finishing;
  the text after the name is the tool's own one-line summary of what it
  did. A failed call shows `✗` instead, followed by the first line of
  its error, and failure is not fatal: the whole error text goes back
  to the model, which adjusts and retries.
- Unprefixed text is the assistant's reply (the TUI renders it as
  markdown; the plain REPL prints it raw).
- `  (turn: ... session: ...)` closes every turn with token usage:
  this turn's input/output and cache read/write, then the running
  session totals.
- `  [!]` marks notices: `/status` output, warnings (for example
  `[!] context: ~3495 of 4096 tokens used; /compact frees the window
  by summarizing the conversation, or start a new session` when a
  small context window fills up; see "/compact" below), and safety
  stops such as `[!] stopped: two tool calls alternated 3 times in a
  row` (the doom-loop guard; both examples are from real runs).
- A row of dots (`.`) is streamed thinking activity, shown as a
  passive indicator. On the anthropic provider thinking is off by
  default (`/thinking on` flips it for the session). A reasoning model
  on an OpenAI-compatible server thinks whenever its server lets it; see
  "Picking and keeping a model".

To leave: `exit`, `quit`, or Ctrl+D (EOF); temur prints `bye`. Ctrl+C
during a turn interrupts the turn and leaves the program running
(details in [TUI.md](TUI.md), "Turn interruption").

### Pasting, interrupting, and the way out

A paste is one prompt. A paste of any length arrives in the input
line as text, each newline drawn as a dim return glyph, and nothing is
sent until you press Enter, which submits the whole block as a SINGLE
prompt with its line breaks intact. Only trailing whitespace is
trimmed, so pasted indentation survives; a block that is nothing but
whitespace is not sent. A multi-line paste that begins with `/` is
sent as a prompt. Only a single-line input starting with `/` is a
command.

The input line is not a text editor. It shows a multi-line paste on
one row with return glyphs where the breaks are, and you can move
through it and delete from it, but there is no cursor movement between
lines and no editing of a block as a block.

Interrupting drops whatever was queued behind it. Esc during a turn
interrupts it; in the plain REPL, Ctrl+C does too. If input was still
arriving when you interrupt (a long paste still draining, say), that
input is DISCARDED: it does not reach the input line and it does not
start another turn once the interrupted one ends. Delivering it would
start the next turn the moment the current one stopped, and the
interrupt would read as if it did nothing.

A file search can be interrupted, and bounds itself. `glob` and
`grep` check for an interrupt on every entry they visit, so Esc stops a
search over a large tree instead of waiting for it to finish. Each walk
is also bounded on its own: after 200,000 entries visited or ten
seconds, whichever comes first, the search returns what it found so far
followed by one line saying it stopped and to narrow the path or
pattern. The limits apply to the WALK. A search that completes is
unaffected, and the existing caps on how many results are shown are
unchanged. `grep` also skips, without reading it, any text file over
32 MiB, and ends its result with a line counting the files it skipped
and pointing at bash. Both bounds exist because a working directory on a mounted
Windows drive can be hundreds of thousands of entries deep and minutes
slow. A `glob` pattern that is a comma-separated list of names, such as
`alpha.txt,beta.txt`, is read as alternatives, and the output ends with
a line saying how many.

Double Ctrl+C force-quits. Two Ctrl+C presses within two seconds
during a turn quit the program, whatever else arrived between them.
That is the escape hatch when a turn will not stop; it exits 130.

## Command reference

Inside a session, any input line starting with `/` is a command: it
never reaches the model or the history (which also means a literal
message starting with `/` cannot be sent):

- `/help` - list commands
- `/status` - profile, provider, model, the endpoint of an openai-compat
  profile (`local 127.0.0.1:8080`, `local network gpu-box:8080` or
  `hosted api.example.com`), thinking,
  prompt profile, context use, an estimated session cost when the active
  profile is
  keyed and priced (see "Cost estimate"), permission rules, session file
- `/model` - list profiles, then two hint lines saying what a
  non-profile argument does · `/model <name>` - switch profiles
  mid-session · `/model <model-id>` - switch the model WITHIN the
  active provider (profile names win on collision; endpoint,
  credentials, limits, and prompt profile stay; a bad id surfaces as
  the provider's error on the next turn; if the id is absent from the
  last `/models` listing an advisory notice says so, without blocking).
  Exception - the cross-provider hop: a `claude-*` id on a
  non-anthropic provider with an anthropic profile configured switches
  to that profile instead (the exact-model match, else the first
  anthropic profile by name), then applies the id on top when it is
  not the profile's own model; the notice names the profile. An id the
  active provider listed in `/models` always switches
  literally, and with no anthropic profile a hint notice explains the
  hop. · `/model <model-id> --save` - the same switch, persisted to
  config.json on success (a surgical edit: your key order and unknown
  fields survive; when a profile is active - including one a hop just
  activated - the save site is that profile's `model` and the notice
  names it) · `/model --save` - persist the currently active model;
  `/model <profile> --save` - switch to the profile, then write it as
  the startup `profile` key in config.json (the same surgical edit,
  made only when the switch succeeds)
- `/models` - list model ids from the active provider (live GET; ids
  feed `/model` Tab completion in the TUI)
- `/clear` - archive the conversation under a timestamped key and start
  fresh; the empty state is persisted immediately, so quitting and
  `--continue` resumes empty, and `/resume <key>` brings the archive back
- `/compact` - one model call summarizes the conversation, then the
  session continues from that summary plus the last user-initiated
  exchange kept verbatim (fail-closed: any error, interrupt, or empty
  summary leaves history untouched; the compacted state is persisted
  immediately, like `/clear`); the call can take as long as a turn, so
  the TUI shows `compacting` on its busy row, where Esc cancels it, and
  the plain REPL prints a `compacting` line before the call
- `/sessions` - list every saved session, all projects: name (or
  `(default)`), the directory it was recorded in, message count, file
  name, and a title derived from its first prompt; the active session
  is starred
- `/resume <session>` - switch to a saved session by name or file-name
  prefix; the saved history renders into the transcript as backscroll
- `/new <name>` - start a fresh named session for this project (the
  file is created on the first turn)
- `/thinking` · `/thinking on|off` - show or flip adaptive thinking for
  this session (only the anthropic provider uses it)

Under `--mock`/`--capture-sse` the state-mutating commands, and
`/models`, which is a live network GET, report themselves unavailable
to keep replays deterministic.

In the TUI (the default on a terminal; design notes and key bindings in
[TUI.md](TUI.md)), assistant replies render as
markdown (headings, emphasis, lists, quotes, links, and code blocks
behind a dim gutter) in the same monochrome, default-terminal-color
style; the plain REPL prints raw text unchanged. TUI command
ergonomics: `/`-input renders in the cyan accent, the status row shows
a live hint for the command being typed, and Tab cycles completions
in place (command names; profile names and `/models`-cached ids after
`/model`; `/sessions`-cached session keys after `/resume`; `on|off`
after `/thinking`) with BackTab reversing.

### /clear vs /new vs /resume

Every live run saves the conversation after each turn (the "Sessions"
section below has the full model). Three commands manage it; pick by
what you want to keep:

- `/clear` archives the current history to its own session file, then
  empties the session in place and persists the empty state immediately.
  The archive's key is the UTC time of the clear, `YYYYMMDD-HHMMSS` (a
  named session archives under `<name>-<stamp>`), and the notice prints
  it: `/resume <key>` brings the conversation back, and `/sessions` lists
  it. Clearing at a fresh prompt archives nothing. When the context
  advisory starts firing but you want to keep working in the same thread,
  `/compact` (next section) preserves a summary instead.
- `/new <name>` leaves the current transcript on disk and starts a
  fresh named session for this project. Use it when switching to a
  different piece of work you may want to return to; the old session
  stays resumable.
- `/resume <session>` switches to a saved session (by name or file-name
  prefix; `/sessions` lists everything, and the same key works at
  startup as `temur --resume <key>`). The saved history renders into
  the transcript as backscroll. Use it to pick an earlier thread back
  up, in this project or another (resuming another project's session
  warns that tools still run in the current directory).

## Sessions

Every live run saves the conversation after every round-trip, under
`$XDG_STATE_HOME/temur/sessions/` (fallback
`~/.local/state/temur/sessions/`). Sessions live under the state
directory because transcripts carry tool output and grow to megabytes.
Each working directory has a
**default session**, plus any number of **named sessions** created with
`/new <name>` (names keep `[A-Za-z0-9._-]` and cap at 32 chars). A plain
start begins a fresh default session; `temur --continue` resumes the
saved one instead.

`/sessions` lists everything saved, across all projects, newest first.
`/resume <key>`, or `temur --resume <key>` at startup, switches to a
saved session: a key is a session name (a name in the current project
wins; a globally-unique name works from anywhere; a duplicated one is an
error listing the candidates) or a file-name prefix, which is how
default sessions are addressed. Resuming renders the saved history into
the transcript as backscroll (prompts, replies, and tool names - tool
output and arguments are not replayed) and redirects saving to the
resumed file. Resuming another project's session warns that tools still
run in the current directory. A failed `/resume` (unknown key,
ambiguous key, unreadable file) changes nothing.

The saved history is provider-neutral, so a session recorded against
one provider resumes against another. Saves are atomic (write, fsync,
rename) and the FORMAT contains no timestamps, so a power cut at any
instant leaves the previous complete file, resumable on a clock-less
device.

When a turn ends on a provider error, the file also records that error
under `errors`: the message as the screen showed it (a registered API key
already replaced with `[redacted]`), the model, and the history length at
the time. A stored message longer than 1,000 characters is cut there and
marked `(truncated)`; what the screen showed is never cut. It keeps the
most recent 50. `/clear` and `/new` drop them with
the history they describe (the archive `/clear` writes keeps both), and
the key is absent from a session that has had no errors. The same list
records each time a llama.cpp server rejected part of a response and
temur kept the tool call it had delivered (see "The weak-model floor").

The save happens *within* a turn as well as at the end of one. An
agentic turn can run for many minutes across many tool calls, so the
session is written after each assistant message (before its tools run,
which is where a long turn spends its time) and again before each
following request; a `SIGKILL` costs at most the single request that
was in flight. Until v0.29.0 the file was written once, after the turn
returned, and 4 of 32 Terminal-Bench cells in T39 whose budget expired
left no session file at all. Replay runs (`--mock`) still write
nothing. The `/sessions` listing order comes from filesystem mtimes,
read at list time and used for nothing else: on a clock-less device
every file sorts equal and the listing falls back to name order. Past
the size cap the
file drops its oldest exchanges, always cutting at a message boundary
that keeps the remainder replayable; the in-memory conversation is
never trimmed. Two processes in one directory don't corrupt anything:
last complete writer wins.

A saved conversation is not overwritten by starting over. At startup, a
plain start (no `--continue` or `--resume`) copies the directory's
default file to an archive named by the UTC time, `YYYYMMDD-HHMMSS`,
empties the default file, and says so: "previous session archived as
<key>". A start that runs no turn therefore leaves one archive, not one
per start, and `--continue` after it resumes empty. `/clear` does the
same for the session it clears, and a named session archives as
`<name>-<stamp>`. `/resume <key>` brings an archive back and `/sessions`
lists them. An empty session archives nothing. A `/clear` archive larger
than the session size cap is trimmed like any save and says so. A
default file that exists but cannot be read is never overwritten: that
run goes unsaved and says why. Use `/new <name>` for a separate named
file. One-shot `temur -p` is the exception: it is scripted, so it saves
over the default file as before, and `temur --continue -p` chains onto
it. Archives accumulate in the sessions dir until you delete them.

## Context lifecycle

With a `context_window` configured, temur tracks an advisory estimate
of context use (the last response's reported input+output tokens) and
warns once per session when the conversation gets tight: at 80% of the
window, or when the remaining room is smaller than `max_tokens` (for a
model whose id does not mark it as a reasoning model, smaller than
`max_tokens` or a quarter of the window, whichever is less; "Picking and
keeping a model" lists the id fragments), whichever comes first. The advisory names both remedies: `/compact`
summarizes the conversation and continues in a fraction of the window;
a new session starts clean. The same advisory also fires immediately
at `--continue`/`--resume`/`/resume` when the restored session is
already past the threshold.

That estimate is one round-trip behind: it is what the last response
reported, so a large tool result appended since is invisible to it.
The check therefore runs a second time immediately before each request
goes out, adding a rough four-characters-per-token estimate of
everything appended since. Dense content defeats that average (G-code
measured about 1.2 characters per token in one experiment), so it
catches the ordinary large result rather than every one. What it misses
is handled further down: a separate check sizes each request against
the whole window before it is sent, and temur also recovers *after* a
server rejects an over-sized request. One crossing produces exactly one
line.

### Auto-compaction for unattended runs

The advisory assumes a reader. One-shot `-p` has none: the estimate
crosses the threshold, temur prints advice nobody will act on, and the
next request is rejected by the server for exceeding the window. That
is how T39's Terminal-Bench cells died on two different machines, and
`auto_compact` is the answer:

```json
"auto_compact": true
```

When it is on and the advisory would fire, the session compacts itself
at the next safe point and carries on with the turn. The default
follows the invocation, because the question is whether anyone is there
to act on the advice:

| Mode | Default | Why |
| --- | --- | --- |
| one-shot `-p` | on | nobody can type `/compact` |
| plain REPL | off | the advisory plus `/compact` already work |
| TUI | off | same |

This setting governs the advisory crossing only. When a request is
about to exceed the window, or the server has rejected one, temur may
compact in every mode, `"auto_compact": false` included; see "When the
server rejects the request anyway" below.

An explicit `true` or `false` wins in every mode: `true` enables the
same mechanism interactively, `false` restores advisory-only behaviour
in one-shot. It is a base-config key: whether an unattended run may
spend a summary call to survive depends on how temur was invoked, so a
`/model` switch must not change it.

Auto-compaction keeps a different shape from `/compact`. `/compact`'s
verbatim tail runs back to the last plain
user message, which *mid-turn* is the task prompt itself, so the whole
turn would be tail and the compaction would free nothing. Auto-
compaction instead cuts inside the turn:

```
[ the task prompt, verbatim ] + [ summary of the work so far ] + [ the last 2 round-trips ]
```

The prompt survives byte-identical because in a one-shot run it is the
only statement of the task, and a model handed a paraphrase of its
assignment does the wrong job. The cut always falls on a
`tool_use`/`tool_result` boundary, so no tool call is ever separated
from its result. A turn with fewer than three completed round-trips has
nothing to fold and is left alone. Such a crossing is not reported the
moment it happens, since the next round-trip may fold it; if the turn
ends and nothing ever folded, the ordinary advisory
prints then, and the once-per-session latch is left open so a later
turn can still compact.

On resume it works differently. When
`--continue`/`--resume` (or `/resume`) restores a session that is
already past the threshold, there is no turn to cut inside yet, so the
whole restored history is what folds and the ordinary `/compact` rule
is used instead. Resume is also the cheapest moment to do it: no
provider cache prefix is warm, so the one-time rebuild `/compact`
normally pays for is not paid at all.

A successful compaction reports what it did in round-trips and bytes:

```
[!] context: ~11942 of 12288 tokens used; compacting automatically
[!] compacted: 9 round-trip(s) summarized, 2 kept, ~48211 -> ~9820 bytes
```

Those byte figures are measured. Folding a single short round-trip
can cost more than it saves, and the line will say so.

Both lines print together, immediately before and after the fold they
describe.

It is bounded at three compactions per turn; a fourth crossing prints
the ordinary advisory and lets the request go out as it would have,
which may still be rejected. A failed summary call names the error and
continues uncompacted. Compaction
happens between round-trips, never in the middle of one, so a response
whose tool calls are still unanswered is never cut.

### When the server rejects the request anyway

Prediction is not enough on its own. A single capped tool result of
dense content can take one request past the window with no crossing
ever detected, and on the first round-trip of a turn there is nothing
to fold even if it were.

So before each request goes out, temur estimates its full size: the
last response's reported tokens plus what has been appended since,
counting ordinary characters at four per token and characters outside
plain ASCII text (raw binary output, for example) at one and a half
tokens each. If that reaches the window, temur makes room before
sending, with the same two remedies a rejection gets (below): it folds
the turn once if it can, otherwise it cuts the largest tool result in
half, and estimates again, at most four times per request. Then the
request goes out whether or not the estimate now fits; the server
decides. Each step prints one line. Here a turn too short to fold has
just read a PDF's text and then dumped the raw file:

```
[!] context: ~11981 of 8192 tokens estimated for the next request; truncated the largest tool result before sending: 8336 -> 4410 chars (pre-send 1 of 4)
[!] context: ~8930 of 8192 tokens estimated for the next request; truncated the largest tool result before sending: 7795 -> 4139 chars (pre-send 2 of 4)
```

A fold made here is followed by the ordinary "compacted:" line. The
check folds at most three times per turn, a bound of its own; after
that it only cuts tool results. These folds do not use up the
recoveries below and do not count as a rejection. The
check acts only when the estimate reaches the whole window, so a
conversation that stays below it sends exactly what it sent before.

The estimate can still be low, for code in particular, so a rejection
is treated as recoverable too: when a request comes back as a
context-size rejection, temur recovers and retries, and says which it
did.

```
[!] context overflow: the server rejected the request; compacting and retrying
[!] compacted: 3 round-trip(s) summarized, 2 kept, ~40118 -> ~9204 bytes
```

```
[!] context overflow: the server rejected the request; truncating the largest tool result and retrying
[!] truncated the largest tool result: 12433 -> 6216 chars
```

The first line is the ordinary fold, taken when the turn has enough
round-trips for it. This happens with auto-compaction off as well: at
this point the request does not fit, so the advisory's "/compact or
start a new session" would come too late. The second is for the case
a fold cannot reach: the largest tool result in the conversation is cut
to half its size in place, keeping its head and tail with a marker in
the middle saying what happened, so the model can see its own earlier
read got shorter and re-read a narrower range. Only tool results are
ever cut. The task prompt and the model's own messages are never
touched, and a result already under about a thousand characters is left
alone, because it is not what filled the window.

The fold is tried first, because a fold that works is cheaper than
cutting a result and loses nothing. But a fold only counts as a
recovery if it freed space. When a compaction has already
taken the turn, the one round-trip left to fold can be summarized for
no saving at all, and the thing that filled the window is sitting in
the round-trips kept verbatim, where a fold cannot reach it. So a fold
that frees less than a sixteenth of the conversation is not treated as
a recovery: it says so and cuts the largest tool result as well.

```
[!] context overflow: the server rejected the request; compacting and retrying
[!] compacted: 1 round-trip(s) summarized, 2 kept, ~29756 -> ~29851 bytes
[!] context overflow: the compaction freed too little; truncating the largest tool result as well
[!] context overflow: the server rejected the request; truncating the largest tool result and retrying
[!] truncated the largest tool result: 12433 -> 6459 chars
```

That is still ONE recovery and one retry: both things happen before the
single retry goes out.

Bounded, like everything else here: at most one recovery per request
and three per turn, counted separately from the three automatic
compactions and from the three folds made before sending. A
retry that is rejected again gets at most three more halvings of the
largest tool result, each followed by a retry, then the last rejection
is reported:

```
[!] context overflow: the request was rejected again; truncated the largest tool result: 7795 -> 4139 chars (elision 1 of 3)
```

With auto-compaction on, a turn the server has already rejected once
(a fold made before sending does not count) may also fold proactively
again at the advisory threshold after its three ordinary compactions,
up to three more times:

```
[!] context: ~6265 of 8192 tokens used; compacting again after an overflow
```

If anything goes wrong inside a recovery, the error reported is the
server's original one.

Requests are append-only by design (pinned by a prefix-stability test
suite), which is what makes provider prompt caching effective: the
anthropic provider marks cache breakpoints (system+tools, plus a
moving one at the end of history), and against local llama.cpp the
same append-only shape makes prefix KV reuse work for free (start the
server with `--cache-reuse 256` to keep prompt processing incremental
across turns). `/compact` invalidates that warm prefix once, in
exchange for a small history from then on; per-turn trimming would
invalidate it on every turn, so there is none.

### /compact: summarize and keep going

The advisory above needs a configured `context_window`: with none
there is no estimate to judge, and it never fires. A real sequence
against a local llama.cpp server
(Qwen3-4B, `context_window` 4096, `max_tokens` 512): three verbose
answers crossed 80% and the advisory fired, the session was quit, and
`--continue` re-warned at load, before any turn:

```
  [!] resumed session: 6 messages, ~9423 tokens in / 1099 out
  [!] context: ~3911 of 4096 tokens used; /compact frees the window by summarizing the conversation, or start a new session
>   [!] compacted: 6 message(s) summarized into 2; the next request rebuilds the provider's cached prefix (one-time cost)
```

Where should the `context_window` number come from? For a local
llama.cpp server the truth is the server's own context allocation (its
`-c` flag), and temur reads it from the server's `/props` endpoint:
`temur init` writes the detected value into a fresh local config when
the server is up, startup asks the same question when a keyless local
selection has no `context_window` configured at
all, and `temur doctor` compares a configured value against the same
source, warning in both directions
(configured larger than the allocation means this advisory fires too
late and requests can fail at the real limit; smaller is safe but
early) and naming the exact line to add when the value is missing.
Non-llama.cpp servers answer nothing useful at `/props` and stay
silent, and doctor NOTEs any profile with no `context_window` at all.

The startup probe runs only for an `openai-compat` selection with no
key file, never under `--mock`, and is the same unauthenticated GET
`init` and `doctor` make. It has two cases. With no configured window
it asks for the served size and the trained size, falling back to
`/props` if the listing gives no served size, so the server sees at
most two requests; on an answer it fills the window, says so once and
writes nothing to disk. With a configured window below the `"auto"`
compaction threshold, on the `"auto"` prompt profile, it asks for the
trained size alone, which only
words the compact notice: exactly one request, never `/props`, and the
configured window is never replaced. An explicit `prompt_profile` means
no probe at all.

```
[!] context window 12288 detected from the server (/v1/models); the context advisory, auto-compaction, and the tool-output cap now use it
```

If the detected window also puts the selection below the `"auto"`
prompt-profile threshold, the ordinary profile line follows it. A
configured `context_window` is never probed over, and a server that is
down, or is not llama.cpp, is silent. Doctor still recommends adding
the explicit `"context_window"` line to the config.

Doctor also checks for a `max_tokens` larger than the `context_window`
it runs against, which draws a WARN naming both numbers. In that
configuration every request reserves more completion than the server
can hold. For a reasoning model id it also makes the advisory's second
arm (`window - used < max_tokens`) true from the first response of
every session, so temur recommends `/compact` about a window that is
barely touched; for any other model that arm is capped at a quarter
of the window. It is a WARN, never a FAIL: the config runs, and it is what
a hand-written local config falls into when it names a window but
keeps the default cap.
On an anthropic profile the truth is the per-model `max_input_tokens`
the models API reports, and the `/models` command already receives it:
after a listing, a configured window larger than the reported value
draws a warning, a smaller one draws a hint (safe, but the advisory
fires earlier than it needs to), and a missing one draws a hint naming
the exact config line. Equal is silent. The listing carries dated ids
only, so a profile on a bare alias like `claude-haiku-4-5` is matched
against listing entries that are the alias plus a date suffix, and the
notice names the dated id it matched so the inference is visible. That
match is made only when it is unambiguous: if several dated entries
disagree about the window, temur says nothing.
Doctor sends one authenticated listing per keyed endpoint, and none
when the key file is empty. That listing carries model ids only, so
the window comparison above still rides only the `/models` request you
make yourself.

`/compact` makes ONE model call (the session's own model and system
prompt, tools omitted) asking for a structured summary: goal, state,
decisions, files touched, next steps. On success the history becomes
that summary plus a verbatim tail, the last user-initiated exchange
(from the last user message that is not a tool result through the end),
so recent work stays byte-exact and a tool call is never split from its
result. The summary rides INSIDE the tail's first user message as a
leading `[conversation summary (compacted)]` block, and the compacted
state is saved immediately, like `/clear`. It is fail-closed: a
provider error, an interrupt (Esc in the TUI, Ctrl+C in the plain REPL,
as for a turn), or an empty summary leaves the history exactly as it
was and says so.

Two costs. First, the request after a `/compact` re-processes its
now-short prompt from scratch, because the provider's cached prefix
(and a local server's reused KV state) was built on the old history.
Resuming is the exception:
at `--continue`/`/resume` nothing is warm yet, so compacting right
after the resume-time advisory throws away nothing. Second, the model
writing the summary is the session's own; a small local model writes a
rougher summary than a hosted one, which the structured headings exist
to keep useful.

Naming note: `/compact` is unrelated to the `"compact"` value of
`prompt_profile` in config.json. That knob picks the SIZE of the tool
prompts and system prompt served to small models (see "Prompt profiles"
below); `/compact` is a command that shrinks the conversation history. A
session can use either, both, or neither.

## Configuration reference

Config lives at `~/.config/temur/config.json`; README "Configure"
shows the minimal keyless starter and `temur init` writes any of the
recipes below for you. The default provider is `anthropic` (model
`claude-sonnet-5`); any API key is read from a file path at startup,
never from env or argv.

Two safety keys are documented beside the behaviour they govern:
`approve_mutations` under "Approval mode", and
`allow_bash_without_key_sandbox` under "Bash approval mode". The
`permission` list is under "Permission rules".

The Anthropic template writes a curated profile set over the current
model tiers, every profile reading the same key file, and asks which
profile to start on (default `sonnet`, keeping `claude-sonnet-5` as the
effective default model):

```json
{
  "profiles": {
    "fable":  { "provider": "anthropic", "model": "claude-fable-5",
                "api_key_file": "/home/you/.secrets/temur-anthropic-key",
                "context_window": 1000000,
                "price_input_per_mtok": 10.0, "price_output_per_mtok": 50.0 },
    "haiku":  { "provider": "anthropic", "model": "claude-haiku-4-5",
                "api_key_file": "/home/you/.secrets/temur-anthropic-key",
                "context_window": 200000,
                "price_input_per_mtok": 1.0, "price_output_per_mtok": 5.0 },
    "opus":   { "provider": "anthropic", "model": "claude-opus-5",
                "api_key_file": "/home/you/.secrets/temur-anthropic-key",
                "context_window": 1000000,
                "price_input_per_mtok": 5.0, "price_output_per_mtok": 25.0 },
    "sonnet": { "provider": "anthropic", "model": "claude-sonnet-5",
                "api_key_file": "/home/you/.secrets/temur-anthropic-key",
                "context_window": 1000000,
                "price_input_per_mtok": 2.0, "price_output_per_mtok": 10.0 }
  },
  "profile": "sonnet"
}
```

The baked `context_window` values are per model: haiku serves 200k of
input where the other three serve 1M. They are knowledge as of
2026-08-04, read once off the authenticated models API; `init` never
makes an authenticated call, so it does not detect them. `/models`
checks them against the live wire, so if a tier's real limit moves you
will see it there; doctor sends one authenticated listing per keyed
endpoint, and none when the key file is empty, but that listing carries
model ids only, so a moved limit does not show up there. Nothing
rewrites an existing profile, so a config written by an older version
keeps its values; edit them by hand, or re-run `temur init` into a
scratch config, for the current ones.

The baked prices are per model too, USD per million tokens at
Anthropic's standard list rate, knowledge as of 2026-08-19. They feed
the `/status` cost estimate and nothing else; see "Cost estimate" below.
Sonnet's 2.0/10.0 was announced as an introductory rate through
2026-08-31; Anthropic has since made it the standard price and
cancelled the increase to 3.0/15.0 scheduled for 2026-09-01. Nothing
re-checks list prices, so edit them if they move. Only the anthropic
template bakes any.

The hosted OpenAI-compatible templates share one shape and differ only
in endpoint and default model; the xAI one, for instance (OpenAI:
`https://api.openai.com/v1` / `gpt-4o`; Gemini:
`https://generativelanguage.googleapis.com/v1beta/openai` /
`gemini-3.6-flash`):

```json
{
  "provider": "openai-compat",
  "openai_compat": { "base_url": "https://api.x.ai/v1",
                     "model": "grok-4",
                     "api_key_file": "/home/you/.secrets/temur-xai-key" }
}
```

The OpenAI template is the one exception on `max_tokens`: it also writes
`"max_tokens": 16384`, because gpt-4o caps completions there and rejects
anything larger, while temur's default is 32000. The others accept the
default.

The Gemini template bakes one thing of its own, the served context window,
because `gemini-3.6-flash` publishes a single figure for it:

```json
{
  "provider": "openai-compat",
  "openai_compat": { "base_url": "https://generativelanguage.googleapis.com/v1beta/openai",
                     "model": "gemini-3.6-flash",
                     "context_window": 1000000,
                     "api_key_file": "/home/you/.secrets/temur-gemini-key" }
}
```

Without that line the context usage advisory, auto-compaction and the
context-scaled tool-output ceiling are all off for the profile, and a
profile does not inherit a global `context_window` the way it inherits
`max_tokens`. The figure is right for the versioned id the template
defaults to; check it if you point the profile at a different model.

Prices are not baked, for Gemini or any other hosted non-Anthropic
provider, because they change more often than windows do. Add them
yourself if you want cost reporting:

```json
                     "price_input_per_mtok": 0.75,
                     "price_output_per_mtok": 3.75
```

Those two numbers are an example to check, not values temur maintains. They
are the promotional rate on Google's Gemini API pricing page as read on
2026-09-13, which that page gives until 2026-12-31, with 1.50 and 7.50 per
million tokens after it. Read the page before relying on either pair.

The OpenAI, Gemini, and Anthropic paths were verified against the real
endpoints on 2026-08-05, with two follow-up legs on 2026-08-10; xAI
was not, for want of a key. Three caveats:

- gpt-5 era model ids use a different token-cap field, and temur
  now works it out for you. They reject `max_tokens` and require
  `max_completion_tokens`. You can still say so explicitly, and an
  explicit setting always wins:

  ```json
  {
    "profiles": {
      "gpt5": {
        "provider": "openai-compat",
        "model": "gpt-5",
        "base_url": "https://api.openai.com/v1",
        "api_key_file": "~/.secrets/temur-openai-key",
        "max_tokens_parameter": "max_completion_tokens"
      }
    }
  }
  ```

  The field is openai-compat only, takes exactly `"max_tokens"` (the
  default) or `"max_completion_tokens"`, and anything else is a
  startup error. No template bakes it.

  Left unset, two things cover you. On `https://api.openai.com/v1`, a
  `gpt-5`-or-later or o-series model id gets `max_completion_tokens`
  up front, including an id you switch to mid-session with `/model`.
  Anywhere else, and for any id the rule does not recognise, temur
  sends the classic name; if the server rejects it by name, temur
  retries the same request once with the other name, keeps it for the
  rest of the session, and prints one line to say so:

  ```
  note: this model wants max_completion_tokens; using it for this
  session (set "max_tokens_parameter" on the profile to skip the retry)
  ```

  The learned name lives in the session. Nothing is written to disk,
  and it resets whenever the selection changes, because the next model
  may want the other name. Setting the field on a profile you use
  often skips the one rejected request per session.

  Only that exact rejection triggers a retry: the server has to name
  the field as an UNSUPPORTED parameter, or name both fields in its
  message. A complaint about the VALUE, such as a cap larger than the
  model allows, reaches you unchanged, as does every other 400. If
  BOTH names are refused, temur stops after two attempts and says so:

  ```
  ... (set "max_tokens_parameter" on the profile; temur tried both names)
  ```

  Live-verified on `gpt-5` on 2026-08-10, including a tool call. The
  symptom it removes, seen live on `gpt-5-mini` on 2026-09-07:

  ```
  provider error: api error (HTTP 400) invalid_request_error:
  Unsupported parameter: 'max_tokens' is not supported with this
  model. Use 'max_completion_tokens' instead.
  ```

  (wrapped for the page; temur prints it as one line.)
- A hosted profile has no `context_window`, so the context
  advisory and the context-scaled tool-output caps are off for it and
  `/status` says "window size unknown". `init` never makes an
  authenticated call, so it cannot detect one; set the value by hand
  if you want the advisory.
- `/status` still reads as a floor on wires that omit usage
  entirely: a server that reports no usage object contributes nothing
  to the session total. Where a server DOES report a `total_tokens`
  larger than the counts it names, temur folds that difference into
  the output count, which is where an unreported thinking spend
  belongs and how it is priced. Gemini is the case this covers: it
  bills thinking tokens and counts them in its total while naming
  them nowhere. Servers whose total already equals the sum of its
  parts, OpenAI and llama.cpp among them, are unaffected.
  Live-verified on the streaming path on 2026-08-10: a Gemini turn
  reporting 6498 prompt and 1 completion token against a total of
  6526 was recorded as 28 output tokens, the 27-token gap folded in.

Gemini needed two fixes before its tool calling worked at all, both
shipped: its streaming responses report `finish_reason` "stop" while
attaching real tool calls, and it requires the opaque thought
signature on each call to be echoed back on the following request.
Model ids in its listing all carry a `models/` prefix, and the bare
form works on the wire. temur ignores the prefix when it compares ids,
doctor's model check included, so a bare id draws no "not in the
listing" note and Tab completion offers the bare form. Appearing in
that listing is no guarantee an id is usable, since retired ids stay
listed and 404 for new accounts.

Two more optional keys: `sessions_dir` overrides where saved sessions
live (default: the state dir, see "Sessions" above), and
`session_max_bytes` caps the saved session file's size (default 4 MiB,
minimum 64 KiB).

`temur doctor` verifies a config without side effects, one
PASS/WARN/FAIL line per check: config parse and the same validation as
startup, key files by metadata only (present, non-empty by size, mode
600, WARN on group/other bits, a rotation reminder once a key file is
older than `key_rotate_warn_days`), whether the `temur` on your PATH is
the binary that is running, sessions dir writability, one
TCP-connect/TLS-handshake reachability probe per endpoint, whether each
configured model is one its endpoint lists, and, for keyless local
endpoints only, whether `context_window` matches what the server itself
reports. `--no-network` skips the probes and those checks. Running
`temur` with no config at all prints quickstart pointers instead of a
raw credential error.

The model check asks each configured endpoint what it serves. A keyless
local endpoint is asked without credentials, as it always has been. A
KEYED endpoint is asked too, and that is the one place doctor reads a
key at all: ONE authenticated listing GET per distinct endpoint, sent
only to the endpoint your config already gives the key to on every
turn, cached so a shared endpoint is asked once, and skipped entirely
under `--no-network`. No doctor line ever contains a key.

If the key file is missing, empty, or not a regular file, doctor opens
no connection at all, and the line says so:

```
NOTE: model check at https://api.anthropic.com skipped: the key file is empty (no request sent)
```

Absence from a listing is advisory, never a failure. Hosted providers
omit live aliases from their own listings (`claude-haiku-4-5` is
unlisted while `claude-haiku-4-5-20251001` is listed) and proxies alias
freely, so an id that some listed dated id extends counts as listed:

```
PASS: model "claude-haiku-4-5" matches claude-haiku-4-5-20251001 in the listing at https://api.anthropic.com (one authenticated GET)
```

Anything else absent is a WARN naming your id and up to ten ids the
endpoint does list. A refused, timed-out, or unparseable listing is a
NOTE rather than a FAIL, since the reachability probe above already
reported whether the endpoint is there.

For the active selection, again on a keyless local endpoint only,
doctor also checks whether the server renders your tool definitions.
llama.cpp's `--jinja` mode drops the tools array outright when the
model's chat template has no tool support: HTTP 200, nothing in the
log, nothing in the response, and an agent whose tools never fire.
Doctor sends the same one-token completion twice, once
bare and once carrying the tool definitions this session would
send, and compares the reported prompt tokens:

```
WARN: the server at http://127.0.0.1:8080/v1 appears to drop tool definitions for "gemma-3-4b" (prompt_tokens 10 with and without temur's tools): the chat template has no tool support, so tool calls can silently never happen
```

Identical counts mean the array went nowhere. Differing counts PASS,
naming both. A server that reports no usable token counts is a NOTE,
never a FAIL.

There is a third answer, and it is why the probe carries the real
definitions: a server that answers the bare completion and then
rejects the request the moment tools are attached.

```
WARN: the server at http://127.0.0.1:8080/v1 rejected temur's tool definitions for "local-gguf" (HTTP 400: Unable to generate parser for this template. Error: Object key of unhashable type: Array): every turn that sends tools will fail the same way
```

That is a chat template that cannot render what temur sends, quoted in
the server's own words. It is still a WARN, never a FAIL, but unlike
the drop it will not be silent in use: every turn dies there.

The two extra requests are capped at one generated token each, go to a
local keyless endpoint, and are skipped entirely under `--no-network`.
See OFFLINE.md for which models this hits.

When the tools do render, doctor asks one more question of the same
endpoint: what comes back when the model uses them. It sends one
streamed request carrying the session's system prompt and tool
definitions and a prompt that invites two calls ("Read a.txt and b.txt
in this directory, then tell me what each file says."), capped at 256
generated tokens. Nothing the model asks for is run; the answer is only
classified. Doctor says what it is waiting for first:

```
NOTE: tool-call probe: asking "local-gguf" at http://127.0.0.1:8080/v1 for a two-step answer (up to 256 generated tokens; waits up to 300s for the server)
```

The 300 seconds bound the wait for the response to begin and, again,
each wait between two reads of the stream. The request is sent once.
Three answers matter:

```
PASS: "local-gguf" at http://127.0.0.1:8080/v1 answered the tool-call probe with a call through the tool interface
```

```
WARN: "local-gguf" at http://127.0.0.1:8080/v1 answered the tool-call probe with a call written as text, not through the tool interface; temur's text-call recovery is on
```

```
WARN: the server at http://127.0.0.1:8080/v1 rejected part of the tool-call output of "local-gguf" (several calls in one message): temur keeps the first call and goes on, and the calls after it are lost
```

The second is a model that writes its call as plain text. "Prose tool
calls are recovered" below says what temur does with such a call, and
the line ends `off (prose_tool_calls: false)` when that recovery is
disabled. The third is a llama.cpp server whose parser took the first of
several calls and rejected the rest; the paragraph on a response cut
short after the first tool call, further down, covers it. When the
server delivered no whole call the WARN reads `rejected the tool-call
output of "local-gguf" and delivered no whole call: a turn that goes
this way ends on the server's error`. An answer with no tool call, or
one doctor cannot classify, is a NOTE beginning `tool-call probe at
<url> inconclusive:`. The probe never FAILs. One answer is one sample: a
model that passes here can still be rejected on another prompt. It does
not run under `--no-network`, with a key file, or when the tools-drop
probe did anything but PASS.

A session asks the first of these questions itself. On a keyless
local endpoint, every session start and every `/model` switch asks the
server to render the prompt, bare and with a single small tool
definition, not the session's list. This uses llama.cpp's
`/apply-template`, which runs no completion. Identical prompts draw one
line before the first chat request. The session reports only the drop;
doctor still sends the full list:

```
[!] the server at http://127.0.0.1:8080/v1 appears to drop tool definitions for "gemma-3-4b" (it renders the same prompt with and without a tool definition): the chat template has no tool support, so the model cannot call tools in this session; `temur doctor` has the full report
```

A server that answers the bare request with an error, or with no
rendered prompt, gets the two completions instead, and the line then
gives the count:
`(prompt_tokens 10 with and without a tool definition)`.

Any other outcome is silent: differing prompts or counts, a template
that fails only with the tool, a server that cannot be reached, and one
whose answers have not arrived within 5 seconds of the probe's start.
The session starts either way. On 0.40.0, whose session probe sent the
full list, the time from the first probe request to the session's first
chat request had a median of about 0.3 to 2.4 seconds by model and 2.8
seconds at most on a GPU llama.cpp server (4 slots, `--cache-ram 0`,
2026-11-18); on a CPU-only server that probe could hold the server for
over a minute, and the first turn timed out. Since 0.41.0, on a
CPU-only server (2026-11-25), with the two completions, the first chat
request waited 5.8 seconds behind the probe for Qwen3.5-4B and 0.3
seconds for Qwen3-4B-Instruct-2507.

Under the same gate, and capped the same way, doctor also measures the
prompt floor: how much of the context window this selection spends
before the first instruction. That check has an offline half that runs
everywhere, `--no-network` included. See "The prompt floor" above.

The install check answers a question that costs real debugging time
after a rebuild: is the `temur` your shell runs the one you just built?
Doctor compares the first `temur` on your PATH against the binary
running the check, by metadata and bytes only. The same file, or a
byte-identical copy at another path, PASSes. A different build WARNs,
naming both paths, when each was last modified, and which is newer, so
you know whether to reinstall (`scripts/install.sh` installs to
`~/.local/bin`) or to rebuild. It is never a FAIL, because keeping a
second copy is a legitimate setup, and it runs offline like the checks
above. Nothing found on PATH is ever executed, since a diagnostic that
runs a binary it found by searching directories would be a worse
problem than the one it reports: the comparison is contents-only, and
doctor never asks the other copy for its version.

### Adding a provider

`temur init --add <local|anthropic|openai|gemini|xai>` merges a
template into your EXISTING config as named profiles, leaving every
other setting, the startup `profile` key included, untouched:
`anthropic` adds the four-profile set above sharing one key file;
`openai`, `gemini`, and `xai` each add one profile named after the
template; `local` adds a keyless `local` profile through the same
base-URL question and model picker as the fresh wizard. A name
collision with any existing profile aborts the whole merge with the
file untouched. Afterwards `/model <name>` switches to the new
profile, and `/model <name> --save` also makes it the startup default.

For keyed templates the wizard (fresh or `--add`) creates the key
file empty (mode 600), then offers a hidden paste prompt: input is
never echoed, Enter skips, and a pasted key is written only to the
key file. If the file already holds a key, an interactive wizard asks
once whether to replace it, defaulting to No; only an explicit `y`
reaches the hidden prompt, and the replacement is written at mode 600
over the old contents. Answering No, or running with input piped
(where there is nobody to ask), leaves the file alone and says how to
replace it by hand. `--force` governs the config only and never
touches a key file.

`temur init` writes a config only when the key step succeeds. A key
path it cannot use is named, with the reason, before anything is
written; a key step that fails after the config was written takes the
config back with it, restoring the previous one if `--force` had
overwritten it. A path with no directory part, like `mykey`, means the
working directory.

As a rotation reminder, `temur doctor` WARNs when a key
file has not changed in `key_rotate_warn_days` days (optional config
field; default 90, `0` disables); re-running `temur init --add`
re-prompts after you rotate the key at the provider.

### Named profiles and in-session switching

Define named profiles (nicknames bundling provider + model + endpoint +
key file + limits) and switch between them from inside a session with
`/model <name>`, no quit-and-edit-JSON round trip:

```json
{
  "profiles": {
    "local":  { "provider": "openai-compat", "model": "qwen3-1.7b",
                "max_tokens": 4096, "context_window": 8192 },
    "sonnet": { "provider": "anthropic", "model": "claude-sonnet-5",
                "max_tokens": 32000 }
  },
  "profile": "local"
}
```

Optional `profile` picks the startup profile; omit it and the base
provider/model fields apply exactly as before profiles existed. Profile
fields: `provider` (`"anthropic"` or `"openai-compat"`), `model`
(required), and optional `base_url` (default: the provider's own default
endpoint), `api_key_file` (path to a key file: openai-compat profiles
without one are keyless, anthropic profiles without one fall back to
`APP_SECRET_FILE`), `max_tokens` (default: the global value),
`context_window`, `prompt_profile` (`"auto"`, `"full"`, or `"compact"`
for THIS profile; default: the global `prompt_profile`, which itself
defaults to `"auto"` - `"auto"` resolves against THIS profile's own
`context_window`, so one config can hold a small local server and a
large hosted model and get the right answer for each; switching between
profiles swaps the system prompt and tool descriptions accordingly, and
an explicit `system_prompt` still wins in either profile), and the
price pair `price_input_per_mtok` / `price_output_per_mtok` (see "Cost
estimate"). Every
profile is validated at startup, so `/model` can
only fail on a credential/IO problem, and a failed switch leaves the
session untouched. History continues across a switch (it is stored
provider-neutrally), and each save records whichever provider/model is
active at that moment.

### Prompt profiles

`prompt_profile` picks the SIZE of what temur sends before your first
word: the tool descriptions and the default system prompt. `"full"` is
the stock OpenCode-ported set, sized for Claude-class windows;
`"compact"` is hand-trimmed for small local models. The input schemas
are identical in both, and an explicit `system_prompt` in config wins
over either default.

The compact profile also offers fewer tools: it leaves out `todowrite`
and `todoread`, which cost 562 prompt tokens and which small models
seldom call. The other tools keep their order. This
follows the profile, not the window: `"auto"` below 20480 and an
explicit `"compact"` at any window both drop them; `"full"` never does.
A model that calls one of them anyway gets the ordinary unknown-tool
error (`unknown tool: todowrite`) and the turn goes on. A saved session's
todo list is kept as it is under compact and saved again unchanged; a
`/model` switch onto a full-profile selection offers both tools again
from the next request, with the same list.

It takes three values, and an absent field means `"auto"`, which is the
default:

| Value | Effect |
| --- | --- |
| `"auto"` (or absent) | `compact` when `context_window` is set and below 20480, `full` otherwise (an unconfigured window included) |
| `"full"` | the stock prompts, at any window |
| `"compact"` | the trimmed prompts, at any window |

Anything else is a startup config error naming all three spellings. An
explicit value is never second-guessed; the threshold applies to
`"auto"` alone.

When auto picks compact, temur says so once at startup and nowhere
else:

```
  [!] prompt profile: compact (context_window 12288 is below 20480; set prompt_profile to "full" to override)
```

Nothing is printed when auto picks full. A `/model` switch onto a
profile whose window puts it on compact prints the same line.
`/status` names both the profile and where it came from:

```
thinking: off · max_tokens: 32000 (from config) · prompt: compact (auto)
```

`(auto)` means the rule chose it; a bare `prompt: compact` means your
config did.

**Changed in v0.30.0.** Through 0.29.x this field was explicit-only and
temur never inferred a profile from `context_window`. If your config
sets a window below 20480 and no `prompt_profile`, you now get the
compact descriptions where you used to get the full ones; add
`"prompt_profile": "full"` to keep the old behavior. What an explicit
value means is unchanged.

**Changed again in v0.30.1.** The threshold was 16384 in v0.30.0, which
put it below temur's own full-profile floor: a 16384 window got `full`
from the rule and then a `doctor` WARN telling you to make it compact.
20480 is the smallest round window where the full floor stays under
that WARN line by both the count and doctor's offline estimate
(re-measured 2026-12-30, nothing saved in memory): 37.3% counted, 38.0%
estimated. At 18432 both are over it, 41.4% and 42.2%. If your window is
between 16384 and 20479 and you have no `prompt_profile`, v0.30.1
moves you from the full descriptions to the compact ones.

### Today's date in the prompt

Both default system prompts carry `Today's date is YYYY-MM-DD (UTC).`
just before the working-directory line, so a model knows the current
year. The date is fixed when the session starts, so a `/model` switch
sends the same prompt prefix even across midnight. Set `TEMUR_TODAY` to
pin it:

```
TEMUR_TODAY=2026-01-01 temur
```

A value not shaped `YYYY-MM-DD` is ignored with a startup notice. `--mock`
runs use 2026-01-01 unless `TEMUR_TODAY` is set. An explicit
`system_prompt` in config replaces the default prompt, so it carries no
date line unless you write one. The line costs 18 tokens in each profile.

### The prompt floor

The floor is what a turn costs before the conversation starts. Counted
on 2026-12-30 (Qwen3-4B-Instruct-2507 Q4_K_M, `context_window` 12288, cwd
`/home/dev/temur-desktop`, no skills installed, nothing saved in memory):
one request per profile, rendered with the model's chat template by
llama.cpp `server-b10438` and counted by its tokenizer.

| Prompt profile | Floor | Left of a 12288 window |
| --- | --- | --- |
| `full` | 7,630 tokens | ~4,658 |
| `compact` | 2,876 tokens | ~9,412 |

That is the reason auto-selection exists: on the full profile a 12288
window is 62% spent before the model reads the task, and at a
`context_window` of 4096 the floor exceeds the whole window.

Your own number will differ. The floor moves with the length of your
cwd path, the number of installed skills and what is saved in memory, all
of which ride in the system prompt, so `temur doctor` reports it for the
ACTIVE selection rather than quoting the table above:

```
PASS: prompt floor (estimate): ~2562 tokens; window 12288; 20% of the window
NOTE: that estimate is prompt bytes divided by 4, which is not tokenization: expect it to be off by some percent in either direction. A networked run against a keyless openai-compat server reports a measured figure instead. Reference measurement (2026-12-30, llama.cpp, Qwen3-4B-Instruct-2507, measured from a short working-directory path; a longer one raises both): 7,630 tokens for the full profile, 2,876 for the compact one.
NOTE: the prompt floor moves with the length of the cwd path and the number of installed skills, both of which ride in the system prompt
```

The estimate is offline and always runs. On a keyless openai-compat
endpoint with network checks enabled, doctor also asks the server that
will serve the session, with one more one-token request carrying the
real system prompt and definitions, and reports `prompt floor
(measured): N tokens` instead. When the measurement cannot be taken,
doctor says so and falls back to the estimate:

```
NOTE: prompt floor measurement inconclusive: the server at http://127.0.0.1:8080/v1 did not answer within 300s (a slow local server may need longer to prefill the system prompt and every definition); the figure below is the estimate
```

That request is the largest prefill a doctor run asks for, and on a
CPU-only local server it can take minutes, so doctor says what it is
waiting for before it waits:

```
NOTE: measuring the prompt floor against the server; on a CPU-only server this is a large prefill (up to 300s)
```

The tools-drop probe that follows announces its own pair the same way.
Neither line appears under `--no-network`, where nothing is sent. The
300 seconds apply to each request separately: the floor request and
each request of the tools-drop pair get up to 300 seconds of their own.

The verdict is on whichever number is in hand: PASS below 40% of the
window, WARN at or above it, never a FAIL.

```
WARN: prompt floor (estimate): ~7785 tokens; window 12288; 63% of the window is spent before the task starts; set prompt_profile to "compact" or raise context_window
```

If the active profile is already compact and the floor is still over
the line, the WARN says so and points at `context_window` instead of at
a knob that is already turned. With no `context_window` configured
there is nothing to divide by, so the line is a NOTE carrying the
number alone.

A WARN at exactly 20480 with no `prompt_profile` set is possible: the
auto threshold keeps temur's own full-profile floor under the WARN
line on a baseline install, but your floor also carries your installed
skills, what is saved in memory, any `system_prompt` override and your
real cwd. A skills-heavy install can get `full` from the rule and still
be told to make it compact; set `"prompt_profile": "compact"` there.

### Cost estimate

Give a profile a price pair and `/status` adds one line:

```
  [!] cost: ~$0.42 this session (estimate, configured list rates)
```

It is an estimate. temur multiplies the token counts the provider
reported for this session by the list prices YOU configured, offline;
it never asks any provider what you owe, and no provider offers an API
that would answer. Two decimals
once there is a cent to show, four below that, so a small real spend
never renders as `$0.00`.

The two fields are per profile, in the key's billing currency (USD for
the values `temur init` bakes), and per MILLION tokens:

```json
"opus": { "provider": "anthropic", "model": "claude-opus-5",
          "api_key_file": "/home/you/.secrets/temur-anthropic-key",
          "price_input_per_mtok": 5.0, "price_output_per_mtok": 25.0 }
```

At those rates, a session that reported 400k input and 30k output
tokens estimates at 400000/1e6 * 5.0 + 30000/1e6 * 25.0 = $2.00 + $0.75
= `~$2.75`. Set both or neither: half a pair would silently disable the
estimate, so it is a startup error naming both fields, as is a negative
rate.

The line is absent whenever computing it would mean guessing:

- an unpriced profile (nothing to compute; add the two fields),
- a keyless profile (a local server bills nobody; anthropic profiles
  are always keyed, openai-compat ones only with an `api_key_file`),
- a session that has not reported any usage yet.

The anthropic template bakes prices for its four profiles; no other
template bakes any, because no other provider's rates were verified,
and a wrong price is worse than none. The base (non-profile)
configuration has nowhere to carry a price pair, so the estimate is a
profiles feature: put your hosted selection in a profile to get it.

The two error directions:

- It can UNDERSTATE. The estimate can only count tokens the
  provider reported, and some providers do not report all of them.
  Gemini omits thinking tokens from its usage, so its session total is
  a floor and so is any figure derived from it (the same limit noted
  under the hosted-template caveats above). A provider that reports
  nothing at all shows no line rather than a fabricated zero.
- It can OVERSTATE. On the OpenAI-compatible wire, cached prompt
  tokens are reported as a SUBSET of the prompt tokens already counted,
  and the discount for them is not modeled, so a cache-heavy compat
  session estimates a little high. High is the safe direction for a
  spend number.

Anthropic is the one wire that reports cache tokens as separate counts,
so the estimate does model its published cache multipliers there: cache
reads at 0.1x and cache writes at 1.25x the input rate (the 5-minute
TTL temur uses). Those multipliers, like the baked prices, are
knowledge as of 2026-08-07 and nothing re-checks them.

### The mid-session advisory

The same estimate also speaks up on its own, every `$5` it crosses:

```
  [!] cost: this session has crossed $5.00 (estimate: ~$6.12 at configured list rates); set cost_advisory_step_usd to change the step or 0 to disable
```

One turn can be hundreds of provider round-trips, so the check runs
after EVERY response inside a turn. A jump that
clears several steps at once says so once, at the highest step crossed,
rather than printing a line per step it flew past.

The step is one global field, beside `max_tokens` and the rest:

```json
"cost_advisory_step_usd": 5.0
```

Absent means $5.00. `0` disables the advisory entirely. Negative or
non-finite is a startup error naming the field. It is global because
a budget is yours whichever provider is active, and must not reset on
a `/model` switch.

The advisory rides the estimate's own gate, so it appears exactly where
the `/status` line appears and nowhere else: a keyless, unpriced, or
local selection never sees it, whatever the step says. It is a notice
like any other, which means in `temur -p` it goes to stderr with the
rest of the chrome and never touches the prose on stdout.

Money already spent never fires. The session starts latched at
whatever its usage already comes to, and re-latches whenever that
number is no longer new news: on `--continue` / `--resume` / `/resume`,
on `/clear` (which zeroes usage, so the next `$5` is new money again),
and on a `/model` switch (rates changed, so past spend is re-measured
against the new ones). Resuming a session that already spent $40 is
silent until it spends its way past $45.

## Picking and keeping a model

Two conveniences (T15) remove the "type a model id blind, keep it by
editing JSON" round trip. Both are real transcripts against a local
llama.cpp server (keyless; the listing GET init and doctor make there
is unauthenticated and never touches key files, while a keyed endpoint
gets one authenticated listing per endpoint).

`temur init`'s local template asks where the server lives, then offers
what it serves, numbered:

```
Template [1]: Base URL [http://127.0.0.1:8080/v1]: Models on http://127.0.0.1:8080/v1:
  1) /model.gguf
Model (number or id) [/model.gguf]: 
Wrote /tmp/t15-demo/config/temur/config.json
```

A number picks from the listing; free text still works for anything
else. With no server reachable the question falls back to free text
after a one-line note, plus a short baked shortlist of known-good small
models (the full table stays in [OFFLINE.md](OFFLINE.md), section
"Recommended small models").

`temur doctor` also compares each configured model against the
server's listing, the most likely new-user misconfig. A mismatch is a
WARN, because servers alias ids (Ollama tags, llama.cpp path names):

```
WARN: model "qwen3-bogus" is not in the server listing at http://127.0.0.1:8080/v1 (server lists: /model.gguf; advisory only, servers may alias ids)
doctor: 5 pass, 1 warn, 0 fail
```

The same check now covers KEYED endpoints (the `temur doctor` paragraph
above), which is where this misconfiguration actually costs you: an id
your key cannot use passes `temur init`, because init is bring-your-own
and makes no authenticated call, and it used to reach you for the first
time as the provider's raw 404 on your first message. Three things now
point at the fix. Doctor asks the endpoint. `/models` says when the id
you are running is not in the listing it just printed:

```
note: the active model "luna" is not in this listing; the provider may still serve it under an alias
```

And a 404 on a turn names the active model and the two commands:

```
provider error: api error (HTTP 404) not_found_error: model luna does not exist (the active model is "luna"; /models lists what this key can use, /model <id> switches)
```

(wrapped for the page; temur prints each as one line.) All three stay
advisory, because a listing is not a capability list. Only a 404 gains
that sentence; every other status reaches you exactly as before.

And a raw-id `/model` switch can persist itself: `--save` writes the
model into config.json after the switch succeeded (a surgical edit;
your key order and any unknown fields survive), so the next start picks
it up. The transcripts here and in the next section were recorded on
v0.5.0; the banner line prints the installed version:

```
temur 0.5.0 (model=/model.gguf, thinking=false)
>   [!] switched model to qwen3-1.7b (openai-compat · profile settings kept)
  [!] saved model qwen3-1.7b to /tmp/t15-demo/config/temur/config.json
> bye
```

```
temur 0.5.0 (model=qwen3-1.7b, thinking=false)
>   [!] profile: (none — base config)
  [!] provider: openai-compat · model: qwen3-1.7b
```

`/model --save` (no id) persists whatever is currently active.
`/model <profile> --save` switches to that profile and, once it is
active, writes it as the `profile` key in config.json, which sets the
profile temur starts with. The notice reads
`saved "profile": "<name>" to <path>`. If the switch fails, the file is
left unchanged.

A reasoning model (Qwen3 Thinking, DeepSeek-R1 and the like) served by
llama.cpp streams its reasoning ahead of the answer. temur shows it as
the thinking indicator (dots in the plain REPL, a dim "thinking" line in
the TUI) and does not print the text. The reasoning is kept in the session
file and is not sent back to the server. It counts against `max_tokens`
like the answer, so a reply cut off at `max_tokens` can be all reasoning
and no answer: give a reasoning model a `max_tokens` of half its context
window, between 4096 and 16384, the figure `temur init` writes and
`temur doctor` checks (below).
`/status` shows the cap and where it came from (`max_tokens: 16384 (from
profile "local")`). When the cap runs out before any answer, the notice
says so:

```
response truncated: max_tokens (4096, from config) reached while the model was still thinking (~4096 tokens of reasoning, no answer yet); raise max_tokens in config.json (on an OpenAI-compatible server a reasoning model wants half the context window, 4096 to 16384; doctor says the figure)
```

A reply that ends with reasoning and no answer gets its own notice:

```
the model produced reasoning only and no answer (~512 tokens); ask again, or raise max_tokens in config.json if this repeats
```

The token count is what the server reported, or the reasoning's length
over four when it reports none.

temur recognises a reasoning model by its id (names containing
`thinking`, `reason`, `-r1`, `qwq`, the o-series or `gpt-5`). For such a
model on the local template, `temur init` writes `max_tokens` as half the
context window, between 4096 and 16384, instead of the usual 4096, and
says so. Under a 32768-token window it also suggests restarting
`llama-server` with `-c 32768`. On an OpenAI-compatible profile,
`temur doctor` warns when a reasoning model's `max_tokens` is below that
figure or its window is under 32768, and passes the profile otherwise.
It adds nothing for an Anthropic profile, whose thinking has its own
budget. Other ids get the same 4096 and no extra lines.

## Switching providers by model id (the T16 hop)

When an anthropic profile is configured (the Anthropic init template
writes a set of four), typing a `claude-*` model id while a local (or
any non-anthropic) provider is active hops to it: a full profile
switch, so the profile's key file, endpoint, and limits apply. It used
to set that id on the local server and fail on the next turn, which
read as "/model seems broken". Real transcript against
a keyless llama.cpp server, config with a `local` profile plus the
anthropic set:

```
temur 0.5.0 (model=/model.gguf, thinking=false)
>   [!] "claude-opus-5" is an anthropic model - switched to profile "opus" (anthropic, claude-opus-5)
>   [!] profile: opus
  [!] provider: anthropic · model: claude-opus-5
```

An id no anthropic profile carries exactly still hops - to the first
anthropic profile by name - and applies the id on top; `--save` then
persists it to that profile's `model` and the notice names the site.
The same session shows the `/models`-listing advisory on a typo'd raw
id (the switch stands; a wrong id surfaces as the provider's error):

```
temur 0.5.0 (model=/model.gguf, thinking=false)
>   1 model id(s) from the provider:
    /model.gguf
>   [!] switched model to bogus-id (openai-compat · profile settings kept)
  [!] note: "bogus-id" is not in the last /models listing; the switch stands — a wrong id surfaces as the provider's error on the next turn
>   [!] "claude-opus-4-8" looks anthropic - hopped to profile "fable" (its key file and limits apply), model claude-opus-4-8
  [!] saved model claude-opus-4-8 to profile "fable" in /tmp/t16-demo/config/temur/config.json
> bye
```

The restart shows the persisted model in the profile listing, with the
new hint lines after it:

```
temur 0.5.0 (model=/model.gguf, thinking=false)
>   [!] fable — anthropic · claude-opus-4-8
  [!] haiku — anthropic · claude-haiku-4-5
  [!] local — openai-compat · /model.gguf (active)
  [!] opus — anthropic · claude-opus-5
  [!] sonnet — anthropic · claude-sonnet-5
  [!] /model <name> switches profiles; any other argument is a raw model id on the ACTIVE provider
  [!] /models lists what the active provider serves; /model <id> --save persists the switch
```

Two escape hatches keep the hop out of the way when it would be wrong:
an id the active provider itself listed in `/models` always switches
literally (proxies legitimately serve `claude-*` ids over
openai-compat), and with no anthropic profile configured the raw
switch happens as before plus a hint that an anthropic profile enables
the hop.

## One-shot scripting with -p

`temur -p "<prompt>"` runs exactly one full agentic turn (tool calls
included) and exits. The contract that makes it scriptable:

- stdout carries only the assistant's prose. All tool and status
  chrome, and any `--continue`/`--resume` backscroll, goes to stderr.
- The exit code reports the outcome: 0 for a completed turn, 1 for
  a provider or startup error, 130 when interrupted with Ctrl+C (the
  shell convention for SIGINT).
- Mutating tool calls are refused unless you pass
  `--allow-mutations`. A one-shot run cannot ask, so it denies; the
  refusal names the flag and the config key. Read-only one-shots are
  unaffected, except that a permission rule that asks refuses the call;
  the built-in ones cover `.env` files. See "Approval mode" and
  "Permission rules" below.
- Live one-shots save the session exactly like interactive runs, so
  `--continue -p` chains work. The save happens after every round-trip,
  so a killed one-shot still leaves a resumable transcript of the work
  it got through.
- Auto-compaction is on by default here, and only here: a one-shot
  run has nobody to act on the context advisory, so it compacts itself
  and continues. Set
  `"auto_compact": false` to restore advisory-only behaviour. See
  [Auto-compaction for unattended runs](#auto-compaction-for-unattended-runs).
- A turn that ends without a tool call gets one nudge telling the model
  nobody is reading. See "The unattended nudge" below.

Redirect stdout and the chrome stays on your terminal. Real run:

```
$ temur -p "Read greet.sh and describe in one sentence what it does." > answer.txt
  → read
  ✓ read: /home/dev/demo/greet.sh
  (turn: 5530 in / 42 out, cache read 5446 write — — session: 5530 in / 42 out, cache read 5446 write —)
$ cat answer.txt
The `greet.sh` script displays a greeting message that includes the current username.
```

In a shell script, branch on the exit code and keep only stdout:

```sh
#!/bin/sh
summary=$(temur -p "Summarize the TODO comments under src/")
case $? in
  0)   printf '%s\n' "$summary" ;;
  130) echo "interrupted, no summary" >&2; exit 130 ;;
  *)   echo "temur failed" >&2; exit 1 ;;
esac
```

Chaining: `--continue -p` resumes this directory's default session and
runs one more turn on top of it. The resumed backscroll (the `> `
prompt echoes, prior replies, `⚙` tool one-liners (`✗` for a call
whose saved result is an error, an interrupted one included), and the
`[!] resumed session` summary) goes to stderr, so stdout is still only
the new turn's answer. Real run, continuing the session from the
previous example:

```
$ temur --continue -p "Run it once more to confirm it still works, and tell me exactly what it printed."
> Read greet.sh and describe in one sentence what it does.
  ⚙ read
The `greet.sh` script displays a greeting message that includes the current username.
  [!] resumed session: 4 messages, ~5530 tokens in / 42 out
  → bash
  ✓ bash: bash /home/dev/demo/greet.sh
The script printed: "Hello, dev!".
  (turn: 5752 in / 36 out, cache read 5707 write — — session: 11282 in / 78 out, cache read 11153 write —)
$ echo $?
0
```

(Everything except the line `The script printed: "Hello, dev!".` is
stderr.) This run predates the unattended nudge. The same turn today
would not get it either: it ran only `bash` and ended in prose (see
"The unattended nudge" below). `--resume <key> -p` works the same way against any saved
session. `-p` is mutually exclusive with `--tui` and with the `init`
and `doctor` subcommands. `--allow-mutations` combines with `-p` and
with interactive runs, and is rejected on a subcommand, which runs no
tools.

Interruption, demonstrated for real by sending SIGINT to a running
one-shot after three seconds:

```
$ temur -p "Count the files in this directory." & pid=$!
$ sleep 3; kill -INT $pid; wait $pid; echo "exit=$?"
  → bash
  ✓ bash: find . -type f | wc -l
  [!] turn interrupted
  (turn: 2715 in / 27 out, cache read 2714 write — — session: 2715 in / 27 out, cache read 2714 write —)
exit=130
```

Nothing reached stdout: an interrupted one-shot never emits a
partial answer as if it were complete.

### The unattended nudge

An unattended run has nobody to answer a question or approve a plan, so
a turn that ends on either one ends the work. When temur is unattended
and a turn ends with no tool call in the model's final message, it sends
one more user message and takes one more turn:

```
Nobody is reading this session, so no answer or approval will come. If
the task is not finished, decide for yourself and finish it. If it is
finished, run whatever proves the result (the tests, the compiler, the
file's contents), fix what fails, then stop.

The task as it was given:
<task>
...the prompt of this turn, verbatim...
</task>

Before you stop, go through what that task asks for one item at a time
and check each against what you actually produced: open the file or run
the command and compare what is there with what was asked. Fix every
item that does not match.
```

The quoted task is the prompt of the turn the nudge fires in. Only its
first 1500 bytes are quoted; a longer prompt is cut at a character
boundary and a line inside the block says how many bytes were shown.

When a `write` or `spreadsheet` call in that turn saved a document
beside the original instead of over it (see "Documents and
spreadsheets" below), the nudge also names the new file as the result.
It adds one paragraph per saved copy, placed before "The task as it was
given:":

```
<new> is your result. <original> was left unchanged on purpose, and it
must stay unchanged: do not edit, rewrite or replace it. Check <new>
against the task, not <original>.
```

The notice on stderr says it fired:

```
  [!] unattended: the turn ended without a tool call; one continue nudge sent
```

Two conditions narrow it. The turn must have written a file with a
`write`, `edit` or `spreadsheet` call that succeeded, or the model's
reply must end on a question mark. A turn that only looked gets
nothing, because it has no result to prove. That includes a turn that
used `bash` to look (a `grep`, a script that sums a file): temur cannot
tell such a command from one that changes something, so `bash` does not
count. A turn whose only change went through `bash` (`sed -i`, a
compiler, `mv`) and that ends in prose gets no nudge either. A write
that failed or was refused changed nothing and does not count, and
neither does a save in memory.

It fires at most once per session. The latch survives `/clear`,
compaction and a provider switch, because the model has already been
told once and a second telling is a second bill for the same sentence.
The existing recovery paths keep their own wording: a prose-formatted
tool call, an unknown tool name, or a stated promise to act each get the
nudge written for that case, and this one runs only when none of them
matched.

Unattended means `-p`, and it also means the plain REPL with piped
stdin, which is the same shape with no reader. A typed REPL and the TUI
never see it.

The cost is one extra request per nudged session, which resends the
history and therefore costs at least a prompt floor: on a 16-task
Terminal-Bench subset it fired in 9 of 16 cells per run and added 17.5%
wall clock on Qwen3-4B, 44.6% on Qwen3-8B. What the turn buys depends on
the model. Counted per nudged cell, a tool call followed it in 4 of 24
(nine-task eval, 4B) and 6 of 18 (subset, 4B), against 15 of 16 (subset,
8B). See
[COMPARISON.md](COMPARISON.md#same-rig-one-commit-apart-the-unattended-nudge-4b-row-refreshed-2026-09-11)
and the 8B sub-row below it.

To turn the nudge off, set `"unattended_nudge": false` in the config,
top-level next to `provider`. An unattended turn then ends where the
model stops, as it did before the nudge existed, except that a request to
remember or forget something is still checked (see "Memory" below).
`temur doctor` accepts the key and runs no check for it.

## Documents and spreadsheets

temur reads PDFs and office files and writes spreadsheets with no
system tools: the parsers are pure Rust compiled into the binary, so
this works on a machine with nothing installed.

Reading rides the `read` tool, with no new argument: the model reads
`resume.pdf` the way it reads `main.rs`. The tool's own description
names these formats and says they come back as extracted text, so a
model has a written reason to open the file rather than report that it
cannot read one.

| extension | what comes back |
|---|---|
| `.pdf` | the text layer, page by page, a line set larger than the body text starting with Markdown `#`, `##` or `###`; on other lines, bold and italic runs as Markdown `**bold**`, `*italic*` and `***both***`, and a line whose marks would not parse back to the same spans comes back plain |
| `.xlsx` `.xlsm` `.xls` `.ods` | one block per sheet, `== Sheet: <name> ==` then rows as CSV lines |
| `.docx` | paragraphs as lines, a heading paragraph starting with Markdown `#` marks, one per level up to six (Title and Heading 1 get one), a paragraph in a Word list starting with `- ` or `N. ` and indented under its parent item, with a blank line around each run of list items, tables as tab-separated rows; in a body paragraph or list item, bold and italic runs as Markdown `**bold**`, `*italic*` and `***both***`, and a paragraph whose formatting cannot be written as Markdown that parses back to the same spans comes back plain |

A PDF stores no heading styles, only the size each character is drawn
at, so a `.pdf` read finds headings by size and marks them with the
same `# `, `## ` and `### ` a `.docx` read prints. The body size is
the most common size, counted by characters, leaving out monospace
lines. A line is a heading when every character on it is one size and
that size is more than 1.05 times the body size: 1.40 times or more
gets `#`, 1.20 times or more gets `##`, anything smaller gets `###`.
A line mixing two sizes is not marked, and a monospace line, code, is
never marked. The rule goes by size only, so a bold heading set at the
body size is not marked, and a large line that is not a heading, a
subtitle on a cover page or a big number, is marked. A PDF temur wrote
reads back with its headings at the levels they were written with.

A PDF has no bold or italic setting either, only the font each run is
drawn in, so a `.pdf` read goes by the font. A run is bold when the
font's name says bold, black, heavy, semibold or demi, when its
descriptor sets the ForceBold flag, or when the text is drawn filled
and stroked (render mode 2, a fake bold). It is italic when the name
says italic or oblique, when the descriptor sets the Italic flag or a
non-zero italic angle, or when the text is drawn slanted by the page
itself. That last signal has been seen only in test files built for
it, not yet in a PDF from a real program. The marks are the ones a
`.docx` read prints, and a heading line gets none: it reads `# Title`,
never `# **Title**`. A bold line at the body size is not a heading; it
reads `**Results**`. A font named bold but drawn at a regular weight
reads bold, and a weight the name does not spell out (Medium, a number)
reads plain. A whole line drawn slanted by the page, not in an italic
font, can read as a `###` heading, because the slant makes it measure
larger than the body. Marks never add a line, so `offset` and `limit`
page a PDF as before.

Spreadsheet cells come back as their CACHED VALUES: a cell holding
`=SUM(B2:B8)` reads as `47`, what a person looking at the sheet sees.
Extracted text flows through the ordinary `read` pipeline, so `offset`
and `limit` page a 300-page PDF the way they page a long log, with the
same "has more" tail, and PDF extraction stops once the requested
window is full.

Writing a spreadsheet rides the `write` tool. Write CSV content to a
path ending in `.xlsx` and you get a one-sheet workbook: a field that
parses as an integer or a float is written as a number, everything
else as text. Nothing is written as a FORMULA, so a field beginning
`=`, `+`, `-` or `@` that is not a number becomes text and CSV content
cannot inject one; `-5` is still a number.

Writing a document rides the same tool. Write Markdown to a path
ending in `.docx` or `.pdf` and you get the document. The subset that
is rendered: headings 1 to 3, paragraphs, bold, italic, inline code,
fenced code blocks, bullet lists and numbered lists. Each line of text
becomes its own paragraph, so paragraphs need no blank line between
them. Tables, images and
links are not rendered (a link becomes its text). A `.docx` gets real
Word lists, with Word's own bullets and numbers, nested where the
Markdown is nested. In a `.pdf` a nested list is flattened to one level
and list items carry a literal `- ` or `1. ` in the text.
A `.docx` has Normal, Heading 1 to 3 and a Code style on
Courier New; a `.pdf` is Helvetica with Courier for code, US Letter,
one inch margins, and its text is WinAnsi (Latin-1 plus the Windows
extras such as curly quotes and dashes). A character outside WinAnsi
is written as `?` and the tool's result says how many were replaced,
so the model can tell you. In a `.pdf`, bold, italic and bold-italic
runs in paragraphs and list items are written in Helvetica-Bold,
Helvetica-Oblique and Helvetica-BoldOblique, and a `.pdf` read gives
them back with their marks; headings are bold as a whole, and inline
code takes the face of the text around it.

A write never changes an existing document that temur did not write
itself. The rule covers the six extensions `read` extracts. When
`write` or `spreadsheet` targets such a document, the file is left
unchanged and the new content is saved beside it as
`<stem>.edited.<ext>`, or as `<stem>.edited-2.<ext>`, `-3` and so on
up to `-999` when that name is taken. A name counts as taken when
anything other than temur's own write occupies it, a dangling link
included. The result line names both files. If every one of those names is taken,
nothing is written and the result asks for a new path. Later writes in
the session to the same path go to that same new file, as long as it
is still temur's own or has been deleted. A document temur created or
wrote itself in the session is replaced directly. A file changed
outside temur since its last write, a save from Excel or Word, counts
as yours again and is left unchanged in its turn. A session resumed
with `--continue` or `--resume` starts without this memory, so every
existing document counts as yours, including one temur wrote before
the resume and its own `.edited` copies: the first write to any of
them is saved beside it under the next free name instead of replacing
it. A write to an old `.edited` copy goes to
`<stem>.edited.edited.<ext>`.

Once temur has saved a document beside its original, it fingerprints
the original for the rest of the session: its size, its modification
time and, up to 16 MiB, a SHA-256 of its bytes. After each `bash`
command that ran, temur compares the original with that fingerprint.
If the command changed it, the command's result ends with a note that
names both files, in one of three forms:

```
Note: <original> changed while this command ran. temur had left it as it was and saved your edit as <new>.
Note: <original> no longer exists after this command. temur had left it as it was and saved your edit as <new>.
Note: <original> changed while this command ran. temur had left it as it was and saved your edit as <new>. It no longer opens as a .<ext> file: <reason>.
```

The third form is for a `.docx` or `.xlsx` that no longer opens.
`<reason>` is `it is not a zip archive`, `it has no <part> part`
(`word/document.xml` or `xl/workbook.xml`), or, for the first part
that fails to read, `a part of it cannot be read` or `a part of it
fails its checksum`. temur only reports the change; it never restores
the file. A change made between commands, for example by you in Word,
is not reported, and a file whose bytes are the same (after `touch`)
gets no note. An original over 16 MiB is compared by size and
modification time only, so `touch` on it counts as a change, and it is
not checked for whether it still opens.

temur watches a document it has read the same way, even if it never
saved anything beside it. Once `read` has shown a `.pdf`, `.docx`,
`.xlsx`, `.xlsm`, `.xls` or `.ods`, temur fingerprints it for the rest
of the session and keeps a copy of it as it was read. A `bash` command
that changes it gets a note in one of three forms:

```
Note: <path> changed while this command ran. temur kept a copy of it as it was before the command: <copy>.
Note: <path> no longer exists after this command. temur kept a copy of it as it was before the command: <copy>.
Note: <path> was emptied by this command (0 bytes; it was <N> bytes before it ran). temur kept a copy of it as it was before the command: <copy>.
```

`<N>` is the file's size before the command. `<copy>` is the path of
the copy; copy that file back to recover the document. A `.docx` or
`.xlsx` that changed and no longer opens gets the first form followed
by `It no longer opens as a .<ext> file: <reason>.`, with the reasons
above. A document over 16 MiB is not copied, and its note ends
`temur kept no copy of it: it is too large (<N> bytes).` instead. A
note names a copy only when the copy matches the document as it was
just before the command. When none does, for example because the
document changed between commands or copies are turned off, a note
about a document temur has only read says `temur kept no copy of it.`,
and temur cannot give the old content back.

Copies live in `$XDG_STATE_HOME/temur/originals/<run id>/`, or in
`~/.local/state/temur/originals/<run id>/` when `XDG_STATE_HOME` is not
set to an absolute path. Each run of temur gets its own directory,
mode 0700, named for the time it started and its process id. Each copy
is a file named `<n>-<file name>`, mode 0600. temur copies a document
the first time `read` shows it with given bytes, so a document read
again after it changed gets a second copy. A run keeps at most 64 MiB
of copies. When a new copy would pass that, temur deletes the oldest
copies of documents that have not changed since they were copied; if
that does not make room, the new document gets no copy. A run's
directory is removed at a later startup of temur once its newest file
is more than 7 days old, so a run left open longer than that can lose
its copies, and its notes then say no copy was kept. temur keeps no
copies under `--mock`.

To turn the copies off, set `"document_copies": false` in the config,
top-level next to `provider`. temur then keeps no copy and removes no
old ones, and the notes read as they did before copies existed.
`temur doctor` accepts the key and runs no check for it.

Only a `read` through temur's read tool starts the watch and the copy;
a document read with `cat` or any other `bash` command is neither
watched nor copied. temur's own `.edited` copies are watched once they
have been read, so a command that deletes one gets a note. A document
temur has saved an edit beside gets the notes that name both files
instead, with `temur kept a copy of it as it was before the command:
<copy>.` added after the saved-edit sentence when a copy matches. The rules above hold
here too: a change made between commands is not reported, a file whose
bytes are the same (after `touch`) gets no note, and a document over
16 MiB is compared by size and modification time only, so `touch` on
it counts as a change, and it is not checked for whether it still
opens. An in-session `/resume` keeps the watch and the copies. A
session started with `--continue` or `--resume` watches no document
until temur reads one, or saves an edit beside one, again.

`edit` changes an existing `.xlsx` in place, cell by cell. It works on
the text `read` shows (a `== Sheet: <name> ==` line per sheet, then
the rows as CSV), replaces `oldString` with `newString` there by the
same exact rules as a text file, and writes only the cells whose
values changed. Everything else in the workbook is kept as it was: the
other cells and sheets, styles, column widths, formulas and defined
names. A number typed the way `read` prints numbers (`4200`, `-3.5`)
is written as a number, anything else as text, `true` or `false` in a
boolean cell stays a boolean and any other value typed there is written
as text, and an emptied value clears the cell.
A cell that holds a formula is left as it is when the new text changes
its value: the other changed cells are written and the result names the
formula cells left alone; if only formula cells changed, edit refuses.
edit refuses, and writes nothing, a change that adds or removes rows,
columns or sheets, a change to a cell that holds a date, and new text
it cannot read as CSV. After a change the workbook flags
its formulas for recalculation when it is next opened; until then
`read` shows their old values. No `.previous` copy is made. The
edited workbook is written the way a text edit is written (see "A failed
edit or write leaves the file as it was" below): to a new file beside it,
renamed over it, or rewritten in place for a workbook with more than one
hard link, another owner or group, or extended attributes or ACLs, or in
a directory the user cannot write to. A workbook the user cannot write
is refused. edit also refuses a workbook too large to lay
out within its 64 MiB memory limit for an in-place edit; `read` and
`write` still take it. A macro-enabled `.xlsm`, a `.docx` and a `.pdf`
are not edited in place; `write` builds a whole new `.docx` or `.pdf`,
saved beside the original by the rule above.

Math written as LaTeX into a `.docx` or a `.pdf` is rendered the way the
screen renders a reply.
The delimiters are `$...$`, `$$...$$`, `\(...\)` and `\[...\]`, read
under the same guard that keeps "costs $5 and $10" money, and you get
the same symbols, Greek letters, lifted exponents, spacing commands and
wrappers. Fractions and roots take a plain form a line of text can hold:
`\frac{1}{4}` is `1/4`, `\frac{x+1}{2}` is `(x+1)/2`, and `\sqrt{x+1}`
is `√(x+1)`. A PDF substitutes only what WinAnsi can hold, so `x^2`
becomes `x²` while `x^4` keeps its source, `\int` stays `\int`
rather than becoming `?`, and a root reads `sqrt(x)`. Code spans and
code blocks are never touched.

Charts and multiple sheets need the one new tool, `spreadsheet`,
because CSV cannot express them. It takes sheets of values and charts
over A1 ranges (`line`, `column`, `bar`, `scatter`, `pie`); a range
outside the rows you passed is an error naming the range. Its own
instructions tell the model to use `write` for a single sheet of plain
data.

Caps: an input document is at most 32 MiB, and a zip-based format
(`.xlsx`, `.docx`, `.ods`) at most 64 MiB decompressed, with only the
entries needed opened. An old binary `.xls` is at most 8 MiB, because
it is laid out whole in memory; that bounds an ordinary file, but a
small `.xls` whose cells sit far apart can still demand a large layout.
Each refusal names the cap. The limits are
fixed because temur is a 32-bit binary and the address space sets
them.

A read extracts only as far as its own window. A workbook or PDF read
with the default 2000-line window stops there instead of rendering the
whole file, and the result then says more was not extracted rather than
quoting a total line count. A later `offset` extracts from the start
again; the rows before the window are counted and dropped, so paging to
row 400,000 costs no more memory than paging to row 1.

An `.ods` is measured before it is opened, because an ODS sheet is laid
out during the open and no check after that can intervene. A sheet whose
content spans more than two million cells is refused with a sentence
naming the rows and columns; the trailing empty block LibreOffice writes
at the end of every sheet does not count toward the span. The same sheet
saved as `.xlsx` reads, because that path streams instead.

Not supported: images of any kind, so a scanned PDF with no text layer
is refused with a sentence saying so; encrypted PDFs, refused by name
so you know to supply an unencrypted copy; writing `.pptx`; and
formulas evaluated by temur. A malformed or hostile file is a
one-line error the model can act on, never a crash or a raw parser
message.

## Project instructions

A project can tell temur how to behave. Put a `TEMUR.md` in the
repository and its text joins the system prompt at startup: build
commands, conventions, what not to touch.

Two names. `TEMUR.md` is temur's own; `AGENTS.md` is the cross-tool
convention other agents read, so a repository that has one works
unmodified. When both sit in the SAME directory, `TEMUR.md` wins
there.

Two locations, root first: the repository root (found by walking up
for a `.git`, so no `git` binary is needed) and the working directory,
so a monorepo's shared rules and a subdirectory's own both arrive.
Nothing between the two is read, and a working directory that IS the
root contributes once.

Read once per session. The file is loaded at startup and never
re-read, which keeps the prompt prefix stable and a provider's prompt
cache warm. The model can read and edit the file with its ordinary
tools, but what it was TOLD does not change until you restart temur.

Capped. The combined instructions are limited the way tool output is,
scaled by context window between 4,000 and 30,000 characters. Over the
cap the head is kept, the tail dropped, and both the text and the
startup line say `truncated` with the true byte count.

When a file loads, one line at startup names it:

```
project instructions: TEMUR.md (1,204 bytes)
project instructions: AGENTS.md (root) + TEMUR.md (cwd), 3,410 bytes, truncated
```

`/status` repeats that line mid-session, and `temur doctor` reports
what it would load from the directory it runs in, `none here`
included. A session with no project file prints nothing.

A `TEMUR.md` in a repository you cloned is text the model will follow.
Read it before you run an agent there, as you would read a `Makefile`
before running `make`. To refuse it:

```
temur --no-project-instructions
```

or `"project_instructions": false` in the config, top-level next to
`provider`. The flag wins over the config in either direction.

There is no way to load, reload, or edit project instructions from
inside a session.

## Memory

temur can keep a few facts from one session to the next: who you are and
what you prefer, how a machine is set up, what a project is called. The
model saves them with the `memory` tool, when you ask it to remember
something or when it learns something worth keeping. A model, a small one
above all, can still say it noted a fact without saving it. Only the
memory result line shows that the fact is saved: it starts with
`✓ memory:`, or `⚙ memory:` in the TUI. The approval question before it
does not, and `✗ memory` means that this call failed. They go into the
system prompt of every later session, in every project.

When you ask temur to remember or forget something and the turn would end
without a successful memory call, temur asks the model once more, and
says so:

```
  [!] no memory call succeeded in this turn; asked the model once to make it
```

If that saves nothing either, the last notice of the turn is:

```
  [!] nothing was saved in this turn: your message looked like a request to remember or forget something, but no memory call succeeded. Do not rely on a reply that says it did.
```

The check goes by your message, not by the reply. It reads requests in
English and can miss some wordings. It can also take a question about the
past for a request, which costs one extra model call. Any memory call
that succeeds in the turn ends the check, whatever it saved, and so does
declining the approval question.

The model is asked again only when it ended the turn itself. In a run
where memory calls are refused (see below), or when the turn stopped for
another reason, such as a reply cut off at the token limit, only the
second notice appears. A turn that you interrupt or that ends in a
provider error shows neither, unless the model had already been asked
again: then the second notice appears.

Two text files hold them, in `memory/` beside `config.json` (normally
`~/.config/temur/memory/`):

| File | Holds | Limit |
|---|---|---|
| `user.md` | who you are and what you prefer | 1,375 characters |
| `notes.md` | everything else | 2,200 characters |

Each line is one entry, written as `- text`. You can edit the files
yourself: the tool changes only the line it was asked to change. When a
file is full, the tool refuses to add and tells the model to shorten,
merge or remove entries first. The limits are the same in both prompt
profiles. With both files full, a `context_window` of 20480 and the full
profile, `temur doctor` warns that the prompt floor is over 40% of the
window.

The files are read when a session starts: when temur starts, and at
`/new`, `/clear` and `/resume`. A fact saved during a session is in the
file at once, but joins the prompt only in the next session. If something
was loaded, one line at startup, and in `/status`, says how full they
were when they were read:

```
memory: user 43/1,375, notes 512/2,200 characters
```

The tool asks first, as `write` does, and shows the whole change:

```
memory: replace in notes: "the printer is upstairs" with: the printer is downstairs
```

Answering `a` allows every later memory call of the session, removals
too. If the entry changes while the question is open, nothing is written
and the model is told to try again. In a one-shot `-p` or a piped run
nobody can be asked, so nothing is saved without `--allow-mutations` or
`"approve_mutations": "allow"`. Permission rules cannot name this tool.

Because the text reaches every later session, some of it is refused, and
a line that has it is left out when the file is read, with a notice:

- control characters and invisible formatting characters, such as a
  zero-width space. In a file you edit, that includes a tab inside an
  entry and a byte order mark at the start;
- text that looks like a tag that marks a part of the prompt, such as
  `<system>`, `</memory>` or `<|`.

A line that is left out cannot be changed or removed by the tool; edit
the file. A whole file is left out, with a notice, when it is not UTF-8
text or a regular file, is over 64 KiB, is a link that leads nowhere, or
leads to a configured key file. When a file is over its limit, only the
lines up to the limit are loaded. The tool still lists the others and can
change them.

Saves replace the file in one step. The exception, as with `write`, is a
file with a second hard link, another owner or group, or extended
attributes: it is rewritten in place, so a crash at that moment can leave
it incomplete.

Do not save passwords or keys: the files are plain text, and the model's
provider gets them with every request. The files temur makes are
readable by your user only.

Memory is on by default. To turn it off, set `"memory": false` in the
config, top-level next to `provider`: there is no tool, the files are not
read, and requests to remember are not checked. `temur doctor` reports what a session would load.

## Skills

A skill is a reusable instruction file the model loads on demand:
`<skill-dir>/<name>/SKILL.md`, with optional playbooks and assets
beside it (the same layout other CLI agents ship skills in, so
existing skills drop in unmodified).

**Where temur looks.** In order, deduplicated, first hit wins:

1. any `:`-separated directories in the `TEMUR_SKILLS_DIR` environment
   variable (which overrides the `skills_dir` config key, same format);
2. `<cwd>/.temur/skills`, then the legacy `<cwd>/.opencode/skills`;
3. `~/.temur/skills`, then the legacy `~/.opencode/skills`.

The defaults are always searched, even when an override is set. Skills
are enumerated once at startup, so restart the session after installing
one.

**How they surface.** Each installed skill's `name` and `description`
are advertised to the model in an `<available_skills>` block in the
system prompt; when a task matches a description, the model calls the
`skill` tool, which returns the full SKILL.md plus the skill's base
directory (so relative references to playbook or asset files resolve).
If no skills are installed, nothing is advertised. A SKILL.md whose
frontmatter opens with `---` but never closes is skipped at startup
with a warning on stderr.

**A minimal working skill.** The one used for the transcript below:

```
$ cat .temur/skills/commit-style/SKILL.md
---
name: commit-style
description: House rules for writing commit messages in this repo
---

# Commit message style

- Subject line: imperative mood, lower-case, no trailing period, max 50 chars.
- Body: explain WHY, wrapped at 72 columns.
- Reference the issue number when one exists, as "refs #N".
```

`name` (falling back to the directory name) and `description` are the
only frontmatter keys read; the description is what the model sees when
deciding whether to load the skill, so write it as a trigger condition.

Real run, one-shot (stdout was exactly the last line; the rest is
stderr chrome):

```
$ temur -p "Load the commit-style skill, then draft a commit message for adding greet.sh that follows it."
  → skill
  ✓ skill: skill: commit-style
  → write
  ✓ write: /home/dev/demo/CHANGELOG.md
  (turn: 8511 in / 59 out, cache read 8344 write — — session: 8511 in / 59 out, cache read 8344 write —)
add greet.sh script
```

The model loaded the skill and the answer follows its rules
(imperative, lower-case, no trailing period). It also chose to write a
CHANGELOG.md on its own, which is a fair reminder that instructions in
a skill shape but do not fence a turn: state what you do NOT want in
the prompt or the skill.

### Skills too large for one tool result

A tool result is capped (see "The weak-model floor" below: 30,000
characters, or less when `context_window` is set). A skill bigger than
that comes back as a section index instead of being middle-elided like
other oversized output, which would lose the middle of a document the
model asked for by name. This is the tool's verbatim output for a
48,427-character SKILL.md, produced over a generated fixture rather
than captured from a live session:

```
<skill_index name="widget-cli">
This skill is 48365 chars, over this session's 30000-char tool output limit, so it is returned as a section index instead of being cut off in the middle. Nothing is summarized and nothing is omitted: every section listed below is available in full. Fetch one with {"name": "widget-cli", "section": "<number or heading>"}, using either the number or the heading text.

Drive the widget CLI with these instructions.

Sections:
1. ## Authentication (16597 chars)
2. ### Token file layout (8294 chars)
3. ### Rotating a token (8233 chars)
4. ## Deploying (15611 chars)
5. ### Staging (7684 chars)
6. ### Production (7867 chars)
7. ## Troubleshooting (16110 chars)
8. ### Common errors (8050 chars)
9. ### Getting logs (7988 chars)
</skill_index>
```

That index is 773 characters, 1.6% of the file it describes. A
follow-up call with `{"name": "widget-cli", "section": 5}` returns
Staging's 7,684 characters in full. Numbers and heading text both work,
matching
ignores case, surrounding whitespace, and a leading `#` run, and
section extents are hierarchical: asking for `## Deploying` brings its
`### Staging` and `### Production` subsections with it, so a fetch
never ends mid-thought. When two sections share a heading, the first is
returned along with the numbers that reach the others.

Nothing is cached: the index is a pure function of the file's bytes,
recomputed on every call, so it cannot go stale and the feature adds
no config keys and no session state.

The tool also minifies a SKILL.md before returning it: a frontmatter
block holding only `name:` and `description:` is dropped (the model
already has both from `<available_skills>`), trailing whitespace goes,
and blank runs collapse, all of it outside fenced code, which is
copied byte for byte because whitespace is semantic in a heredoc or in
Python. Measured, it saves 0.0% on this repo's own markdown, 2.2% on a
SKILL.md with frontmatter and loose spacing, and 62 characters (0.1%)
on the 48k skill above, so minification is a rounding error kept
because it is free and lossless. The section index is the mechanism.

The `Base directory for this skill: <path>` line is emitted only when
the skill's directory holds at least one entry besides its SKILL.md (a
`playbooks/` directory, a template, a script); the fixture above is a
lone SKILL.md, so it names no path. Naming it always did harm:
watching three local models work an over-cap skill, one went to grep
the directory instead of asking for a section and gave up, and another
wrote its answer into the skill directory instead of the working
directory.

Two cases keep the old behavior, because an index would
not help: a skill with no headings at all, and one whose prose before
the first heading already exceeds the cap. Both are returned whole and
truncated centrally, now with advice to fetch a section rather than to
run grep.

## The weak-model floor (T19)

Three behaviors keep small local models productive; all of them are
also active on hosted models.

Tool output keeps both ends. A tool result larger than the per-result
cap is elided in the MIDDLE, so build errors and log tails survive.
The marker between the kept halves reads:

```
(output truncated: showing the first 4096 and last 4096 of 31532 chars; narrow the command, e.g. grep or head/tail, to see the elided middle)
```

The cap scales to the model: with a configured `context_window` it is
that many chars, clamped to 4,000..30,000 (derivation: a quarter of
the window in tokens, at roughly 4 chars per token). No configured
window keeps the 30,000-char cap. The cap follows `/model` switches.

bash reads each output stream to the end but keeps only its first and
last 4 MiB, so a command with huge or endless output cannot exhaust
memory. A stream over 8 MiB is shown as its start and its end, a
quarter of the tool-output cap each, with one line between them giving
the bytes left out:

```
[... 8373609 bytes of output omitted ...]
```

Output up to 8 MiB per stream is shown as before. read holds at most
8,004 bytes of one line; a longer line is shown as its first 2000
characters and `... (line truncated to 2000 chars)`, as before.

The file tools refuse a path in which `..` follows a directory that does
not exist, such as `missing/../report.xlsx`, and create nothing. After a
directory that exists, `..` works as usual.

**write is read-first.** Overwriting an existing file the session has
not seen fails with:

```
<path> exists but has not been read in this session. Read it first, or use edit for targeted changes.
```

Reading the file, an edit that applied, or having successfully written it
earlier in the session all count as "seen". New files are unaffected.
For a text file, it must still be the same file:

```
<path> is not the file this session last read or wrote; nothing was written. Read it, then write again.
```

This happens when something else put a new file at the path: many editors
when they save, and `sed -i`, `patch` or `git checkout`, also when the
model runs them through bash. Reading the file again is enough. Where the
file system keeps no creation time, or the kernel or a sandbox does not
report it, a new file can get the old file's inode number, and then
`write` does not notice it. A program that rewrites the same file in place
is not detected, and `write` then replaces what it wrote. In a container,
the first change to a file that came with the image can cause this refusal
although it is the same file.
Edit's approximate block-anchor match (oldString's first and last lines
found in the file, its middle differing) is held to a stricter rule
since v0.38.3: it splices only inside lines a `read` showed in this
session, of the file as it was at that read (same length and
modification time). An edit or a write does not count, and only lines
the model received count as shown: a line that read cut at 2000
characters, a line that carries the session key (shown as [redacted]),
a read whose result was shortened after a context overflow, and a read
in the same response as the edit do not count. On a small
context window read stops at the size the window allows and ends with
a continuation offset instead of having its middle cut. It fails with
one of:

```
<path> has not been read in this session, and oldString was not found exactly, so the approximate (block-anchor) match is not trusted. Read the file and copy oldString exactly.
<path> has changed since this session last read it, and oldString was not found exactly, so the approximate (block-anchor) match is not trusted. Read the file again and copy oldString exactly.
lines <N>-<M> of <path> were not shown by a read in this session, and oldString was not found exactly, so the approximate (block-anchor) match is not trusted. Read those lines and copy oldString exactly.
line <N> of <path> is one read cannot show whole (over 2000 characters, or it carries the session key), so edit cannot change it. Change that line another way, or leave it.
<path> was read in this same response, so its lines count as shown only from the next response, and oldString was not found exactly. The read's result is in this message: send the edit again with oldString copied from it.
```

An exact edit, or one that differs from the file only in each line's
leading and trailing whitespace, needs no prior read, since every line
it names is in the file. A block-anchor middle counts only lines with
at least one letter or digit, at least half of them must appear in
order in the file's, and a three-line block with a changed middle line
is "not found". `/compact`, auto-compaction, `/clear`, `/resume` and
the context-overflow backstop that shortens the largest tool result
forget the shown lines (the read left the context), so an approximate
edit after any of them needs a fresh read.
`--continue` and `--resume` start with an empty read
set: the file may have changed on disk while temur was away, so a
resumed session must re-read before overwriting.

A write that destroys content says so. The guard above is about files
the session has not seen; it says nothing about a file the model read
a moment ago and then overwrote with something shorter, which weak
models do (one read three files, then replaced the 30-byte file
holding the answer with an 8-byte one and reported success). Any
successful write over a non-empty file now names what is gone:

```
Overwrote /work/beta.txt (8 bytes, replaced 30 bytes of prior content)
```

Always, with no smallness threshold, and never for a new or previously
empty file. It is a fact in the result the model has to read past.
`write` still replaces exactly what it is told to.

A failed edit or write leaves the file as it was, except in the cases
named below. `edit` and `write` write the new
content to a temporary file beside the target (readable by its owner
only), flush it to disk, give it the target's permissions and rename it
over the target, so a failed write leaves the file as it was and the
error says so. A symlink is followed: its target changes and the link
stays a link. A file that a rename would change in another way, one with
more than one hard link, another owner or group, or extended attributes
or ACLs, is rewritten in place from that complete temporary copy
instead, and so is a writable file in a directory the user cannot write
to, with its temporary copy in the system temp directory. That in-place
rewrite is not atomic: if it fails twice, the file may be incomplete,
and the error names where the complete new content was kept; the old
content is not kept. A file the user cannot write is refused.
Right before it changes the file, `edit` checks that no other program has
replaced it since `edit` read it, as many editors do when they save. If one
has, `edit` changes nothing and says to read the file again. It does not
detect another program that rewrites the same file in place. `write`
checks an existing text file in the same way, against the file this
session last read or wrote at that path; see "write is read-first" above.
`write`
and `spreadsheet` refuse a symlink whose target does not exist, and a
new file is removed again if its write fails. A FIFO or a device is written
directly, as before. `edit` refuses a text file over 4 MiB, or an edit
whose result would be over 4 MiB, and points at bash.

Prose tool calls are recovered. When a model writes its tool call
as plain text instead of using the tool interface, and that text is
one unambiguous call (a single `<tool_call>` block or the whole
message as a JSON object, parsing losslessly, naming a real tool),
temur executes it and feeds the result back as plain text, announcing
it with a notice:

```
  [!] prose-call recovery: executed the write tool call the model wrote as plain text
```

Ambiguous or truncated shapes are never executed; they get the
corrective nudge instead. Set `"prose_tool_calls": false` in
config.json to turn recovery off and restore nudge-only behavior.
`temur doctor` reports a model that answers this way before a session
starts: its tool-call probe WARNs that the call was written as text and
says whether this recovery is on.

A sentence of preamble before a fenced call is one of those shapes:
`I'll create the file now.` followed by a fenced JSON object is not
executed, because "the whole message is the call" is what makes a
prose call unambiguous. The nudge fires there instead, so a model that
narrates before it calls (Qwen2.5-Coder-1.5B does) gets a retry prompt
and one more chance at the tool interface. A bare
JSON object mid-prose with no fence around it stays silent:
prose that quotes a call shape while discussing a plan is common, and
the fence is the only cheap evidence the model meant it as a call.

A prose call is executed once, however often it is resent. One model
wrote a single fenced `write` about sixty consecutive times, each
resend a fresh execution, until the context window overflowed. A
resend byte-identical to the call just dispatched is answered instead
of run:

```
  [!] prose-call recovery: the write call repeated verbatim; not executed again
```

The model is told the call was already made and its result is above.
Any change of tool name or argument resets this, so a model making
progress never notices it, and the answers are capped like every other
nudge, so a model that will not move on ends its turn. Structured tool
calls have had their own doom-loop guard since M2 and are unaffected.

A call to a tool that does not exist gets named. Both the executor
and the nudge require a REGISTERED tool name, so a fenced call to,
say, `delete` used to end the turn in silence; temur now says which
tool does not exist and lists the ones that do:

```
  [!] the model called a tool that does not exist ("delete"); listed the available tools
```

It never executes anything, it is capped like the other nudges, and it
requires both a fence and an arguments key, so a `{"name": ...}`
package.json fragment in a code block still says nothing.

A turn that promises work and then stops gets one nudge. A model
that ends its turn with "Please wait while I analyze it" and makes no
tool call has stopped without starting: nothing runs between turns, so
the promise never resolves and you wait on a model that is no longer
doing anything.

```
  [!] the model promised work without calling a tool; asked it to act or answer
```

The check is narrow. It fires only when the turn made ZERO
tool calls anywhere, and only when one of a few fixed phrases ("please
wait", "one moment", "I will now", and a handful more) falls in the
LAST part of the message. That last-part rule is what separates "I will
now summarize:" followed by an actual summary, which is a finished
answer, from the same words as the final thing written, which is a
turn that stalled. A genuine answer that ends on one of those phrases
costs one extra request, since the nudge is capped like every other
one.

A turn that says it cannot read a file, having read nothing, gets one
nudge. Asked "can you read my resume and give me feedback?" in a
directory holding a single PDF, a 4B model answered "I can't directly
read files" and called nothing. It never asked for the file, so the
prompt sentences about finding files did not apply. It declared an
inability instead.

```
  [!] the model said it cannot read a file without trying; asked it to read the file
```

The nudge says files are readable here, names the two ways to find one
(`glob`, or reading the working directory), and says that PDF, Word and
spreadsheet files come back as text. The check is the promise nudge's:
ZERO tool calls anywhere in the turn, and one of nine fixed phrases in
the LAST part of the message. Those phrases are the wordings the models
were actually observed to use, so a model that declines in some other
wording is not caught. It counts against the same per-turn cap as the
other nudges, so a model that keeps declining ends its turn.

Tool calls that keep re-fetching what you already have get stopped.
A model can slip between the guards above by ROTATING: call A, then B,
then C, then A again, forever.
No two consecutive calls are identical, no two alternate, and the turn
runs until the context window ends it. One archived run did that for 77
calls and 440,983 input tokens.

A model editing ten files calls the same few tools over and over, so
temur counts FUTILE calls instead of repeats: a call that repeats an
earlier call
from the same turn and gets back a byte-identical result. Nothing
changed between the two, so the second one learned nothing. At six of
those the model is told once, in the tool results themselves, that what
it is re-fetching is already in front of it:

```
  [!] 6 tool calls this turn repeated earlier calls with unchanged results; asked the model to use what it already has (6 by input, 0 by result)
```

At eighteen the turn ends:

```
  [!] stopped: 18 tool calls this turn repeated earlier calls with unchanged results (18 by input, 0 by result)
```

A model can also dodge that rule by changing its arguments by one
character and getting the same answer back. So temur counts a second
kind of futile call: the third identical result in a row, and every one
after, from a call whose arguments are new to the turn. A call whose
arguments the turn has already seen is judged by the first rule only.
An empty result and `(no output)` never count, because distinct real
work (`mkdir`, `touch`, `chmod`) returns exactly that, and neither do
`grep`'s `No matches found` and `glob`'s `No files found`, which twenty
distinct searches that find nothing all return. An acknowledgement from
`edit`, `write`, the `spreadsheet` tool or `todowrite` never counts
either when the call succeeded, because a change made is not information
re-fetched. A failed call never breaks a run of identical results: it
extends the run when its result is the same and is otherwise passed over,
because a failure is neither progress nor information. A run of identical
failures does count on its own, wherever in the turn it starts, because
that is the same fetch failing the same way under a new input each time;
any successful call ends the run. Both kinds feed the
same count, and the brackets at the end of each notice say how many came
from each rule.

Rereading a file you just wrote is never futile, because the result
changed. A failing call counts exactly like a succeeding one, since an
identical error message is just as uninformative the second time. The
real false positive is the opposite case: if you ask a model to POLL
for something outside temur, waiting on a file another process writes
or a server coming up, an unchanged answer is the point. That is why
six calls buy only a notice, and why the gap to eighteen is wide.

An empty or whitespace `workdir` on bash falls back to the working
directory (a model that filled it with `""` used to get `failed to
spawn shell: No such file or directory (os error 2)` and parrot that
text into its next call). A workdir that does not exist, or whose path
goes through a file (`f.txt/x`, `f.txt/`), is refused with a message
that names it, before the approval prompt. A workdir of
"/" or of a directory above the project (`..`, `/home`) runs the
command in the project directory instead, and the result starts with
one line saying so; any other directory, such as `/tmp`, runs as
given.

Not-found answers point at the likely fix. When edit's `oldString`
matches one place only once ' and " are treated as the same, the
not-found message names that line and asks for the file's exact
quotes. A read of a path that does not exist names a file of the same
name in the project directory, if there is one.

Binary refusals suggest the right tool. `read` refuses binary files
it cannot parse (PDFs and office documents it reads directly; see
"Documents and spreadsheets") and points at a remedy per type:
`unzip -l` for an archive, `zcat` for a gzip, and "ask the user to
describe it" for an image, since temur cannot see images. Unknown
binary types keep the general suggestion to inspect with `file`,
`unzip -l` or `strings`.

A bash command that names a `.pdf` or `.docx` and fails with 127 or is
a failed `pip` or `apt` install gets one line saying that no converter
is installed and that `write` produces those formats from Markdown, as
does a failed lookup or install of a known converter (`which pandoc`,
`pip install reportlab`, and the like); a command that exits 0 after
redirecting text into a `.pdf` or `.docx` name gets the same line,
prefixed with the path and that it starts with plain text. The
`spreadsheet` tool refuses any path that does not end in `.xlsx` with
the same pointer, so a workbook is never written under a document's
name.

A llama.cpp server can cut a response short after the first tool
call. Some models (Llama 3.1 and 3.2 among them) write several calls
in one message, the server's parser takes the first and rejects the
rest, and the stream ends with a `server_error` naming the
"peg-native format". When the call the server did deliver is whole,
temur runs it and the turn goes on:

```
[!] the server rejected the rest of the model's output; temur kept the first tool call and goes on with it
```

The calls the server rejected are lost, and the model sees only the
result of the one that ran. When the server delivered no whole call,
the turn ends on the server's error as before:

```
[!] provider error: api error (HTTP 200) server_error: The model produced output that does not match the expected peg-native format
```

One limit: a response cut this way carries no usage figures. The turn
line and the session totals in `/status` leave that request's tokens
out, so they undercount for a session where a call was kept, and
temur's estimate of context use is not refreshed on that round trip.

## Key isolation

Tools run in the same process, as the same user, as temur itself, so
file modes alone cannot keep the model away from API keys: anything the
key-owning user can read, a shell command could too. Three layers close
that hole, on by default whenever any key file is configured:

- **File guard** (read, write, edit, glob, grep). Every configured
  `api_key_file` (the active selection and every named profile) plus the
  `APP_SECRET_FILE` path is protected. A tool path is denied when it
  resolves to a protected file (symlinks and not-yet-existing write
  targets are canonicalized first), when it lies under a protected
  file's parent directory (a secrets directory holds sibling keys), or
  when it shares the file's device and inode identity (hardlinks,
  renames). grep never reads a protected file, glob never lists one,
  and writes are denied too: overwriting a key is destruction and a
  poisoning vector.
- **bash sandbox.** With keys configured, every bash command runs in an
  unprivileged user namespace plus a private mount namespace where each
  existing key file is bind-masked with `/dev/null`: inside the shell
  the key path reads as empty and writes to it are discarded, while the
  host file stays untouched. On kernels without unprivileged user
  namespaces, an interactive session (the TUI, or the plain REPL on a
  real terminal) asks you to approve each bash command before running
  it unsandboxed, showing the exact command; the default answer is no,
  and nothing is remembered between commands. Non-interactive runs
  (one-shot `-p`, piped stdin) refuse to run bash instead. Setting
  `allow_bash_without_key_sandbox` to `true` in `config.json` accepts
  running bash unsandboxed, for non-interactive use. It answers only the
  key sandbox question: the mutation prompt under "Approval mode" still
  applies, and a `-p` or piped run still needs `--allow-mutations`. It is
  a real risk (an unsandboxed shell can read anything you can),
  the other layers still apply, and a working sandbox is always used
  when available, silencing both the ask and the override.
- **Redaction.** The ACTIVE provider's key, the one credential temur
  has read, is scrubbed from every tool result (successes and
  errors, before output truncation), so even an unexpected leak path
  cannot echo it back verbatim.

The invariant: a keyless config behaves byte-identically to earlier
releases. No guard, no namespace, no probe, no redaction.

Known limits: the identity check knows a key's identity only while the
file exists at its configured path, so a hardlink made beforehand
escapes it if the key file itself is later removed; redaction covers
the active key only (inactive profiles' keys are never read, so there
is nothing to redact them with); a masked write inside the bash sandbox
is discarded silently rather than reported; and the parent-directory
rule means a key file placed in a broad directory (a home directory, a
project root) blocks tool access to that entire directory. Keep key
files in their own directory, as `temur init` sets up.

`temur doctor` reports the guard count and the sandbox availability,
and warns when bash would need approval or refuse.

## Approval mode

By default temur asks before a tool changes anything. `write`, `edit`,
`spreadsheet`, `memory` and `bash` ask; `read`, `glob`, `grep`, `skill` and the todo pair do
not, because they change nothing. A permission rule can make `read`,
`glob` and `grep` ask, and built-in ones do for `.env` files (see
"Permission rules"). The prompt shows what is about to
happen: the command for bash, `write <path> (<n> bytes)` for a write,
`edit <path> (replaces "<first line>"...)` for an edit, and the whole
change for `memory` (see "Memory").

A plain REPL whose stdin or stdout is not a terminal, such as a piped
run, cannot ask, so it refuses, exactly as `-p` does and with the same
message: the first mutating call fails naming `--allow-mutations` and
the config key, and the turn continues from there. A piped run that
must mutate passes `--allow-mutations` or sets `"approve_mutations":
"allow"`. In v0.36.0 and earlier such a run neither asked nor refused:
mutating tools ran as if `--allow-mutations` had been given.

This section's transcripts were captured 2026-09-04 against a local
llama.cpp server (image `server-cuda-b10438`) serving
Qwen3-4B-Instruct-2507 Q4_K_M with the compact prompt profile and a
12,288-token context, so their context figures differ from the 8,192
shown elsewhere. A real run, approving one command and declining the
next (plain REPL, keyless config):

```
> Use the bash tool to run exactly this command: echo approved > allowed.txt
  → bash
  [!] context: ~2765 of 12288 tokens used; /compact frees the window by summarizing the conversation, or start a new session
  [?] bash approval needed:
        echo approved > allowed.txt
      allow? [y/a/N] (y once, a every bash this session) y
  ✓ bash: echo approved > allowed.txt
The command `echo approved > allowed.txt` was executed successfully, and the file `allowed.txt` has been created with the content "approved". Since there was no output from the command, it indicates that the operation completed silently as expected. If you need further actions or verification, let me know!
  (turn: 5522 in / 84 out, cache read 2764 write — — session: 5522 in / 84 out, cache read 2764 write —)
> Use the bash tool to run exactly this command: rm -rf /tmp/temur-demo-dir
  → bash
  [?] bash approval needed:
        rm -rf /tmp/temur-demo-dir
      !! recursive delete
      allow? [y/a/N] (y once, a every bash this session) n
  ✗ bash: bash
The command to remove `/tmp/temur-demo-dir` was declined by the user. I will not proceed with it. Let me know if you'd like an alternative action or further assistance.
  (turn: 5801 in / 68 out, cache read 5737 write — — session: 11323 in / 152 out, cache read 8501 write —)
```

(The `y` and `n` were typed at the `[y/a/N]` prompts. `allowed.txt` was
written; the `rm -rf` never ran.)

The three answers:

- `y` allows this one call.
- `a` allows this TOOL for the rest of the session. It is per tool:
  allowing bash does not allow write.
- `n` denies, and so does an empty line, an unrecognized answer, or end
  of input: the plain REPL treats anything that is not an explicit allow
  as a refusal. The TUI is stricter about stray keys: `n` and Esc deny
  there, and every other key is ignored rather than read as an answer,
  so a keystroke that arrives while the prompt is opening can neither
  approve nor deny.

A denial goes back to the model as an ordinary tool error saying the
call was declined and asking it not to retry unchanged, so the turn
continues and the model can adjust or finish. It gets no exemption from
the repetition guards: a model that resends the identical denied call
gets the identical result, and the doom-loop guard ends the turn on the
third one. Against qwen3-4b, 8 of 8 scripted denials ended with the
model finishing rather than retrying.

The `!! recursive delete` line above is emphasis only. A short fixed
list (recursive `rm`, `mkfs`, `dd` to a device, `git reset --hard` and
`git clean -f`, `shred`) adds that line to a prompt that was
already going to appear. Missing one costs nothing, because the base
rule already asks about every mutation; there is no list of commands
that skips the prompt.

Turning it off, in order of scope:

- `"approve_mutations": "allow"` in `config.json` restores the behaviour
  from before this default changed, for every session: mutating tools
  just run, and only an `ask` permission rule still asks.
  `"ask"` is the default and can be set explicitly. Any other value is a
  startup error.
- `--allow-mutations` on the command line does the same for one run. It
  is the flag form of the config value, so it also silences the
  interactive prompt, and where the two disagree the flag wins. Neither
  can make temur ask MORE than the default; only an `ask` permission
  rule does that.

### One-shot `-p` refuses instead of asking

A one-shot run has nobody to ask, so it denies. The first mutating call
fails with an error naming both ways out:

```
$ temur -p "Create a file called notes.txt containing the single line hello."
  [!] context window 12288 detected from the server (/v1/models); the context advisory, auto-compaction, and the tool-output cap now use it
  → write
  ✗ write: write
I cannot create or modify files as requested due to safety restrictions in this non-interactive session. Please let me know if there's another way I can assist!
  [!] context: ~2874 of 12288 tokens used; /compact frees the window by summarizing the conversation, or start a new session
  (turn: 5564 in / 63 out, cache read 2831 write — — session: 5564 in / 63 out, cache read 2831 write —)
$ ls notes.txt
ls: cannot access 'notes.txt': No such file or directory
$ temur --allow-mutations -p "Create a file called notes.txt containing the single line hello."
  [!] context window 12288 detected from the server (/v1/models); the context advisory, auto-compaction, and the tool-output cap now use it
  → write
  ✓ write: /home/dev/demo/notes.txt
The file `notes.txt` has been successfully created with the content "hello".
  [!] context: ~2794 of 12288 tokens used; /compact frees the window by summarizing the conversation, or start a new session
  (turn: 5500 in / 47 out, cache read 5474 write — — session: 5500 in / 47 out, cache read 5474 write —)
```

(The two `[!]` lines in each run are this server's startup and advisory
notices, on stderr with the rest of the chrome; they have nothing to do
with approval.)

What temur handed the model was the refusal text, and the model then
described it in its own words. The text itself is the sibling of the
bash key-sandbox refusal below: `<tool> is disabled: this call would
change your system... For non-interactive use, pass --allow-mutations,
or set "approve_mutations": "allow" in config.json`. Read-only `-p` runs
are untouched: a run that only reads, globs or greps never meets this
refusal. An `ask` permission rule has its own (see "Permission rules").

Every script in this repository that drives temur non-interactively
passes `--allow-mutations` for this reason. A script of your own that
mutates needs the flag or the config value. A plain REPL fed by a pipe
refuses the same way.

## Permission rules

The `permission` list in `config.json` allows, asks about or denies tool
calls by pattern:

```json
"permission": [
  {"tool": "bash",  "pattern": "git status *", "action": "allow"},
  {"tool": "bash",  "pattern": "git push *",   "action": "ask"},
  {"tool": "write", "pattern": "*.lock",       "action": "deny"},
  {"tool": "read",  "pattern": "secrets/**",   "action": "deny"}
]
```

- `allow` runs the call without the mutation question. It does not open a
  key file, answer the key sandbox question, or lift the refusal of a `-p`
  or piped run without `--allow-mutations`.
- `ask` prompts every time, with `y`/`N` only. No session allow,
  `--allow-mutations` or `"approve_mutations": "allow"` answers it. A run
  that cannot ask refuses the call.
- `deny` refuses the call, whatever else allows it.

The last rule that matches wins, so put general rules first and
exceptions after them. A call no rule matches behaves as described under
"Approval mode". `permissions` is accepted as another name for the key.
Rules come from the global config only: a project file that could say
`allow` would let a cloned repository approve its own commands. They load
once, at startup.

A path rule stops the model opening a file through temur's own tools. It does
not protect the file: a bash command can still read it. To keep a secret from
the model, keep it off the machine or run temur as a user who cannot read it.

What a pattern is matched against depends on the tool:

| Tool | Pattern is matched against |
|---|---|
| `bash` | the command text, one segment at a time (see below); `workdir` is not matched |
| `read`, `write`, `edit`, `spreadsheet` | the file path |
| `glob` | the directory searched, then every file it would list |
| `grep` | the directory or file searched, then every file it would search |
| `*` | every tool above |

- A rule on `write` leaves `edit` and `spreadsheet` open. Name each one.
- `grep` obeys the `read` rules as well as its own, and the stricter
  answer applies.
- `glob` and `grep` leave out a file they find when its rule says `deny`,
  or says `ask` and you have not approved that rule for the call. A
  closing line gives the count: `(3 files skipped by a permission rule)`.
- A document saved beside the original is checked at its new path too.
  If a rule you have not just approved asks about that path, the write is
  refused.

### Path patterns

| Form | Meaning |
|---|---|
| `*` | any run of characters except `/` |
| `**` | any run of characters including `/` |
| `?` | one character except `/` |
| `dir/**` | `dir` itself and everything under it |
| no `/` in the pattern | the file name at any depth (`*.pem`) |
| starts with `/` or `~/` | an absolute path |
| any other `/` | relative to the project root (`src/**`) |
| `@outside` | any path outside the project root |

The project root is the git repository holding the working directory, or
the working directory itself when there is none. `[...]` and `{...}` are
ordinary text. `a/**/b` does not match `a/b`, and `dir/` without `**`
covers only the directory itself. Matching is case-sensitive, so on a
case-insensitive mount `.ENV` can open a file that a `.env` rule names.

temur checks a path both as written and with symlinks followed, and the
stricter answer applies. Two kinds of path cannot be followed: one through
a symlink whose target does not exist, and one with a `..` after a missing
directory. The rules see such a path only as written, and the file tools
refuse to create or change a file through it. The check does not detect
hard links, or a link that another program changes after it. `write`,
`edit` and `spreadsheet` are the exception for a link changed that way:
they ask the rules again about the file they have found or created,
before they write to it. Missing parent directories are created before
that second check. If another program moves a real directory at the moment
of the check and puts a file in it, the rules can be asked about the
directory's old path.

This rule asks before any file tool uses a path outside the project. It
is off unless you add it, and temur's own safety copies and installed
skills are outside the project too:

```json
"permission": [ {"tool": "*", "pattern": "@outside", "action": "ask"} ]
```

### Bash patterns

In a bash pattern `*` matches any characters, spaces and `/` included,
and `?` matches one. A pattern ending in ` *` also matches the bare
command: `git *` matches `git` and `git log`, and leaves `github` alone.
`**`, `~/` and `@outside` have no special meaning.

temur splits a command at `;`, `&&`, `||`, `|`, `&` and newlines and
matches each segment by itself, so a pattern such as `curl * | sh` never
matches.

- `allow` needs every segment allowed. It does not apply to a command
  over 64 KiB, or to one containing any of these outside single quotes:
  `$`, a backtick, a backslash, a group, a comment, or a redirection
  other than `2>&1`, `>/dev/null` and `2>/dev/null`. It does not apply
  either when a segment starts with `X=1` or a shell keyword, or when the
  program's name has a wildcard or a quote in it. Such a command is
  treated as if no rule matched it. The name counts as typed:
  `/usr/bin/git status` does not match `git status *`.
- `deny` and `ask` need one matching segment. They also look inside
  quotes and past a leading `X=1`, `env`, `command`, `exec` or absolute
  directory, so `deny` on `rm *` refuses `X=1 /bin/rm x` and also
  `echo "a; rm x"`.

`deny` and `ask` on bash are best effort: temur reads the text of a
command, and is not a shell. The real boundary is a container or user
account that cannot do the harm, or a run where mutations are not approved
up front (no `--allow-mutations`, and no `"approve_mutations": "allow"`):
there bash asks first unless you have allowed it, and `-p` and piped runs
refuse it. With `rm *` as the pattern, these are among the forms not
caught:

- another spelling of the program: `./rm x`, `$"rm" x`, `$(echo rm) x`
- a command that another one runs: `sh -c 'rm x'`, `env -i rm x`,
  `time -p rm x`, `find . -delete`, a Python script, or anything after
  `nohup`, `timeout`, `eval`, `xargs` or `sudo`
- a command on the line after a comment that ends in a backslash, or after
  a line that ends in `\\`
- a command after an assignment whose `$(...)` contains a `case`, a
  here-document with an apostrophe in it, or a `#` after an escaped blank,
  or whose value uses the old `$[1 + 2]` arithmetic
- inside backticks, a bare command after a separator and an assignment
  with a substitution in it: ``echo `cd r; X=${Y}/a rm` ``
- a command after an assignment with a substitution in it, when very many
  other substitutions come before it (200 on one line, for example)

Three warnings before you write an `allow`:

- `git *` is a poor `allow`. git runs other programs through aliases,
  hooks and `-c` options, so allowing `git *` allows any command. The same
  goes for `make`, `find`, `xargs`, `env`, `sudo` and every interpreter.
  Allow narrow forms such as `git status *`. `temur doctor` warns about
  the broad ones.
- A program's own options can write files with no redirection. `git diff *`
  and `git log *` look read-only but accept `--output=<file>`, and `sort`
  has `-o`. An `allow` says that every form of the command is acceptable.
- An exception carved from a broad `allow` is weak. With `allow` on
  `git *` and then `deny` on `git push *`, the command `git -C . push`
  matches only the `allow` and runs unasked.

### `.env` files ask by default

temur has built-in rules that make `read` ask for `.env` and `.env.*`,
except `.env.example`, `.env.sample` and `.env.template`. `grep` follows
them too. A `-p` or piped run cannot ask, so it refuses to read those
files, with or without `--allow-mutations`. To turn this off, add two
rules:

```json
"permission": [
  {"tool": "read", "pattern": ".env",   "action": "allow"},
  {"tool": "read", "pattern": ".env.*", "action": "allow"}
]
```

### Checking your rules

`/status` lists the rules in order, built-in ones marked, and
`temur doctor` checks them. A mistake in a rule (an unknown tool or
action, a missing or extra field, an empty pattern, a pattern over 1,024
characters, more than 256 rules) is a startup error that names the rule
by number.

A temur older than this feature ignores the whole list, denies included.

## Bash approval mode (T21)

This is a SECOND, independent question, about key isolation. With key
files configured, bash normally runs inside the
key sandbox ("Key isolation" above). On a kernel that denies
unprivileged user namespaces (locked-down containers and playgrounds,
commonly), the sandbox cannot start, and an interactive session asks you
about each bash command instead of refusing. The prompt shows the exact
command; `y` runs that one command unsandboxed, anything else denies it.
A denial goes back to the model as an ordinary tool error, so the turn
continues and the model can adapt. Nothing is remembered: the next
command asks again.

When a command needs BOTH answers, one prompt carries both facts, and
that combined prompt offers `y`/`N` only. No session allow is offered
for it: needing the sandbox waiver AND changing the system is the
riskiest combination temur has, and a session-wide answer is the wrong
shape for it. A session allow already held for bash answers the mutation
question only; this one still gets asked.

A real transcript (plain REPL inside a container whose seccomp policy
denies `unshare`, keyed profile with a placeholder key file, local
llama.cpp serving Qwen3-4B):

```
> Use the bash tool to run exactly this command: echo live-approved > /smoke/home/live-marker.txt
  → bash
  [?] bash approval needed: the key sandbox is unavailable on this host,
      so this command would run with NO key isolation:
        echo live-approved > /smoke/home/live-marker.txt
      run it? [y/N]   ✓ bash: echo live-approved > /smoke/home/live-marker.txt
The command `echo live-approved > /smoke/home/live-marker.txt` was executed successfully, and the file `/smoke/home/live-marker.txt` has been created or updated with the content "live-approved". If you need further actions or verification, let me know!
>   → bash
  [?] bash approval needed: the key sandbox is unavailable on this host,
      so this command would run with NO key isolation:
        echo live-denied > /smoke/home/deny-marker.txt
      run it? [y/N]   ✗ bash: bash
The command to write "live-denied" to `/smoke/home/deny-marker.txt` was not executed, as the user declined to run it. Let me know if you'd like to proceed with any other actions!
```

(The `y` and `n` answers were typed at the `[y/N]` prompts; in the
raw pty capture their echo sits with the piped input block, so they
do not appear beside the prompts above.) In the TUI the same question
appears in the input area with the command wrapped below it, answered
with a single `y`, `n`, or Esc keypress.

The rules:

- A working sandbox always wins: this question is never asked when the
  sandbox runs. Keyless configs never face it either, there being
  nothing to guard. Both still meet the mutation prompt above, which is
  a different question.
- Only interactive sessions ask: the TUI, and the plain REPL when
  stdin and stdout are a real terminal. One-shot `-p` and piped runs
  never ask; with keys guarded and no sandbox they refuse bash, and
  the refusal names both this mode and the config override.
- This refusal comes first. On a keyed host with no working sandbox, a
  one-shot `-p` gets it rather than the mutation refusal, and
  `--allow-mutations` is no way around it: `allow_bash_without_key_sandbox`
  is the only override for the key sandbox.
- `allow_bash_without_key_sandbox: true` silences this question and
  lets bash run unsandboxed. It answers nothing else: the mutation
  prompt still applies, and so does `--allow-mutations` for a `-p` or
  piped run. It exists for non-interactive use on sandbox-less hosts and
  is a real risk. See
  "Untrusted hosts in practice" below for safer patterns
  (spend-capped throwaway keys, a LiteLLM-style relay).

## Untrusted hosts in practice

Ephemeral playgrounds, throwaway VMs, and shared machines deserve more
suspicion than your own workstation: anything that reaches the host
root user, a snapshotting hypervisor, or another user with your file
access can read whatever key you place there, and temur's key isolation
guards against the MODEL only.

- Never place a primary key on a host you do not control. Use a
  dedicated key with a spend cap, rotate it on a schedule, and revoke
  it when the machine goes away. `temur doctor` warns when a key file
  has not been rotated in `key_rotate_warn_days` (default 90).
- The durable pattern is a relay you control. Run a small
  OpenAI-compatible proxy (LiteLLM is the common choice) on a machine
  you trust, holding the real provider key. Point the playground
  profile's `base_url` at the relay and give the playground only a
  revocable virtual key with its own budget. The existing
  `openai-compat` provider and per-profile `base_url` support this
  unchanged; the untrusted host never sees the real credential, and
  killing the virtual key ends its access without touching anything
  else. If the relay stops answering mid-session, the turn ends with a
  network error inside a minute: temur bounds connecting (10s) and the
  wait for a response (60s), and tolerates 120 seconds of silence
  mid-stream, a limit that resets on every chunk so a long answer is
  never cut short.
- Locked-down kernels. Playground containers often deny
  unprivileged user namespaces, so the bash key sandbox cannot start.
  Interactive sessions then ask per-command approval (see "Bash
  approval mode" above); for non-interactive use on such a host,
  either accept `allow_bash_without_key_sandbox` (with a throwaway
  key only) or leave bash refusing and rely on the other tools.
- Paste carefully. `temur init` never accepts a key at the
  question asking where to SAVE it; a key-shaped answer there is
  dropped with a warning to rotate, because the value reached the
  terminal. Keys go in only at the hidden prompt, or into the key
  file with your editor.

## Where the other guides are

- TUI design, markdown rendering, key bindings, turn interruption:
  [TUI.md](TUI.md).
- Local/offline model serving (llama.cpp, Ollama, LM Studio, WSL2
  topology), recommended small models, the compact prompt profile:
  [OFFLINE.md](OFFLINE.md).
- Install, quickstart, and the starter config: the README.
- Every crate that ships inside the binary, with its licence and the
  command that regenerates the census:
  [THIRD-PARTY-LICENSES.md](THIRD-PARTY-LICENSES.md).
