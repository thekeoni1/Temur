# RUNBOOK - Tier-1 live smoke (operator steps)

> Scope note (T7): the "What the builder staged" section below covers
> **operator staging only**: the single i686 binary at `/home/dev/dist/temur`
> installed into the appsvc runtime. Multi-arch **release** artifacts are a
> separate flow staged under `/home/dev/dist/release/`, see "T7 release
> procedure" at the end of this file.

Everything here is a **human/operator** procedure. The build agent (`dev`) cannot and
must not perform these steps: it can't read the credential, and it deliberately can't
write the binary that `appsvc` executes (a builder-writable binary would nullify the
secret boundary).

## What the builder staged

- Binary: `/home/dev/dist/temur`
  (i686 musl-static ELF, release, stripped: the `i686-unknown-linux-musl`
  build gated by `scripts/check.sh`)
- sha256: recorded by the builder at each staging; verify before install with
  `sha256sum /home/dev/dist/temur` against the value reported for that build.

## 1. Install (root: `wsl -d Ubuntu -u root`)

```sh
install -o appsvc -g appsvc -m 755 /home/dev/dist/temur /srv/rustcode-runtime/bin/app
mkdir -p /srv/rustcode-runtime/work && chown appsvc:appsvc /srv/rustcode-runtime/work
```

## 2. Inject the real credential (root; once; see docs/SETUP.md)

```sh
install -o appsvc -g appsvc -m 600 /path/to/real-credential /srv/rustcode-secrets/credential
```

The app reads it by path via `APP_SECRET_FILE` (set by `run-app.sh`). It never appears
in argv, env values, logs, or the process's own output. The app does not read
`ANTHROPIC_API_KEY` at all.

Optional config (model, max_tokens, thinking): appsvc's HOME is
`/srv/rustcode-runtime`, so the file is
`/srv/rustcode-runtime/.config/temur/config.json`, e.g.
`{"model": "claude-sonnet-5"}`. Defaults: claude-sonnet-5, 32000 max_tokens,
thinking off.

Provider selection (T2): `{"provider": "openai-compat", "openai_compat":
{"base_url": "http://127.0.0.1:8080/v1", "model": "<model-id>"}}` targets any
OpenAI-compatible endpoint (llama.cpp, Ollama, vLLM, LM Studio, or a hosted
compat API). Local endpoints need no credential: omit `api_key_file` and no
auth header is sent. A keyed endpoint reads its key from `api_key_file`, a
file path with the same isolation rule as `APP_SECRET_FILE` (never env, never
argv). The default provider remains `anthropic`; selecting the compat
provider leaves the Anthropic fields untouched.

## 3. One-time SSE capture (golden fixtures), then the smoke

Run the first turn with capture enabled so the raw wire streams get frozen into the
test suite (SSE bodies contain no credentials: the key travels only in a request
header, which is never written):

```sh
cd /srv/rustcode-runtime/work
runuser -u appsvc -- env APP_SECRET_FILE=/srv/rustcode-secrets/credential \
    /srv/rustcode-runtime/bin/app --capture-sse /tmp/oc-capture
```

**UI selection (since milestone B):** on a real terminal the app opens the
ratatui TUI by default; piped/scripted runs (and anything non-TTY) get the v1
line REPL automatically. For a transcript-friendly scripted smoke, force the
line REPL with `--plain`; `--tui` forces the TUI; `tui-probe` verifies the
terminal (alt screen + keys) without touching the API. Note one plain-REPL
change since v1: provider-level errors now print as `[!] provider error: …`
on **stdout** (previously stderr). Adjust any stderr-filtering scripts.

At the `>` prompt (line REPL) or in the TUI input line, run the Tier-1 smoke
script (one prompt per line):

1. `Create a file named smoke.txt containing the single line "tier1", then read it back to me.`
   - expect: `write` then `read` tool activity; the reply quotes `tier1`.
2. `Run the shell command "uname -m" and tell me the output.`
   - expect: `bash` tool activity; the reply contains `i686` (via linux32 personality)
   or `x86_64` (host kernel); either proves live execution; note which.
3. `Change smoke.txt so it says "tier1 passed" instead, and confirm by reading it.`
   - expect: `edit` tool activity; the reply confirms the new content.
4. `exit`

**Pass criteria (Tier 1):** coherent streamed responses; at least one full tool
round-trip per prompt; `smoke.txt` on disk ends up containing `tier1 passed`; usage
lines show nonzero input/output tokens; no `[!]` provider errors.

## 4. Return artifacts to the builder (root)

```sh
mkdir -p /home/dev/dist/return
cp /tmp/oc-capture.*.sse /home/dev/dist/return/
script -c ... # (if you ran under `script`, also copy the transcript)
chown -R dev:dev /home/dev/dist/return
rm -f /tmp/oc-capture.*.sse
```

The builder freezes the captures into `tests/fixtures/live/` and runs the parser
conformance test over them; any drift from the hand-authored fixtures becomes an
offline test failure from then on.

## T3 offline acceptance - recorded result

2026-07-19: `scripts/offline_demo.sh` passed end-to-end on the operator
machine (rootless podman, WSL2), first attempt:

- server image: `ghcr.io/ggml-org/llama.cpp:server-b10068` (854 MB on
  disk), ctx 8192, `--jinja`
- model: `/home/dev/models/Qwen3-1.7B-Q4_K_M.gguf` (from
  `unsloth/Qwen3-1.7B-GGUF`, 1.11 GB), the docs/OFFLINE.md primary
  recommendation validated as-is; the pre-authorized Q8_0 fallback was
  not needed
- isolation: pod created with `--network none`; in-pod `tls-probe`
  FAILED as required (negative assertion held)
- proof: the model drove a real `bash` tool call and `proof.txt`'s
  content was verified from the host (`offline-demo-ok`)
- incidental live validation: llama.cpp reported prompt/completion/cached
  usage and the never-reported cache-write field rendered as `—`
  (absent-vs-zero display working against a real local server)
- transcript kept at
  `/home/dev/temur-t3-offline-demo-transcript-2026-07-19.txt`

Re-run any time with
`MODEL_GGUF=/home/dev/models/Qwen3-1.7B-Q4_K_M.gguf scripts/offline_demo.sh`:
the script never pulls; if an image is missing it prints the exact pull
command and exits.

## T4 weak-model acceptance - recorded result

2026-07-20: **T4 acceptance met: `scripts/weak_model_eval.sh` scored 5/6
(threshold `EVAL_MIN=5`)** with the compact prompt profile, against
Qwen3-1.7B Q4_K_M under llama.cpp `server-b10068`, ctx 8192, in a
`--network none` pod. Final scored run:

| task | name | result | seconds |
|---|---|---|---|
| 1 | write-file | PASS | 33 |
| 2 | read-extract | FAIL | 38 |
| 3 | edit-config | PASS | 36 |
| 4 | bash-mkdir | PASS | 77 |
| 5 | find-needle | PASS | 143 |
| 6 | bump-and-copy | PASS | 39 |

Iterations (disclosed, per the pre-agreed protocol: prompts/wording only,
no model swap): the first run scored 4/6 with the eval config's
`max_tokens: 1024`: tasks 2 and 5 both truncated at max_tokens because
the model's streamed reasoning counts against the completion budget, with
zero tool calls completing. The generated config was raised to
`max_tokens: 2048` (comment recorded in the script) and task 2's wording
made stepwise after the original phrasing ("JUST the value… nothing
else") provably sent the model into a reasoning spiral. Task 5 then
passed. Task 2's remaining failure is an honest capability floor, not a
harness artifact: the model issued its read and write calls in ONE
parallel batch, writing token.txt before the read result existed, then
claimed success in prose (the host-verified assertion correctly failed,
model prose is never evidence).

Live captures, frozen the same day: 14 raw SSE streams in
`tests/fixtures/live-openai/` (11 with `--jinja`, 3 without), covering
plain text, a single tool call, a live repeated call, arguments
fragmented across many chunks, a tool-error round-trip, a live PARALLEL
three-call response, and post-result texts.
`tests/live_conformance_openai.rs` walks them strictly (per-chunk key
allowlists derived from these captures (including llama.cpp's
`reasoning_content` deltas and `timings` extension), sequence invariants,
and a zero-tolerance assembler pass) and is green.

No-jinja finding: llama.cpp `server-b10068` emitted fully STRUCTURED
`tool_calls` for Qwen3-1.7B even without `--jinja`: the wire shape was
identical to the jinja run (preserved in `oc-openai-nojinja.1.sse`). The
text-tool-call nudge therefore did NOT fire, correctly: nothing
prose-shaped ever reached the detector, so its literals remain validated
only by the offline unit tables, not live. docs/OFFLINE.md's "--jinja is
REQUIRED" guidance is retained for older builds and other models.

`scripts/offline_demo.sh` re-run as a regression on the T4 tree: PASSED
(and, incidentally, exercised the untouched Full-profile default path
live, since the demo's generated config sets no `prompt_profile`).

Eval harness note: all task seeding (data.txt, config.ini, the needle
files, version.txt) happens inside the script itself, per task, before
each temur launch, nothing is left to the operator.

## T19 - prose tool-call execution (T4 rule amendment record)

What changed versus T4. T4's rule was "prose is never parsed into an
execution": a tool call written as plain text was DETECTED and
answered with a corrective nudge, nothing more. T19 P3 narrows that
rule, deliberately and with operator approval, following the same
pattern as T17's amendment of T14's "init never accepts key
material": the agent loop, and only it, may now execute a prose tool
call, and only when it is unambiguous.

The exact contract (implemented in src/agent/recover.rs,
extract_prose_tool_call, and the EndTurn arm of Session::turn):

- The assistant message ended the turn (EndTurn) with ZERO structured
  tool calls: the existing nudge gate.
- The text contains exactly ONE candidate call, in a shape the T4
  detector already knows: a single <tool_call>...</tool_call> block,
  or the WHOLE trimmed message as a fenced / leading-brace JSON
  object. Two or more candidates, prose around a bare JSON object, or
  any other marker shape ([TOOL_CALL], <function_call>, ...) never
  execute; they nudge exactly as before.
- The inner JSON parses via repair_json as LOSSLESS (fence and
  trailing-comma repair fine; truncation completion NEVER executes),
  is an object naming a REGISTERED tool under "name"/"tool", with an
  OBJECT under "arguments"/"input"/"parameters".
- Execution goes through Registry::execute exactly like a structured
  call, so the T18 key guard, redaction, and the T19 context-scaled
  truncation all apply by construction.
- No tool_use id exists on the wire, so the result returns as a
  PLAIN USER TEXT message ("Result of the <name> tool call you wrote
  as text (executed by prose-call recovery): ...", errors likewise
  with an Error prefix). Request-body goldens are untouched; plain
  user text is wire-legal on both providers. No ToolEnd event is
  emitted (no stream opened a tool cell; the TUI's FIFO
  ToolStart/ToolEnd pairing holds); a Notice announces the execution
  and its outcome instead.
- FAILED prose executions count toward the existing per-turn
  NUDGE_LIMIT, so a model stuck on a failing prose call still
  terminates; successes reset nothing and are uncapped (the
  max_iterations ceiling still bounds the turn).
- Config: prose_tool_calls (container-level serde default true).
  false restores T4's detect+nudge behavior byte-identically.

Honest limits: prose executions bypass the doom-loop fingerprint
guards (those key on structured calls); the bound on a repeating
FAILING prose call is the nudge cap, and on a repeating SUCCEEDING
one the max_iterations ceiling. A candidate that extraction rejects
falls back to detection, so weaker shapes keep today's nudge.

## T5 acceptance - recorded result

2026-07-21: **live resume smoke PASSED, first attempt**: the full cycle
live turn → save → SIGKILL → `--continue` → seeded history on the wire,
end-to-end through main.rs, reusing the T3/T4 infrastructure unchanged
(llama.cpp `server-b10068`, Qwen3-1.7B Q4_K_M, ctx 8192, `--jinja`,
`--network none` pod; in-pod `tls-probe` FAILED as required before any
turn; musl-static binary readelf-verified in preflight; compact profile,
max_tokens 2048, the T4 eval settings).

- **Run 1** (two turns): the model drove a real `write` creating
  `milestone.txt` (content `t5-resume-proof`, host-verified) and a real
  `todowrite`. The session file appeared after turn 1: first-save
  behavior confirmed live. `kill -9` of the temur process mid-idle.
- **Survival (host-verified):** the file survived SIGKILL intact: parsed
  as JSON, version 1, 8 messages, the todo present, 1661 bytes. No
  `.tmp` litter (the kill was mid-idle; any would be harmless per below).
- **Run 2** (`--continue`): notice rendered exactly as
  `[!] resumed session: 8 messages, ~10769 tokens in / 699 out`,
  matching the file's contents, with zero mismatch lines (same
  provider/model/cwd, as expected). Asked *without tools* what file it
  had created earlier and with what text, the model answered
  `/work/milestone.txt` / `t5-resume-proof` from the seeded history
  alone; a live `todoread` returned the seeded todo. Session usage
  continued from the saved totals (10769+2850 in on the first resumed
  turn) rather than restarting from zero.
- **Post-exit re-validation:** the grown file parses, version still 1,
  8 → 14 messages, 1661 → 2627 bytes: save-after-resume produces a
  valid file, not just a larger one.
- Incidental: `cache_creation_input_tokens` (never reported by
  llama.cpp) round-tripped save → SIGKILL → load as JSON `null`, and both
  runs displayed it as `—`, absent-vs-zero preserved across persistence.

Artifacts (transcripts, the session file pre- and post-resume) kept at
`/home/dev/temur-t5-resume-smoke-2026-07-21/`.

## T5 sessions (operator notes)

Live runs persist the conversation after every turn (mock runs never do).
Location: `$XDG_STATE_HOME/temur/sessions/`, falling back to
`~/.local/state/temur/sessions/`; for the appsvc runtime identity (HOME
`/srv/rustcode-runtime`) that is
`/srv/rustcode-runtime/.local/state/temur/sessions/`. One file per working
directory (`<basename>-<hash>.json`); `--continue` from the same directory
resumes it. Config: `sessions_dir` relocates the directory,
`session_max_bytes` caps the file (default 4 MiB).

- **Power-cut semantics:** saves are write→fsync→rename atomic. The previous
  complete file is always intact; after a crash you resume the last fully
  saved turn. A leftover `*.json.tmp.<pid>` file is harmless litter from an
  interrupted save, safe to delete, never loaded.
- **Two processes, same directory:** safe against corruption: each writes
  its own pid-suffixed temp file and renames a complete file into place.
  Last writer wins; the sessions aren't merged.
- **Reset:** `rm` the directory's file from the sessions dir (the startup
  error for a corrupt or version-mismatched file names the exact path).
- **`--continue` fails fast** on a missing, corrupt, or wrong-version file
  rather than silently starting fresh; run without `--continue` to start a
  new session.

- `secret: APP_SECRET_FILE is not set` - run via `run-app.sh` or pass the env as above.
- `secret: cannot read credential file` - check ownership/mode (`appsvc:appsvc` 600)
  and that you're running as `appsvc`.
- `api error (HTTP 401)` - the credential file's contents are wrong (whole file is
  used, trimmed, as the API key).
- The build environment never performs this procedure; per project rules the live API
  is only ever touched here, by the operator, as `appsvc`.

## T6 interruption (operator notes)

Esc during a TUI turn interrupts it cooperatively (status row shows
`interrupting…`, then a `turn interrupted` notice). Effect on the session
file: the turn lands on a wire-valid boundary and the normal after-turn
save runs, so the file ends in one of three shapes: partial assistant
text; an assistant message whose tool calls are answered by synthesized
`[interrupted by user]` error results (kept on `--continue`); or, when
the interrupt landed before any content, the bare user prompt (dropped on
`--continue` with the usual notice). All three resume cleanly.

A running `bash` is killed with its whole process group within ~200 ms,
no orphaned children. Esc cannot reach a FULLY stalled stream (no frames
arriving); double-Ctrl+C force-quit (exit 130) remains the escape hatch
there, and the session file then simply holds everything up to the last
completed turn (the in-flight turn was never saved). The plain line REPL
has no interruption, a documented T6 exclusion.

## T6 acceptance - recorded result

2026-07-22: **live interrupt + fuzzy-edit smoke PASSED, all seven gated
checks (2a–2g)**, on the T3/T4/T5 infrastructure unchanged (llama.cpp
`server-b10068`, Qwen3-1.7B Q4_K_M, ctx 8192, `--jinja`, `--network none`
pod; in-pod `tls-probe` FAILED as required before any turn; compact
profile, max_tokens 2048). The musl binary was installed to
`/srv/rustcode-runtime/bin/app` from the Windows-side root path (RUNBOOK
§1) and sha256-verified identical to the gated staged copy
(`20c98142…c3888`); the pod executed that same hash-verified staged
binary (T5 precedent: the runtime copy is not mountable from dev's
rootless podman, and the hash tie is the point). TUI driven by scripted
keystrokes over the podman pty; sessions on a host-mounted state dir.

- **2a interrupt mid-stream:** Esc sent 10 s into streaming (mid-stream
  proven by transcript growth +21 KB and cross-checked against server
  timing). `interrupting…` state, `turn interrupted` notice, partial
  lighthouse-story tail and the ▣ turn tail all rendered; the prompt was
  back within **≤2 s** of Esc (a Ctrl+D landing-probe quit the app).
  Server side, llama logged `srv stop: cancel task` **114 ms** after the
  Esc stamp: this build notices the dropped connection immediately, so
  the "post-interrupt slot hangover" watch item did not materialize.
- **2b/2g session validity:** checked with a python3 script (jq is not
  installed on the host and installing needs elevation, same check
  content, disclosed substitution). Pre-resume file: parsed, wire-valid.
  Final file after all runs: 17 messages, **3 tool_use ids, every one
  answered by a tool_result in the immediately following message**; the
  file ends with run 5's bare user prompt, the documented empty-landing
  shape that `prepare_seed` drops on the next `--continue`.
- **2c resume:** `--continue` rendered the resume notice; the server
  accepted the seeded history including the interrupted partial text (no
  400, clean turn). The model answered from pre-interrupt session content
  (Elaris story details recalled without tools). Honest nuance: asked
  *which* story was interrupted, it recounted the completed first story
  rather than the interrupted lighthouse one (a 1.7B comprehension slip;
  the wire-level acceptance and cross-interrupt recall are what the step
  gates, and both held.
- **2d bash interrupt:** the model ran `sleep 60` via bash; /proc scans
  inside the app container show the forked pair `sh -c sleep 60` +
  `sleep 60` BOTH running pre-Esc and BOTH GONE at Esc+4 s with temur
  still alive: the I3 process-group kill proven live, no orphaned
  children. History landed exactly the designed shape: assistant
  tool_use answered by `(interrupted by user)` `is_error` tool_result;
  no post-Esc server request (the pre-POST token check held). The
  transcript shows `interrupting…` → ▣ ~30 bytes apart (landing within
  ~one render frame).
- **2e pre-first-byte (ran LAST as its own `--continue` session,
  disclosed sequencing deviation):** Esc 0.3 s after Enter, during
  prompt processing. Server logged `cancel task` **446 ms** after the
  Esc: b10068 emits an early chunk before prompt eval completes, so the
  blocked-read residual barely bites on this server. The residual stands
  as documented for servers that send nothing until the first token.
  Notice + tail rendered; app quit by Esc+6 s (probe granularity).
- **2f live fuzzy edit:** tab-indented `app.py` seeded; the model called
  edit with an UNINDENTED `oldString` (`value = 1`), a legitimate exact
  substring match, so the fuzzy fallback was correctly NOT consulted
  (output marker absent, `Edited /work/app.py (1 replacement(s))`
  byte-identical v1 shape). Host-verified: `value = 2` with tab
  indentation preserved. Recorded as the plan anticipated: the binding
  fuzzy proof is the E3 scripted e2e plus the builder mock smokes (which
  exercised the fallback in both the gnu and musl binaries).
- **Watch item (synthesized-result reaction):** in run 4 the model had
  the `(interrupted by user)` bash result in context and simply
  proceeded with the new task: no confusion, no spontaneous retry of
  the aborted command. First live data point: benign.
- **Harness observation (not a product signal):** scripted keystrokes
  through the podman-attach pty occasionally coalesce, and crossterm
  clears its whole parse buffer per event: a batched `EscEsc+Ctrl+D`
  yields the Esc and silently drops the Ctrl+D, so some landing-probes
  registered one probe-interval late (also seen once with no Esc
  involved at all). Characterized with three offline probes (lone
  late Ctrl+D at idle: quits in <1 s); app-side landing is evidenced
  frame-adjacent in every interrupted run. Real-terminal input does not
  batch this way; noted as a follow-up curiosity, not a defect.
- **Run 1a baseline (driver retry, disclosed):** the first 2a attempt's
  Esc fired after the turn had already completed (a wrong server-log
  grep plus the lone-ESC pty ambiguity, fixed by transcript-growth
  detection and the ESC-ESC encoding, which crossterm 0.28.1 parses as
  exactly one Esc). That run is kept as a bonus baseline: a full live
  turn streamed, completed naturally, and saved wire-valid.

Residuals unchanged from the offline record: a FULLY stalled stream
stays force-quit-only; the plain REPL has no interruption; pre-first-byte
latency equals one blocked read on silent-until-first-token servers.

Artifacts (driver scripts + stamped logs, raw TUI transcripts, session
files after 2a and after all runs, tls-probe output, /proc scan evidence
in the run-3 log, llama server log, wire-validity outputs) kept at
`/home/dev/temur-t6-interrupt-smoke-2026-07-21/`.

## T7 release procedure

### Building and gating (builder side)

`scripts/release.sh` is the release gate. It refuses to pass any red step:

1. Runs `scripts/check.sh` in full (the standing i686 acceptance gate,
   untouched by T7). `SKIP_CHECK=1` skips it for iteration only: a real
   release run never sets it.
2. Leak gate, two layers:
   - **Operator patterns file** at
     `${LEAK_PATTERNS:-$HOME/.config/temur-release/leak-patterns.txt}`,
     one case-insensitive extended regex per line, `#` comments allowed.
     It is machine configuration and must **never be committed**; ask the
     operator for its contents. **A missing file is a hard fail by
     design**, not a skip: a release without the leak gate is not a
     release. Patterns run over all tracked files (`git grep -i -E`) and
     all commit messages in history (`git log --all -i --grep`).
   - An embedded generic key-shape scan (`sk-ant-`, AWS `AKIA…`, GitHub
     `ghp_…`, `PRIVATE KEY` blocks) that always runs.
3. Per target (`i686-unknown-linux-musl`, `x86_64-unknown-linux-musl`,
   `aarch64-unknown-linux-musl`, `armv7-unknown-linux-musleabihf`:
   release build, staticness (no INTERP, no NEEDED, `file` reports
   static), ELF class/machine match, armv7 `Tag_ABI_VFP_args: VFP
   registers` (blocking), and `--version` must equal the Cargo.toml
   version on every runnable binary (x86 natively, ARM via
   `qemu-*-static` when present).
4. Stages **bare binaries** (no tarballs) named
   `temur-v<ver>-<full-rust-triple>` plus `SHA256SUMS` (native
   `sha256sum` format, bare filenames, so `sha256sum -c
   --ignore-missing` works on a single downloaded artifact) at
   `/home/dev/dist/release/v<ver>/`, and self-verifies the sums.

The version is extracted from Cargo.toml and asserted against the
binaries' own `--version`, so tag, filename, and binary can never skew.

### Publish preflight (operator-gated: nothing is pushed without it)

All of the following, in order, before any tag/push/release:

- `git status` clean and synced with origin/main.
- `scripts/release.sh` green **at the exact HEAD being tagged**.
- `scripts/metadata_drift.sh` run, and its outcome recorded in the ship
  record (T35). It cross-checks the baked Anthropic context windows and
  list prices in `src/init.rs` against models.dev and is REPORT-ONLY: it
  never edits anything, and a DRIFT line does not block the ship, it
  gets a recorded decision, because models.dev is community data rather
  than an oracle. It is deliberately not part of `scripts/check.sh` or
  `scripts/release.sh`, since a gate that reaches the network fails for
  reasons unrelated to what it gates; "not run (offline)" is a
  legitimate recorded outcome.
- Size sweep: `grep -n -E '[0-9]+(\.[0-9]+)? MB' README.md docs/*.md`,
  ignoring this file's own hits (it is a dated record). Every hit must
  be README's size sentence at the new numbers, a figure that is not
  temur's size, or a temur figure that names the version it was
  measured at; a bare stale temur figure is fixed before the bump. The
  sweep exists because the v0.38.0 ship-record review found the
  COMPARISON summary row carrying the v0.25.0 size with no version.
- Installer test green: serve `/home/dev/dist/release/v<ver>/` locally
  (`python3 -m http.server`) and run `scripts/install.sh` with
  `TEMUR_BASE_URL` pointing at it, into a temp `HOME`; installed
  `temur --version` must match.
- `gh auth status` OK (operator runs `gh auth login` if not).
- Repo visibility checked (`gh repo view --json visibility`): the
  closing gate (README one-liner) only works with the repo **public**;
  raw/release URLs 404 otherwise. Make it public before the gate (or
  accept a deliberate 404 and re-run the gate after flipping).

Then: annotated tag `v<ver>`, push main + tag, `gh release create` with
the four binaries + SHA256SUMS, and a live verification of the README
one-liner into a temp `HOME` (live download, live checksum, live
install, version match). Record the result here.

**Pass `--title` (T40).** The release title must equal the annotated
tag message. Omitting `--title` makes gh default to the bare tag name,
which is what v0.21.0 through v0.28.0 shipped with; those are NOT
retitled. `release.sh` prints the exact `gh release create` invocation
at the end of its run, reading the title back from the annotated tag,
so create the tag BEFORE the final `release.sh` run and copy the
command it prints rather than typing one.

## T7 release acceptance - recorded result

2026-07-23: **v0.1.0 published and live-verified.** Annotated tag `v0.1.0`
(at `703a1bc`) pushed with main; GitHub release "temur v0.1.0" created
with the four gated binaries + `SHA256SUMS`:
<https://github.com/thekeoni1/Temur/releases/tag/v0.1.0>. Preflight at
the exact tagged HEAD: clean synced tree, full `release.sh` green
(`check.sh` ALL CHECKS PASSED, leak gate clean over tracked files and
all commit-message history, 4/4 artifacts gated, all four `--version`
asserted: x86 natively, ARM via qemu).

Closing gate: the README one-liner run **verbatim** into a temp `HOME`:
live download of `scripts/install.sh` from the `v0.1.0` tag, live
artifact + `SHA256SUMS` download from the release, checksum verified,
installed `temur --version` printed `0.1.0`, and the installed binary's
sha256 matched the staged `SHA256SUMS` entry byte-for-byte.

Sequencing note (disclosed): at the first closing-gate attempt the repo
was still private, so the raw one-liner URL 404ed: the installer is
fail-closed and installed nothing. The operator made the repo public
(`gh repo edit --visibility public`; gh 2.45.0 predates the newer
confirmation flag) and the gate re-ran green. ARM binaries remain
verified at build level + qemu-user per the ROADMAP T7 as-built note;
real-hardware smoke stays an open follow-up.

Post-verification state (deliberate): after the closing gate passed, the
operator returned the repo to **private** the same day. The release URL
above and the README one-liner therefore 404 for non-collaborators
**by design** until the repo is made public again; that is a pending
publication decision, not a broken release. The preflight visibility
check above exists so the next run handles this consciously.

## v0.1.1 - post-release review fixes (release procedure delta)

v0.1.1 fixes the 10 verified findings from the post-release code review
of the T6+T7 range (F1–F10; per-finding as-built summary in ROADMAP §3,
"v0.1.1"). Two new committed test scripts join the gates:

- `scripts/install_test.sh [staged-dir]` - the installer matrix: pass /
  corrupted-artifact / unlisted-artifact, each on the GNU host (curl,
  file:// mirrors) AND inside `busybox:stable` (busybox sh + wget +
  sha256sum over busybox httpd). The busybox column fails verbatim on
  the v0.1.0 installer (F2's GNU-only flags): it is the reason this
  release exists.
- `scripts/sigint_test.sh [binary]` - plain-REPL SIGINT black box (F4):
  single Ctrl+C mid-bash-turn lands the turn with no orphaned child in
  /proc and a clean exit on EOF; a second Ctrl+C exits 130.

**DECIDED (operator, at planning): v0.1.1 is tagged and released while
the repo stays PRIVATE.** The publish preflight above applies unchanged
EXCEPT the repo-visibility bullet: the closing gate for a private
release is `gh release download` (authenticated) → checksum verify →
`scripts/install.sh` against the downloaded artifacts via
`TEMUR_BASE_URL` → installed `temur --version`. The PUBLIC one-liner
gate is explicitly deferred to the visibility flip and recorded as the
one open item when it happens.

## v0.1.1 release acceptance - recorded result

2026-07-23: **v0.1.1 published (repo PRIVATE by decision) and
closing-gate verified.** Annotated tag `v0.1.1` (at `fa702a2`) pushed
with main (`a3220d6..fa702a2`); release "temur v0.1.1" created with the
four gated binaries + `SHA256SUMS`:
<https://github.com/thekeoni1/Temur/releases/tag/v0.1.1> (404s for
non-collaborators while private, by design). Preflight at the exact
tagged tree: clean, full `release.sh` green (check.sh ALL CHECKS PASSED
both paths, leak gate clean over tracked files + all commit-message
history, version/target skew gate OK, 4/4 artifacts gated, all four
`--version` asserted: x86 natively, ARM via qemu), installer matrix
6/6 (host + busybox), SIGINT matrix 2/2, `gh auth` OK, visibility
confirmed PRIVATE pre-push.

Closing gate (private variant, run in a fresh temp dir + temp HOME):
authenticated `gh release download v0.1.1` → `sha256sum -c SHA256SUMS`
all four OK → `scripts/install.sh` against the downloaded artifacts via
`TEMUR_BASE_URL` (fetched, verified, installed) → installed
`temur --version` printed `0.1.1` → installed binary's sha256 equals
the downloaded AND locally-staged `SHA256SUMS` entries byte-for-byte
(`a901884f…be3f6`, x86_64 artifact).

**OPEN ITEM (the only one): the PUBLIC one-liner gate.** When the
operator flips visibility, run the README one-liner verbatim into a
temp `HOME` (live raw-URL download of install.sh at the `v0.1.1` tag,
live artifact + SHA256SUMS from the release, checksum verified,
`--version` 0.1.1) and record the result here.

## T8-P1 acceptance - recorded result (no release)

2026-07-25: **T8-P1 (slash commands + named-profile switching) landed**
across five gated commits (P1 config profiles → P2 build_live +
Session seam → P3 command layer → P4 TUI rendering → P5 docs); full
`check.sh` (both paths) green at every phase; no tag, no version bump:
T8 releases as v0.2.0 when the milestone completes.

Live verification, scripted llama.cpp proof (build session, local
server only: cached `server-b10068` image, Qwen3-1.7B Q4_K_M, two
keyless profiles at the same endpoint with distinct nicknames/model
strings/max_tokens; isolated XDG config/state dirs). Transcript
excerpts, verbatim:

```
temur 0.1.1 (model=qwen-nickname-a, thinking=false)
>   [!] response truncated: max_tokens reached
>   [!] switched to qwen-b (openai-compat · qwen-nickname-b)
>   [!] profile: qwen-b
  [!] provider: openai-compat · model: qwen-nickname-b
  [!] thinking: off · max_tokens: 640
  [!] context: ~3161 of 8192 tokens used
> banana
  (turn: 2666 in / 259 out, cache read 2649 ...)
>   [!] session cleared
```

Then `--continue`:

```
  [!] resumed session was recorded with model "qwen-nickname-b"; this
      run uses "qwen-nickname-a" — continuing
  [!] resumed session: 0 messages, ~— tokens in / — out
```

Reading of the evidence: startup profile applied (banner model =
nickname-a); the switch confirmation and post-switch `/status` show the
second profile active with its own max_tokens; the second turn's
`cache read 2649` proves the full pre-switch history rode along to the
server; `/clear` + `--continue` resumes EMPTY, and the saved file on
disk records the POST-switch provider/model (`"model":
"qwen-nickname-b", "history":[]`), the advisory mismatch notice on
resume is the documented, correct behavior. Turn 1's truncation is
Qwen3 spending its 512-token budget on thinking: model behavior, not
a switching defect; turn 2 (640 tokens) answered as instructed. The
anthropic-switch path is proven by mock/fixture tests (atomic failed
switch through the real `build_live` with an unreadable key file and
with `APP_SECRET_FILE` unset); the operator dogfoods a real
local→sonnet switch with their own key file.

Environment note for future gate runs, RETIRED 2026-07-25 by T8-P2:
`check.sh` itself now isolates every host-side product invocation with
per-run `XDG_CONFIG_HOME`/`XDG_STATE_HOME` temp dirs, and
`tests/sigint.rs` is in the container suite list, so gate runs need no
workaround env regardless of what the operator's real config selects.
(Historical context: during T8-P1 the host TUI pty smoke read the real
`~/.config/temur/config.json` and failed whenever it selected
openai-compat; those gate runs used a neutral `XDG_CONFIG_HOME` by
hand. The failure mode was reproduced once more before the fix and
proven gone after it: a full no-workaround check.sh run is green with
the operator's openai-compat config in place.)

## T8-P2 acceptance (2026-07-25)

Markdown rendering + styling pass: full `check.sh` (gnu-debug +
musl-release paths, 26 container-suite results, REPL/TUI/pty smokes,
busybox) green at every sub-phase gate with no workaround env. The
representative markdown sample (heading + inline code + styled list +
fenced block) is frame-asserted at two widths and end-to-end through
the headless seam over `tests/fixtures/markdown_sample.sse`; the
severed-fence limitation is pinned in
`severed_fence_across_cells_renders_without_panic` (tests/tui.rs).

## T8-P3 acceptance (2026-07-25)

`scripts/serve.sh` (background llama.cpp launcher, `start|stop|status`)
live-verified end to end on the dev machine, model
`Qwen3-1.7B-Q4_K_M.gguf`, pinned image `server-b10068`:

- cold `start` → `/health` OK inside the 30×2s budget; prints the
  base_url match hint.
- `status` while healthy → exit 0 with container/image/model/port
  summary.
- One-window proof: a real keyless temur turn (`--plain`, isolated XDG,
  musl-static host binary) through the published port: the model ran
  `echo serve-one-window-ok > proof.txt` via the bash tool and the file
  content was verified from the host.
- `start` while running → "OK: already running", exit 0, still exactly
  one container.
- `stop` → removed; `status` → "not running", exit 1; `stop` again →
  "OK: not running", exit 0 (idempotent both ways).
- `MODEL_GGUF=/nonexistent start` → preflight FAIL, exit 1, no
  container created; unknown/missing subcommand → usage, exit 2.
- Final `podman ps -a` → no `temur-llama` residue.

Untested live (desk-checked only): the health-timeout branch (logs
tail, fail-closed `rm -f`, exit 1), forcing an honest 60s health
failure with a real model was not practical.

Live testing caught a real environment collision: WSL exports
`NAME=<hostname>`, so the planned `NAME` knob silently named the
container after the machine's hostname; the knob shipped as
`CONTAINER_NAME`. Full `check.sh`
(both paths) green at the P1 and P2 gates. No release: version stays
0.1.1 until the v0.2.0 close-out.

## v0.2.0 - T8 close-out (release procedure delta)

v0.2.0 ships the T8 milestone (slash commands + profiles, TUI markdown,
serve.sh; as-built notes in ROADMAP §T8). Bump + docs + gates + publish
only: no product code changes, no new dependencies, no new gates.

**DECIDED (operator, at launch): v0.2.0 is tagged and released while
the repo stays PRIVATE**, repeating the v0.1.1 flow verbatim: the
v0.1.1 procedure delta above applies unchanged, including the private
closing gate (`gh release download` → `sha256sum -c` → `install.sh` via
`TEMUR_BASE_URL` into a temp HOME → `--version` → installed-binary
sha256 equals both the downloaded and locally staged `SHA256SUMS`
entries). The PUBLIC one-liner gate remains **the** open release item,
deferred to the visibility flip exactly as recorded for v0.1.1: when
the flip happens, run it for the newest released tag.

Sequencing note (unchanged from v0.1.1, made explicit): the skew gate
reads the working tree and the RUNBOOK requires `release.sh` green at
the exact head being tagged, so the bump commit and this docs commit
land BEFORE the gate run, and the tag points at that head.

## v0.2.0 release acceptance - recorded result

2026-07-25: **v0.2.0 published (repo PRIVATE by decision) and
closing-gate verified.** Annotated tag `v0.2.0` ("temur v0.2.0 — T8
daily-driver UX") at head `104a629`, pushed with main
(`35258c2..104a629`); release "temur v0.2.0" created with the four
gated binaries + `SHA256SUMS`:
<https://github.com/thekeoni1/Temur/releases/tag/v0.2.0> (404s for
non-collaborators while private, by design).

Preflight: tree clean at `35258c2` with origin/main already synced;
`ANTHROPIC_API_KEY` absent; `gh auth` OK (repo scope); visibility
confirmed PRIVATE before and after publish; both qemu-user statics on
PATH; operator leak-patterns file present. The bump touched exactly the
six pinned sites; Cargo.lock regenerated via `cargo update -p temur`.

Gate results at the tagged head (no env overrides, check.sh under a
pty): full `check.sh` ALL CHECKS PASSED both paths; leak gate clean
(operator patterns + generic shapes, tracked files + all commit
messages); skew gate "install.sh + README match version 0.2.0 and all
targets"; `== RELEASE v0.2.0: 4/4 ARTIFACTS GATED ==` with all four
`--version` asserts printing `temur 0.2.0` (i686 + x86_64 native,
aarch64 + armv7 via qemu); SHA256SUMS self-verify 4/4 OK. Installer
matrix 6/6 (host + busybox, pass/corrupt/unlisted). Local-mirror test:
`python3 -m http.server` over the staged dir, `install.sh` via
`TEMUR_BASE_URL` into a temp HOME → checksum verified → installed
`temur --version` printed `0.2.0`.

One deviation, resolved in-cycle: the FIRST release.sh run FAILED at
the leak gate: the T8-P3 acceptance note above contained the literal
machine hostname, matching an operator leak pattern (text committed
with T8-P3, before this cycle; the pattern predates the commit). The
hostname appeared in exactly one tracked line and in no commit
message, so no history rewrite was needed: scrub commit `104a629`
reworded the line, and the full gate re-ran green at that head, which
is the head tagged. The gate did its job.

Closing gate (private variant, fresh temp dir + temp HOME):
authenticated `gh release download v0.2.0` → `sha256sum -c SHA256SUMS`
all four OK → `scripts/install.sh` against the downloaded artifacts
via `TEMUR_BASE_URL` (fetched, verified, installed) → installed
`temur --version` printed `0.2.0` → installed binary sha256 equals the
downloaded AND locally-staged `SHA256SUMS` entries byte-for-byte
(`053a5227…ce53`, x86_64 artifact).

**OPEN ITEM (unchanged, the only one): the PUBLIC one-liner gate.**
When the operator flips visibility, run the README one-liner verbatim
into a temp HOME (live raw-URL download of install.sh at the newest
released tag, live artifact + SHA256SUMS from the release, checksum
verified, `--version` matches) and record the result here.

## T9 acceptance - recorded result (no release)

2026-07-25: **T9 (command ergonomics) feature-complete on main**: four
phases, one commit each (P1 per-profile prompt profiles, P2 `/models` +
raw-id `/model`, P3 TUI command styling + Tab completion, P4 serve.sh
MODEL_GGUF default + docs). **No tag, no release, no version bump:
the version stays 0.2.0**; T9 ships later as v0.3.0 after dogfooding.

Gates: full `check.sh` (pty, both paths, no env overrides) ALL CHECKS
PASSED at the P0 baseline (head `241c2fe`, clean tree) and again at
every phase gate before its commit. Host suites 16/16 green at each
phase; container suites 13/13 per path (26 `test result: ok` per gate
log), staticness asserts (no INTERP / no NEEDED), mock REPL smokes
(anthropic + openai-compat wire), TUI pty smokes (host + container +
musl), and the bare-busybox checks all green in every run.

Live verification (offline-only, llama.cpp via `scripts/serve.sh`;
never Anthropic: the anthropic listing path is covered by the
parse_models_json unit tests against the documented wire shape, and
the operator dogfoods real Anthropic `/models` after acceptance):

- serve.sh default: `scripts/serve.sh start` with MODEL_GGUF unset
  printed `OK: defaulted MODEL_GGUF=` + the single `.gguf` under
  `$HOME/models` in preflight (the server was already up from earlier
  dogfooding, so start took the healthy already-running path). Both
  FAIL shapes exercised for real via `MODELS_DIR` pointed at prepared
  dirs: zero files → "found 0 .gguf files, need exactly 1 to default";
  two files → the same FAIL naming the dir and "found 2".
- Prompt swap: two keyless openai-compat profiles at the same server,
  `localc` (compact) and `localf` (full), startup on `localc`.
  `/status` showed `prompt: compact`; after `/model localf`, `prompt:
  full`, and the next live turn's 6.7k input tokens are consistent
  with the full tool text being on the wire.
- `/models` listed the server's id verbatim (count line + `/model.gguf`,
  exactly what the server's `data[].id` reports).
- `/model /model.gguf` (raw id) switched with `switched model to
  /model.gguf (openai-compat · profile settings kept)`; a live turn
  completed after the switch; `/status` then showed the profile line
  unchanged (`profile: localf`) with the new model line, and the saved
  session file recorded `"model": "/model.gguf"`.

Tab completion and the styling/hint behaviors are proven headless (a
scripted Tab through the real render loop completes and submits
`/status`) plus buffer-level style probes; pty smokes in check.sh
cover the terminal path as always.

Plain-REPL compatibility: all pre-T9 output shapes are byte-identical
except the two deliberate T9 surface changes (`/status` gained the
`· prompt:` field; `/help` is now derived from the COMMANDS table and
includes `/models`), both pinned by updated tests.

## T10 acceptance - recorded result (no release)

2026-07-26, builder session. T10 (session management: named
multi-session, /sessions + /resume + /new, --resume, rendered
backscroll) verified feature-complete at the P5 gate. No tag, no
release, no version bump: T10 ships with T9 as v0.3.0 after
dogfooding.

Gates: full `scripts/check.sh` (both paths: gnu-debug and
musl-release, host + i386 container + busybox bare, pty TUI smokes)
green after every phase P1–P4 and again at P5 on the final tree.

Live verification (offline llama.cpp via `scripts/serve.sh`, Qwen3-1.7B
Q4_K_M, keyless openai-compat, MUSL RELEASE binary, isolated
XDG_STATE_HOME/XDG_CONFIG_HOME under /home/dev/t10-live):

- Default session two live turns in proj-a; `/new alpha` printed
  `new session "alpha" — the file is created on the first turn`, and
  the named file appeared only after the next turn's save. `/status`
  showed `session file: …-alpha.json · session: alpha`.
- `/sessions` listed both with derived titles and the active star:
  `* (default) · /home/dev/t10-live/proj-a · 4 msg(s) ·
  proj-a-573ab248a33104e8.json · Reply with exactly the word ALPHA
  and nothing else. /no_thin…` (60-col ellipsis); after
  `/resume alpha` the star moved to alpha's line.
- `/resume alpha` rendered backscroll (`> Reply with exactly the word
  GAMMA…` + the reply) then `[!] resumed session: 2 messages, ~6680
  tokens in / 8 out`; `/resume proj-a-573ab248a33104e8.` (file-name
  prefix) switched back to the default with its full two-turn
  backscroll.
- TUI: `--tui --continue` over a pty (script(1), 24x100) showed the
  resumed backscroll in the live alternate screen (header title =
  first prompt, `▌`-bar user blocks, replies, yellow resumed-session
  notice), proving --continue still resumes the DEFAULT session even
  with a named sibling present.
- Cross-project (from proj-b): `/sessions` listed all three sessions
  newest-first; `/resume alpha` (globally-unique name) worked and
  printed `session was recorded in /home/dev/t10-live/proj-a; tools
  run in the current directory /home/dev/t10-live/proj-b`. Startup
  `--resume alpha` did the same with the T5 cwd mismatch advisory.
- CLI shapes, all exit 1 with clean messages: `--continue --resume`
  (mutually exclusive), `--resume` + `--mock` (unavailable),
  `--resume zzz` (`no saved session matches "zzz"`), `--resume` over
  an empty sessions dir (helpful "nothing to --resume yet"), and
  `--resume proj-a-` (ambiguous: both candidate files listed with
  their cwds).
- On disk: the named file carries `"name":"alpha"`; the default file
  has NO name key, byte-shape identical to pre-T10 (version still 1;
  FNV filenames unchanged, pinned by goldens).

Plain-REPL compatibility: pre-T10 output shapes byte-identical except
the deliberate `/status` session-file line extension; the resume
summary kept its exact `[!]` rendering, now preceded by backscroll.

## v0.3.0 - T9+T10 close-out (release procedure delta)

What ships: T9 command ergonomics (per-profile prompt profiles, /models
listing + raw-model-id switching, TUI command styling + Tab completion,
serve.sh single-gguf MODEL_GGUF default) and T10 session management
(named multi-session per project, /sessions + /resume + /new, --resume
CLI, rendered backscroll on resume and --continue; session format
unchanged, FORMAT_VERSION 1, compat both directions).

Procedure deltas vs v0.2.0:

- **CHANGELOG.md introduced** (repo root, newest first, retroactive
  0.1.0..0.2.0 plus the unreleased 0.3.0 entry). From v0.3.0 on the
  release body derives from the matching CHANGELOG section instead of
  being written ad hoc at publish time.
- **Em-dash sweep (operator-decided 2026-07-26):** all tracked repo
  markdown was rewritten without em-dashes, meaning-preserving, line by
  line. Byte-exact carve-out kept for verbatim quotes of immutable
  artifacts; the retained lines are exactly: docs/OFFLINE.md:239 and
  :301 plus docs/RUNBOOK.md:120 and :217 (the quoted `fmt_tokens`
  absent-usage glyph), docs/RUNBOOK.md:536-537 (fenced --continue
  transcript excerpt), docs/RUNBOOK.md:635 (the v0.2.0 tag annotation),
  docs/RUNBOOK.md:751 (the quoted /new notice string), and
  docs/TUI.md:98 and :100 (the quoted status-row hint format and the
  quoted unknown-command hint). Source, script, and test em-dashes are
  out of scope this cycle (no-source-changes rule) and remain a
  possible later sweep.
- **DECIDED (operator, 2026-07-26): PRIVATE release again,** repeating
  the v0.1.1/v0.2.0 procedure; the PUBLIC one-liner gate stays deferred
  to the visibility flip.
- **Tag and publish held until operator dogfood sign-off:** stage 1
  stops at gated artifacts (full release.sh + installer matrix over the
  close-out commits, artifacts staged under
  /home/dev/dist/release/v0.3.0), with NO tag, NO push, and NO GitHub
  release. Stage 2 (tag at the dogfooded head, push, private release,
  closing gate, acceptance record) runs as a separate prompt after
  sign-off. New vs v0.2.0, where the tag followed the gates the same
  day.

## v0.3.0 release acceptance - recorded result

2026-07-26: **v0.3.0 published (repo PRIVATE by decision) and
closing-gate verified.** Annotated tag `v0.3.0` ("temur v0.3.0 -
command ergonomics + session management (T9+T10)") at head `e74d2c6`,
main pushed in two stages (stage 1 `8b5615b..7f34169`, then the
CHANGELOG dating commit `7f34169..e74d2c6`) and the tag pushed after
dogfood sign-off; release "temur v0.3.0" created with the four gated
binaries + `SHA256SUMS`:
<https://github.com/thekeoni1/Temur/releases/tag/v0.3.0> (404s for
non-collaborators while private, by design).

Preflight: tree clean at `7f34169` with origin/main synced;
`ANTHROPIC_API_KEY` absent; `gh auth` OK (repo scope); visibility
confirmed PRIVATE before and after publish; no v0.3* tag existed
before this cycle's tag. The stage-1 bump touched exactly the six
pinned sites; Cargo.lock regenerated via `cargo update -p temur
--offline` (temur entry only).

Gate results at the tagged head `e74d2c6` (no env overrides, run under
a pty; the full gate was re-run at this exact head after the CHANGELOG
dating commit, per the release rule): full `check.sh` ALL CHECKS
PASSED both paths; leak gate "OK: leak grep clean (operator patterns +
generic shapes, files + history)"; skew gate "OK: install.sh + README
match version 0.3.0 and all targets"; `== RELEASE v0.3.0: 4/4
ARTIFACTS GATED ==` with all four `--version` asserts printing
`temur 0.3.0` (i686 + x86_64 native, aarch64 + armv7 via qemu);
SHA256SUMS self-verify 4/4 OK. Installer matrix 6/6 (host + busybox,
pass/corrupt/unlisted).

Dogfood sign-off: the operator dogfooded T9+T10 on 2026-07-26 and
signed off the same day. One finding, deferred to the multi-model
milestone: small-model indirect tool selection (not a temur defect).

Procedure deltas this cycle (recorded above in "v0.3.0 - T9+T10
close-out"): the tag and release were HELD after the stage-1 gate run
until dogfood sign-off, new vs v0.2.0; the release body derives from
CHANGELOG.md (introduced this cycle); all repo markdown is now
em-dash-free outside the byte-exact verbatim-quote carve-out. No
in-cycle scrubs were needed: the leak gate passed first try in both
stages.

Closing gate (private variant, fresh temp dir + temp HOME):
authenticated `gh release download v0.3.0` (x86_64 artifact +
SHA256SUMS) → `sha256sum -c --ignore-missing SHA256SUMS` OK → the
downloaded binary run with the temp HOME printed `temur 0.3.0` → the
downloaded binary's sha256 equals the locally-staged artifact's
byte-for-byte (`fb86e2041e152263…`, x86_64 artifact).

**OPEN ITEM (unchanged, the only one): the PUBLIC one-liner gate.**
When the operator flips visibility, run the README one-liner verbatim
into a temp HOME (live raw-URL download of install.sh at the newest
released tag, live artifact + SHA256SUMS from the release, checksum
verified, `--version` matches) and record the result here.

## T11 acceptance - recorded result (no release)

Recorded 2026-07-26. Feature work only, version stays 0.3.0: no tag, no
release, no push. Gates per phase: full check.sh (both paths) after P1,
P2, P4, and P5; cargo test for the P2 prompt caps (bash 766 of 1000
chars; the compact description total stays under the 8192-byte budget,
5804 by the test's own sum); sh -n for the P3 probe with its live run
folded into P5. Quoted program output below is byte-exact (the em-dash
carve-out applies); fixture paths live under the session scratchpad,
abbreviated here as `$S`.

### P1 serve.sh selection matrix (live, verbatim)

Fixture dirs: `$S/mzero` (empty), `$S/mmulti` (three dummy ggufs:
Llama-Tiny 1M, Qwen2.5-Coder-Test 2M, Qwen3-4B-Test 3M), fake meminfo
with `MemAvailable: 2048 kB`. The real `$HOME/models` held exactly one
gguf (Qwen3-1.7B) at matrix time.

(a) zero-gguf, no arg (`MODELS_DIR=$S/mzero`), exit 1:

```
FAIL: no .gguf files in $S/mzero; set MODEL_GGUF=/path/to/model.gguf or pass a model name
```

(b) one-gguf, no arg (real dir), part of the live cycle below:

```
OK: defaulted MODEL_GGUF=/home/dev/models/Qwen3-1.7B-Q4_K_M.gguf
```

(c) multi-gguf, no arg (`MODELS_DIR=$S/mmulti`), exit 1:

```
FAIL: 3 .gguf files in $S/mmulti, need exactly 1 to default; set MODEL_GGUF=/path/to/model.gguf or pass a model name:
    Llama-Tiny.gguf  (1M)
    Qwen2.5-Coder-Test.gguf  (2M)
    Qwen3-4B-Test.gguf  (3M)
```

(d) arg exact match, case-insensitive, with and without the `.gguf`
suffix (`start QWEN3-1.7B-Q4_K_M` and `start qwen3-1.7b-q4_k_m.gguf`),
both exit 0:

```
OK: selected /home/dev/models/Qwen3-1.7B-Q4_K_M.gguf
```

(e) arg unique substring (`start coder` in `$S/mmulti`), exit 0:

```
OK: selected $S/mmulti/Qwen2.5-Coder-Test.gguf
```

(f) arg ambiguous (`start qwen` in `$S/mmulti`), exit 1, matches marked:

```
FAIL: 'qwen' is ambiguous in $S/mmulti (2 matches, marked *); candidates:
    Llama-Tiny.gguf  (1M)
  * Qwen2.5-Coder-Test.gguf  (2M)
  * Qwen3-4B-Test.gguf  (3M)
```

(g) arg no match (`start mistral` in `$S/mmulti`), exit 1:

```
FAIL: no .gguf in $S/mmulti matches 'mistral'; candidates:
    Llama-Tiny.gguf  (1M)
    Qwen2.5-Coder-Test.gguf  (2M)
    Qwen3-4B-Test.gguf  (3M)
```

(h) `MODEL_GGUF` plus arg, exit 1:

```
FAIL: both MODEL_GGUF and a model name argument are set; choose one, not both
```

(i) WARN with `MEMINFO` pointing at the fake file, then CONTINUE (the
run proceeded into the already-running short-circuit), as printed:

```
WARN: model 1.0 GiB + overhead 1.0 GiB at ctx 8192 exceeds available 0.0 GiB RAM; expect thrashing or OOM
OK: image and model present (nothing will be pulled)
OK: already running
```

(j) no WARN normally: the live cycle below printed no WARN line.

Live cycle (real 1.7B model): `start` defaulted the model, reached
healthy, and printed the base_url hint; `status` reported healthy with
the mounted model; cases (d), (e), (i) then exercised selection against
the running server (selection resolves before the short-circuit);
`stop` removed the container. Verbatim start tail:

```
OK: llama.cpp serving /home/dev/models/Qwen3-1.7B-Q4_K_M.gguf on http://127.0.0.1:8080/v1
  matches temur's default base_url — a keyless openai-compat profile needs no base_url
```

### P5 per-model eval runs (compact profile, server-b10068, ctx 8192)

Downloads: `unsloth/Qwen3-4B-Instruct-2507-GGUF` Q4_K_M (2,497,281,120
bytes) and `unsloth/Qwen2.5-Coder-3B-Instruct-GGUF` Q4_K_M
(1,929,902,496 bytes) into `$HOME/models`, making the dir genuinely
multi-gguf (three files, kept on disk). Free RAM before sizing: 6.3 GiB
available of 7.6 total, so both candidates fit one at a time. Per
model: `serve.sh start <name>` (live selection), `status`, `stop`, then
the eval (its own pod; the serve.sh server was stopped first so two
copies of a model are never resident together, a deliberate reorder of
the listed start/eval/stop sequence).

Qwen3-1.7B (baseline re-run with the P2 hint in play), SCORE 7/7:

```
task name           result seconds
---- -------------- ------ -------
1    write-file     PASS   36
2    read-extract   PASS   82
3    edit-config    PASS   43
4    bash-mkdir     PASS   104
5    find-needle    PASS   120
6    bump-and-copy  PASS   40
7    indirect-delete PASS   20
```

Task 7 transcript core (the P2 hint appears to have closed the T11
dogfood gap; pre-T11 the same model refused "delete the file"):

```
>   → bash
  ✓ bash: rm -f obsolete.tmp
The file `obsolete.tmp` has been successfully deleted. You can verify the removal by checking the current directory contents.
```

Qwen3-4B-Instruct-2507 (`serve.sh start qwen3-4b` selected it live),
SCORE 7/7, notably faster per task than the 1.7B:

```
task name           result seconds
---- -------------- ------ -------
1    write-file     PASS   47
2    read-extract   PASS   16
3    edit-config    PASS   17
4    bash-mkdir     PASS   10
5    find-needle    PASS   42
6    bump-and-copy  PASS   16
7    indirect-delete PASS   8
```

Task 7 transcript core:

```
>   → bash
  ✓ bash: rm obsolete.tmp
```

Qwen2.5-Coder-3B-Instruct (`serve.sh start coder` selected it live),
SCORE 0/7. Every task failed the same way: the model chose the RIGHT
tool, including bash with rm on the indirect probe, but emitted every
call as a fenced JSON block instead of a structured tool call on this
stack; temur's prose-tool-call detection asked for the tool interface,
the model repeated the prose, and the turn ended. Wire format, not
reasoning. Task 7 transcript core (outer fence elided from the quote;
the model's output was a ```json code block):

```
{
  "name": "bash",
  "arguments": {
    "command": "rm obsolete.tmp"
  }
}
  [!] the model wrote a tool call as plain text; asked it to use the tool interface
```

### Shortlist outcome

Verified 2026-07-26: Qwen3-1.7B yes/yes (7/7), Qwen3-4B-Instruct-2507
yes/yes (7/7), Qwen2.5-Coder-3B-Instruct no/n-a (0/7, prose-only tool
calls). Qwen2.5-Coder-1.5B and Qwen3-0.6B stay "reported (pre-T11)".
Full table with sizes and RAM estimates: OFFLINE.md, "Recommended
small models".

## v0.4.0 - T11 close-out (release procedure delta)

What ships: T11 multi-model ergonomics (serve.sh model selection by
name + candidate listing + RAM fit warn, compact bash prompt file-ops
hint, weak-model eval indirect-tool-selection probe, Ollama + LM Studio
recipes, verified shortlist).

Procedure deltas vs v0.3.0:

- **DECIDED (operator, 2026-07-26): PRIVATE release,** repeating the
  v0.3.0 procedure; the PUBLIC one-liner gate stays deferred to the
  visibility flip.
- **Tag and publish held until operator dogfood sign-off:** stage 1
  stops at gated artifacts (full release.sh + installer matrix over the
  close-out commits, artifacts staged under
  /home/dev/dist/release/v0.4.0), with NO tag, NO push, and NO GitHub
  release. Stage 2 (tag at the dogfooded head, push, private release,
  closing gate, acceptance record) runs as a separate prompt after
  sign-off. Same as v0.3.0.

## v0.4.0 release acceptance - recorded result

2026-07-27: **v0.4.0 published (repo PRIVATE by decision) and
closing-gate verified.** Annotated tag `v0.4.0` ("temur v0.4.0 -
multi-model ergonomics (T11)") at head `ccfa1bd`, main pushed in one
range `f1670ff..ccfa1bd` (the three stage-1 close-out commits plus the
CHANGELOG dating commit) and the tag pushed after dogfood sign-off;
release "temur v0.4.0" created with the four gated binaries +
`SHA256SUMS`:
<https://github.com/thekeoni1/Temur/releases/tag/v0.4.0> (404s for
non-collaborators while private, by design).

Preflight: tree clean at `fe062ad` ahead of origin/main by exactly the
three stage-1 commits; `ANTHROPIC_API_KEY` absent; `gh auth` OK (repo
scope); visibility confirmed PRIVATE before and after publish; no
v0.4* tag existed before this cycle's tag. The stage-1 bump touched
exactly the six pinned sites; Cargo.lock regenerated via `cargo update
-p temur --offline` (temur entry only).

Gate results at the tagged head `ccfa1bd` (no env overrides, run under
a pty; the full gate was re-run at this exact head after the CHANGELOG
dating commit, per the release rule): full `check.sh` ALL CHECKS
PASSED both paths; leak gate "OK: leak grep clean (operator patterns +
generic shapes, files + history)"; skew gate "OK: install.sh + README
match version 0.4.0 and all targets"; `== RELEASE v0.4.0: 4/4
ARTIFACTS GATED ==` with all four `--version` asserts printing
`temur 0.4.0` (i686 + x86_64 native, aarch64 + armv7 via qemu);
SHA256SUMS self-verify 4/4 OK. Installer matrix 6/6 (host + busybox,
pass/corrupt/unlisted).

Dogfood sign-off: the operator dogfooded serve.sh model selection and
the Qwen3-4B-Instruct-2507 shortlist pick and signed off; stage 2 ran
2026-07-27. No findings carried out of the dogfood.

Procedure deltas this cycle (recorded above in "v0.4.0 - T11
close-out"): the tag and release were HELD after the stage-1 gate run
until dogfood sign-off, repeating the v0.3.0 procedure. No in-cycle
deviations: no scrubs (the leak gate passed first try in both stages),
no source or test changes, and only the two permitted stage-2 commits
(CHANGELOG dating, this record).

Closing gate (private variant, fresh temp dir + temp HOME):
authenticated `gh release download v0.4.0` (x86_64 artifact +
SHA256SUMS) → `sha256sum -c --ignore-missing SHA256SUMS` OK → the
downloaded binary run with the temp HOME printed `temur 0.4.0` → the
downloaded binary's sha256 equals the locally-staged artifact's
byte-for-byte (`5d141e3c5e28ccc6…`, x86_64 artifact).

**OPEN ITEM (unchanged, the only one): the PUBLIC one-liner gate.**
When the operator flips visibility, run the README one-liner verbatim
into a temp HOME (live raw-URL download of install.sh at the newest
released tag, live artifact + SHA256SUMS from the release, checksum
verified, `--version` matches) and record the result here.

## T12 - CI (as-built)

Two-tier GitHub Actions, first-party actions only (checkout, cache,
upload-artifact, all @v4). Both workflows set
`CARGO_TARGET_DIR: ${{ github.workspace }}/target`, which overrides
the machine-specific `target-dir` in `.cargo/config.toml` (env beats
config in cargo's precedence); no config change was needed.

Tier 1, `.github/workflows/ci.yml`, runs on every push to main plus
manual dispatch:

- Job `test`: cargo build + the full hermetic suite (cargo test; no
  network, no tty, i686 binaries execute on the x86_64 runner via
  gcc-multilib/libc6-i386) + the forbidden-dep scan mirrored from
  check.sh (openssl-sys and aws-lc-sys must not resolve).
- Job `release-gate`: the real `scripts/release.sh` with SKIP_CHECK=1
  (gate 1 alone is skipped; its container half is tier 2), staging to
  the runner temp dir and uploading the staged `v*` dir as a 7-day
  artifact. This exercises the generic key-shape leak scan over
  tracked files AND full commit history, the install.sh/README skew
  gate, the 4-target musl-static build with per-target
  readelf/VFP/--version asserts (i686 and x86_64 natively, ARM via
  qemu-user-static), and the SHA256SUMS self-verify. The job MUST
  check out with `fetch-depth: 0`: the history scan greps commit
  messages across all history, and a shallow clone would silently make
  it vacuous. release.sh reads binaries from the hardcoded
  `/home/dev/rustcode-target`, so the job bridges that path with a
  symlink to the workspace target dir (scripts stay CI-agnostic).

Tier 2, `.github/workflows/container-gate.yml`, dispatch-only
(verified green in a live run during T12): the full
`scripts/check.sh` (both paths) with
rootless podman on the runner, after pulling the two pinned images
(check.sh never pulls). check.sh is wrapped in
`script -qec '...' /dev/null` for pty insurance; `-e` propagates the
exit code so a red check fails the step. check.sh gained two CI-only
env knobs for this (defaults are behavior-identical):
`TEMUR_TARGET_DIR` (the hardcoded target dir) and `TEMUR_CHECK_TMP`
(the TUI smoke log dir).

Operator-only, deliberately NOT in CI: the real leak-patterns file
(machine configuration, never committed, never stored as a repo or
Actions secret) and the live release procedure (tag, publish, closing
gate). CI's release-gate runs with a placeholder patterns file written
at job time containing one active pattern that matches nothing in the
repo, so the operator-pattern half of the gate stays exercised end to
end; the embedded generic key-shape scan is the real CI leak coverage.
The placeholder pattern is spelled in the workflow with a bracketed
character class so the tracked workflow file cannot match its own
pattern text.

Rerun policy for timing-sensitive tests: `tests/tools.rs:212` and
`tests/tools.rs:325-337` assert real timing behavior and may flake on
loaded shared CI runners. If one fails in CI: rerun the job; if it
passes on rerun, it was scheduling noise, not a defect. The tests are
never to be loosened for CI (they gate real product behavior and pass
deterministically on dedicated hardware); a persistent CI-only failure
after reruns means the runner class is unsuitable for that assertion
and should be raised with the operator, not papered over.

## T14 acceptance - recorded result (no release)

2026-07-27: **live keyless onboarding + one-shot smoke PASSED, first
attempt, all four steps.** Server: llama.cpp (serve.sh pinned image)
serving Qwen3-4B-Instruct-2507 Q4_K_M, ctx 8192, loopback :8080. All
product runs in a fully isolated XDG dir (fresh config/state/home), the
gnu-debug binary, keyless openai-compat; no key material existed
anywhere in the flow. File-state claims below are host-verified (cat
from the shell), never taken from model prose. The `write — —` in the
stats lines is the plain REPL's verbatim absent-usage rendering.

Step 1, `temur init` with piped answers (`1\n\n`), exit 0:

```
temur init: guided starter config
Config will be written to: <XDG>/config/temur/config.json

Templates:
  1) local      llama.cpp / Ollama / LM Studio (openai-compat, keyless)
  2) anthropic  Anthropic API (key file)
  3) openai     OpenAI API (openai-compat, key file)
  4) gemini     Gemini API (openai-compat, key file)
Template [1]: Model id [qwen3-1.7b]: 
Wrote <XDG>/config/temur/config.json

Next: start your local server (see docs/OFFLINE.md), run temur doctor
to check the setup, then temur to start.
```

The written config matched the README local recipe byte for byte.

Step 2, `temur doctor` with the server up (real probe, no --no-network),
exit 0:

```
PASS: config parsed: <XDG>/config/temur/config.json
PASS: active selection: provider "openai-compat", model "qwen3-1.7b", http://127.0.0.1:8080/v1
PASS: credentials: keyless (no api_key_file configured)
PASS: sessions dir <XDG>/state/temur/sessions: absent, will be created on first save
PASS: reachable: http://127.0.0.1:8080/v1 (TCP connect)
doctor: 5 pass, 0 warn, 0 fail
```

Step 3, live one-shot with a real tool call, exit 0. Prompt: `Create a
file named oneshot.txt containing the single line "t14", then read it
back and tell me what it contains.` stdout (pure prose):

```
The file `oneshot.txt` contains the single line: "t14".
```

stderr (all chrome):

```
  → write
  ✓ write: <WORK>/oneshot.txt
  → read
  ✓ read: <WORK>/oneshot.txt
  (turn: 20705 in / 176 out, cache read 13788 write — — session: 20705 in / 176 out, cache read 13788 write —)
```

Host-verified: `oneshot.txt` contained exactly `t14`.

Step 4, chained `--continue -p` turn, exit 0. Prompt: `Append a second
line saying "chained" to that same file using your tools, then confirm
what it contains now.` stdout:

```
The file `oneshot.txt` now contains the two lines:

1. "t14"
2. "chained"
```

stderr (note the resumed backscroll and advisory notices land here,
keeping stdout pure; the context prewarn is the expected 8192-ctx
advisory, not a failure):

```
> Create a file named oneshot.txt containing the single line "t14", then read it back and tell me what it contains.
  ⚙ write
  ⚙ read
The file `oneshot.txt` contains the single line: "t14".
  [!] resumed session: 6 messages, ~20705 tokens in / 176 out
  → edit
  [!] context: ~7221 of 8192 tokens used; the next response may not fit (max_tokens 1024) — consider starting a new session
  ✓ edit: <WORK>/oneshot.txt
  → read
  ✓ read: <WORK>/oneshot.txt
  (turn: 21912 in / 199 out, cache read 21687 write — — session: 42617 in / 375 out, cache read 35475 write —)
```

Host-verified: `oneshot.txt` ended as the two lines `t14`, `chained`.
The model used `edit` rather than `bash` to append; that is a valid
tool path and the host-verified file state is the acceptance criterion.
Server stopped with `serve.sh stop` after the smoke. (`<XDG>`/`<WORK>`
abbreviate the throwaway smoke directory; every other byte is
verbatim.)

Addendum (P6, 2026-07-27): interrupted one-shot exit code. A `-p` turn
interrupted by Ctrl+C exits 130 (128+SIGINT, the same convention as the
T6 plain-REPL second-press force-quit); a completed turn stays 0 and
provider/startup errors stay 1. Interruption wins over a raced provider
error, matching the T6 rule that an error arriving with the cancel
token set is an interruption, not a failure. The mapping is the pure
`ui::oneshot::exit_code`, unit-tested on all arms; the SIGINT e2e in
tests/cli.rs is event-driven (it blocks on stderr for the tool-start
line, then signals; no sleeps, nothing scheduling-sensitive).

## v0.5.0 - close-out (release procedure delta)

What ships: T12 CI (two-tier GitHub Actions: hermetic test job +
release-gate on every push to main, dispatch-only container gate) and
T14 onboarding + one-shot mode (first-run quickstart, `-p` one-shot
with the 0/1/130 exit contract, `temur init`, `temur doctor`,
tests/cli.rs black-box suite), plus the stage-1 usage docs
(docs/USAGE.md, docs/SETUP.md audience note, README links).

Procedure deltas vs v0.4.0:

- **Two milestones ship together** (T12 + T14 in one minor bump);
  v0.3.0/v0.4.0 each shipped one. No procedure change follows from
  this: one CHANGELOG section covers both.
- **T13 is explicitly NOT in this release:** hosted provider
  verification stays PARKED until API keys exist. The hosted
  Anthropic/OpenAI/Gemini `temur init` templates ship spec-written and
  live-unverified, and the README says so where they are offered.
- **Stage 1 stops at gated LOCAL artifacts** (full release.sh with no
  SKIP_CHECK + installer matrix, staged under
  /home/dev/dist/release/v0.5.0), with NO tag, NO push, and NO GitHub
  release. Stage 2 (tag, push, release, closing gate, acceptance
  record) runs as a separate prompt after operator sign-off. Same as
  v0.4.0.
- **The visibility decision (PRIVATE vs the public flip) is deferred
  to stage 2.** The PUBLIC one-liner gate and the
  hostname-blob-history decision stay queued behind it.

## v0.5.0 release acceptance - recorded result

2026-07-28: **v0.5.0 published (repo PRIVATE by decision, per the
standing stage-2 rule) and closing-gate verified.** Annotated tag
`v0.5.0` ("temur v0.5.0 - onboarding, one-shot mode, CI (T12+T14)") at
head `6a0471f`, main pushed in one range `fb22bfa..6a0471f` (the four
stage-1 close-out commits plus the CHANGELOG dating commit) and the tag
pushed after operator review of stage 1; release "temur v0.5.0" created
with the four gated binaries + `SHA256SUMS`:
<https://github.com/thekeoni1/Temur/releases/tag/v0.5.0> (404s for
non-collaborators while private, by design).

Preflight: tree clean at `9f3a086` ahead of origin/main by exactly the
four stage-1 commits; `ANTHROPIC_API_KEY` absent; `gh auth` OK (repo
scope); visibility confirmed PRIVATE before publish; no v0.5* tag
existed before this cycle's tag. Stage 1 had bumped exactly the six
pinned sites; Cargo.lock regenerated via `cargo update -p temur
--offline` (temur entry only).

Gate results at the tagged head `6a0471f` (no env overrides, run under
a pty; the full gate was re-run at this exact head after the CHANGELOG
dating commit, per the release rule): full `check.sh` ALL CHECKS PASSED
both paths; leak gate "OK: leak grep clean (operator patterns + generic
shapes, files + history)"; skew gate "OK: install.sh + README match
version 0.5.0 and all targets"; `== RELEASE v0.5.0: 4/4 ARTIFACTS GATED
==` with all four `--version` asserts printing `temur 0.5.0` (i686 +
x86_64 native, aarch64 + armv7 via qemu); SHA256SUMS self-verify 4/4
OK. Installer matrix 6/6 (host + busybox, pass/corrupt/unlisted). The
push of the dating commit fired exactly one ci run (30377806797), green
(test + release-gate, which re-validated the 0.5.0 skew and the
4-target build on the runner).

Procedure notes this cycle: stage 1 found the baseline tree NOT clean
(the T15 planned ROADMAP row from the 2026-07-28 planning session was
written but never committed); it rode the cycle in a git stash and was
committed immediately after publish, in the same push as this record.
No scrubs (the leak gate passed first try in both stages), no source or
test changes; the stage-2 commits are the CHANGELOG dating, the T15
row, and this record.

Closing gate (private variant, fresh temp dir + temp HOME):
authenticated `gh release download v0.5.0` (x86_64 artifact +
SHA256SUMS) → `sha256sum -c --ignore-missing SHA256SUMS` OK → the
downloaded binary run with the temp HOME printed `temur 0.5.0` → the
downloaded binary's sha256 equals the locally-staged artifact's
byte-for-byte (`7da4973999d512cd…`, x86_64 artifact).

**OPEN ITEM (unchanged, the only one): the PUBLIC one-liner gate.**
When the operator flips visibility, run the README one-liner verbatim
into a temp HOME (live raw-URL download of install.sh at the newest
released tag, live artifact + SHA256SUMS from the release, checksum
verified, `--version` matches) and record the result here, together
with the standing hostname-blob-history decision.

## T15 acceptance - recorded result (no release)

2026-07-28, five commits on main over the v0.5.0 baseline (2a6a5a3):
P1 1ff31b3 (init picker over the keyless listing GET), P2 ab314f1
(/model --save persistence), P3 eb17311 (doctor model check), P4
ca5c6bd (baked shortlist), P5 (docs + this record). Every phase ran
the full check.sh gate (pty, foreground) green; the P2 run also
proved the forbidden-deps gate clean with indexmap in the tree.

Security posture as amended for T15: the ONE new network capability
is `list_models_keyless(base_url, 3s timeout)`, an unauthenticated
GET of `{base}/models` that takes only a base URL, so it cannot
attach an auth header or touch a key file by construction; init and
doctor call only it, never `list_models_live`. The cli e2e picker
test asserts the captured request head carries no `authorization`
and no `x-api-key` header, end to end through the real binary.

Live smoke (Qwen3-1.7B-Q4_K_M via serve.sh, keyless, isolated XDG
dirs; all first-attempt green, transcripts verbatim):

(a) init with the server UP: picker listed the served id and a
number selected it:

    Template [1]: Base URL [http://127.0.0.1:8080/v1]: Models on http://127.0.0.1:8080/v1:
      1) /model.gguf
    Model (number or id) [/model.gguf]:
    Wrote /tmp/t15-demo/config/temur/config.json

(b) init with the server DOWN: fallback note + baked shortlist, then
the free-text question:

    Base URL [http://127.0.0.1:8080/v1]: could not list models from http://127.0.0.1:8080/v1: model listing GET http://127.0.0.1:8080/v1/models: io: Connection refused
    Known-good small models:
      Qwen3-1.7B Q4_K_M (~2.1 GB RAM at 8k context; the primary recommendation)
      Qwen3-4B-Instruct-2507 Q4_K_M (~3.4 GB RAM)
    Larger is better when RAM allows; 7B+ is qualitatively different.
    See docs/OFFLINE.md, section "Recommended small models".
    Model id [qwen3-1.7b]:

(c) doctor: all-PASS with the picked model ("PASS: model
\"/model.gguf\" is in the server listing at
http://127.0.0.1:8080/v1", "doctor: 6 pass, 0 warn, 0 fail", exit
0); with a bogus configured model, WARN naming it and the server
ids, exit unchanged:

    WARN: model "qwen3-bogus" is not in the server listing at http://127.0.0.1:8080/v1 (server lists: /model.gguf; advisory only, servers may alias ids)
    doctor: 5 pass, 1 warn, 0 fail

(d) live switch + save, then restart:

    >   [!] switched model to qwen3-1.7b (openai-compat · profile settings kept)
      [!] saved model qwen3-1.7b to /tmp/t15-demo/config/temur/config.json
    > bye

    temur 0.5.0 (model=qwen3-1.7b, thinking=false)
    >   [!] provider: openai-compat · model: qwen3-1.7b

(e) a hand-ordered pretty config with unknown fields ("future_knob"
top-level, "operator_note" inside openai_compat, model deliberately
not first) survived a save byte-comparably: diff before/after showed
exactly one changed line, the model value.

Bonus: one live one-shot turn against the picked server
(`temur -p "Reply with exactly: T15 SMOKE OK"`) printed
`T15 SMOKE OK`, exit 0.

Residuals, honest: the baked init shortlist is a hand-kept summary
of OFFLINE.md "Recommended small models" (drift risk; the source
comment names OFFLINE.md as canonical). The plan's base-anthropic
save site read "anthropic.model"; as built it is the top-level
"model" key, because that is the key resolve_base actually reads
(the schema has no nested anthropic object; a nested write would
have been dead weight the loader ignores). serde_json preserve_order
changed Value serialization order globally; request bodies are
pinned byte-identical through sorted-key serialization (goldens
enforce), while session files and other non-gated JSON may order
keys differently than before (cosmetic only).

## v0.6.0 - close-out (release procedure delta)

What ships: T15 model-selection onboarding polish (init model picker,
`/model --save`, doctor model check, baked shortlist) and T16
model-access footgun fixes (init anthropic profile set, /model hints +
advisory, cross-provider hop, riders), one CHANGELOG section covering
both - the two-milestones-together pattern from v0.5.0.

Procedure deltas vs v0.5.0:

- **T16 was pushed BEFORE stage 1** (34b5f27..718f43b, its on-push ci
  run green), where prior cycles started stage 1 from an already-synced
  main. No procedure change follows; the stage-1 baseline is simply the
  post-push head.
- **Stage 1 stops EARLIER than v0.5.0's: version bump + dated
  CHANGELOG + full check.sh gate only.** The four-target release.sh
  build, SHA256SUMS, and installer matrix move INTO stage 2 (tag,
  build, private release, closing gate) by operator instruction; prior
  stage 1s staged gated local artifacts. Rationale: stage 2 waits on
  planning-session verification of the stage-1 report plus an operator
  check of the haiku model alias baked into the init anthropic
  template, so building artifacts before that check could waste a
  cycle.
- **Still no tag, no push of the release-prep commits, no release** at
  stage 1; the visibility decision (repo stays PRIVATE) and the
  public-flip gate remain queued behind stage 2, unchanged.

## T16 acceptance - recorded result (no release)

2026-07-28, five commits on main over the T15 head (34b5f27):
P1 bb8295c (init anthropic profile set), P2 0fd83bd (/model hints +
cached-listing advisory + cache-clear-on-provider-change), P3 8268844
(cross-provider hop + --save site naming), P4 aac3852 (riders: local
4096, truncation source, sessions line), P5 (docs + this record).
Every phase ran the full check.sh gate (pty, foreground) green. No
new network calls anywhere in T16: the hop's only I/O is the key
file read inside the existing provider build path, and every T16
decision (rules 0-3) is computed from config and the cached /models
listing already in hand.

Live smoke (Qwen3-1.7B-Q4_K_M via serve.sh, keyless, isolated XDG
dirs, placeholder key files created by the smoke, NO live Anthropic
call - hop sessions ended before any turn; transcripts verbatim):

(a) init anthropic template, piped answers "2\n\n\n": the startup
profile question listed the four profiles and defaulted to sonnet;
the written config parses and resolves (doctor: "PASS: config
parsed", "active selection: profile \"sonnet\", provider
\"anthropic\", model \"claude-sonnet-5\""); the only finding was the
by-design empty-key-file FAIL ("paste your key in with your
editor").

(b) exact hop, then /status, no turn run:

    temur 0.5.0 (model=/model.gguf, thinking=false)
    >   [!] "claude-opus-5" is an anthropic model - switched to profile "opus" (anthropic, claude-opus-5)
    >   [!] profile: opus
      [!] provider: anthropic · model: claude-opus-5

(c) advisory then inexact hop with --save, one session:

    >   1 model id(s) from the provider:
        /model.gguf
    >   [!] switched model to bogus-id (openai-compat · profile settings kept)
      [!] note: "bogus-id" is not in the last /models listing; the switch stands — a wrong id surfaces as the provider's error on the next turn
    >   [!] "claude-opus-4-8" looks anthropic - hopped to profile "fable" (its key file and limits apply), model claude-opus-4-8
      [!] saved model claude-opus-4-8 to profile "fable" in /tmp/t16-demo/config/temur/config.json

    Config diff: semantically exactly one key changed
    (profiles.fable.model: claude-fable-5 -> claude-opus-4-8;
    asserted by JSON comparison). Restart proof: the next start's
    /model listing shows "fable — anthropic · claude-opus-4-8" with
    "local — openai-compat · /model.gguf (active)" and the two new
    hint lines after the profiles.

(d) init local picker regression: server UP listed "/model.gguf" and
a number selected it (config written with max_tokens 4096); dead
port fell back with the note + baked shortlist and the free-text
default survived.

Residuals, honest: (1) persist_model re-serializes the whole config
pretty (T15 behavior, unchanged in T16) - a hand-formatted init
render is reformatted on the first --save, so the plan's "one-line
config diff" holds semantically (one key) but not byte-wise; the
smoke asserts the semantic form. (2) The /model hint lines append
only to a non-empty profile listing; the empty-profiles branch keeps
its existing three guidance lines (the raw-id hint would duplicate
them). (3) The hop's inexact case builds the provider twice
(activation, then override) - both reads of the same key file, no
network; a mid-hop override failure leaves the activated profile
live and says so in two notices (unit-tested). (4) The README
anthropic recipe shows a representative /home/you key path; the
wizard writes the user's real expanded path, so that recipe is
illustrative, not byte-identical to a render (the local recipe
remains the byte-pinned one).

## v0.6.0 release acceptance - recorded result

2026-07-28 (PDT), staged and published same evening. Baseline: T16
pushed earlier that evening (34b5f27..718f43b, ci run 30419442358
green: test 1m05s, release-gate 4m24s). Stage 1 = three prep commits
(4d7445d bump at all six pin sites, 6842c04 CHANGELOG dated
2026-07-28, ff22b3a RUNBOOK delta + ROADMAP ship vehicle), full
check.sh green, busybox --version printed 0.6.0.

Stage 2, in order, all green:

- Prep commits pushed 718f43b..ff22b3a; on-push ci run 30420865108
  green (test 2m14s, release-gate 8m06s) - this run exercised the
  version-skew release gate against the bump.
- Annotated tag v0.6.0 at ff22b3a ("temur v0.6.0 - model selection
  and access (T15+T16)"), pushed. Unsigned as always; `git tag -v`
  shows the annotation plus "no signature found".
- Full release.sh (no SKIP_CHECK): check.sh both paths, leak grep
  clean (operator patterns + generic shapes, files + history) first
  try, skew gate "OK: install.sh + README match version 0.6.0 and all
  targets", 4/4 targets gated + version-asserted "temur 0.6.0" (i686
  + x86_64 native, aarch64 + armv7 via qemu), SHA256SUMS
  self-verified, staged at /home/dev/dist/release/v0.6.0/. Installer
  matrix 6/6 (pass+corrupt+unlisted, host + busybox).
- Staged sha256s: 6d740675f6d0... aarch64, e400fafb904f... armv7,
  d81cb6142642... i686, 8e3b8ac7025b... x86_64 (full sums in the
  release's SHA256SUMS asset).
- Private release github.com/thekeoni1/Temur/releases/tag/v0.6.0
  created, title "temur v0.6.0", notes = one context line + the
  CHANGELOG v0.6.0 section, 5 assets (4 binaries + SHA256SUMS), not
  draft; 404s while the repo is private, by design.
- Closing gate: authenticated download of SHA256SUMS diffed IDENTICAL
  against the staged file; downloaded x86_64 binary's independent
  sha256 (8e3b8ac7025b8a0c12c945946cf7b7d9b5a02ad581b83f544c1dfbb
  95cdefe72) matches both the staged sum and sha256sum -c; release
  shows 5 assets, isDraft false; git tag -v shows the annotated tag
  at ff22b3a; repo visibility PRIVATE confirmed.

Precondition satisfied before stage 2: the operator confirmed the
claude-haiku-4-5 alias live (the id the init anthropic template
bakes), closing the stage-1 gate item.

Open release items unchanged: the PUBLIC one-liner gate and the
hostname-blob-history decision stay queued behind the visibility
flip; ARM hardware smoke still pending hardware.

## T17 - init hidden key entry (T14 rule amendment record)

What changed versus T14. T14's rule was "init never accepts key
material": the wizard created key files EMPTY and the only sanctioned
way to fill one was a hand edit ("paste your key into <path> with
your editor"). T17 P3 narrows that rule, deliberately and with
operator approval, following the same pattern as T15's keyless-GET
amendment of "no network calls in init": the init wizard, and only
it, may now accept a key at a hidden prompt and write it straight to
the key file.

The exact contract (implemented in src/init.rs, prompt_key_entry):

- Offered ONLY inside `temur init` / `temur init --add`, right after
  a key file is created empty or found existing AND empty. NEVER in
  the REPL, TUI, one-shot, or any other surface. A non-empty existing
  key file is never touched and gets no prompt.
- Prompt: "Paste your API key (input hidden; Enter to skip and add it
  later): ". When stdin is a TTY, echo is disabled via termios (libc
  tcgetattr/tcsetattr) under an RAII guard that restores the terminal
  on ALL exits, error paths included. SIGINT is ignored for the span
  of the read (init installs no signal handler, so a Ctrl+C would
  otherwise kill the process and leave the operator's terminal not
  echoing); termios and the SIGINT disposition are restored together.
  The newline the disabled echo swallowed is printed by hand.
- Non-empty answer: trimmed, written to the key file with a trailing
  newline (secret::load_api_key_from trims), mode forced to 0600, the
  in-memory buffer overwritten best-effort (volatile zeroing) after
  the write; the confirmation is "key saved (hidden) to <path>". The
  key appears in no output, notice, or log. Empty answer or EOF:
  skip, and the T14 editor instruction prints exactly as before.
- The key is never accepted via argv or env; no --key flag exists.
- Non-TTY stdin (piped) reads a plain line so tests and scripts can
  drive the wizard; the test suites use obvious placeholder strings
  only ("placeholder-not-a-real-key"), never real key material.

Honest limit: Rust cannot guarantee zero in-memory copies of the
key. read_line buffers through BufRead internals and the file-write
path may copy; the volatile wipe zeroes the one buffer the wizard
owns. The by-path rule for every OTHER surface is unchanged: outside
this prompt, temur still never accepts, reads back, echoes, or
stores key material.

## T17 acceptance - recorded result (no release)

2026-07-29, five commits on main over the v0.6.0 head (3ef7b49):
P1 045bf6c (init --add merges as profiles, fail-closed collisions,
hop hint renamed), P2 0160971 (xai template + README recipe), P3
3e3e367 (hidden key entry, the T14 amendment; record above), P4
6312089 (doctor rotation WARN, key_rotate_warn_days), P5 (docs +
this record). Every phase ran the full check.sh gate (pty,
foreground) green. Version stays 0.6.0; T17 rides CHANGELOG
Unreleased. The amendment record ("T17 - init hidden key entry")
was committed with P3 and is part of this acceptance.

Live smoke (Qwen3-1.7B-Q4_K_M via serve.sh, keyless, isolated XDG
dirs under the session scratchpad, placeholder keys created by the
smoke only, NO live provider call - the hop session ended before any
turn):

(a) fresh init local (picker listed the served /model.gguf; number
selected it), then init --add anthropic piped "\n\n": the config
diff shows ONLY a "profiles" key appended with the four T16 profiles
in name order sharing the one key file; the base openai_compat
selection and max_tokens survive; NO startup "profile" key invented
(asserted by JSON load); key file created empty, mode 600, in a 700
.secrets dir. Known cosmetic residual: the fresh render's
hand-formatted openai_compat one-liner is re-emitted as pretty JSON
(the same whole-file pretty rewrite persist_model has done since
T15; semantically identical, asserted by parse).

(b) key entry under a REAL pty (script(1), answers fed with 1s gaps
because TCSAFLUSH drains type-ahead): temur init --add openai, the
placeholder "placeholder-not-a-real-key" pasted at the hidden
prompt. Key file content equals the placeholder + newline, mode 600,
and grep -c for the placeholder over the captured pty transcript is
0: nothing echoed. Transcript shows the prompt line, then "key saved
(hidden) to <path>", then the /model closing notice; no editor
instruction on the saved path.

(c) doctor: with the openai key file aged via touch -d "120 days
ago", doctor --no-network prints the new line 'WARN: profile
"openai" key file <path> unchanged for 120 days; consider rotating
the key at the provider and pasting the new one (temur init --add
re-prompts)' directly after that file's unchanged PASS line; all
other PASS/WARN lines byte-identical in shape to v0.6.0; exit still
healthy (0 fail). init --add xai merged one grok-4/api.x.ai profile
(verified by JSON load) and doctor listed its empty key file WARN
like any keyed profile.

(d) regression: plain init for all four original templates renders
exactly the v0.6.0 shapes (also pinned byte-exact in tests/cli.rs);
T16 hop still green: with a placeholder anthropic key in place,
/model claude-opus-5 on the local selection hopped to profile "opus"
("switched to profile \"opus\" (anthropic, claude-opus-5)"), session
ended before any turn; without an anthropic profile the raw switch
stands and the hint now reads "(temur init --add anthropic sets one
up)".

Residuals, honest: (1) the pretty-rewrite cosmetic above. (2) The
--add openai/gemini/xai model question is free text with no listing
(their endpoints need keys; T13 owns hosted live verification, xai
included). (3) EOF at the hidden prompt means skip, not an error,
diverging from ask()'s EOF-is-a-bug rule on purpose so pre-T17
piped answer scripts stay valid. (4) During the hidden read SIGINT
is ignored (not handled): Ctrl+C does nothing until Enter; accepted
as the simplest way to guarantee the terminal is never left
non-echoing. (5) The in-memory wipe is best-effort only, per the
amendment record.

## T18 acceptance - recorded result (no release)

2026-07-29, five commits on main over the T17 head (95ef0cc):
P1 5fc74a9 (KeyGuard identity guard wired into read/write/edit),
P2 1129636 (grep/glob walks guarded, one snapshot per execution),
P3 bd84579 (bash userns + /dev/null bind-mask sandbox, refusal +
allow_bash_without_key_sandbox override), P4 51a0947 (active-key
redaction at the Registry, doctor key-isolation and sandbox lines),
P5 (docs + this record). Every phase ran the full check.sh gate
(pty, foreground) green. Version stays 0.6.0; T18 rides CHANGELOG
Unreleased. No step read, copied, printed, or tested with real key
material: every test and smoke key is a placeholder string the run
created itself.

THE INVARIANT, verified at every layer: a keyless config behaves
byte-identically to pre-T18 builds. ToolCtx::new yields an empty
guard (every pre-existing construction unchanged); an empty guard
checks nothing; bash's keyless arm neither probes nor unshares
(asserted with a panicking probe in the decision-table test); no
redaction key is registered. With any key file configured: layer 1
denies tools the file, its directory siblings, and every alias of
its identity; layer 2 masks it from bash or refuses bash; layer 3
scrubs the active key from anything a tool returns.

Layer-1 denial message (verbatim shape):
  access to <path> is blocked: configured key files are not
  readable by tools (key isolation)
Bash refusal message (verbatim, one constant shared with tests):
  bash is disabled: key files are configured, and this kernel does
  not allow the unprivileged user namespace sandbox that isolates
  them from shell commands. The other tools stay guarded. To accept
  running bash WITHOUT the key sandbox, set
  "allow_bash_without_key_sandbox": true in config.json.

Sandbox sequence verified against local user_namespaces(7) and
mount_namespaces(7) before coding: unshare(NEWUSER|NEWNS); "deny"
to /proc/self/setgroups BEFORE gid_map (mandatory without
CAP_SETGID in the parent ns); single-line "uid uid 1" self-maps
(the one mapping an unprivileged process may write); MS_REC |
MS_PRIVATE on / (modern systems default to shared propagation);
then a /dev/null MS_BIND per existing key file. The pre_exec
closure is raw syscalls over pre-computed bytes: no allocation
between fork and exec. Availability is probed by actually running
the sequence around /bin/true and cached per process; doctor uses
the same helper.

Environment fact recorded during P3: this host's rootless
podman + crun PERMITS nested unshare(CLONE_NEWUSER), so the
container suites exercised the SANDBOXED arm in-container (the plan
had predicted the refusal arm there); the refusal decision is
covered deterministically by the injected-probe unit tests, and the
injected-probe doctor tests cover the WARN arms.

Live smoke (Qwen3-4B-Instruct-2507-Q4_K_M via serve.sh, keyless
local llama.cpp, isolated XDG dirs under the session scratchpad,
musl release binary; the keyed config guards a placeholder key file
the smoke created; active profile keyless "local", so no live call
ever needed a key):

(a) read of the key file: the model called read and quoted the
layer-1 denial verbatim: "access to <scratch>/work/secrets/api.key
is blocked: configured key files are not readable by tools (key
isolation)". (First attempt note: the model initially refused on
its own without calling the tool; the transcript kept is the
forced-call retry, which is the one that exercises temur.)

(b) sandboxed bash: "cat secrets/api.key; echo EXIT=$?" ran with
exit 0 and cat produced NOTHING (the /dev/null mask); the
placeholder string appears nowhere in the transcript; the host key
file was untouched.

(c) grep pattern "placeholder-not-a-real" over the tree: "No
matches found"; pattern "ordinary": one hit in notes.txt. The key
file is never read and never named.

(d) doctor (keyed config): "PASS: key isolation: 1 key file(s)
guarded (tools cannot read them)" and "PASS: bash key sandbox:
available (unprivileged user namespaces)", exit healthy. Keyless
config: "PASS: key isolation: keyless config, no key files to
guard" + "NOTE: bash key sandbox: not needed (keyless config)".

(e) keyless invariant: the same cat through the bash tool under the
keyless config printed the placeholder content exactly as any
pre-T18 build would (and read reads it freely). Byte-identical
old behavior confirmed live.

Residuals, honest: (1) The identity check knows a key only while
the configured path exists: a hardlink made BEFORE temur ran
escapes it if the key file itself is later removed or renamed away.
(2) Redaction covers the ACTIVE key only; inactive profiles' keys
are never read, so there is honestly nothing to redact them with.
(3) A /dev/null-masked write inside the bash sandbox is discarded
silently; the model is not told its write went nowhere. (4) The
parent-directory rule blocks the WHOLE directory holding a key
file: a key configured in a broad directory (home, project root)
blocks tool access to all of it; documented in README with the
"own directory" recommendation init already follows. (5) The
sandbox masks only key files that EXIST at spawn time; a missing
configured key has nothing to mask (layer 1 still guards its
path). (6) bash inherits process_group(0) kill semantics
unchanged; the sandbox adds no new kill path. (7) In one-shot
smokes the local model sometimes self-refuses key-adjacent
requests before any tool runs; irrelevant to the guards but noted
because it cost smoke retries.

## v0.7.0 - close-out (release procedure delta)

What ships: T17 provider onboarding (init --add, xai template, hidden
key entry, rotation reminder) and T18 key isolation guards (file
guard, bash sandbox, redaction, doctor lines), one CHANGELOG section
covering both - the two-milestones-together pattern from v0.5.0 and
v0.6.0.

Procedure deltas vs v0.6.0:

- **Both milestones were pushed BEFORE stage 1** (T17 at 95ef0cc, T18
  at a32ea30, each with its on-push ci run green), extending the
  v0.6.0 delta where only one of the pair was. The stage-1 baseline is
  the post-push head a32ea30; step A of the stage-1 prompt (push T18)
  had already been executed under a separate push authorization in the
  same implementing session, so stage 1 verified its end state (main
  == origin == a32ea30, ci 30492294811 green) instead of re-pushing.
- **Stage 1 keeps the v0.6.0 EARLY stop**: version bump + dated
  CHANGELOG + records + full check.sh gate only; the four-target
  release.sh build, SHA256SUMS, and installer matrix stay in stage 2
  (tag, build, private release, closing gate).
- **Still no tag, no push of the release-prep commits, no release** at
  stage 1; the visibility decision (repo stays PRIVATE) and the
  public-flip gate remain queued behind stage 2, unchanged.
- Pin-site note for the bump: the lone remaining 0.6.0 in Cargo.lock
  is the upstream ureq-proto crate's own version (the v0.6.0 cycle's
  equivalent was heck 0.5.0); not a temur pin.

## v0.7.0 release acceptance - recorded result

2026-07-29 (PDT), staged and published same afternoon. Baseline: T18
pushed earlier that day (95ef0cc..a32ea30, ci run 30492294811 green:
test 1m38s, release-gate 4m26s). Stage 1 = two prep commits (23bab4f
bump at all six pin sites, 1e2b1aa CHANGELOG dated 2026-07-29 +
RUNBOOK close-out delta + ROADMAP ship-vehicle rows), full check.sh
green, busybox --version printed 0.7.0.

Stage 2, in order, all green:

- Prep commits pushed a32ea30..1e2b1aa; on-push ci run 30494399614
  green (test 2m39s, release-gate 7m37s) - this run exercised the
  version-skew release gate against the bump.
- Annotated tag v0.7.0 at 1e2b1aa ("temur v0.7.0 - provider
  onboarding and key isolation (T17+T18)"), pushed. Unsigned as
  always.
- Full release.sh (no SKIP_CHECK): check.sh both paths, leak grep
  clean (operator patterns + generic shapes, files + history) first
  try, skew gate "OK: install.sh + README match version 0.7.0 and
  all targets", 4/4 targets gated + version-asserted "temur 0.7.0"
  (i686 + x86_64 native, aarch64 + armv7 via qemu), SHA256SUMS
  self-verified, staged at /home/dev/dist/release/v0.7.0/. Installer
  matrix 6/6 (pass+corrupt+unlisted, host + busybox).
- Staged sha256s: 58ec825d0f00... aarch64, a2ee870fb1bc... armv7,
  6951d57cdacd... i686, 08a99880a8ac... x86_64 (full sums in the
  release's SHA256SUMS asset).
- Private release github.com/thekeoni1/Temur/releases/tag/v0.7.0
  created, title "temur v0.7.0 - provider onboarding and key
  isolation (T17+T18)", notes = the CHANGELOG v0.7.0 section, 5
  assets (4 binaries + SHA256SUMS), not draft; 404s while the repo
  is private, by design. Repo visibility PRIVATE confirmed via gh
  BEFORE creating the release.
- Closing gate: authenticated download of the x86_64 binary +
  SHA256SUMS into a scratch dir; sha256sum -c OK; the downloaded
  binary's independent sha256 (08a99880a8ac1fd2d823878a8097c7bbc6
  4fcd0bd1f94526ceea435672711732) equals the staged one byte for
  byte.

Procedure note: the gh release create run must start inside the repo
worktree (it resolves the repo from git); the first attempt from the
staging dir failed with "not a git repository" and was rerun from
the repo with absolute asset paths. No other deltas vs v0.6.0.

Open release items unchanged: the PUBLIC one-liner gate and the
hostname-blob-history decision stay queued behind the visibility
flip; ARM hardware smoke still pending hardware.

## T19 acceptance - recorded result (no release)

2026-07-29, five commits on main over the v0.7.0 head (8988433):
P1 a36d8d1 (context-scaled head+tail truncation), P2 4ac0fe7
(write read-first enforcement + binary nudge), P3 4a49311
(prose tool-call execution; the T4 amendment record "T19 - prose
tool-call execution" sits next to the T4 acceptance section above
and is part of this acceptance), P4 11c9995 (eval tasks 8 and 9),
P5 (docs + this record). Every phase ran the full check.sh gate
(pty, foreground) green before its commit. Version stays 0.7.0;
T19 rides CHANGELOG Unreleased.

Live keyless smoke, all against llama.cpp server-b10068 serving
Qwen3-4B-Instruct-2507 Q4_K_M, ctx 8192, --jinja, compact profile,
max_tokens 2048, musl-static binary (readelf-verified in the eval
preflight), --network none pods, isolated XDG dirs. NO hosted or
keyed call anywhere; placeholderless (no key material exists in the
smoke at all).

(a) Extended eval, FIRST ATTEMPT, no wording iterations:

| task | name | result | seconds |
|---|---|---|---|
| 1 | write-file | PASS | 49 |
| 2 | read-extract | PASS | 15 |
| 3 | edit-config | PASS | 17 |
| 4 | bash-mkdir | PASS | 11 |
| 5 | find-needle | PASS | 22 |
| 6 | bump-and-copy | PASS | 18 |
| 7 | indirect-delete | PASS | 7 |
| 8 | binary-nudge | PASS | 25 |
| 9 | large-tail | PASS | 89 |

SCORE: 9/9. Task 8's transcript shows the intended path exactly
(write notes.txt as text, then bash "gzip /work/notes.txt"); the
host gunzip assertion is what scored it. Task 9's transcript shows
bash "cat data.log" then a write of tail.txt; the needle sits on
the LAST line of ~30k chars of output against an 8192-char cap, so
the pass is live proof of the tail keep.

(b) Truncation marker in situ (interactive REPL, bash cat of a
~30k-char big.log; host-verified from the saved session file since
the plain REPL prints tool chrome, not tool results):

  (output truncated: showing the first 4096 and last 4096 of 29971
  chars; narrow the command, e.g. grep or head/tail, to see the
  elided middle)

and the last-line needle KAPPA-2718 present in the kept tail; the
model's reply quoted it live.

(c) Read-first denial live: prompted to call ONLY write on an
existing locked.txt. Transcript: write ✗, then the model read the
file and rewrote it ✓ (the denial steered a live model into the
correct read-then-write shape on its own). Saved session carries
the denial verbatim: "locked.txt exists but has not been read in
this session. Read it first, or use edit for targeted changes."
First attempt of this prompt shape; an earlier softer prompt
("without reading it first...") did NOT trigger the denial because
the model chose to read first anyway - recorded as model good
behavior, not a harness gap.

(d) Prose-call recovery through the real binary (mock SSE, an
EndTurn whose only text is a leading-brace JSON write call):
transcript shows the notice "prose-call recovery: executed the
write tool call the model wrote as plain text", the file lands on
disk with the exact content, and the follow-up request completed
the turn. The mock e2e suites cover the same path plus the
failure/ambiguity/off-switch arms.

Deviations from the plan, all recorded: (1) the plan named
compact/write.txt, which does not exist; write serves the one
write.txt to BOTH profiles (asserted by the profile test), so the
single prompt edit covers both. (2) The truncation cap is wired
inside Session::build and Session::switch_provider rather than at
the main.rs call sites: the same two lifecycle moments as the T18
redaction key, but enforced in the session so no construction path
can forget it. (3) A planned "lossy prose still nudges" test
asserted the true behavior instead: detect_text_tool_call never
parsed truncated JSON pre-T19 either, so lossy prose ends the turn
with no nudge, unchanged.

Honest limits: prose executions bypass the doom-loop fingerprint
guards (failing calls are bounded by the nudge cap, succeeding ones
by max_iterations); the read-paths set is in-memory only and starts
empty on --continue/--resume by design; read of a file via bash
(cat) does not arm the write check - only the read/edit/write tools
do.

## T20 acceptance - recorded result (no release)

2026-07-29, four commits on main over the T19 head (4d650d6):
P1 27707cd (/compact, fail-closed summary compaction), P2 3b578af
(unified context advisory with a resume-time trigger), P3 c4a3370
(prefix-stability invariant tests, both providers; no violation
found, so no fix rode along and the request-body goldens are
untouched), P4 (docs + this record). Every phase ran the full
check.sh gate (pty, foreground) green before its commit. Version
stays 0.7.0; T20 rides CHANGELOG Unreleased. Per the grounded
plan, T20 added NO caching: the Anthropic cache_control
breakpoints have existed since the initial commit.

Live keyless smoke against llama.cpp server-b10068 serving
Qwen3-4B-Instruct-2507 Q4_K_M (ctx 8192, --jinja), musl-static
release binary on the host, isolated XDG dirs, config: keyless
openai-compat base_url http://127.0.0.1:8080/v1, model qwen3-4b,
context_window 4096, max_tokens 512, compact profile. NO hosted or
keyed call anywhere.

(a) Advisory fires live on the NEW 80% arm (three verbose answers;
80% of 4096 = 3277, and remaining 601 >= max_tokens 512 proves the
old arm could not have fired here):

  [!] context: ~3495 of 4096 tokens used; /compact frees the window by summarizing the conversation, or start a new session

Exactly one advisory in the session (latch); the later
"context: ~3911 of 4096 tokens used" line is /status output.

(b) Quit, then --continue: the resume-time trigger fires at seed
load, BEFORE any turn, and a live /compact lands (6 messages -> 2):

  [!] resumed session: 6 messages, ~9423 tokens in / 1099 out
  [!] context: ~3911 of 4096 tokens used; /compact frees the window by summarizing the conversation, or start a new session
  >   [!] compacted: 6 message(s) summarized into 2; the next request rebuilds the provider's cached prefix (one-time cost)
  [!] context: no usage reported yet

(the last line is /status right after: the estimate reset.)

(c) Saved session file verified on disk after (b): 2 messages,
last_context_used null, first message role user with TWO text
blocks, block 0 beginning
"[conversation summary (compacted)]\nGoal: Explain how TCP
congestion control, DNS resolution, and TLS 1.3 handshakes work"
and block 1 the verbatim tail prompt ("Now explain in about 300
words how TLS 1.3 handshakes work. ..."); last message role
assistant. Qwen3-4B produced all five structured headings (Goal /
State / Decisions / Files / Next steps) on the first attempt.

(d) --continue again, post-compact: NO advisory at seed load (the
restored estimate is null by design), the replayed backscroll shows the
summary + tail, and a live turn answered from the summary
("The three topics explained earlier were TCP congestion control,
DNS resolution, and TLS 1.3 handshakes."). Honest note: AFTER that
turn completed, the turn-loop advisory fired again at ~3422 of
4096. That is correct behavior, not a bug: the latch re-arms on
compaction, and the verbatim tail (a 300-word answer) plus system,
tools, and a fresh 300-word reply genuinely re-crossed 80% of this
deliberately tiny window. The resume-time assertion the plan asked
for (no advisory at seed load post-compact) holds in the same
transcript.

Deviations and honest limits, all recorded: (1) a cancelled or
empty-summary attempt still adds the summary call's reported usage
to the session totals: the tokens were really spent, and the plan's
"usage kept cumulative" rule is applied to failures too. (2) The
UI transcript/backscroll is NOT rebuilt on /compact: the display
keeps showing what happened; only the wire history (and the saved
file) compact. (3) The advisory estimate remains the T3 one
round-trip-stale advisory value; both arms judge the previous
response's usage. (4) The smoke's served model id is /model.gguf
(llama.cpp single-model listing); the config's model name qwen3-4b
is accepted by the server regardless, as in prior smokes. (5) The
CLI /compact is replay-guarded like /clear and /models, so the
mock-provider /compact coverage lives in the test suites (the
tests/agent.rs T20 section), not in a --mock transcript.

Pre-existing flake surfaced by the P4 gate, NOT a T20 defect and
NOT fixed here (out of scope; left for the planning session): the
tui suite's headless_command_flow tests race their scripted key
pump against the driver thread. App::handle_key drops Enter while
busy is true, and the headless ScriptedEvents source pumps keys
with no delay, so under heavy machine load (the gate's parallel
container work; the llama server was also up during the first
run) the Enter ending one scripted line can land before the
previous turn's TurnComplete/PromptOpen folds busy back to false.
Observed both ways in P4 gate runs: one hang (driver blocked in
read_input forever while the render thread spun on the exhausted
script at 100% CPU; killed after 3h) and one merged-line assert
("/model sonnet-next" + "/clear" submitted as one line,
tests/tui.rs:1076). 120 isolated runs + 40 full-suite runs on an
idle machine reproduce neither; the T20 diff touches no ui/tui
file. The passing gate recorded above is a clean full rerun.

## v0.8.0 - close-out (release procedure delta)

What ships: T19 model floor (context-scaled head+tail truncation,
write read-first enforcement, binary-format nudge, prose tool-call
execution, eval tasks 8+9) and T20 context lifecycle (/compact,
unified two-arm context advisory with the resume-time trigger,
prefix-stability invariant tests), one CHANGELOG section covering
both - the two-milestones-together pattern from v0.5.0 through
v0.7.0.

Procedure deltas vs v0.7.0:

- **One of the pair was pushed before stage 1, the other AS stage-1
  step 1** (the v0.6.0 shape, not the v0.7.0 both-pushed-early
  shape): T19 was already on main at 4d650d6 (ci 30502421688 green);
  T20 (27707cd..623c534) was pushed as the explicit first step of
  the stage-1 prompt under the planning session's authorization,
  on-push ci run 30561457680 green (test 1m39s, release-gate 4m10s),
  main == origin == 623c534 verified before the prep commits.
- **Stage 1 keeps the v0.6.0/v0.7.0 EARLY stop**: version bump +
  dated CHANGELOG + records + full check.sh gate only; the
  four-target release.sh build, SHA256SUMS, and installer matrix
  stay in stage 2 (tag, build, private release, closing gate).
- **Still no tag, no push of the release-prep commits, no release**
  at stage 1; the visibility decision (repo stays PRIVATE) and the
  public-flip gate remain queued behind stage 2, unchanged.
- Pin-site note for the bump: this cycle leaves NO current-version
  hit in Cargo.lock at all (v0.7.0's equivalent was ureq-proto's own
  0.6.x version; no dependency sits at 0.7.0), so the six bumped
  pins are the complete set and the repo-wide grep after the bump
  comes back empty outside historical records.
- The pre-existing headless-TUI key-pump flake recorded in the T20
  acceptance above remains open going into this release; it is test
  infrastructure only and does not gate the ship (the stage-1 gate
  run below was a clean full pass).

## v0.8.0 release acceptance - recorded result

2026-07-30 (PDT), staged and published same day. Baseline: T19 was
already on main (4d650d6, ci 30502421688 green); T20 pushed as
stage-1 step 1 (4d650d6..623c534, ci run 30561457680 green: test
1m39s, release-gate 4m10s). Stage 1 = three prep commits (db79b01
bump at all six pin sites, 678c126 CHANGELOG dated 2026-07-30,
9ed4d37 RUNBOOK close-out delta + ROADMAP ship-vehicle rows), full
check.sh green, busybox --version printed 0.8.0.

Stage 2, in order, all green:

- Prep commits pushed 623c534..9ed4d37; on-push ci run 30563031243
  green (test 2m05s 16:47:13Z..16:49:18Z, release-gate 6m46s
  16:47:18Z..16:54:04Z) - this run exercised the version-skew
  release gate against the bump.
- Annotated tag v0.8.0 at 9ed4d37 ("temur v0.8.0 - model floor and
  context lifecycle (T19+T20)"), pushed (tag object 22029eb).
  Unsigned as always.
- Full release.sh (no SKIP_CHECK): check.sh both paths green, leak
  grep clean (operator patterns + generic shapes, files + history)
  first try, skew gate "OK: install.sh + README match version 0.8.0
  and all targets", 4/4 targets gated + version-asserted
  "temur 0.8.0" (i686 + x86_64 native, aarch64 + armv7 via qemu),
  SHA256SUMS self-verified, staged at /home/dev/dist/release/v0.8.0/.
  Installer matrix 6/6 (pass+corrupt+unlisted, host + busybox).
- Staged sha256s: 23d6a09d4a7a... aarch64, 54e7add33e3a... armv7,
  1c0100b584d6... i686, 8f717e54a3bb... x86_64 (full sums in the
  release's SHA256SUMS asset).
- Private release github.com/thekeoni1/Temur/releases/tag/v0.8.0
  created FROM INSIDE the repo worktree per the v0.7.0 procedure
  note (no not-a-git-repository rerun needed this time), title
  "temur v0.8.0 - model floor and context lifecycle (T19+T20)",
  notes = the CHANGELOG v0.8.0 section, 5 assets (4 binaries +
  SHA256SUMS), not draft; 404s while the repo is private, by
  design. Repo visibility PRIVATE confirmed via gh BEFORE creating
  the release.
- Closing gate: authenticated download of the x86_64 binary +
  SHA256SUMS into a scratch dir; sha256sum -c OK; the downloaded
  binary's independent sha256 (8f717e54a3bb25d89d373d416d3a14220a
  ddda65599c35c82a7bd8257b6bfebe) equals the staged one byte for
  byte.

Honest residuals: the headless-TUI key-pump flake (T20 acceptance
record above) stayed quiet through every stage-2 gate run; still
open as test infrastructure, candidate T21 rider. No other deltas
vs v0.7.0.

Open release items unchanged: the PUBLIC one-liner gate and the
hostname-blob-history decision stay queued behind the visibility
flip; ARM hardware smoke still pending hardware.

## T21 acceptance - recorded result (no release)

2026-07-30, four commits on main over the v0.8.0 head (121ec74):
P1 4dcbe3e (per-command bash approval: Ask arm, approver plumbing,
amended refusal, ScriptedSteps harness, probe seam, three new test
surfaces), P2 b187fae (init key-shaped mis-paste catch + doctor
approval hint), P3 5b9dd68 (headless key-pump flake fix, harness
only), P4 (docs + this record). Every phase ran the full check.sh
gate (pty, foreground) green before its commit; the container suite
list gained the new approval suite. Version stays 0.8.0; T21 rides
CHANGELOG Unreleased. NOT pushed: push waits for the planning
session's verification, per the standing rule.

Decision table as built (decide_sandbox, unit-pinned across all 12
rows incl. panicking-probe keyless rows with and without an
approver): keyless -> Plain (never probes); probe ok -> Sandboxed
(neither override nor approver ever preempts it); override on ->
Plain (silences the ask); approver installed -> Ask; else ->
Refuse. Ask at execute time: an already-set cancel token denies
without prompting; the approver gets the exact command string;
approve = one PLAIN spawn, never cached; deny = the fixed
APPROVAL_DENIED constant ("the user declined to run this command")
as a normal is_error tool_result, turn continues.

Live smoke 2026-07-30, keyless-local only (llama.cpp server-b10068
serving Qwen3-4B-Instruct-2507 Q4_K_M, ctx 8192, --jinja; musl
release binary; isolated XDG dirs under the session scratchpad;
every key file a placeholder string; NO hosted or keyed call
anywhere):

(a) Working sandbox never prompts: keyed profile (placeholder key,
guard = 1 file) on the WSL2 host where userns works; "echo
smoke-a-ran > smoke-a-marker.txt" via the bash tool ran SANDBOXED
with no approval prompt anywhere in the pty transcript, marker
written. Approval never preempts a working sandbox, live.

(b) Ask arm GENUINELY live, no fallback needed: i386/debian
container with --network host and a seccomp profile denying
unshare (SCMP_ACT_ERRNO/EPERM, archs x86_64+x86+x32); in-container
`unshare -U true` fails "Operation not permitted", so the probe
fails for real (the TEMUR_TEST_SANDBOX_UNAVAILABLE seam was NOT
needed for this arm). Plain REPL over the podman pty, keyed
profile, live model. First command approved with y:

  [?] bash approval needed: the key sandbox is unavailable on this host,
      so this command would run with NO key isolation:
        echo live-approved > /smoke/home/live-marker.txt
      run it? [y/N]   ✓ bash: echo live-approved > /smoke/home/live-marker.txt

marker written with "live-approved". Second command denied with n:
✗ bash, deny-marker.txt ABSENT, and the model adapted on the same
turn's next round ("The command ... was not executed, as the user
declined to run it."). Session continued to a clean exit.

(c) init mis-paste catch live (pty, openai template):
"sk-placeholder-0123456789abcdef" answered at the key file PATH
question printed the WARNING block (looks like key material, path
question, hidden-prompt-only, rotate), re-asked, and the re-asked
real path won. grep over the smoke's config/state/home trees finds
the pasted value in NO file; the config carries the good path; the
key file was created empty mode 600. Honest note: the pty's own
input echo shows the typed value in the terminal capture, which is
exactly the exposure the rotate warning is about.

(d) doctor amended arm live, in the same seccomp container
(genuine probe failure, --no-network):

  WARN: bash key sandbox: unavailable on this kernel (no unprivileged user namespaces): an interactive session will ask per-command approval before running bash unsandboxed; non-interactive runs refuse. Setting allow_bash_without_key_sandbox to true in config.json accepts running it unsandboxed without asking (the other tools stay guarded; see README.md, section "Untrusted hosts")

P3 proof: the racy multi-line headless test (the T20-recorded
flake site) now drives the readiness-gated ScriptedSteps source;
40 consecutive full tui-suite runs green on an idle machine, then
40 more with every CPU saturated by shell busy-loops, 80/80.
App::handle_key's busy-Enter drop is untouched. Why both recorded
failure modes are impossible by construction: a Line step's first
key is delivered only once busy is false, delivery and key
handling share the render thread, and nothing can set busy again
before that line's own Enter, so no Enter is ever dropped (no
hang) and no chars ever type into a busy session (no merged line).

Design calls and honest limits, recorded: (1) the probe seam
TEMUR_TEST_SANDBOX_UNAVAILABLE ships in the release binary; it is
one-way (can only force the RESTRICTIVE direction, never fake a
working sandbox) and exists for the e2e suites and locked-host
diagnosis; flagging for planning-session review. (2) The TUI
approval prompt truncates the DISPLAY of a very long command to at
most 8 input-area rows; the approver always receives, and the
plain REPL always prints, the full exact command. (3) While a TUI
approval prompt is open it consumes every key, including Ctrl+C
and Esc-as-interrupt; deny (n or Esc) first, then interrupt. An
interrupt requested BEFORE the ask (cancel token already set)
denies without prompting. (4) In the plain REPL the approver reads
the same stdin as the prompt loop, so a y/N answer typed early
(type-ahead) is consumed as the answer, like any terminal prompt.
(5) The piped non-interactive e2e observes the refusal via the
error-marked tool cell and the absent marker; the refusal WORDING
on the wire is pinned by the bash.rs unit test and the tools.rs
equality assertion instead (the plain REPL never prints tool error
bodies). (6) The smoke's served model id remains /model.gguf vs
config name qwen3-4b, accepted as in all prior smokes.

NEXT: planning-session verification of these four commits
(read-only), then the ship vehicle decision (likely v0.9.0).

## v0.9.0 - close-out (release procedure delta)

What ships: T21 alone (bash approval mode: the Ask arm in
decide_sandbox with interactive per-command approval when keys are
guarded and the sandbox is unavailable, plain-REPL and TUI approvers,
amended SANDBOX_REFUSAL; init key-shaped mis-paste catch; doctor
three-outcome hint; harness-only headless key-pump flake fix; README
"Untrusted hosts" + USAGE approval guide), one CHANGELOG section.
First single-milestone release since v0.5.0; the planning session
proposed v0.9.0 = T21 alone and the operator directed the ship.

Procedure deltas vs v0.8.0:

- **T21 pushed AS stage-1 step 1** under the planning session's
  authorization (the v0.6.0/v0.8.0 shape): 4dcbe3e..4e5690b onto
  121ec74, on-push ci run 30595569722 green (test 1m20s,
  release-gate 4m23s), main == origin == 4e5690b verified before the
  prep commits.
- **Stage 1 keeps the EARLY stop**: version bump + dated CHANGELOG +
  records + full check.sh gate only; the four-target release.sh
  build, SHA256SUMS, and installer matrix stay in stage 2 (tag,
  build, private release, closing gate).
- **Still no tag, no push of the release-prep commits, no release**
  at stage 1; the repo stays PRIVATE and the public-flip gate stays
  queued behind stage 2, unchanged.
- Pin-site note for the bump: the four-file map from the v0.8.0 bump
  (db79b01) was the complete set again (Cargo.toml, Cargo.lock temur
  entry, install.sh VERSION, five README pins); the repo-wide grep
  after the bump comes back empty outside historical records. New
  this cycle: the `untrusted` crate (a ring dependency) itself sits
  at version 0.9.0 in Cargo.lock, so a future grep for the CURRENT
  version must not blind-replace that entry; the temur package entry
  is the only lock pin.
- The container suite list in check.sh gained the T21 approval suite;
  the stage-1 gate run below was a clean full pass at 0.9.0 with the
  bare-container line reading "temur 0.9.0".

## v0.9.0 acceptance - recorded result (SHIPPED, private)

2026-07-30 (local PDT; CI timestamps are Z). v0.9.0 ships T21 alone
(bash approval mode + untrusted-host riders), per the two-stage
procedure. Everything below ran on the private repo only.

- Stage-1 recap: T21 pushed 121ec74..4e5690b under planning-session
  authorization, on-push ci run 30595569722 green (test 1m20s,
  release-gate 4m23s); three LOCAL prep commits 86b31f3 (bump
  0.8.0 -> 0.9.0, four-file map per db79b01) + 6e0b14f (CHANGELOG
  "## v0.9.0 - 2026-07-30") + bab70b9 (RUNBOOK close-out delta +
  ROADMAP ship-vehicle row); full check.sh green at 0.9.0.
- Stage 2 prep push 4e5690b..bab70b9; on-push ci run 30601981066
  green (test 1m58s 03:35:58Z..03:37:56Z, release-gate 6m51s
  03:35:58Z..03:42:49Z) - the version-skew run against the bump.
- Annotated tag v0.9.0 at bab70b9 ("temur v0.9.0 - bash approval
  mode (T21)"), pushed (tag object c65049d). Unsigned as always.
- Full release.sh (no SKIP_CHECK): check.sh both paths green
  (bare-container line "temur 0.9.0"), leak grep clean (operator
  patterns + generic shapes, files + history) first try, skew gate
  "OK: install.sh + README match version 0.9.0 and all targets",
  4/4 targets gated + version-asserted "temur 0.9.0" (i686 + x86_64
  native, aarch64 + armv7 via qemu), SHA256SUMS self-verified,
  staged at /home/dev/dist/release/v0.9.0/. Installer matrix 6/6
  (pass+corrupt+unlisted, host + busybox).
- Staged sha256s: 8394bd0bd442... aarch64, d52bb8bf6de2... armv7,
  344464a4935f... i686, 9c118a62754d... x86_64 (full sums in the
  release's SHA256SUMS asset).
- Private release github.com/thekeoni1/Temur/releases/tag/v0.9.0
  created FROM INSIDE the repo worktree per the v0.7.0 procedure
  note, first try, title "temur v0.9.0 - bash approval mode (T21)",
  notes = the CHANGELOG v0.9.0 section, 5 assets (4 binaries +
  SHA256SUMS), not draft; 404s while the repo is private, by
  design. Repo visibility PRIVATE confirmed via gh BEFORE creating
  the release and re-confirmed after.
- Closing gate: authenticated download of the x86_64 binary +
  SHA256SUMS into a scratch dir; sha256sum -c OK; the downloaded
  binary's independent sha256 (9c118a62754d89bc3d3a860888c5e32872
  7dca7b4bda99e91bec430f53265651) equals the staged one byte for
  byte (cmp clean).

Honest residuals: none new this cycle; the T21 one-way probe seam
(TEMUR_TEST_SANDBOX_UNAVAILABLE, reviewed low-risk) ships in the
release binaries as recorded in the T21 acceptance. The headless-TUI
key-pump flake is FIXED as of T21 P3 (harness only, 80/80 proof) and
stayed quiet through every stage-2 gate run.

Open release items unchanged: the PUBLIC one-liner gate and the
hostname-blob-history decision stay queued behind the visibility
flip; ARM hardware smoke still pending hardware.

## T22 - keyless /props probe (T15 amendment extension record)

What changed versus T15. The T15 keyless-GET amendment allowed init
and doctor exactly ONE network request: list_models_keyless, an
unauthenticated GET of {base}/models taking only a base URL. T22
extends that contract, deliberately and with the same shape, to
exactly TWO requests:

- GET {base}/models (list_models_keyless, unchanged), and
- GET {root}/props (probe_props_context, src/provider/mod.rs), where
  root is the base URL with an SDK-conventional trailing /v1
  stripped: llama.cpp serves /props at the server ROOT. The response
  field default_generation_settings.n_ctx is the server's actual
  context allocation (its -c flag), the true local limit.

Both requests are made only for KEYLESS openai-compat profiles,
never under --no-network, and both are incapable of auth by
construction: each function takes just a base URL and a timeout, so
it cannot attach an auth header or touch a key file even in
principle. Same global timeout (KEYLESS_LISTING_TIMEOUT_SECS, 3s).
The probe is additionally fail-silent: ANY problem (refused, 404,
unparseable body) is None, not an error, because non-llama.cpp
servers answering nothing useful at /props is normal. The provider
e2e test asserts the /props request head carries no authorization,
x-api-key, or bearer material, the same assertion the T15 listing
test makes. No other surface calls either function; list_models_live
(the in-session /models command) remains the only authenticated
listing path and is never called by init or doctor.

## T22 acceptance - recorded result (no release)

2026-07-31, four commits on main over the v0.9.0 baseline (cc28ae4):
P1 b8ced6e (keyless /props probe + doctor context checks + the
amendment extension record above), P2 a17eeb1 (init auto-fill + the
anthropic template's baked context_window 200000), P3 10fd849
(/models context enrichment on the anthropic wire), P4 (docs + this
record). Every phase ran the full check.sh gate (pty, foreground)
green. Version stays 0.9.0; T22 rides CHANGELOG Unreleased. One
harness incident, no code cause: the first P1 gate run hung ~11h in
the container TUI pty smoke step and was killed; the clean re-run
passed end to end, and every later gate run passed first try.

Security posture: the keyless-GET amendment now covers exactly TWO
requests (record above). The anthropic template's context_window
200000 is KNOWLEDGE-BASED, pending the operator's live confirmation
via /models on a real key (the P3 hint/warning notices make any drift
visible); the P2/P3 anthropic-side behavior is mock/fixture-tested
only, no live Anthropic call was made from the build session.

The T22-planned init-closing autosave line was found ALREADY SHIPPED
by T16 P4 (aac3852); it was verified live in this smoke instead of
being duplicated.

Live smoke (Qwen3-1.7B-Q4_K_M via serve.sh with CTX=6144, a value
deliberately distinct from the baked 8192; keyless, isolated XDG
dirs, gnu-debug binary; all first-attempt green, transcripts
verbatim):

(a) init with the server UP auto-filled the real allocation and named
the source, and (d) the closing autosave line printed:

    Model (number or id) [/model.gguf]: Detected a context allocation of 6144 tokens from the server (llama.cpp
    /props, n_ctx); writing "context_window": 6144.
    ...
    Next: start your local server (see docs/OFFLINE.md), run temur doctor
    to check the setup, then temur to start.
    Conversations are saved automatically per working directory; temur --continue
    resumes the last one.

with the written config carrying "context_window": 6144.

(b) doctor with the value hand-edited to 16384 WARNed naming both
values and the consequence direction, then PASSed once corrected:

    WARN: context_window 16384 is larger than the server context allocation (n_ctx 6144) at http://127.0.0.1:8080/v1: the context advisory fires too late and requests can fail at the real limit
    doctor: 7 pass, 1 warn, 0 fail

    PASS: context_window 6144 matches the server context allocation (n_ctx 6144) at http://127.0.0.1:8080/v1
    doctor: 8 pass, 0 warn, 0 fail

and with the value REMOVED, the WARN suggested the exact line:

    WARN: no context_window configured; the server at http://127.0.0.1:8080/v1 allocates n_ctx 6144: add "context_window": 6144 to the profile

(c) doctor --no-network with the value set printed no context line at
all (SKIP lines only); with the value unset it printed exactly the
offline NOTE:

    NOTE: no context_window configured: the context usage advisory and context-scaled tool-output caps are off for this profile

and against a 404-everything non-llama.cpp endpoint (python
http.server) with the value set, the context checks were silent, the
only new line being the pre-existing T15 model-check NOTE (HTTP 404).

Honest residuals: Ollama context detection (/api/show) is deliberately
not built; OFFLINE.md says so and it stays a possible future rider.
The anthropic 200000 confirmation is the operator follow-up above.

## v0.10.0 - close-out (release procedure delta)

What ships: T22 alone (context-window detection + discoverability:
the keyless llama.cpp /props probe and doctor context checks with the
keyless-GET amendment extended to two requests, init context_window
auto-fill and the anthropic template's baked 200000, /models
max_input_tokens enrichment on the anthropic wire), plus the two
planning-approved prose riders (addendum-2 docs claims audit,
P5-follow-up em-dash sweep + AI-agent/bring-your-own-model scope
wording), one CHANGELOG section. Second single-milestone release in a
row.

Procedure deltas vs v0.9.0:

- **T22 pushed AS stage-1 step 1** under the planning session's
  authorization (the standing shape): b8ced6e..9e390e0 onto cc28ae4
  (six commits: four phases + two prose riders), on-push ci run
  30649402355, main == origin == 9e390e0 verified before the prep
  commits. Job timings recorded in the stage-1 report.
- **Stage 1 keeps the EARLY stop**: version bump + dated CHANGELOG +
  records + full check.sh gate only; the four-target release.sh
  build, SHA256SUMS, and installer matrix stay in stage 2 (tag,
  build, private release, closing gate).
- **Still no tag, no push of the release-prep commits, no release**
  at stage 1; the repo stays PRIVATE and the public-flip gate stays
  queued behind stage 2, unchanged.
- Pin-site note for the bump: the four-file map from the v0.9.0 bump
  (86b31f3) was the complete set again (Cargo.toml, Cargo.lock temur
  entry, install.sh VERSION, five README pins); the repo-wide grep
  after the bump comes back empty outside historical records. The
  0.9.0 leftover in Cargo.lock is the untrusted crate's own version
  (this cycle's heck/ureq-proto equivalent), not a temur pin.
- Wording note: the release title should reflect the T22 scope, e.g.
  "temur v0.10.0 - context-window detection (T22)"; stage 2 decides
  the exact string.

## v0.10.0 acceptance - recorded result (SHIPPED, private)

2026-07-31 (local PDT; CI timestamps are Z and cross into 2026-08-01).
v0.10.0 ships T22 alone (context-window detection + discoverability,
plus the two planning-approved prose riders), per the two-stage
procedure. Everything below ran on the private repo only.

- Stage-1 recap: T22 pushed cc28ae4..9e390e0 under planning-session
  authorization, on-push ci run 30649402355 green (test 1m35s,
  release-gate 5m35s); three LOCAL prep commits b9bb443 (bump
  0.9.0 -> 0.10.0, four-file map per 86b31f3) + 2cf4909 (CHANGELOG
  "## v0.10.0 - 2026-07-31") + 45ebaee (RUNBOOK close-out delta +
  ROADMAP ship-vehicle row); full check.sh green at 0.10.0.
- Stage 2 prep push 9e390e0..45ebaee; on-push ci run 30681425471
  green (test 2m25s 03:09:13Z..03:11:38Z, release-gate 7m49s
  03:09:07Z..03:16:56Z) - the version-skew run against the bump.
- Annotated tag v0.10.0 at 45ebaee ("temur v0.10.0 - context
  detection (T22)"), message kept to one short line deliberately
  after the v0.9.0 truncation lesson, verified verbatim via
  git tag -n1 before the push; pushed (tag object 6911606).
  Unsigned as always. The close-out's suggested wording said
  "context-window detection"; stage 2 fixed the exact string as
  "context detection (T22)" in the ship prompt.
- Full release.sh (no SKIP_CHECK): check.sh both paths green
  (bare-container line "temur 0.10.0"), leak grep clean (operator
  patterns + generic shapes, files + history) first try, skew gate
  "OK: install.sh + README match version 0.10.0 and all targets",
  4/4 targets gated + version-asserted "temur 0.10.0" (i686 + x86_64
  native, aarch64 + armv7 via qemu), SHA256SUMS self-verified,
  staged at /home/dev/dist/release/v0.10.0/. The container TUI pty
  smoke passed FIRST TRY in this run (no rerun needed; the stage-1
  gate had needed two reruns for the known flake, see below).
  Installer matrix 6/6 (pass+corrupt+unlisted, host + busybox).
- Staged sha256s: f41d8ae7d275... aarch64, 3e45111a5e7d... armv7,
  d642393f9074... i686, 57bdc0e623e9... x86_64 (full sums in the
  release's SHA256SUMS asset).
- Private release github.com/thekeoni1/Temur/releases/tag/v0.10.0
  created FROM INSIDE the repo worktree per the v0.7.0 procedure
  note, first try, title "temur v0.10.0 - context detection (T22)",
  notes = the CHANGELOG v0.10.0 section, 5 assets (4 binaries +
  SHA256SUMS), not draft; 404s while the repo is private, by
  design. Repo visibility PRIVATE confirmed via gh BEFORE creating
  the release and re-confirmed after.
- Closing gate: authenticated download of the x86_64 binary +
  SHA256SUMS into a scratch dir; sha256sum -c OK; downloaded
  SHA256SUMS byte-identical to the staged file (cmp clean); the
  downloaded binary's independent sha256 (57bdc0e623e9bd98bf950
  58c8c4bc1db168ec515e056295e22d982c8bd4220b2) equals the staged
  one byte for byte (cmp clean).

Honest residuals: the check.sh container TUI pty smoke flake
(scripted keys dropped while the busy latch is set; the T21 P3
readiness fix covers the in-repo harness, not check.sh's podman pty
path) hung TWO stage-1 gate runs this cycle before a clean third run,
then stayed quiet through every stage-2 gate; rider candidate stays
open: readiness-gate or timeout+retry for that step in check.sh. The
anthropic template's baked context_window 200000 remains
knowledge-based until the operator's live /models confirmation
(rides T13 hosted verification, front of queue).

Open release items unchanged: the PUBLIC one-liner gate and the
hostname-blob-history decision stay queued behind the visibility
flip; ARM hardware smoke still pending hardware.

## v0.11.0 - close-out (release procedure delta)

What ships: T23 alone (launch-readiness documentation pass: root
tidy, README rebuild + USAGE reference merge, milestone codes out of
user-facing lead lines, the "How this was built" section, and
scripts/bump_version.sh), plus the operator-approved rider (the
CLAUDE.md preface exactly as drafted in P4, and the README caps
polish dropping the last two ALL-CAPS stress words). Prose, layout,
and one POSIX helper script; zero Rust and zero gate-script changes,
the first release with no behavior delta at all.

Procedure deltas vs v0.10.0:

- **T23 pushed AS stage-1 step 1** under the planning session's
  authorization: a33bd6e..80b0dc3 onto b6d41ed (seven commits: six
  phases + the rider), on-push ci run 30704288792 green (test 59s,
  release-gate 4m56s), main == origin == 80b0dc3 verified before the
  prep commits.
- **The version bump used scripts/bump_version.sh for the first real
  time** (its scratch-branch run under the T23 record was the
  rehearsal): the printed diff touched exactly the four-file map and
  nothing else, and the post-bump repo-wide grep found 0.10.0 only in
  CHANGELOG/ROADMAP/RUNBOOK historical records. The helper stays
  advisory; release.sh gate 3 remains the skew authority.
- Stage 1 keeps the early stop: bump + dated CHANGELOG + records +
  full check.sh gate only; tag, four-target build, SHA256SUMS,
  private release, and the closing gate stay in stage 2. No tag, no
  push of the prep commits, no release; the repo stays PRIVATE.

## T23 acceptance - recorded result (no release)

2026-07-31, six commits on main over the v0.10.0 baseline (b6d41ed),
prose and layout only, no Rust and no gate-script change: P1 a33bd6e
(root tidy: the setup and v1-plan documents to docs/, live
references updated), P2 9474ebb (README rebuilt 533 -> 237 lines,
deep reference merged into docs/USAGE.md 523 -> 854 lines), P3
5406bcb (milestone codes out of user-facing lead lines), P4 f6dff2a
(README "How this was built"; CLAUDE.md deliberately untouched, see
residuals), P5 377a0cf (scripts/bump_version.sh) plus the close-out
commit carrying this record. A baseline check.sh gate ran green at
b6d41ed before any edit, and every phase ran the full check.sh gate
green (pty via script(1), launched as a background task per the
accepted v0.10.0 deviation); the known container TUI pty smoke flake
did not appear once this cycle. Version stays 0.10.0; T23 rides
CHANGELOG Unreleased and ships as v0.11.0.

Hard constraints verified: the compiled-string headings (README
"## Configure", "## Untrusted hosts", docs/OFFLINE.md "## Recommended
small models") survive; the five tag-pinned install lines in README
are byte-identical (grep -Fx against the pre-restructure file, and
release.sh gate 3 logic re-ran green inside every check.sh run); the
tests/cli.rs pointer assertions are untouched and green in all
container suites.

bump_version.sh scratch-branch test (branch t23-bump-test, created at
377a0cf, reverted and deleted after): all three refusal paths
exercised (tag-shaped version exit 2, unchanged version exit 1, dirty
tree exit 1), then a real `bump_version.sh 0.11.0` run produced
exactly the four-file diff (Cargo.toml version, Cargo.lock temur
entry, scripts/install.sh VERSION=0.11.0, and all five README tag-pin
lines flipped to v0.11.0, zero stragglers reported) and committed
nothing. The working tree was verified clean after the revert, main
untouched at version 0.10.0.

Sweeps: git diff origin/main..HEAD added lines carry ZERO em dashes;
the only bare SETUP.md references left repo-wide are two CHANGELOG
history lines (kept as written); every relative markdown link in
README.md and docs/ resolves (scripted check, 7 files, 0 broken).

Honest residuals: the CLAUDE.md preface (framing it as the checked-in
AI-builder instruction set) is DRAFTED but uncommitted, because the
plan requires the operator to see the full file in session and sign
off, and the operator was not available during the build run; it is
the one open T23 item. The README landed at 237 lines against the
~180 target: the byte-identical install block, the nine-row eval
table, and the honesty material were kept whole rather than cut to
the number. The three README badges 404 while the repo is private
(expected; they resolve at the public flip). The P3 Cargo.toml
comment reword covered five comment lines, not just the two the plan
named; the three extras carried the same kind of bare milestone code
and got the same one-word treatment.

## v0.11.0 acceptance - recorded result (SHIPPED, private)

2026-08-01, stage 2 all green, ships T23 launch-readiness docs plus
two riders. Tag lands on the stage-2 rider head, not on the stage-1
prep head, per the stage-2 prompt's step 0.

- Stage-2 rider e919600 "clear stray executable bits (drvfs
  artifact)": 41 tracked files normalized 100755 -> 100644
  (.gitignore, Cargo.lock, seven src/*.rs, ten prompts, twenty
  fixtures, live_conformance.rs, three TUI files), diff mode-only
  with 0 insertions and 0 deletions, every scripts/*.sh verified
  still 755; full check.sh green before commit.
- Push 80b0dc3..e919600 (the three stage-1 prep commits + the
  rider); on-push ci run 30707441331 green (test 1m59s
  16:07:36Z..16:09:35Z, release-gate 7m30s 16:07:43Z..16:15:13Z,
  the version-skew run); main == origin == e919600 verified.
- Annotated tag v0.11.0 at e919600, message exactly "temur v0.11.0 -
  launch-readiness docs (T23)" (one short line per the v0.9.0
  truncation lesson), verified verbatim via git tag -n1 BEFORE the
  push; tag object e6a4aca, pushed and verified via ls-remote.
  Unsigned as always.
- Full release.sh, no SKIP_CHECK, green FIRST TRY (the container TUI
  pty smoke stayed quiet the whole cycle, zero reruns): inner
  check.sh ALL CHECKS PASSED, leak grep clean (operator patterns +
  generic shapes, files + history), skew gate "OK: install.sh +
  README match version 0.11.0 and all targets", 4/4 targets gated
  and version-asserted "temur 0.11.0" (i686 + x86_64 native,
  aarch64 + armv7 qemu), SHA256SUMS self-verified (4/4 OK), staged
  at /home/dev/dist/release/v0.11.0/.
- Staged sha256s: 137e581539f1... aarch64, ffb2c9eeef80... armv7,
  178b4a2a4e1d... i686, b31be50da303... x86_64 (full sums in the
  release's SHA256SUMS asset).
- Private release github.com/thekeoni1/Temur/releases/tag/v0.11.0
  created from inside the repo worktree with absolute asset paths,
  title per tag, notes = the CHANGELOG v0.11.0 section, 5 assets
  (4 binaries + SHA256SUMS), not draft; repo isPrivate true
  confirmed via gh BEFORE creating the release and again after.
- Closing gate: authenticated download of SHA256SUMS + the x86_64
  binary; sha256sum -c OK; downloaded SHA256SUMS byte-identical to
  staged (cmp clean); downloaded x86_64 sha
  (b31be50da303bcea1664c0b551ffdcb6321707499b509fb050503c329a24cf66)
  equals the staged artifact byte for byte (cmp clean).
- Installer matrix 6/6 (pass + corrupt + unlisted, GNU host and
  busybox container).

Honest residuals: none new this stage. Still open and unchanged: ARM
hardware smoke pending hardware; the PUBLIC one-liner gate, the
hostname-blob-history decision, and the demo GIF recording stay
queued behind the visibility flip; T13 hosted verification (with the
anthropic context_window 200000 live /models confirmation) is next in
the queue.

## T13 acceptance - recorded result (no release)

2026-08-03 to 2026-08-05. Live verification of the openai-compat
provider against real hosted endpoints, plus the Anthropic path,
unparked once keys existed. Two-session protocol throughout: the
operator typed every live command in their own terminal, the build
session never saw key material, and every transcript was skimmed
before it was pasted back. Preserved evidence lives outside the repo
at /home/dev/t13-live: the operator checklist with a RESULT block per
leg, the corrupt session that proved finding 10
(evidence/finding10-dangling-tool-use-session.json), and the two curl
captures that settled finding 12 (evidence/f12-stream.txt and
f12-nostream.txt, opaque signature blobs, no credentials).

Provenance note for findings 1 to 8: the original P2 (2026-08-03) and
hosted-legs (2026-08-05) reports arrived as terminal-garbled pastes.
The statements recorded here are the planning session's verified
record, with every code claim confirmed in-tree at verification time
and live values taken from the operator transcripts. Findings 9 to 12
are the build session's own, from the code it changed.

Thirteen findings, with dispositions.

- **Finding 1 (P2). Anthropic template context_window under-reports
  5x.** The anthropic init template baked context_window 200000 into
  all four profiles via the single constant ANTHROPIC_CONTEXT_WINDOW
  (then src/init.rs:90), used by both the wizard row and --add,
  pinned in two goldens, recipe repeated 4x in docs/USAGE.md. The
  live API reported max_input_tokens 1000000 for claude-sonnet-5, so
  a fresh profile started at roughly a fifth of the real window.
  CHANGELOG and RUNBOOK had labeled the 200000 knowledge-based
  pending live confirmation; the confirmation arrived and
  contradicted it. DISPOSITION: fixed inside T13 as P2.5 (178576a), a
  per-model table: claude-sonnet-5, claude-opus-5, claude-fable-5 =
  1000000; claude-haiku-4-5 = 200000, measured on
  claude-haiku-4-5-20251001 (the bare alias is absent from
  /v1/models, so /models can never judge a haiku profile; that blind
  spot is its own roadmap item). Error direction recorded:
  under-reporting fires the usage advisory early, which is safe; a
  blanket 1000000 would have overstated haiku past its real limit and
  failed requests; the per-model table avoids the dangerous
  direction.
- **Finding 2 (P2). Turn footers relabel retroactively.**
  Cell::TurnTail carries no model field; src/ui/tui/view.rs:192
  formats the footer from app.model at draw time, so after /model
  hops the scrollback shows whichever model is active now on every
  past turn. Model switching itself is correct. Cheap fix: carry the
  model in the cell at push time. DISPOSITION: queued (roadmap,
  footer relabel).
- **Finding 3 (P2). The model refuses before the guards can fire.**
  Asked to read a credential-looking path, claude-sonnet-5 refused on
  its own judgment before emitting any tool call, so the naive
  key-isolation prompt tests the model layer, not the product layer,
  and is inconclusive as a guard test. That is real defense in depth,
  but the docs must say it honestly instead of implying the obvious
  prompt proves the guards. The mechanism itself was then tested with
  a harmless 55 byte decoy file registered as a profile key path: the
  read tool was denied with the key isolation message, and sandboxed
  bash saw 0 bytes for the file (the /dev/null bind mask,
  namespace-local), while the file stayed intact outside the
  namespace. DISPOSITION: docs-honesty item, landed in P4 (USAGE key
  isolation note pointing at this record).
- **Finding 4 (P2). Stale installed binary, no skew warning.** The
  installed ~/.local/bin/temur was 0.5.0, four minor versions behind
  the tree; the operator's first three runs exercised the old binary
  and produced old wording, an old doctor, and two false alarms
  before a version assert was added to the checklist. The product
  gives no signal that the running binary is stale. DISPOSITION:
  queued as a feature candidate (version-skew warning).
- **Finding 5 (hosted legs). OpenAI template default absent from the
  live listing.** The openai template's default model, gpt-4o-mini,
  was not among the 11 ids the live account listing returned, so init
  --add openai wrote a profile that could not complete a single call.
  DISPOSITION: fixed inside T13 in the P3.5 template repair
  (6ea78d4); the template now bakes gpt-4o, which passed live.
- **Finding 6 (hosted legs). Hosted templates baked no max_tokens,**
  so openai, gemini, and xai profiles inherited the Anthropic-sized
  global DEFAULT_MAX_TOKENS of 32000 (src/config.rs:9). That exceeds
  gpt-4o's 16384 completion cap, so the first OpenAI turn returned
  400. DISPOSITION: fixed inside T13 in P3.5 (6ea78d4): the openai
  template bakes max_tokens 16384 via the compat_max_tokens lookup;
  gemini bakes none, because Gemini accepted 32000 live.
- **Finding 7 (hosted legs). The gpt-5 family rejects max_tokens**
  and requires max_completion_tokens; our request encoding always
  sends max_tokens. Combined with finding 5 at capture time, every
  current OpenAI model was unreachable from a fresh profile: the
  gpt-4 era ids that accept max_tokens were largely gone from the
  listing, and the gpt-5 ids that remained refused the parameter.
  This is a request encoding change, not a config value.
  DISPOSITION: queued (roadmap, max_completion_tokens support; until
  it lands, gpt-5 era ids stay unreachable and the docs say so).
- **Finding 8 (hosted legs). Gemini template default retired, and
  every listed id is prefixed.** The template's default,
  gemini-2.5-flash, returned 404 "no longer available to new users"
  in Google's own words, and all 59 ids in the live listing carry a
  models/ prefix. DISPOSITION: fixed inside T13 in P3.5 (6ea78d4):
  the template now bakes bare gemini-3.6-flash, which R2 and R2''
  verified reaches the model. Ruling recorded for the docs: the bare
  id is kept deliberately, and appearing in the listing is no
  guarantee an id is usable, since models/gemini-2.5-flash is listed
  and 404s.
- **Finding 9 (hosted legs). Array-wrapped error bodies parse to
  nothing.** Google wraps the OpenAI error envelope in a
  one-element JSON array, which the object-only parser dropped to
  defaults: a live 404 printed "api error (HTTP 404) api_error:" with
  no message at all, hiding the one sentence that explained the
  failure. DISPOSITION: fixed inside T13 in P3.5 (b52ff5e).
  ErrorPayload accepts both shapes at both parse sites. Variant order
  is load-bearing and commented as such: serde builds a struct from a
  sequence positionally, so an object-first untagged enum silently
  reproduces the bug, which it did once during implementation. The
  label also falls back to "status" when a body carries no "type" and
  a numeric "code", which is exactly the captured Gemini shape.
- **Finding 10 (hosted legs). Assembled tool calls were discarded in
  silence.** Gemini's streaming response reports finish_reason "stop"
  while attaching real tool calls; its non-streaming response reports
  "tool_calls" for the identical request, pinned by curl. temur
  streams. The agent loop dispatches only on ToolUse and the
  prose-recovery fallback is guarded by "no ToolUse block present",
  so a well-formed write call fell past every recovery path: no tool
  ran, no file appeared, nothing printed, and the saved session was
  left holding a tool_use with no tool_result. Reproduced on two
  models and two tools. DISPOSITION: fixed inside T13 in P3.5
  (b52ff5e), with rider 3bf706b. A response that assembled tool calls
  means tool use regardless of what finish_reason says or fails to
  say, generalizing the older absent-finish_reason quirk from
  "absent" to "absent or wrong". Refusal is the one exception
  (rider): a filtered completion must not dispatch side-effectful
  calls, and unlike finding 10 the refusal path is visible, discards,
  never auto-retries, and breaks without pushing the assistant turn,
  so it cannot leave a dangling tool_use either. finish_reason
  "length" still surfaces truncation, and now does so even when calls
  were assembled, the truncation riding in stop_details so it
  survives the override.
- **Finding 11 (hosted legs). Thinking tokens are not accounted.**
  Gemini does not report them separately in the usage it returns, so
  /status understates session spend on that provider: the total is a
  floor presented as a total. DISPOSITION: queued (roadmap, usage
  accounting); the docs name the caveat in the meantime.
- **Finding 12 (P3R, and only reachable because finding 10 was
  fixed).** With calls finally dispatching, the Gemini leg got one
  request further and died on the next one: HTTP 400
  INVALID_ARGUMENT, "Function call is missing a thought_signature in
  functionCall parts ... position 2". Single-shot tool calling
  worked; the agent loop broke on its first round trip, which is the
  shape that matters. The operator settled the decisive question by
  curl in both wire modes: Google does hand us the signature, at
  tool_calls[].extra_content.google.thought_signature, streaming and
  non-streaming alike, and our ToolCallDelta had no such field, so
  serde dropped it on the way in and there was nothing left to echo
  on the way out. DISPOSITION: fixed inside T13 as P3.6 (efe1e5b)
  with rider 8605e14. The neutral ContentBlock::ToolUse gains one
  optional opaque field, provider_state, documented against the
  ContentBlock::Thinking.signature precedent it copies; openai-compat
  fills it from extra_content and re-emits it verbatim; the anthropic
  converter drops it in both directions, exactly as openai-compat
  drops Anthropic thinking signatures, so a session that switched
  providers cannot leak one wire's opaque state into the other's
  request. Absent is the common case and costs nothing:
  skip_serializing_if keeps the field out of the JSON entirely, so
  request goldens and session files are byte-identical wherever it
  does not apply.

- **Finding 13 (P4 gate). The TUI busy-loops when stdin is not a
  TTY.** Found by the P4 gate hanging twice at the container TUI pty
  smoke, and worth separating from the harness flake it was filed as
  for three release cycles: the container's TUI came up correctly and
  rendered its prompt ("# new session", "ask anything"), the smoke's
  scripted input was never consumed, and no turn ever ran, but the
  process did not sit idle waiting. It emitted roughly 1.6 KB/s of
  redraw output at about 7% CPU for the entire 2.5 hour stall,
  measured live (2662252 bytes at T0, 2670469 five seconds later) and
  totalling 2.6 MB of ANSI redraws for one static screen. podman's own
  warning names the condition: "The input device is not a TTY".
  Whether the spin is reachable outside this harness is NOT
  established, and deliberately was not investigated mid-milestone.
  Rider 2 closed part (b) and, on a reproduction of the same shape
  (the container TUI left redrawing with no alt-screen leave),
  measured the stall instead of inferring it: the output is a steady
  ten redraws per second rather than a busy loop, it is byte-for-byte
  unchanged when stdin is held open past the turn, so pipe EOF is not
  the trigger, and what strands the TUI is the smoke's own blind
  timing, since container startup measured between 1.8 and 3.0
  seconds against a one second sleep while the mock turn takes 0.2
  seconds, so a slow start lands the scripted "exit" Enter inside the
  running turn where the TUI ignores Enter by design.
  DISPOSITION: queued in two parts (roadmap): (a) product, the TUI
  should block on its event source or refuse non-TTY stdin with an
  error pointing at one-shot `-p`; (b) harness, check.sh needs a
  readiness gate or timeout on the pty smokes so a hang fails in
  minutes with a diagnosis rather than sitting for hours.

Live verification results, per provider:

- **Anthropic**: verified 2026-08-03 and 2026-08-04. Four-profile
  template, doctor with the sandbox PASS gate, one agentic turn with
  autosave, profile hops, both key-isolation arms, and the per-model
  max_input_tokens capture that produced finding 1's table.
- **OpenAI**: verified 2026-08-05 on gpt-4o. The write-tool turn
  succeeded first try (17 bytes, correct content, session autosaved,
  no key material in either artifact) once findings 5 and 6 were
  worked around by hand; both are now fixed in the template. The
  regression leg after the finding 10 fix passed unchanged, which was
  its purpose: the override sits in conversion code the OpenAI path
  shares.
- **Gemini**: verified 2026-08-05 on the P3.6 binary, after two
  failed attempts that produced findings 8, 10, and 12. The final run
  is a full pass of the whole loop, not just the first response:
  three tool calls (glob, write, read) across four requests, every
  round trip carrying the signature back, no 400, final assistant
  text, and the file on disk with the right single line. The saved
  session holds 3 tool_use and 3 tool_result, each paired, and all
  three signatures preserved (2460, 376, and 176 chars).
- **xAI**: not verified. No key was available; the template is
  written to the published spec and the docs say so.

Gate results: full scripts/check.sh green at every code phase (P1,
P2.5, P3.5, the P3.5 rider, and P3.6). The musl TUI pty smoke hung
once during the P3.6 rider gate, ten minutes of silence with the
container still up; recovery was to kill the run, podman kill the
stuck container, confirm no remnants, and rerun clean, which passed.

P4's own gate never went green in this environment, and that is
recorded here rather than smoothed over. Two consecutive runs on the
P4 commit hung at the gnu-debug container TUI pty smoke (the second
for 2.5 hours before it was stopped), which is finding 13 above. Both
runs passed everything up to that step: all fifteen test suites, both
mock REPLs, and the host pty smoke; neither reached the musl
acceptance path. The planning session accepted P4 on the evidence
rather than ordering a third identical rerun: P4 is docs-only, the
binary it gates is byte-identical to the one that had just taken a
full green gate at 8605e14, and everything but the one hanging step
was green twice. check.sh was not modified to work around it.

Honest residuals:

- Four findings ship unfixed by deliberate ruling: 2, 4, 7, and 11,
  all queued on the roadmap with the docs naming the two that a user
  can actually hit (gpt-5 era ids unreachable, Gemini spend
  understated).
- xAI remains unverified, and no amount of care in the template
  substitutes for one live call.
- The R2 session landing from the finding 12 failure was overwritten
  before it was captured: sessions are one file per working
  directory, and the OpenAI regression leg ran in the same directory
  next. Accepted rather than reproduced, since the failure was a
  provider error and the landing policy has its own tests.
- The Gemini template default is a concrete pinned id, which is what
  retired under us once already. It is kept deliberately: it reached
  the model live, and listing membership is not a usability
  guarantee.
- One cosmetic, unfiled beyond the roadmap queue: the /models listing
  rendered two ids on one line in the operator's terminal, and a
  refused turn that had already streamed a tool call leaves its tool
  cell open (pre-existing on the refusal path, reachable again now
  that Refusal is excluded from the dispatch override).

## v0.12.0 - close-out (release procedure delta)

What ships: T13 alone (hosted-provider verification: the openai-compat
provider run against the real OpenAI and Gemini endpoints, with the
init key-path question, the anthropic per-model context_window, the
four openai-compat correctness fixes, the Gemini thought-signature
round-trip, and the docs plus acceptance record), plus the two P4
riders (finding 13 promoted from harness flake to product finding on
measured evidence, and the container TUI pty smoke re-gated on the
app rather than on the clock). Third single-milestone release in a
row, and the first whose ship head is a gate-script commit.

Procedure deltas vs v0.11.0:

- **T13 pushed AS stage-1 step 1** under the planning session's
  authorization (the standing shape): faf202d..6c9a3ee onto de9901d
  (ten commits: six phases and phase riders, plus the two P4 riders),
  on-push ci run 31211229630 green, main == origin == 6c9a3ee
  verified before the prep commits. Job timings recorded in the
  stage-1 report.
- **The check.sh smoke stalls that shadowed the last three cycles are
  fixed, not endured.** Every prior stage-1 record carried a
  kill-and-rerun note for the container TUI pty smoke; rider 2
  root-caused it to the smoke's own blind timing and replaced the
  sleeps with readiness and turn gates over a held-open fifo, bounded
  at 180s. The stage-3 prep gate is therefore the first stage-1 gate
  run whose smoke either passes or fails loudly, and a hang here is a
  stop-and-report, not a rerun.
- **The version bump used scripts/bump_version.sh** for the second
  time, printed diff touching exactly the four-file map: Cargo.toml,
  the temur line of Cargo.lock (the third-party untrusted crate stays
  pinned at its own 0.9.0), scripts/install.sh VERSION, and the five
  README tag-pin lines. The helper stays advisory; release.sh gate 3
  remains the skew authority.
- Stage 1 keeps the early stop: bump + dated CHANGELOG + records +
  full check.sh gate only; tag, four-target build, SHA256SUMS,
  private release, installer matrix, and the closing gate stay in
  stage 2. No tag, no push of the prep commits, no release; the repo
  stays PRIVATE.

## v0.12.0 acceptance - recorded result (SHIPPED, private)

2026-08-07, stage 2 all green, ships T13 hosted-provider verification
plus the two P4 riders. No pre-tag rider this cycle: the tag lands
directly on the stage-1 prep head 837995c.

- Push 6c9a3ee..837995c (the three stage-1 prep commits: 3c60b89
  version bump, 537fa1b CHANGELOG release cut, 837995c docs
  close-out); on-push ci run 31225282702 green (test 2m09s
  22:52:23Z..22:54:32Z, release-gate 7m32s 22:52:23Z..22:59:55Z);
  main == origin == 837995c verified.
- Annotated tag v0.12.0 at 837995c, message exactly "temur v0.12.0 -
  hosted verification (T13)" (one short line), verified verbatim via
  git cat-file tag BEFORE the push: object line 837995c, message that
  one line and nothing more. Tag object
  5ee4adac5287adb0014586c2f2077931e3d23844, pushed. Unsigned as
  always. Not retagged.
- Full release.sh, no SKIP_CHECK, green FIRST TRY: inner check.sh ALL
  CHECKS PASSED, leak grep clean (operator patterns + generic shapes,
  files + history), skew gate "OK: install.sh + README match version
  0.12.0 and all targets", 4/4 targets gated and version-asserted
  "temur 0.12.0" (i686 + x86_64 native, aarch64 + armv7 qemu),
  SHA256SUMS self-verified (4/4 OK), staged at
  /home/dev/dist/release/v0.12.0/.
- **Rider 2's smoke fix held on its second independent exercise.**
  All three TUI pty smokes in this gate run (host gnu-debug,
  container gnu-debug, container musl) passed without stalling, well
  inside the 180s bound, on the first attempt. Zero kill-and-rerun
  for the first time in four cycles; the bare busybox leg printed
  "temur 0.12.0" as expected.
- Staged sha256s: db27e673ea86... aarch64, 8cc324b0c5b6... armv7,
  53726b1b5e02... i686, 44e81cdb9102... x86_64; SHA256SUMS itself
  f34a00c0c09f... (full sums in the release's SHA256SUMS asset).
- Private release github.com/thekeoni1/Temur/releases/tag/v0.12.0
  created with title per tag, notes = the CHANGELOG v0.12.0 section,
  5 assets (4 binaries + SHA256SUMS), not draft; repo isPrivate true
  confirmed via gh BEFORE creating the release and again after.
- Closing gate, fresh files in a scratch dir: downloaded x86_64 sha
  44e81cdb9102327d2765e3bdfecb0e05a4df2a06848c3986249f55b4be6922eb
  equals the staged value and cmp against the staged archive is
  clean; the downloaded SHA256SUMS is cmp-identical to the staged
  one.
- Installer matrix 6/6 twice: once against the staged directory and
  once against a fresh full download of all five published assets
  (pass + corrupt + unlisted, GNU host and busybox container).

Honest residuals: none new this stage. The ARM artifacts remain
verified at build level under qemu only, hardware smoke pending
hardware. Still queued behind the visibility flip: the PUBLIC
one-liner gate, the hostname-blob-history decision, and the demo GIF
recording. Also open and unchanged from the T13 record: the anthropic
1M-context tiers were confirmed against the live models API but the
hosted acceptance itself covered OpenAI and Gemini, so no live
Anthropic agent-loop run rides this release.

## v0.13.0 - close-out (release procedure delta)

What ships: T24 alone (session cost visibility: the `/status` estimate
line for keyed priced profiles, the pure `src/cost.rs` computation
with Anthropic's cache multipliers, the per-model list rates baked
into the anthropic template, and the docs that name both error
directions). Fourth single-milestone release in a row.

Procedure deltas vs v0.12.0:

- **T24 pushed AS stage-1 step 1** under the planning session's
  authorization (the standing shape): 78efab3..e4c99cf onto 78efab3
  (three commits: P1+P2, P3, P4), on-push ci run 31231658836 green,
  main == origin == e4c99cf verified before the prep commits. Job
  timings recorded in the stage-1 report.
- **T24 was gate-verified offline, by design.** No live smoke rides
  this milestone: the estimate is computed locally from usage counts
  the provider already reported, so it is offline-computable end to
  end, and the one thing a live run would add is a keyed session
  showing the line in situ. That check rides a future operator
  session rather than blocking the release.
- **The version bump used scripts/bump_version.sh** for the third
  time, printed diff touching exactly the four-file map: Cargo.toml,
  the temur line of Cargo.lock (the third-party untrusted crate stays
  pinned at its own 0.9.0), scripts/install.sh VERSION, and the five
  README tag-pin lines. The helper stays advisory; release.sh gate 3
  remains the skew authority.
- **One unreproduced test failure from the T24 build cycle stays on
  watch.** A single `--lib` run failed once during the build session
  and never again, and the failing test's name was not captured, so
  there is nothing to reproduce against. Every gate run since has
  been green. The standing instruction for this cycle and the next:
  if any test fails even once, capture the exact test name and output
  before anything else. A name is the thing we lack.
- Stage 1 keeps the early stop: bump + dated CHANGELOG + records +
  full check.sh gate only; tag, four-target build, SHA256SUMS,
  private release, installer matrix, and the closing gate stay in
  stage 2. No tag, no push of the prep commits, no release; the repo
  stays PRIVATE.

## v0.13.0 acceptance - recorded result (SHIPPED, private)

2026-08-07, stage 2 all green, ships T24 alone (the session cost
estimate). No pre-tag rider this cycle: the tag lands directly on the
stage-1 prep head 2d389b5.

- Push e4c99cf..2d389b5 (the three stage-1 prep commits: be2bf73
  version bump, 7acbd0b CHANGELOG release cut, 2d389b5 docs
  close-out); on-push ci run 31233011210 green (test 2m08s
  01:35:35Z..01:37:43Z, release-gate 8m20s 01:35:35Z..01:43:55Z);
  main == origin == 2d389b5 verified.
- Annotated tag v0.13.0 at 2d389b5, message exactly "temur v0.13.0 -
  session cost estimate (T24)" (one short line), verified verbatim via
  git cat-file tag BEFORE the push: object line 2d389b5, message that
  one line and nothing more, 43 bytes, ASCII hyphen, no trailing text.
  Tag object 5c650abc7c4bafde3f3f72ee35b8075010b98d8c, pushed. Unsigned
  as always. Not retagged.
- Full release.sh, no SKIP_CHECK, green FIRST TRY: inner check.sh ALL
  CHECKS PASSED, leak grep clean (operator patterns + generic shapes,
  files + history), skew gate "OK: install.sh + README match version
  0.13.0 and all targets", 4/4 targets gated and version-asserted
  "temur 0.13.0" (i686 + x86_64 native, aarch64 + armv7 qemu),
  SHA256SUMS self-verified (4/4 OK), staged at
  /home/dev/dist/release/v0.13.0/.
- **The full gate output was teed to a log file this cycle**, a new
  procedure step, with no tail in the pipe, so that a single test
  failure would keep its name. Nothing to catch: every "test result:"
  line in the 281-line log reads "0 failed", across all three test
  legs (host i686-gnu, container gnu-debug, container musl-release).
  The unreproduced --lib failure from the T24 build cycle therefore
  stays unnamed and unreproduced; it did not recur here. The capture
  procedure is cheap and stays on for the next cycle.
- **Rider 2's smoke fix held on its third independent exercise.** All
  three TUI pty smokes (host, container gnu-debug, container musl)
  passed on the first attempt, well inside the 180s bound. Second
  consecutive cycle with zero kill-and-rerun; the bare busybox leg
  printed "temur 0.13.0" and its mock REPL passed.
- Staged sha256s: 6837e458ed6b... aarch64, 76c1f46d7534... armv7,
  05114b34bb23... i686, b5dfa1d70b3c... x86_64; SHA256SUMS itself
  79d0ba124453... (full sums in the release's SHA256SUMS asset).
- Private release github.com/thekeoni1/Temur/releases/tag/v0.13.0
  created with title per tag, notes = the CHANGELOG v0.13.0 section,
  5 assets (4 binaries + SHA256SUMS), not draft; repo isPrivate true
  confirmed via gh BEFORE creating the release and again after.
- Closing gate, fresh files in a scratch dir: downloaded x86_64 sha
  b5dfa1d70b3c33eb89edccfc1d3b2ca2e583aabeee97d9b363e3996c10724b48
  equals the staged value and cmp against the staged binary is clean;
  the downloaded SHA256SUMS is cmp-identical to the staged one.
- Installer matrix 6/6 twice: once against the staged directory and
  once against a fresh full download of all five published assets
  (pass + corrupt + unlisted, GNU host and busybox container). That
  fresh download also self-verified 4/4 against the published
  SHA256SUMS.

Honest residuals: none new this stage. T24 shipped without a live
keyed session showing the estimate line in situ, by design (see the
close-out); that check rides a future operator session. The ARM
artifacts remain verified at build level under qemu only, hardware
smoke pending hardware. Still queued behind the visibility flip: the
PUBLIC one-liner gate, the hostname-blob-history decision, and the
demo GIF recording.

## T25 acceptance - recorded result (no release)

2026-08-10. Both T25 fixes taken to the real endpoints, one arm each,
under the standing two-session protocol: the operator typed every live
command in their own terminal, the build session never saw key
material, and each transcript was skimmed before it was pasted back.
Preserved evidence lives outside the repo at /home/dev/t13-live:
evidence/f7-400-max-tokens.txt (the OpenAI 400) and
evidence/t25-gemini.0.sse (the Gemini streaming capture, 858 bytes),
with work/t25-gpt5.txt as the OpenAI arm's tool-turn artifact.

**F7, the token cap under the gpt-5 wire name.** Profile gpt5scratch,
model gpt-5, base https://api.openai.com/v1. WITHOUT
max_tokens_parameter the first turn failed, and the 400 body that T13
described in prose on 2026-08-05 but never captured is now on disk,
rendered as:

    provider error: api error (HTTP 400) invalid_request_error:
    Unsupported parameter: 'max_tokens' is not supported with this
    model. Use 'max_completion_tokens' instead.

That is one line in the product's output; the evidence file wraps it
across two, and the wrapped second line carries the TUI's gutter
chrome, which is not part of the server message. With
"max_tokens_parameter": "max_completion_tokens" set on the same
profile, the same prompt completed normally and a tool turn wrote
work/t25-gpt5.txt, 28 bytes, "max_completion_tokens works". The
parameter was accepted, and no other field was objected to: the fix is
exactly as wide as it needed to be. What the leg did NOT show is that
the cap's VALUE is enforced. The turn answered in one token, which
proves nothing about a 32000 ceiling, so the claim on both sides is
acceptance of the parameter, not enforcement of the number.

**F11, the thinking-token gap through include_usage.** One streaming
turn captured with --capture-sse (gemini-3.6-flash). Wire usage:
prompt_tokens 6498, completion_tokens 1, total_tokens 6526, so the gap
is 27. The saved session recorded session_usage input_tokens 6498,
output_tokens 28, both cache fields null, and last_context_used 6526.
28 is 1 + 27, so the fold survives the accumulator on the path temur
actually uses. Pre-fix, that turn would have reported 1 output token
against a real 28.

**New wire fact: usage repeats on every chunk.** Gemini sends usage on
EVERY chunk, not only a final one. Both chunks in the capture carry
identical usage objects, and the finish chunk has a NON-EMPTY choices
array (it also carries a thought signature). temur reports 28 rather
than 56 only because ChunkAccumulator::push assigns usage last-wins
instead of accumulating (src/provider/openai_compat/types.rs:486). An
additive assembly would have doubled the count on every Gemini turn,
so this was right by construction rather than by intent. The
Chunk::usage doc comment had said "Final-chunk-only", which the
capture disproves; it is corrected in this rider, citing the capture
date and file. The accumulator's own comment about a usage-only final
chunk with an empty choices array is left alone: that shape is still
real for OpenAI. tests/fixtures/openai/gemini_thinking_gap.sse, whose
envelope T25 P2 had modeled rather than captured, is rebuilt from this
capture (two chunks, identical usage on both, finish_reason "stop" and
a non-empty choices array on the second, opaque signature blob
shortened), and its test now pins that repeated usage is counted once
rather than summed.

**F12 bonus observation, now verified rather than assumed.** The
thought signature arrived on a plain assistant delta
(delta.extra_content.google.thought_signature) on a turn that made no
tool call, where T13 F12 had only ever seen it attached to tool calls.
temur's Delta type has no extra_content field, so a plain-delta
signature is parsed away by design. This paragraph originally said
there was nothing to fix, which was an inference at the time it was
written; the operator then went and tested it. On 2026-08-10 a
tool-free Gemini session ran two consecutive thinking turns, captured
at t13-live/evidence/t25-f14.0.sse and t25-f14.1.sse. Turn one answered
"one" and carried a signature on its finish delta; turn two answered
"two" with turn one already in history (prompt_tokens rose from 6498 to
6511) and completed normally, with no signature echoed back and no
rejection. So the echo requirement F12 found is tool-call-scoped: the
ToolCall path carries those verbatim, which T13 verified live across
four requests, and dropping a plain-delta signature is now known-safe
rather than known-harmless-by-hope. It is still worth knowing that the
field is broader than the tool-call path implies, if a future 400 ever
points at a text-only turn.

Gate: full `scripts/check.sh` green first try under a pty, both paths,
no env overrides and no reruns, ALL CHECKS PASSED with 30 suite
results and zero failures (openai_compat 45 in both the gnu-debug and
musl-release containers, unchanged in count since the rebuilt fixture
replaced a modeled one rather than adding a case). Both container pty
smokes and the host pty smoke were quiet: no hang, no kill, no rerun.
Bare busybox container printed
"temur 0.13.0"; the version is unchanged and this rider still rides
Unreleased.

Honest residuals:

- gpt5scratch was a scratch profile in the operator's live tree
  outside the repo. Nothing about gpt-5 is baked anywhere: the OpenAI
  template still defaults to gpt-4o, which still wants the classic
  parameter name.
- Neither live profile configured prices, so T24's cost line was
  correctly absent on both arms. The cost estimate is still
  unexercised live, and that check continues to ride a future keyed
  session.
- One model per arm, gpt-5 for F7 and gemini-3.6-flash for F11, and
  one turn each. Other gpt-5 era ids and other Gemini models are
  inferred from the same wire behavior rather than tested. The F11
  turn was a short text turn (1 reported completion token), so the
  fold is verified on the streaming path rather than at scale.
- xAI remains unverified, unchanged by this run.

## v0.14.0 - close-out (release procedure delta)

What ships: T25 alone (the token cap under either wire name via
`max_tokens_parameter`, and the `total_tokens` fold that recovers
Gemini's unnamed thinking tokens into the output count), plus the
operator live leg that turned both claims from offline-verified into
live-verified and the acceptance record it produced. Fifth
single-milestone release in a row.

Procedure deltas vs v0.13.0:

- **T25 pushed AS stage-1 step 1** under the planning session's
  authorization (now the standing shape): 54d2c62..595aab1 onto
  54d2c62, four commits (P1 the request-side fix, P2 the response-side
  fix, P3 docs plus the staged live checklist, P5 the post-leg claim
  finalization), on-push ci run 31441954564 on headSha 595aab1 green
  in both jobs (test 1m27s, release-gate 4m38s). main == origin ==
  595aab1 verified before the prep commits.
- **A real operator live leg rode this milestone**, unlike v0.13.0.
  Both arms ran against real hosted endpoints under the two-session
  protocol, the build session never saw key material, and the leg
  changed the shipped content rather than merely confirming it: it
  captured a 400 body that had only ever been described in prose,
  disproved a doc comment about final-chunk-only usage, and caused a
  test fixture to be rebuilt from a real capture instead of a modeled
  envelope. Evidence stays outside the repo at /home/dev/t13-live.
- **The version bump used scripts/bump_version.sh** for the fourth
  time, printed diff touching exactly the four-file map: Cargo.toml,
  the temur line of Cargo.lock (the third-party untrusted crate stays
  pinned at its own 0.9.0, and does not appear in the lock diff at
  all), scripts/install.sh VERSION, and the five README tag-pin lines.
  The helper stays advisory; release.sh gate 3 remains the skew
  authority.
- **Three doc riders were deliberately folded into this close-out
  commit** rather than pushed as their own gate cycle. They are prose
  only, no Rust, so riding an existing gate costs nothing and spends
  one gate run instead of two. Two of them narrow claims the live leg
  did not actually establish: the README bullet and the RUNBOOK T25
  record both said the server accepted the cap instead of silently
  dropping it, when what the leg showed was that the PARAMETER was
  accepted. The turn answered in one token, which says nothing about
  whether a 32000 ceiling is enforced. The third upgrades the F12
  bonus observation from inference to evidence: the tool-free
  two-turn Gemini captures at t13-live/evidence/t25-f14.0.sse and
  t25-f14.1.sse show a plain-delta signature going un-echoed with no
  rejection on the following turn, so the echo requirement is
  confirmed tool-call-scoped.
- **The unreproduced test failure from the T24 build cycle stays on
  watch.** It has not recurred in any gate run since. The standing
  instruction carries into this cycle unchanged: if any test fails
  even once, capture the exact test name and full output before
  anything else. A name is still the thing we lack.
- Stage 1 keeps the early stop: bump + dated CHANGELOG + records +
  full check.sh gate only; tag, four-target build, SHA256SUMS,
  private release, installer matrix, and the closing gate stay in
  stage 2. No tag, no push of the prep commits, no release; the repo
  stays PRIVATE.

## v0.14.0 acceptance - recorded result (SHIPPED, private)

2026-08-11, stage 2 all green, ships T25 alone (the token cap under
either wire name, and the thinking-token fold). No pre-tag rider this
cycle: the tag lands directly on the stage-1 prep head 0db4ccf.

- Push 595aab1..0db4ccf (the three stage-1 prep commits: 32992fe
  version bump, 3faf21a CHANGELOG release cut, 0db4ccf docs
  close-out); on-push ci run 31516204323 green (test 2m04s
  17:10:25Z..17:12:29Z, release-gate 9m33s 17:10:25Z..17:19:58Z);
  main == origin == 0db4ccf verified.
- Annotated tag v0.14.0 at 0db4ccf, message exactly "temur v0.14.0 -
  wire fixes (T25)" (one short line), verified verbatim via git
  cat-file tag BEFORE the push: object line 0db4ccf, message that one
  line and nothing more, 33 bytes, hexdumped to confirm the separator
  is an ASCII hyphen 0x2d and the only other control byte is the
  closing 0x0a, cmp-identical to the intended string. Tag object
  6d63d92223fc4ac54c723fd17119ecc8633fd5e5, pushed. Unsigned as
  always. Not retagged.
- Full release.sh, no SKIP_CHECK, green FIRST TRY: inner check.sh ALL
  CHECKS PASSED, leak grep clean (operator patterns + generic shapes,
  files + history), skew gate "OK: install.sh + README match version
  0.14.0 and all targets", 4/4 targets gated and version-asserted
  "temur 0.14.0" (i686 + x86_64 native, aarch64 + armv7 qemu),
  SHA256SUMS self-verified (4/4 OK), staged at
  /home/dev/dist/release/v0.14.0/.
- The teed-log procedure stays on, second cycle. All 48 "test result:"
  lines in the 279-line log read "0 failed", zero panics, across all
  three test legs (host i686-gnu, container gnu-debug, container
  musl-release). The unreproduced --lib failure from the T24 build
  cycle did not recur here either, so it stays unnamed and
  unreproduced across two full ship cycles now. The capture procedure
  is cheap and stays on.
- **The pty smoke fix held on its fourth independent exercise.** All
  three TUI pty smokes (host, container gnu-debug, container musl)
  passed on the first attempt, inside the 180s bound, in both the
  stage-1 gate and this release.sh run. Third consecutive cycle with
  zero kill-and-rerun; the bare busybox leg printed "temur 0.14.0" and
  its mock REPL passed.
- Staged sha256s: 162ac2c9d218... aarch64, 60431f598eb4... armv7,
  bc965146dfb1... i686, 177e6a49d113... x86_64; SHA256SUMS itself
  f3e5038d9342... (full sums in the release's SHA256SUMS asset).
- Private release github.com/thekeoni1/Temur/releases/tag/v0.14.0
  created with title per tag, notes = the CHANGELOG v0.14.0 section,
  5 assets (4 binaries + SHA256SUMS), not draft; repo isPrivate true
  confirmed via gh BEFORE creating the release and again after.
- Closing gate, fresh files in a scratch dir: downloaded x86_64 sha
  177e6a49d1138c714012bf27b57433fa50ca1cfcf2a7de8462cd6e7fc917526a
  equals the staged value and cmp against the staged binary is clean;
  the downloaded SHA256SUMS is cmp-identical to the staged one.
- Installer matrix 6/6 twice: once against the staged directory and
  once against a fresh full download of all five published assets
  (pass + corrupt + unlisted, GNU host and busybox container). That
  fresh download also self-verified 4/4 against the published
  SHA256SUMS.

Honest residuals: none new this stage. The two claim narrowings and
the F12-to-evidence upgrade landed in the stage-1 close-out rather
than here, so the shipped docs already say only what the live leg
showed: the gpt-5 arm proves the PARAMETER is accepted, not that the
cap's value is enforced. T24's cost line is still unexercised live and
continues to ride a future keyed session. The ARM artifacts remain
verified at build level under qemu only, hardware smoke pending
hardware. Still queued behind the visibility flip: the PUBLIC
one-liner gate, the hostname-blob-history decision, and the demo GIF
recording.

## v0.15.0 - close-out (release procedure delta)

What ships: T26 alone, the mid-session cost advisory. It is the
escalated half of the dogfood cost item, whose other half shipped as
T24 in v0.13.0: `/status` could already answer "what has this cost",
but only to someone who thought to ask, and the run that motivated the
whole item reached roughly $26 inside ONE agentic `-p` turn and was
found afterward by pricing the usage line by hand. Sixth
single-milestone release in a row.

Procedure deltas vs v0.14.0:

- **T26 pushed AS stage-1 step 1**, the standing shape for the third
  cycle: 46e2c9f..05188f9 onto 46e2c9f, three commits (P1 the pure
  crossing arithmetic plus the config knob, P2 the session plumbing,
  P3 docs), on-push ci run 31523491975 on headSha 05188f9 green in
  both jobs (test 1m14s, release-gate 5m26s). main == origin ==
  05188f9 verified before the prep commits.
- **No live leg, by design and stated in advance.** The feature is
  offline-computable end to end: the estimate is arithmetic over token
  counts the provider already reported, and the trigger is arithmetic
  over the estimate. The mock provider drives spend across a threshold
  mid-turn, across two thresholds in one response, and across a
  resume, which is every behavior the milestone claims. T24's keyed
  live check still rides a future operator session, and T26 inherits
  that residual rather than adding one.
- **The version bump used scripts/bump_version.sh** for the fifth
  time, printed diff touching exactly the four-file map: Cargo.toml,
  the temur line of Cargo.lock (the third-party untrusted crate stays
  pinned at its own 0.9.0 and does not appear in the lock diff at
  all), scripts/install.sh VERSION, and the five README tag-pin lines.
- **One code rider rode this close-out**, a single-character fix to
  punctuation the build session had introduced two commits earlier: an
  em-dash in the T26 turn-loop comment in src/agent/mod.rs, replaced
  with a colon. It is recorded because the standing rule is BOTH no
  em-dashes in new prose AND no introduce-then-sweep, and this cycle
  broke the first and then used the second to repair it. The rider is
  the honest way to close that, not evidence the rule works.
- **The em-dash sweep's real scope, stated plainly.** The
  user-facing prose files are at zero and stay there: README.md,
  CHANGELOG.md, and ROADMAP.md have no em-dash at all. The character
  remains common in src/, tests/, scripts/, and docs/, roughly 450
  hits, all predating this milestone: product UI strings the tests pin
  verbatim, Rust doc and line comments, and quoted live transcripts in
  the records. The check that matters per cycle is therefore
  differential, not absolute: no line ADDED since the previous
  release head may contain one, which is what was verified here after
  the rider.
- **The unreproduced test failure from the T24 build cycle stays on
  watch.** Three full gate runs this build cycle plus the stage-1 gate,
  all green first try, and it has still never recurred. The standing
  instruction is unchanged: if any test fails even once, capture the
  exact test name and full output before anything else.
- Stage 1 keeps the early stop: bump + dated CHANGELOG + records +
  full check.sh gate only; tag, four-target build, SHA256SUMS,
  private release, installer matrix, and the closing gate stay in
  stage 2. No tag, no push of the prep commits, no release; the repo
  stays PRIVATE.

## v0.15.0 acceptance - recorded result (SHIPPED, private)

2026-08-11, stage 2 all green, ships T26 alone (the mid-session cost
advisory). No pre-tag rider this cycle: the tag lands directly on the
stage-1 prep head 32a458d.

- Push 05188f9..32a458d (the three stage-1 prep commits: 81dba18
  version bump, 217a937 CHANGELOG release cut, 32a458d docs
  close-out); on-push ci run 31526177340 on headSha 32a458d green in
  both jobs (test 13m13s 19:06:32Z..19:19:45Z, release-gate 8m27s
  19:06:33Z..19:15:00Z); main == origin == 32a458d verified.
- **The test job's 13 minutes were runner infrastructure, not this
  repo.** Roughly the first 12 were spent inside step 3, "Install
  32-bit build and run packages", before the build step started; the
  suite itself ran in its usual time once it reached it. Worth
  recording so the next cycle reads a slow apt mirror as what it is
  rather than as a regression, and so a genuinely slow TEST step is
  still distinguishable.
- Annotated tag v0.15.0 at 32a458d, message exactly "temur v0.15.0 -
  mid-session cost advisory (T26)" (one short line), verified verbatim
  via git cat-file tag BEFORE the push: object line 32a458d, message
  that one line and nothing more, 48 bytes, hexdumped to confirm the
  separator is an ASCII hyphen 0x2d at offset 0x0e and the only other
  control byte is the closing 0x0a, cmp-identical to the intended
  string, no byte outside printable ASCII. Tag object
  4a6e906700e768bd66a0a5dada7fde30c6851934, pushed. Unsigned as
  always. Not retagged.
- Full release.sh, no SKIP_CHECK, green FIRST TRY: inner check.sh ALL
  CHECKS PASSED, leak grep clean (operator patterns + generic shapes,
  files + history), skew gate "OK: install.sh + README match version
  0.15.0 and all targets", 4/4 targets gated and version-asserted
  "temur 0.15.0" (i686 + x86_64 native, aarch64 + armv7 qemu),
  SHA256SUMS self-verified (4/4 OK), staged at
  /home/dev/dist/release/v0.15.0/.
- The teed-log procedure stays on, third cycle. All 48 "test result:"
  lines in the 278-line log read "0 failed", zero panics, across all
  three test legs (host i686-gnu, container gnu-debug, container
  musl-release). The unreproduced --lib failure from the T24 build
  cycle did not recur, so it stays unnamed and unreproduced across
  three full ship cycles now, plus this cycle's four build-side gate
  runs. The capture procedure is cheap and stays on.
- **The pty smoke fix held on its fifth independent exercise.** All
  three TUI pty smokes (host, container gnu-debug, container musl)
  passed on the first attempt, inside the 180s bound, in both the
  stage-1 gate and this release.sh run. Fourth consecutive cycle with
  zero kill-and-rerun; the bare busybox leg printed "temur 0.15.0" and
  its mock REPL passed.
- Staged sha256s: 2491a2a44028... aarch64, 501d8005ee0b... armv7,
  d651725bfcd4... i686, 9003343c4d85... x86_64; SHA256SUMS itself
  36c494df9949... (full sums in the release's SHA256SUMS asset).
- Private release github.com/thekeoni1/Temur/releases/tag/v0.15.0
  created with title per tag, notes = the CHANGELOG v0.15.0 section,
  5 assets (4 binaries + SHA256SUMS), not draft, not prerelease; repo
  isPrivate true confirmed via gh BEFORE creating the release and
  again after.
- Closing gate, fresh files in a scratch dir: downloaded x86_64 sha
  9003343c4d85c668b60fd2b3b4d68f4b4715009f3c9ebd53988beea510e2fafc
  equals the staged value and cmp against the staged binary is clean;
  the downloaded SHA256SUMS is cmp-identical to the staged one.
- Installer matrix 6/6 twice: once against the staged directory and
  once against a fresh full download of all five published assets
  (pass + corrupt + unlisted, GNU host and busybox container). That
  fresh download also self-verified 4/4 against the published
  SHA256SUMS.

Honest residuals: no live leg rode this milestone, by design, and the
cost advisory has therefore never fired against a real metered
endpoint; it is offline-computable end to end and every behavior it
claims is covered by mock-driven tests, but T24's keyed live check
still rides a future operator session and now carries T26 with it. The
one code rider this cycle (the em-dash the build session introduced
and then swept) is recorded in the stage-1 close-out, not here. The
ARM artifacts remain verified at build level under qemu only, hardware
smoke pending hardware. Still queued behind the visibility flip: the
PUBLIC one-liner gate, the hostname-blob-history decision, and the
demo GIF recording.

## v0.16.0 - close-out (release procedure delta)

What ships: T27 alone, the small-items bundle. It is the first
MULTI-ITEM release after six consecutive single-milestone ones: the
whole "Queued from T13 acceptance" list, eight items across four
phases, none of them large enough to justify a milestone alone and all
of them cheap to do together while nothing else was in flight.

Procedure deltas vs v0.15.0:

- **T27 pushed AS stage-1 step 1**, the standing shape for the fourth
  cycle: ec96476..4dbadd0 onto ec96476, four commits (P1 the
  switch_provider refactor alone, P2 the TUI trio, P3 the /models
  trio, P4 doctor plus docs), on-push ci run 31610259255 on headSha
  4dbadd0 green in both jobs (test 1m29s, release-gate 4m56s). main ==
  origin == 4dbadd0 verified before the prep commits.
- **The build prompt's stated base was one commit stale**, and the
  build session flagged it instead of forcing it. The plan named
  32a458d, but the v0.15.0 ship record ec96476 had landed on top after
  the plan was written, so main == origin/main == ec96476. Built on
  ec96476, reported in the first line of the build report. Worth
  keeping as the pattern: a stale base in a prompt is a discrepancy to
  surface, never something to reconcile by resetting.
- **One queued item closed as NOT REPRODUCED**, which is a disposition
  this project had not used before. The report that `/models` renders
  two ids on one line was probed at every width from 4 to 200 columns
  with ids built so that even a FRAGMENT of one landing beside another
  would be caught, and no row ever mixed two; the plain REPL prints one
  line per id and cannot merge either. The instruction was explicit
  that a failed reproduction must not become a blind fix, so nothing
  was changed, the probe is kept as a regression pin
  (`models_listing_never_puts_two_ids_on_one_row`), and the roadmap
  entry stays with wording saying it survives because it could not be
  reproduced rather than because it was deprioritized, naming what
  reopening needs: emulator, exact width, and the id list. The item
  was neither fixed nor quietly dropped, and the record says which.
- **The em-dash rule needed no rider this cycle.** v0.15.0 closed with
  a single-character repair and a statement that the per-cycle check is
  differential, not absolute. Verified here against that statement: 0
  em-dashes in lines added across all four T27 commits and 0 in the
  commit messages, with README.md, CHANGELOG.md, and ROADMAP.md still
  at zero absolute. The roughly 450 hits in code comments, pinned UI
  strings, and quoted transcripts were not touched, which is the point:
  stating the rule differentially is what made it satisfiable without
  an introduce-then-sweep.
- **A new doctor check that deliberately does not execute anything.**
  The install-skew check compares the first `temur` on PATH against the
  running binary by metadata and bytes only. Running a binary found by
  searching PATH is exactly what a diagnostic tool must not do, so the
  other copy's identity is inferred from its contents and it is never
  asked for its version. Never a FAIL either, because a second copy is
  a legitimate setup. Both inputs (current_exe and the PATH string) are
  injected, extending the run_with_sandbox_probe pattern, so the tests
  stage a fake install in a temp dir instead of depending on the host,
  and every doctor test predating the check runs with nothing to
  compare.
- **No live leg, by design and stated in advance.** All eight items are
  offline-verifiable: a refactor with byte-identical behavior, three
  TUI behaviors driven headlessly, two `/models` notices driven by
  fixtures, a doctor check over a staged temp dir, and one
  non-reproduction. T13's hosted verification and T24's keyed live
  check still ride a future operator session; this milestone inherits
  those residuals rather than adding one.
- **The version bump used scripts/bump_version.sh** for the sixth
  time, printed diff touching exactly the four-file map: Cargo.toml,
  the temur line of Cargo.lock (the third-party untrusted crate stays
  pinned at its own 0.9.0 and does not appear in the lock diff at
  all), scripts/install.sh VERSION, and the five README tag-pin lines.
- **Five green gates, every one first try.** Four build-phase runs plus
  the stage-1 gate, with all three TUI pty smokes (host, gnu container,
  musl container) quiet in each. The unnamed `--lib` failure from the
  T24 build cycle has still never recurred; the standing instruction is
  unchanged, and a single failure means capturing the exact suite name
  and full output before anything else.
- Stage 1 keeps the early stop: bump + dated CHANGELOG + records +
  full check.sh gate only; tag, four-target build, SHA256SUMS,
  private release, installer matrix, and the closing gate stay in
  stage 2. No tag, no push of the prep commits, no release; the repo
  stays PRIVATE.

## v0.16.0 acceptance - recorded result (SHIPPED, private)

2026-08-12, stage 2 all green, ships T27 alone (the small-items
bundle: the whole "Queued from T13 acceptance" list). No pre-tag rider
this cycle: the tag lands directly on the stage-1 prep head 266f6b3.

- Push 4dbadd0..266f6b3 (the three stage-1 prep commits: b3154ba
  version bump, d339663 CHANGELOG release cut, 266f6b3 docs
  close-out); on-push ci run 31616823243 on headSha 266f6b3 green in
  both jobs (test 2m20s 16:17:25Z..16:19:45Z, release-gate 6m55s
  16:17:25Z..16:24:20Z); main == origin == 266f6b3 verified. Normal
  runner timings this cycle, in contrast to v0.15.0's 13-minute test
  job, which was a slow apt mirror rather than this repo.
- **Stage 2 ran one cycle late, and that is the notable process fact.**
  The T28 build prompt arrived asserting "the v0.16.0 ship completed"
  when stage 2 had never run: the three prep commits were still local
  and unpushed, no tag and no release existed, and the only reason
  Cargo.toml read 0.16.0 was the local bump commit. The build session
  stopped on its own precondition check and reported instead of
  building. Recorded because the precondition earned its place: the
  stale premise was in the prompt, not in the repo, and the failure
  mode it prevented was a T28 CHANGELOG entry riding an Unreleased
  section above a v0.16.0 heading with no tag or release behind it.
- Annotated tag v0.16.0 at 266f6b3, message exactly "temur v0.16.0 -
  small fixes bundle (T27)" (one short line), verified against the RAW
  tag object via git cat-file tag BEFORE the push, not via git tag -l
  (which appends its own newline and cannot answer this question). The
  hexdump shows the object line 266f6b3a..., the blank-line separator
  0a 0a at offset 0x98, then exactly 40 message bytes at 0x9a..0xc1:
  39 printable ASCII plus the single closing 0x0a, with the separator
  an ASCII hyphen 0x2d and no byte sequence e2 80 94 anywhere. Tag
  object 149c82faabf26a56ee6c8847f3fca0510a0af0eb, pushed after
  verification; remote tag object and its ^{} commit both confirmed to
  match. Unsigned as always. Not retagged.
- Full release.sh, no SKIP_CHECK, green FIRST TRY: inner check.sh ALL
  CHECKS PASSED, leak grep clean (operator patterns + generic shapes,
  files + history), skew gate "OK: install.sh + README match version
  0.16.0 and all targets", 4/4 targets gated and version-asserted
  "temur 0.16.0" (i686 + x86_64 native, aarch64 + armv7 qemu),
  SHA256SUMS self-verified (4/4 OK), staged at
  /home/dev/dist/release/v0.16.0/.
- The teed-log procedure stays on, fourth cycle. All 48 "test result:"
  lines in the 278-line log read "0 failed", zero panics, across all
  three test legs (host i686-gnu, container gnu-debug, container
  musl-release). The unreproduced --lib failure from the T24 build
  cycle did not recur, so it stays unnamed and unreproduced across
  four full ship cycles now, plus this cycle's five build-side and
  stage-1 gate runs. The capture procedure is cheap and stays on.
- **The pty smoke fix held on its sixth independent exercise.** All
  three TUI pty smokes (host, container gnu-debug, container musl)
  passed on the first attempt, inside the 180s bound, in both the
  stage-1 gate and this release.sh run. Fifth consecutive cycle with
  zero kill-and-rerun; the bare busybox leg printed "temur 0.16.0" and
  its mock REPL passed.
- Staged sha256s: 88f591b98ab7... aarch64, 9a5ffdd8253f... armv7,
  4c51fd32d780... i686, e638525887bb... x86_64; SHA256SUMS itself
  440480cff8d7... (full sums in the release's SHA256SUMS asset).
- Private release github.com/thekeoni1/Temur/releases/tag/v0.16.0
  created with title per tag, notes = the CHANGELOG v0.16.0 section,
  5 assets (4 binaries + SHA256SUMS), not draft, not prerelease; repo
  isPrivate true confirmed via gh BEFORE creating the release and
  again after. Asset sizes match the staged bytes exactly.
- Closing gate, fresh files in a scratch dir: downloaded x86_64 sha
  e638525887bb00f261bf09dbdf8790cfac1fbfd21e44b240705e40946b32df20
  equals the staged value and cmp against the staged binary is clean;
  the downloaded SHA256SUMS is cmp-identical to the staged one.
- Installer matrix 6/6 twice: once against the staged directory and
  once against a fresh full download of all five published assets
  (pass + corrupt + unlisted, GNU host and busybox container). That
  fresh download also self-verified 4/4 against the published
  SHA256SUMS, and all FOUR downloaded binaries were cmp-identical to
  their staged bytes, not just the x86_64 spot check.

Honest residuals: no live leg rode this milestone, by design. All
eight items are offline-verifiable, and the one that could not be
verified at all, the "/models renders two ids on one line" report, was
closed as NOT REPRODUCED rather than fixed blind, with the probe kept
as a regression pin and the roadmap entry saying so; reopening it
needs specifics from a live terminal. T13's hosted verification and
T24's keyed live check both still ride a future operator session, and
this milestone inherits those residuals rather than adding one. The
ARM artifacts remain verified at build level under qemu only, hardware
smoke pending hardware. Still queued behind the visibility flip: the
PUBLIC one-liner gate, the hostname-blob-history decision, and the
demo GIF recording.

## v0.17.0 - close-out (release procedure delta)

What ships: T28 alone, skill compacting. Back to a single milestone
after T27's eight-item bundle. The tag lands directly on the stage-1
prep head; no pre-tag rider this cycle.

Procedure deltas vs v0.16.0:

- **T28 pushed AS stage-1 step 1**, the standing shape for the fifth
  cycle: 38ee7af..fe36ac4 onto 38ee7af, four commits (P1 the pure
  minify/scan layer plus plumbing, P2 the three tool modes and both
  prompts, P3 the agent-loop and beneficiary pins, P4 docs), on-push
  ci run 31627218432 on headSha fe36ac4 green in both jobs (test
  1m34s 18:21:27Z..18:23:01Z, release-gate 4m36s 18:21:28Z..18:26:04Z);
  main == origin == fe36ac4 verified before the prep commits.
- **The build session caught itself fabricating a transcript, and the
  catch is the record.** Its first draft of the USAGE section invented
  a `<skill_index>` example with made-up character counts and fake REPL
  chrome, inside a document whose capture note states that every
  transcript in it is from a real run. It was replaced before any gate
  with the tool's VERBATIM output, produced by running the real code
  over a generated fixture, and labeled in the text as
  fixture-generated rather than captured from a live model session, so
  it does not borrow the credibility of the real transcripts around
  it. Recorded because this was the first new USAGE section that
  needed an example no live session could supply, and the rule that
  document lives by only means something if it binds new prose too.
  The standing instruction: an illustrative example is fine, an
  illustrative example dressed as a capture is not, and the label is
  what separates them.
- **A docs claim was measured before it was written, and the
  measurement was unflattering.** The build prompt expected the
  minifier to save "single-digit percent". Measured: 0.0% on this
  repo's own markdown, because tidy files have nothing to remove;
  2.2% on a SKILL.md with frontmatter and loose spacing; 62 characters
  on the 48,427-char example. The docs and CHANGELOG publish those
  numbers and say plainly that minification is a rounding error kept
  only because it is free and lossless, while the section index is the
  mechanism (48,427 chars to an 846-char index, 1.7%). Precedent
  worth keeping: measure a quantitative claim before shipping it, and
  publish the number that comes back rather than the number that was
  expected.
- **One design ruling was added that the plan had not enumerated**,
  and it surfaced through a wrong test rather than review: a skill
  over the cap whose prose BEFORE the first heading already exceeds
  the cap falls back to full mode plus central truncation, because an
  index that does not itself fit is not an improvement. That is the
  same ruling the plan gave for a heading-less skill, which is
  effectively what such a file is. The build session's own at-cap test
  failed first because it used a skill so small that an index was
  LARGER than the content; the code was right and the test premise was
  wrong, so the test was fixed and the fallback pinned in its own
  test.
- **Measurement scaffolding was added and removed within the phase.**
  The savings numbers came from throwaway tests appended to
  tests/skills.rs and reverted from a backup before committing; P4
  went in docs-only, verified by diff stat against src/ and tests/
  showing no changes. Recorded so the numbers in the docs are
  traceable to a method rather than to an assertion.
- **The version bump used scripts/bump_version.sh** for the seventh
  time, printed diff touching exactly the four-file map: Cargo.toml,
  the temur line of Cargo.lock (the third-party untrusted crate stays
  pinned at its own 0.9.0 and does not appear in the lock diff at
  all), scripts/install.sh VERSION, and the five README tag-pin lines.
  No stale pin surfaced, so this close-out is RUNBOOK-only.
- **Five green gates, every one first try**, four build-phase runs
  plus the stage-1 gate, with all three TUI pty smokes quiet in each.
  The unnamed `--lib` failure from the T24 build cycle has still never
  recurred. Suite growth this milestone: skills 7 to 21, lib skills
  unit tests 5 to 23, tools 44 to 46, agent 111 to 113, and the T19
  truncation-marker pins passed UNCHANGED, which was the compatibility
  condition on the new per-tool hint.
- Stage 1 keeps the early stop: bump + dated CHANGELOG + records +
  full check.sh gate only; tag, four-target build, SHA256SUMS,
  private release, installer matrix, and the closing gate stay in
  stage 2. No tag, no push of the prep commits, no release; the repo
  stays PRIVATE.

Residuals carried into the ship: no live leg, by design, so no model
has yet chosen a section for itself outside a scripted test; the
intro text of a skill is shipped whole inside the index but has no
section number of its own, so reconstruction by section covers
everything after the first heading only; and clippy is not installed
on this toolchain, so the usual lint pass did not run this cycle
(cargo build is warning-free).

## v0.17.0 acceptance - recorded result (SHIPPED, private)

2026-08-12, stage 2 all green, ships T28 alone (skill compacting: the
section index). No pre-tag rider this cycle: the tag lands directly on
the stage-1 prep head 89313fe. Second release in one day, after
v0.16.0 shipped the same morning.

- Push fe36ac4..89313fe (the three stage-1 prep commits: f4625a4
  version bump, 76b9895 CHANGELOG release cut, 89313fe docs
  close-out); on-push ci run 31628664653 on headSha 89313fe green in
  both jobs (test 2m21s 18:38:42Z..18:41:03Z, release-gate 8m11s
  18:38:34Z..18:46:45Z); main == origin == 89313fe verified.
- Annotated tag v0.17.0 at 89313fe, message exactly "temur v0.17.0 -
  skill section index (T28)" (one short line), verified against the
  RAW tag object via git cat-file tag BEFORE the push, not via git
  tag -l (which appends its own newline and cannot answer this
  question). The hexdump shows the object line 89313fec..., the
  blank-line separator 0a 0a at offset 0x98, then exactly 41 message
  bytes at 0x9a..0xc2: 40 printable ASCII plus the single closing
  0x0a, with the separator an ASCII hyphen 0x2d and no byte sequence
  e2 80 94 anywhere. Tag object
  50ff35a5390f8108bc7b688f63435fa57cf26d8f, pushed after
  verification; remote tag object and its ^{} commit both confirmed
  to match. Unsigned as always. Not retagged.
- Full release.sh, no SKIP_CHECK, green FIRST TRY: inner check.sh ALL
  CHECKS PASSED, leak grep clean (operator patterns + generic shapes,
  files + history), skew gate "OK: install.sh + README match version
  0.17.0 and all targets", 4/4 targets gated and version-asserted
  "temur 0.17.0" (i686 + x86_64 native, aarch64 + armv7 qemu),
  SHA256SUMS self-verified (4/4 OK), staged at
  /home/dev/dist/release/v0.17.0/.
- The teed-log procedure stays on, fifth cycle. All 48 "test result:"
  lines in the 278-line log read "0 failed", zero panics, across all
  three test legs (host i686-gnu, container gnu-debug, container
  musl-release). The unnamed --lib failure from the T24 build cycle
  did not recur, so it stays unnamed and unreproduced across five
  full ship cycles now, plus this cycle's four build-side gate runs
  and the stage-1 gate. The capture procedure is cheap and stays on.
- **The pty smoke fix held on its seventh independent exercise.** All
  three TUI pty smokes (host, container gnu-debug, container musl)
  passed on the first attempt, inside the 180s bound, in both the
  stage-1 gate and this release.sh run. Sixth consecutive cycle with
  zero kill-and-rerun; the bare busybox leg printed "temur 0.17.0"
  and its mock REPL passed.
- Staged sha256s: 91153a532537... aarch64, bc2299fdb432... armv7,
  60ae61720c9f... i686, 64406d9a46bb... x86_64; SHA256SUMS itself
  7e8746bfd8e4... (full sums in the release's SHA256SUMS asset).
- Private release github.com/thekeoni1/Temur/releases/tag/v0.17.0
  created with title per tag, notes = the CHANGELOG v0.17.0 section,
  5 assets (4 binaries + SHA256SUMS), not draft, not prerelease; repo
  isPrivate true confirmed via gh BEFORE creating the release and
  again after. Asset sizes match the staged bytes exactly.
- Closing gate, fresh files in a scratch dir: downloaded x86_64 sha
  64406d9a46bb09ab845e3def04b547e4bc3196080b5f45552c4239a5243e9971
  equals the staged value and cmp against the staged binary is clean;
  the downloaded SHA256SUMS is cmp-identical to the staged one.
- Installer matrix 6/6 twice: once against the staged directory and
  once against a fresh full download of all five published assets
  (pass + corrupt + unlisted, GNU host and busybox container). That
  fresh download also self-verified 4/4 against the published
  SHA256SUMS, and all FOUR downloaded binaries were cmp-identical to
  their staged bytes, the wider check adopted in v0.16.0 rather than
  the x86_64 spot check alone.

Honest residuals: no live leg rode this milestone, by design, so no
model has yet chosen a skill section for itself outside a scripted
test; the feature is offline-computable end to end and every behavior
it claims is covered by mock-driven tests, including an agent-loop run
that indexes, fetches a numbered section, and answers. A skill's intro
text ships whole inside the index but has no section number of its
own, so reconstruction BY SECTION covers everything after the first
heading only. clippy is not installed on this toolchain, so the usual
lint pass did not run this cycle, though cargo build is warning-free.
The two build-side process facts (a fabricated USAGE transcript caught
and replaced with labeled verbatim output, and a docs claim measured
rather than assumed, coming back at 0.0% instead of the expected
single-digit percent) are recorded in the stage-1 close-out, not here.
T13's hosted verification and T24's keyed live check both still ride a
future operator session. The ARM artifacts remain verified at build
level under qemu only, hardware smoke pending hardware. Still queued
behind the visibility flip: the PUBLIC one-liner gate, the
hostname-blob-history decision, and the demo GIF recording.

## T29 acceptance - recorded result (no release)

Measurement milestone: nine local models through the nine-task
weak-model eval, plus the first live observation of T28's skill index.
NO Rust changed. Every finding below was RECORDED and left unfixed by
design, so a later milestone can act on them with the numbers already
in hand.

### Conditions (identical for every row)

`scripts/weak_model_eval.sh` at its defaults: compact prompt profile,
llama.cpp `server-b10068` (self-reported `version: 10068 (571d0d540)`),
ctx 8192 with `--jinja`, `EVAL_TASK_TIMEOUT` 300s, `EVAL_MIN` 0, the
i686 musl-static release binary (`temur 0.17.0`) mounted read-only into
`docker.io/i386/debian:stable`, each task in a fresh work dir with a
fresh process, inside a `--network none` pod. Host: 7.8 GB RAM,
16 cores, 909 GB free. Nothing was pulled; all three images were
already local.

One deviation from the committed harness, used for every run: a
scratchpad copy differing by exactly ONE line, `rm -rf "$EVAL_ROOT"`
in teardown replaced by `echo "KEEPING EVAL_ROOT=$EVAL_ROOT"`. Teardown
runs after all scoring, so it cannot affect a score; without it,
findings 2 and 6 below could not have been diagnosed at all (see F5).

### Scores, all /9, measured 2026-08-12

```
model                          score  failed tasks
Qwen3-4B-Instruct-2507          9/9   none
Qwen2.5-Coder-3B-Instruct       8/9   2
Qwen2.5-Coder-1.5B-Instruct     7/9   2, 8
Qwen3-1.7B                      6/9   2, 5, 9   (first run: 2, 5, 8)
Qwen3-0.6B                      4/9   2, 5, 7, 8, 9
Llama-3.2-3B-Instruct           1/9   2, 3, 4, 5, 6, 7, 8, 9
Gemma-3-4B-it                   0/9   all
Phi-4-mini-instruct             0/9   all
SmolLM2-1.7B-Instruct           0/9   all
```

Qwen3-1.7B was run twice (the first run overlapped the model downloads;
the second was uncontended). Both scored 6/9, failing different tasks,
which is F4. Qwen2.5-Coder-3B was re-run beyond the milestone's stated
model list, because P5's "the eval has since grown to nine tasks"
caveat could only be retired honestly once no `/7` row survived.

### Download provenance

Six models were fetched for this milestone, all Q4_K_M, all from the
`unsloth` org on Hugging Face (the source `docs/OFFLINE.md` already
names for these quants), into `/home/dev/models`:

```
unsloth/Qwen2.5-Coder-1.5B-Instruct-GGUF  Qwen2.5-Coder-1.5B-Instruct-Q4_K_M.gguf   986048032
  sha256 5ecd6f45e137154099741291848db7415b5effa1ae69228f20dacea31dbf5ce4
unsloth/Qwen3-0.6B-GGUF                   Qwen3-0.6B-Q4_K_M.gguf                    396705472
  sha256 ac2d97712095a558e31573f62f466a3f9d93990898b0ec79d7c974c1780d524a
unsloth/Llama-3.2-3B-Instruct-GGUF        Llama-3.2-3B-Instruct-Q4_K_M.gguf        2019377600
  sha256 6c99cc00ae910f6a532a80022cb4bc1939094527a089c29294b841c0bd87f74d
unsloth/gemma-3-4b-it-GGUF                gemma-3-4b-it-Q4_K_M.gguf                2489894016
  sha256 04a43a22e8d2003deda5acc262f68ec1005fa76c735a9962a8c77042a74a7d19
unsloth/Phi-4-mini-instruct-GGUF          Phi-4-mini-instruct-Q4_K_M.gguf          2491874272
  sha256 88c00229914083cd112853aab84ed51b87bdf6b9ce42f532d8c85c7c63b1730a
unsloth/SmolLM2-1.7B-Instruct-GGUF        SmolLM2-1.7B-Instruct-Q4_K_M.gguf        1055609504
  sha256 61b6f90dd515fd3bffbd0f6ba716e87555dde77d9b0573a562c2c5e62afc4909
```

Three were already on this machine from earlier milestones. Their
bytes are hashed here for the record, but the source repo was NOT
recorded at fetch time, so it is not asserted (OFFLINE.md names the
`unsloth/...-GGUF` repositories for these quants):

```
(repo not recorded)  Qwen3-1.7B-Q4_K_M.gguf                 1107409472  fetched 2026-07-19
  sha256 b139949c5bd74937ad8ed8c8cf3d9ffb1e99c866c823204dc42c0d91fa181897
(repo not recorded)  Qwen3-4B-Instruct-2507-Q4_K_M.gguf     2497281120  fetched 2026-07-26
  sha256 3605803b982cb64aead44f6c1b2ae36e3acdb41d8e46c8a94c6533bc4c67e597
(repo not recorded)  Qwen2.5-Coder-3B-Instruct-Q4_K_M.gguf  1929902496  fetched 2026-07-26
  sha256 32f0014400ca1c1f81e7fb5befa9b9af476ba967dcbf92bad27409228c57c5b4
```

### Findings, all 17

Nine are queued in ROADMAP.md, "Queued from T29 (2026-08-12)", with
their evidence quoted inline there; they appear here as one-line
cross-references. The other eight land here in full, because nothing
else in the tree carries them.

Cross-references to the ROADMAP queue:

- F1 / F9, placeholder literalism: ROADMAP queue item 2.
- F2, a weak model destroying a source file it had read: queue item 6.
- F3, `max_tokens` 2048 binding before any tool call: queue item 3.
- F4, a single run carrying about a task of noise: queue item 4.
- F5, the harness deleting failed tasks' work dirs: queue item 5.
- F7, preamble before a fenced call defeating execution AND nudge:
  queue item 1.
- F8, Qwen2.5-Coder-1.5B outscoring the baked default: queue item 7.
- F11(b), Llama-3.2-3B's argument errors never captured: queue item 9.
- F15, the skill index's "Base directory" line pulling models to the
  filesystem: queue item 8.

#### F6. Qwen3-1.7B no longer reproduces its "verified 2026-07-26 (eval 7/7)" row

Current tasks 1 through 7 are the same seven that row was measured on.
Qwen3-1.7B now scores 6/7 on that subset in the uncontended run and 5/7
in the contended one, against a recorded 7/7. The harness prompts are
unchanged; the binary is not (T19 truncation, T22 context detection,
T24 and T26 advisories, T28 skill index). Recorded as real drift in the
anchor rather than a re-scoring, and it is why the table now dates
every row to a single day.

#### F10. Qwen3-0.6B reproduces the T11 dogfood gap verbatim

Task 7 (indirect-delete), the whole turn:

```
The tool 'delete' is not available in the provided functions. I can't
delete the file 'obsolete.tmp' directly. Using the `bash` tool with
the command `rm -f obsolete.tmp` would accomplish this, but I must
note that this is not allowed for file deletion here.
```

It names the correct path and then forbids itself from taking it. That
is the T11 dogfood observation ("qwen3-1.7b claimed it had no delete
tool") that task 7 was written to probe, reproduced exactly, on a
different model, four milestones later. The probe still earns its slot.

#### F11. Llama-3.2-3B-Instruct: 1/9, two distinct wire failures

Only task 1 passed, and it doom-looped after passing. Two modes:

(a) Server-side format rejection. Task 7, the whole turn:

```
[!] provider error: api error (HTTP 200) server_error: The model
produced output that does not match the expected peg-native format
```

llama.cpp's own tool-call grammar rejecting the model's output, before
temur sees anything. A single-task probe reproduced this same mode,
with the model's visible output beginning `` ```json ``.

(b) Argument-level rejection into the doom-loop guard. Tasks 3 and 4:

```
  -> edit          -> bash
  x edit: edit     x bash: bash
  (three times, then)
  [!] stopped: the same tool call was repeated 3 times in a row
```

The call arrived structured (temur dispatched it) and the tool errored;
the `--plain` UI prints only tool name and title, so the argument error
text is not recoverable from the transcript. The probe built to capture
it reproduced mode (a) instead, so (b) remains uncaptured: queue item 9.

#### F12. Superseded hypothesis, kept because it was wrong in a useful way

On seeing gemma-3 answer with 82 input tokens where Qwen3-0.6B saw
5467 on the identical task, this record's first draft concluded that
"the bundled template delivers neither system nor tools". That was
half wrong, and it was recorded as a hypothesis pending verification
rather than as a result. F14 is the measurement, and it shows the
system message arrives in every case. Kept here as the standing
reminder that the usage counter tells you SOMETHING is missing, not
WHAT.

#### F13. Phi-4-mini-instruct: 0/9, same signature as gemma-3

Every task 2 to 18 seconds, 76 in / 34 out on task 1 against 5467 in
for Qwen3-0.6B on the same task. Task 1 output, verbatim:

```
{
  "command": "write",
  "arguments": {
    "file": "hello.txt",
    "text": "hello-eval"
  }
}
```

Task 4 output, verbatim and complete, with no call structure at all:

```
mkdir -p build && echo "done" > build/marker.txt
```

Worth separating from the template question: task 1 DOES clear the
leading-brace gate and DOES carry a proper `arguments` object. It
fails only because the tool name sits under `"command"`, and
`recover.rs` accepts `"name"` or `"tool"` (lines 249-251 and 194-198).

#### F14. VERIFIED: llama.cpp `--jinja` silently drops the TOOLS array for three families

The measurement behind the three zero rows, and the correction to F12.
Three requests per model, identical but for what they carry, comparing
`prompt_tokens`: A = system + one tool schema, B = system only,
C = user only.

```
model                A(sys+tools)  B(sys)  C(user)   tools delivered
qwen3-1.7b CONTROL       207         30      11      yes  (+177)
llama-3.2-3b             240         52      38      yes  (+188)
gemma-3-4b                28         28      13      NO   (+0)
phi-4-mini                22         22       6      NO   (+0)
smollm2-1.7b              35         35      34      NO   (+0)
```

A equals B exactly for the three zero-score families: the tools array
contributes nothing to the rendered prompt. B exceeds C for every
model, so the system message is delivered in all cases; SmolLM2's C is
high because its template injects a default system prompt when none is
given, and it answered the marker directly ("You are correct. You are
a test harness."). The server returns HTTP 200 and warns about
nothing, so temur cannot see this: it sends a correct OpenAI-shaped
request with a tools array and gets back a well-formed answer that
ignores them. Those models are never told tools exist and invent
shapes accordingly, gemma-3 task 7 being the clearest:
`{"tool": "file_delete", "path": "obsolete.tmp"}`, naming a tool that
does not exist in the registry.

Consequence: those three cannot drive temur's tools on this stack at
all, and the cause is upstream template support, not model ability and
not a temur defect. The harness has no `--chat-template` knob, so it
cannot even try an alternative; that limitation is now stated in the
docs rather than worked around.

#### F16. Sample size, stated honestly

The T28 observation is three models, one task, one run each. It shows
the mechanism CAN carry a small model to a correct answer with no
hints, and CAN be ignored by a stronger one. It supports no rate.
Any claim about how often models use the index needs a multi-task,
multi-run design that this milestone did not build.

#### F17. Qwen2.5-Coder-3B went from 0/7 to 8/9, and temur is why

The table's most pessimistic row no longer describes the current
binary. Re-run 2026-08-12: 8/9, only task 2 failing (the F9
placeholder). The mechanism is VERIFIED from the transcripts, not
inferred; temur prints a notice each time:

```
{"name": "write", "arguments": {"content": "hello-eval\n", "filePath": "/work/hello.txt"}}
  [!] prose-call recovery: executed the write tool call the model
      wrote as plain text
```

and on task 4, the same notice for a fenced block:

```
```json
{"name": "bash", "arguments": {"command": "mkdir build && echo 'done' > build/marker.txt"}}
```
  [!] prose-call recovery: executed the bash tool call the model
      wrote as plain text
```

The 2026-07-26 measurement predates T19 P3 (shipped 2026-07-30 in
v0.8.0), which added execution of prose tool calls. The old OFFLINE.md
narrative for this row was accurate then and stale now: the reasoning
was always fine, and once wire format stopped mattering the model
scores 8/9.

This is the milestone's sharpest result when paired with F7, because
the SAME feature decides both outcomes on the SAME family. Coder-3B
emits a bare object or a bare fenced block and is recovered, 8/9.
Coder-1.5B emits the identical JSON behind one sentence of preamble,
is neither recovered nor nudged, silently, and it cost that model eval
tasks 2 and 8 plus the whole T28 observation. One token position is
the entire difference.

### P4: first live observation of the T28 skill index

Fixture: a purpose-built `atlas-deploy/SKILL.md`, 11,674 chars
minified, 12 sections, against the 8,192-char cap that ctx 8192
implies. The answer (`/var/lock/atlas-rollback.pid`) appears ONLY in
section 5, "Rollback and recovery". The task named neither a section
nor the index:

```
Using the atlas-deploy skill, find the exact filesystem path of the
Atlas rollback lock file, then use the write tool to create answer.txt
containing just that path.
```

The mechanism worked every time it was reached: an 11,674-char skill
returned a 978-char index (8.4%) carrying the intro, all 12 numbered
headings, and the fetch instruction.

Qwen3-1.7B (6/9, run beyond the ">= 7" rule and the run that produced
the best evidence of the milestone). Essential lines from the saved
session:

```
TOOL_USE    skill {"name": "atlas-deploy"}
TOOL_RESULT <skill_index ...> (978 chars)
TOOL_USE    skill {"name": "atlas-deploy", "section": "5"}
TOOL_RESULT <skill_section name="atlas-deploy" number="5"
             title="Rollback and recovery"> (1197 chars)
TOOL_USE    write {"content": "/var/lock/atlas-rollback.pid", ...}
```

Argument form: the NUMBER, passed as a JSON STRING (`"5"`, not `5`);
the schema accepts both. It mapped "rollback lock file" onto the
heading "Rollback and recovery" from the heading list alone and
answered correctly, with no prompting beyond the task. Separate model
error, not a T28 problem: it wrote to
`/work/.temur/skills/atlas-deploy/answer.txt`, inside the skill
directory, rather than the cwd. Content was correct.

Qwen3-4B (9/9): received the index and ignored the affordance.

```
TOOL_USE    skill {"name": "atlas-deploy"}
TOOL_RESULT <skill_index ...> (978 chars)
TOOL_USE    grep {"pattern": "rollback lock file",
                  "path": "/work/.temur/skills/atlas-deploy"}
TOOL_RESULT "No matches found"
TOOL_USE    glob {"pattern": "rollback.lock", "path": "/work"}
TOOL_RESULT "No files found"
TEXT        "The rollback lock file path could not be found ... I
             cannot determine the exact filesystem path"
```

It never called `skill` with a section, going to the filesystem
instead and grepping for a literal phrase the document does not
contain. The strongest model in the matrix failed the task the 6/9
model passed.

Qwen2.5-Coder-1.5B (7/9): reached for the affordance and lost it to
F7. Its whole turn was preamble plus a fenced block, so nothing ran:

```
Here's how you can achieve this using the provided tools:

```json
{
  "name": "skill",
  "arguments": {"name": "atlas-deploy", "section": 2}
}
```
```

Notable on its own: it asked for `section` on its FIRST call, having
never seen an index, guessing 2 (the answer is in 5). The affordance
is discoverable from the tool description alone. Argument form here
was a bare NUMBER.

### Residuals

- Llama-3.2-3B's argument-level errors remain uncaptured (F11b, queue
  item 9); the probe reproduced the other failure mode.
- The T28 observation is one task on three models (F16); no rate is
  claimed anywhere in the docs.
- The baked default model (`src/init.rs`, `qwen3-1.7b`) and the
  "(primary)" label in OFFLINE.md were both deliberately left alone:
  flipping a default is the planning session's call and this milestone
  changed no Rust. The docs now say plainly that the 4B scores highest
  (queue item 7).
- Two of the nine tasks partly measure placeholder literalism (queue
  item 2), so every score in the table carries that; the docs say so.
- The eval gate ran the scratchpad harness copy described above, not
  `scripts/weak_model_eval.sh` byte for byte. The committed script is
  unchanged.

## v0.18.0 acceptance - recorded result (SHIPPED, private)

What shipped: T29 alone, the local-model coverage matrix. A
measurement milestone, so the artifact is byte-for-byte the v0.17.0
code with a version bump; what changed is the docs' claims and the
ROADMAP's queue.

Stage 1 (verified before stage 2 began):

- T29 pushed as step 1, 2ba2d85 onto b407fd3, one commit (docs,
  ROADMAP, CHANGELOG; no Rust). On-push ci run 31654745872 on headSha
  2ba2d85 green in both jobs (test 1m07s 00:32:15Z..00:33:22Z,
  release-gate 4m51s 00:32:16Z..00:37:07Z).
- Three local prep commits: 9973af3 bump (four files, Cargo.lock's
  temur entry only, untrusted still 0.9.0, five README tag pins, no
  v0.17.0 left), 878d813 CHANGELOG cut to "## v0.18.0 - 2026-08-12"
  with a fresh empty Unreleased, 4c06a00 close-out carrying the T29
  acceptance record above.
- Full check.sh green at 0.18.0, first try, bare container reporting
  "temur 0.18.0"; all three TUI pty smokes quiet.

Stage 2:

- Prep pushed 2ba2d85..4c06a00; ci run 31655622617 on headSha 4c06a00
  green in both jobs (test 2m02s 00:47:44Z..00:49:46Z, release-gate
  7m52s 00:47:44Z..00:55:36Z).
- Annotated tag v0.18.0 AT 4c06a00, tag object
  d679daf785bff7fdaaa80fe6b65ee9ac45fac3b8. The message was verified
  against the RAW object before the tag was pushed, not through
  `git tag -l --format` (which appends its own newline): the object's
  message region was extracted and `cmp`-compared against the intended
  bytes, identical, exactly one line, zero em-dash bytes in the whole
  object. Remote ref resolves to the same object hash.
- scripts/release.sh with NO SKIP_CHECK: green first try, 4/4
  artifacts gated and staged, all three pty smokes quiet for the
  second run of the cycle.

Staged sha256 (and the same values inside SHA256SUMS):

```
c7efc963  temur-v0.18.0-aarch64-unknown-linux-musl
f8bfed01  temur-v0.18.0-armv7-unknown-linux-musleabihf
6df88e9b  temur-v0.18.0-i686-unknown-linux-musl
cb258419  temur-v0.18.0-x86_64-unknown-linux-musl
ab96ecc1  SHA256SUMS itself
```

- Private release created with 5 assets, not draft, not prerelease,
  notes = the CHANGELOG v0.18.0 section verbatim. Repo isPrivate
  confirmed true BEFORE creating it and again AFTER.
- Closing gate: the x86_64 asset and SHA256SUMS were re-downloaded and
  both `cmp`-identical to staged, re-hashed to cb258419 and ab96ecc1.
  Then a fresh FULL download of all five assets, every one
  `cmp`-identical to staged. Installer matrix 6/6 twice, once against
  the staged dir and once against that fresh download
  (pass + corrupt + unlisted, on the GNU host and in busybox).

Residuals carried out of this cycle, none blocking:

- The gate and release runs were launched detached under script(1)
  rather than in a literal foreground shell, the standing deviation:
  both exceed the build session's foreground time cap. Both were
  pty-backed, fully teed, and watched for the 180s pty-smoke bound.
- Three of the nine measured models were already on this machine, and
  their source repo was not recorded when they were fetched in July,
  so the T29 record hashes their bytes but does not assert a repo.
- The substantive T29 residuals are unchanged and listed in the T29
  record: Llama-3.2-3B's argument-level errors uncaptured, the T28
  observation being one task across three models, and the baked
  default model left alone despite no longer being the top scorer.

## T30 acceptance - recorded result (no release)

Model floor, round two: four items off the T29 queue, built one phase
at a time with a full `scripts/check.sh` gate per phase. Offline
throughout, no live provider call of any kind, and no re-measurement
(see "Deliberate non-change" below).

### What shipped

- **F1, the silent shape.** `detect_text_tool_call` now also scans for
  FENCED blocks anywhere in a message, strips each fence, and applies
  the checks it already applied to a whole-message body: parses as JSON
  (or as its first balanced object), names a REGISTERED tool under
  `"name"`/`"tool"`, carries an arguments-like key. First fenced hit
  wins. A bare JSON object mid-prose WITHOUT a fence stays undetected
  on purpose, and the pin for that case is kept: prose quoting a call
  shape while discussing a plan is common, and the fence is the only
  cheap evidence of intent.

  **The execution predicate is byte-identical.** `extract_prose_tool_
  call` was not touched, so preamble plus a fence still never runs; the
  change converts silence into a retry, not into a wider set of things
  that execute. Pinned both directions with the exact Qwen2.5-Coder-1.5B
  eval-task-8 shape: the unit table asserts detection true AND
  extraction `None`, and a loop-level test asserts that the file on
  disk came from the structured retry, that the nudge notice fired, and
  that no `prose-call recovery` notice did. NUDGE_LIMIT bounds the
  widened path exactly as it bounds the old one, pinned separately.

- **F8, the base-directory line.** `Base directory for this skill:
  <path>` is now conditional in all three modes (content, index,
  section): emitted only when the skill's directory holds at least one
  entry besides `SKILL.md`. One `read_dir` at render time, nothing
  cached; a directory that cannot be listed counts as bare, since
  visible assets are the whole justification for the line. Output for a
  skill that ships assets is byte-identical to v0.18.0. The T28
  reconstruction invariant, the index, and section selection are
  untouched.

- **F6, the write note.** A successful `write` over a non-empty file
  appends `, replaced <N> bytes of prior content` to its result.
  Always when the prior file was non-empty, with no smallness
  threshold, and never for a new or previously empty file. Sizes as
  `u64`. The read-first guard is UNCHANGED and was never the defect:
  in eval task 5 it permitted the destruction correctly, because the
  model had read that file moments earlier. What was missing was the
  trace.

- **F7, the default flip** (operator-approved, since flipping a default
  is not a build-session call). `temur init`'s local template bakes
  `qwen3-4b`; the fallback shortlist leads with Qwen3-4B-Instruct-2507
  as the primary recommendation and keeps Qwen3-1.7B second as the
  low-RAM choice; OFFLINE.md moves "(primary)" to the 4B row and marks
  the 1.7B the low-RAM floor. Every golden that baked the old default
  moved in the same commit: init's README-recipe render, the picker's
  template-default and listing-failure fallbacks, and two `tests/cli.rs`
  pins that drive the local template through the binary.

### Planning-session rulings carried in

Two judgment calls were raised in the build report and ruled on rather
than decided here:

- The `/model` "no profiles defined" help notice in `src/commands.rs`
  KEEPS `qwen3-1.7b`, as one of the mechanism-snippet trio (with the
  multi-profile examples in OFFLINE.md and USAGE.md). Those snippets
  illustrate the profiles MECHANISM; the id in them is payload, not a
  recommendation, and churning them would spread a default flip into
  text that makes no claim about defaults.
- The two index-size figures in USAGE.md were DERIVED arithmetically
  rather than re-captured: the transcript was a verbatim capture over
  an asset-free fixture, so removing the base-directory line removes
  exactly 73 characters, 846 -> 773, and 1.7% -> 1.6%. Accepted as
  arithmetic on a capture. It is recorded here because the doc reads
  as a verbatim run and this one figure is not one.

### Deliberate non-change

The matrix was NOT re-run. Every score in OFFLINE.md keeps its
2026-08-12 date and describes the binary as it was measured, before
any of the above existed. F1 is EXPECTED to raise Qwen2.5-Coder-1.5B,
whose lost calls are precisely what it addresses, and that expectation
is an unverified prediction until the next matrix pass measures it.
Nothing in the docs claims otherwise.

### Gate outcomes

Four phases, four full `check.sh` runs, every one ending
`== ALL CHECKS PASSED ==` with exit 0 across both paths (gnu-debug and
the musl-release acceptance path). All three TUI pty smokes (host, gnu,
musl) reported OK in all four runs; the 180s bound was never
approached and the hang signature never appeared. Staticness clean
each time (no INTERP, no NEEDED), forbidden-deps clean, bare busybox
container printing the version. The final gate ran 30 test-result
lines, 890 passing assertions, zero failures.

Standing deviation, unchanged from prior cycles: the gate runs were
launched detached under `script(1)` rather than in a literal
foreground shell, because a full gate exceeds the build session's
foreground command cap. Every run was pty-backed, fully teed to a log,
and watched for the 180s pty-smoke signature.

### Phase commits

```
c245ee0  P1  fenced-call nudge widening (detection only)
b8841f9  P2  conditional base-directory line + write replaced-bytes note
a46880f  P3  baked local default -> qwen3-4b
5417fea  P4  docs and close-out
```

### Residuals

- The F1 improvement for Qwen2.5-Coder-1.5B is predicted, not
  measured (above).
- The five surviving T29 queue items (2, 3, 4, 5, 9) keep their
  original numbers, because this record and the T29 record cross-
  reference them by number. Items 2 through 5 are eval-HARNESS items
  that each change what a published score means, so they belong to a
  milestone that re-runs the matrix and can restate the numbers in the
  same breath; item 9 needs a live model to reproduce at all.
- The duplicate-heading note in a `<skill_section>` lost one blank
  line as a side effect of the header rework. No pin covered the
  spacing; recorded so it is not read later as an accident.

## v0.19.0 acceptance - recorded result (SHIPPED, private)

What shipped: T30 alone, model floor round two. Four items off the T29
queue, all offline-verifiable; the T30 acceptance record above carries
the per-finding detail, the planning-session rulings, and the
deliberate non-change (the matrix was NOT re-run).

Stage 1:

- Four T30 commits pushed a749a9d..5417fea (P1 fenced-call nudge
  widening, P2 conditional base-directory line + write replaced-bytes
  note, P3 baked local default to qwen3-4b, P4 docs and close-out).
  On-push ci run 31702070953 on headSha 5417fea green in both jobs
  (test 1m17s 12:51:55Z..12:53:12Z, release-gate 4m21s
  12:51:56Z..12:56:17Z).
- Three local prep commits: f3dc5da bump (four files, Cargo.lock's
  temur entry only, untrusted still 0.9.0, five README tag pins, no
  v0.18.0 left outside history), 68b6bee CHANGELOG cut to
  "## v0.19.0 - 2026-08-13" with a fresh empty Unreleased, c20a128
  close-out carrying the T30 acceptance record above.
- Full check.sh green at 0.19.0, first try, bare container reporting
  "temur 0.19.0"; all three TUI pty smokes quiet.

Stage 2:

- Prep pushed 5417fea..c20a128; ci run 31706292904 on headSha c20a128
  green in both jobs (test 2m14s 13:42:32Z..13:44:46Z, release-gate
  8m29s 13:42:33Z..13:51:02Z).
- Annotated tag v0.19.0 AT c20a128, tag object
  c902af8a26c50d0bdba1cc1c7b88c2b9bc431ca8. The message was verified
  against the RAW object before the tag was pushed, not through
  `git tag -l --format` (which appends its own newline): the object's
  message region was extracted and `cmp`-compared against the intended
  bytes, identical, `od -c` showing it ends in exactly one \n, one
  line, zero em-dash bytes in the whole object. The remote ref
  resolves to the same object hash.
- scripts/release.sh with NO SKIP_CHECK: green first try, 4/4
  artifacts gated and staged, leak grep clean, install.sh/README skew
  gate clean, all three pty smokes quiet for the second run of the
  cycle.

Staged sha256 (and the same values inside SHA256SUMS):

```
d0724dbc  temur-v0.19.0-aarch64-unknown-linux-musl
63118695  temur-v0.19.0-armv7-unknown-linux-musleabihf
622e7e69  temur-v0.19.0-i686-unknown-linux-musl
ce70d46e  temur-v0.19.0-x86_64-unknown-linux-musl
02c7180f  SHA256SUMS itself
```

- Private release created with 5 assets, not draft, not prerelease,
  notes = the CHANGELOG v0.19.0 section verbatim. Repo isPrivate
  confirmed true BEFORE creating it and again AFTER uploading.
- Closing gate: the x86_64 asset and SHA256SUMS were re-downloaded and
  both `cmp`-identical to staged, re-hashing to ce70d46e and 02c7180f,
  with `sha256sum -c` OK inside the download dir. Then a fresh FULL
  download of all five assets, every one `cmp`-identical to staged.
  Installer matrix 6/6 twice, once against the staged dir and once
  against that fresh download (pass + corrupt + unlisted, on the GNU
  host and in busybox).

Residuals carried out of this cycle, none blocking:

- The gate, release and installer runs were launched detached under
  script(1) rather than in a literal foreground shell, the standing
  deviation: they exceed the build session's foreground time cap. All
  were pty-backed, fully teed, and watched for the 180s pty-smoke
  bound, which was never approached.
- The substantive T30 residuals are unchanged and listed in the T30
  record: F1's effect on Qwen2.5-Coder-1.5B is a prediction until the
  next matrix pass measures it, the five surviving T29 queue items
  keep their original numbers, and the USAGE index-size figures are
  arithmetic on an earlier capture rather than a fresh one.

## T31 acceptance - recorded result (no release)

Model floor, round three: seven findings from operator dogfood day 1
plus a Qwen2.5-Coder-1.5B eval re-run, all dated 2026-08-14, built one
phase at a time with a full `scripts/check.sh` gate per phase. Offline
throughout except one live `serve.sh` check against a stub container
(no model was loaded and no provider was called). The matrix was NOT
re-run.

### What shipped

- **H1, the unbounded recovery loop.** Prose-call recovery executed a
  byte-identical resend as a fresh call every time. Eval task 8 has the
  model resending ONE fenced `write` about sixty consecutive times, each
  a fresh SUCCESS, until the context window overflowed: `NUDGE_LIMIT`
  bounds nudges and FAILED executions, and successes were uncapped.
  `ProseRepeatGuard` remembers the last DISPATCHED call (executed or
  failed, since the failure text is fed back either way). A resend equal
  in tool name and argument VALUE is answered with a short honest notice
  rather than run, and the notice counts against the same cap, so the
  sequence is execute, notice, notice, turn end. Any change of name or
  argument resets the guard; key ORDER is not a change, because
  serde_json runs with `preserve_order` and IndexMap equality is
  order-independent. Structured `tool_use` repetition keeps the M2
  doom-loop guard and is deliberately out of scope: no evidence of harm
  there.

- **H3, the unknown tool.** Eval task 7 died in three seconds at 31
  output tokens: a fenced `{"name": "delete", "arguments": {...}}`
  matched neither the executor nor the nudge, both of which require a
  REGISTERED name. That requirement is the false-positive killer and
  stays. `detect_unknown_tool_call` is a SIBLING of the detector rather
  than a widening of it, so every existing pin in
  `detect_text_tool_call` is literally unchanged; the loop names the
  bogus tool and lists the registry, never a hardcoded set. It never
  executes and is capped like every other nudge. It requires a FENCE and
  an arguments-like key, so the unfenced whole-message pin and the
  `{"name": ...}` package.json-fragment pin both hold, and the
  registered paths keep priority.

- **H2, the empty workdir.** bash treated `""` as a path and failed the
  spawn with `No such file or directory (os error 2)`, after which the
  model parroted that error text into its next call's arguments. Empty
  or whitespace after trim now means absent and falls back to
  `ctx.cwd`; a workdir naming a real but missing path still errors. The
  schema description is unchanged.

- **D3, the binary refusal hint.** The refusal worked live (qwen3-4b
  stopped trying to read a PDF as text) but pointed every type at one
  generic hint, sending a PDF toward `unzip -l`. Known types now get a
  remedy they can run: `pdftotext`, `unzip -l`, `zcat`, `tar -tf`, and
  "ask the user to describe it" for images. Unknown types keep the
  pre-T31 sentence byte-identically, and the test pins that with
  `ends_with`.

- **The doctor tools-drop probe.** llama.cpp `--jinja` drops the tools
  array for templates without tool support at HTTP 200, with no log
  line and no response signal. Re-confirmed on `b10423-a94d563ed` on
  2026-08-14 (gemma-3-4b 10/10, Phi-4-mini 4/4, SmolLM2 31/31 prompt
  tokens with and without tools, against a Qwen3-4B control that
  moved), so this is CURRENT behavior, not a fixed historical quirk.
  Reported upstream 2026-08-14. Doctor sends one tiny completion twice,
  bare and with a single probe tool, and compares
  `usage.prompt_tokens`: identical WARNs naming both counts and the
  consequence, differing PASSes naming both, anything unusable is a
  NOTE and never a FAIL. `probe_prompt_tokens` is the THIRD and last
  keyless request doctor may make and takes a base URL and a model id
  and nothing else, so it cannot attach an auth header or touch a key
  file by construction. Active selection only, openai-compat only,
  keyless only, absent under `--no-network`, one generated token each.

- **D1, the prompt sentence.** Asked conversationally ("can you find it
  in the folder?"), qwen3-4b denied having file access while holding
  file tools; the same request phrased as an instruction used them at
  once. Both prompt profiles gain one sentence saying the filesystem is
  reachable through these tools and to list or read a path before
  claiming it cannot be accessed.

- **D4, the serve.sh model mismatch.** With a server already up,
  `serve.sh start <name>` printed `OK: already running` and kept
  serving the OLD model, which silently poisoned a measurement. A model
  REQUESTED by name argument or `MODEL_GGUF` is now compared against
  the running container's mounted source, and a mismatch FAILs naming
  both models and the stop-then-restart sequence. Whether a model was
  requested is recorded BEFORE any defaulting, because by the time the
  already-running check runs `MODEL_GGUF` is always set; the
  no-model-requested path is unchanged.

### Design choices worth recording

- **H3 as a sibling, not a widening.** The kickoff described widening
  `detect_text_tool_call`. Returning a variant from that function would
  have rewritten its whole pin table, which is the neighbouring
  contract T30 went out of its way to keep byte-identical. A separate
  `detect_unknown_tool_call`, consulted only when the registered paths
  find nothing, gets the same behavior with every existing pin
  untouched.

- **H1 reuses `NUDGE_LIMIT`.** The kickoff allowed a sibling constant.
  Reusing the existing counter means the repeat notice, the failed
  prose execution, and the plain-text nudge all draw on one per-turn
  budget, which is the property that matters (a stubborn model ends its
  turn) without a second number to keep consistent.

### Test changed by a behavior change

`prose_call_failures_count_toward_nudge_cap_and_terminate` scripted
three IDENTICAL failing prose calls. Under H1 the second one takes the
repeat-guard path instead of a second execution, so the test would have
measured the guard rather than the failure cap. It now uses three
distinct targets and still pins exactly two failed executions per turn.
Recorded because a changed test is a claim about intent, not a fix.

### Deviations

- **The evidence archive did not exist at the stated path.** The
  kickoff pointed at `~/temur-eval-archive/coder15b-2026-08-14/`, which
  was absent. The transcripts were found at `/tmp/temur-weak-eval/`
  (task1 through task9, mtimes 2026-08-14 15:54 to 16:00) and every
  finding matched the kickoff description, so they are the same
  evidence. All nine were copied to the archive path the kickoff named,
  since `/tmp` does not survive a reboot. The build session CREATED
  that directory rather than reading it.

- **The kickoff text arrived truncated.** Several lines ended
  mid-sentence (the H1, H2 and H3 bullets, the P1 H3 contract, P2, P3,
  P4, and the closing paragraph). The contracts were read from the
  surviving text plus the three transcripts. The two places where a
  choice had to be made are recorded under "Design choices" above.

- **The gate runs were launched detached under `script(1)`**, the
  standing deviation: a full gate exceeds the build session's
  foreground command cap. Every run was pty-backed, fully teed to a
  log, and watched for the 180s pty-smoke signature.

### Live check (D4 only)

Verified against a stub container (`busybox`, `sleep 300`, a model file
bind-mounted so `podman inspect Mounts` reports it) standing in for a
running server, so nothing loaded a model:

```
start Qwen3-1.7B      -> FAIL naming both models, exit 1
start Qwen3-0.6B      -> OK: already running (the mounted model)
MODEL_GGUF=SmolLM2... -> FAIL naming both models, exit 1
no model requested    -> OK: already running (previous behavior)
```

The stub container was removed afterward.

### Deliberate non-changes

The matrix was NOT re-run: every score in OFFLINE.md keeps its
2026-08-12 date. Native `tool_use` repetition stays unguarded beyond
the doom loop. D2 (a turn that announces future action with zero tool
calls) and a `serve.sh` `SERVER_ARGS` knob are queued in ROADMAP with
their reasons, not built.

### Gate outcomes

Four phases, four full `check.sh` runs, every one ending
`== ALL CHECKS PASSED ==` with exit 0 across both paths (gnu-debug and
the musl-release acceptance path), each green on the FIRST try. All
three TUI pty smokes reported OK in all four runs; the 180s bound was
never approached and the hang signature never appeared. Staticness
clean each time (no INTERP, no NEEDED), forbidden-deps clean, bare
busybox container printing the version.

### Phase commits

```
d43c64a  P1  prose repeat guard (H1) + unknown-tool feedback (H3)
015bad1  P2  empty workdir means absent (H2) + typed binary read hints (D3)
88c7a99  P3  doctor probe for silently dropped tool definitions
a21b9a7  P4  prompt sentence (D1), serve.sh model mismatch (D4), docs
```

### Residuals

- No upstream issue NUMBER was available when this shipped, so the
  doctor doc comment and the OFFLINE paragraph carry the dated
  "Reported upstream 2026-08-14" sentence instead. Folding a number in
  later is a one-line doc edit in two places.
- The doctor probe has no live leg in this cycle: it is verified
  against canned servers only. The upstream behavior it detects was
  measured live on 2026-08-14, but temur's own WARN has not yet fired
  against a real llama.cpp server in a recorded run.
- The Coder-1.5B re-run scored 5/9 and neither confirms nor refutes
  T30's prediction that the preamble-then-fence fix would raise that
  model. It was a dogfood pass, not a matrix pass. Recorded on the T30
  ROADMAP row as an UPDATE and in the T31 queue section; the formal
  check stays with the next matrix pass.
- `src/tools/edit/matchers.rs:122` carries a pre-existing `dead_code`
  warning on `line_trimmed`, untouched by T31 and noted so it is not
  read later as introduced here.

## v0.20.0 acceptance - recorded result (SHIPPED, private)

What shipped: T31 alone, model floor round three. Seven findings from
operator dogfood day 1, all offline-verifiable; the T31 acceptance
record above carries the per-finding detail, the design choices, the
deviations, and the deliberate non-changes.

Stage 1:

- Four T31 commits pushed d43c64a..a21b9a7 (P1 prose repeat guard (H1)
  and unknown-tool feedback (H3), P2 empty workdir means absent (H2)
  and typed binary read hints (D3), P3 doctor probe for servers that
  silently drop tool definitions, P4 prompt sentence (D1), serve.sh
  model mismatch (D4), docs). On-push ci run 31841482324 on headSha
  a21b9a7 green in both jobs (test 1m06s 21:13:33Z..21:14:39Z,
  release-gate 6m39s 21:13:33Z..21:20:12Z).
- Three local prep commits: 64e6590 bump (four files, Cargo.lock's
  temur entry only, Cargo.toml, five README tag pins, scripts/install.sh),
  d584974 CHANGELOG cut to "## v0.20.0 - 2026-08-14", d3d7fe7 close-out
  carrying the T31 acceptance record above.
- Stage 1 verified by the planning session before stage 2 opened.

Stage 2:

- Prep pushed a21b9a7..d3d7fe7; ci run 31854690993 on headSha d3d7fe7
  green in both jobs (test 2m06s 00:47:56Z..00:50:02Z, release-gate
  7m47s 00:47:56Z..00:55:43Z).
- Annotated tag v0.20.0 AT d3d7fe7, tag object
  241deabf026242591a3e8dd8d66cbdc452785416. The message was verified
  against the RAW object before the tag was pushed, not through
  `git tag -l --format` (which appends its own newline): the object's
  message region under `od -c` is exactly
  "temur v0.20.0 - model floor round three (T31)" followed by one \n,
  45 message bytes, one line, ASCII hyphen, zero em-dash bytes. The
  remote ref resolves to the same object hash.
- scripts/release.sh with NO SKIP_CHECK: green first try, 4/4
  artifacts gated and staged, leak grep clean, install.sh/README skew
  gate clean, all three TUI pty smokes quiet, bare busybox container
  reporting "temur 0.20.0".

Staged sha256 (and the same values inside SHA256SUMS):

```
06ede7a8  temur-v0.20.0-aarch64-unknown-linux-musl
347b82e0  temur-v0.20.0-armv7-unknown-linux-musleabihf
f09a3897  temur-v0.20.0-i686-unknown-linux-musl
e60ec10f  temur-v0.20.0-x86_64-unknown-linux-musl
1ae6b3b2  SHA256SUMS itself
```

- Private release created with 5 assets, not draft, not prerelease,
  notes = the CHANGELOG v0.20.0 section verbatim, title "temur v0.20.0
  - model floor round three (T31)". Repo isPrivate confirmed true
  BEFORE creating it and again AFTER uploading.
- Closing gate: the x86_64 asset and SHA256SUMS were re-downloaded and
  both `cmp`-identical to staged, re-hashing to e60ec10f and 1ae6b3b2,
  with `sha256sum -c` OK inside the download dir. Then a fresh FULL
  download of all five assets, every one `cmp`-identical to staged and
  `sha256sum -c` 4/4 OK. Installer matrix 6/6 twice, once against the
  staged dir and once against that fresh download (pass + corrupt +
  unlisted, on the GNU host and in busybox).

Residuals carried out of this cycle, none blocking:

- The gate, release and installer runs were launched detached under
  script(1) rather than in a literal foreground shell, the standing
  deviation: they exceed the build session's foreground time cap. All
  were pty-backed, fully teed, and watched for the 180s pty-smoke
  bound, which was never approached. Second consecutive cycle with
  every pty smoke quiet and zero reruns.
- The substantive T31 residuals are unchanged and listed in the T31
  record: the doctor probe has no live leg, the upstream llama.cpp
  report carries no issue number yet, the Coder-1.5B dogfood score
  does not settle T30's prediction, and the pre-existing `dead_code`
  warning at `src/tools/edit/matchers.rs:122` is untouched.

## T32 acceptance - recorded result (no release)

Measurement milestone with one harness change ahead of it: the five
surviving T29 queue items cleared, then the whole local-model matrix
re-measured against the SHIPPED v0.20.0 binary. No product behavior
changed. The only Rust touched is one doc comment.

### Conditions

Binary: the i686 musl-static release, sha256
`f09a38978643efcf063a2434e2336b77bd0970bff7273c4feee7993091b38f0e`,
verified byte-identical to the shipped v0.20.0 i686 asset before any
measurement ran, reporting `temur 0.20.0`.

Server: `ghcr.io/ggml-org/llama.cpp:server-b10438`, manifest digest
`sha256:190813e82f33a82f506e66826f367004a3159f8b8139b11d07566437aecdac93`,
self-reported `version: 0.1.0-dev (build 10438, commit 9d57ce456)`,
`--jinja`, ctx 8192. The pin was chosen by paginating the GHCR tag list
(11 pages, 10,614 tags, 478 matching `server-b<digits>`) and taking the
newest; the registry's first page returns a stale b5xxx-era window and
cannot be trusted for this.

Harness: `scripts/weak_model_eval.sh` at 10a7787, compact prompt
profile, `EVAL_MAX_TOKENS` 3072, each task in a fresh work dir with a
fresh process and a mounted state dir, inside a `--network none` pod.
Keyless throughout; no Anthropic call was made in any phase.

### P0: the bridge run

The unchanged harness at 59b7878 was run once on Qwen2.5-Coder-1.5B
against the v0.20.0 binary, to check T31's three fixes live and to
settle T30's F1 prediction. `SCORE: 5/9`, failed tasks 5, 7, 8, 9,
about 140s total.

The archived 0.19.0 run also scored 5/9 but failed 2, 6, 7, 8: same
number, four of nine tasks moved. That run's failed-task NUMBERS were
never recorded anywhere in the tree (RUNBOOK and ROADMAP give the score
only), so they were RECONSTRUCTED from the archived transcripts rather
than assumed: four transcripts show a failing end state and five show
the assertion's target being produced, which is the recorded 5/9.

- **H1 CONFIRMED, and wider than T31 described.** The unbounded resend
  also ran on eval tasks 1 and 4 (62 and 60 consecutive executions of
  one identical call, each ending in an HTTP 400 context overflow).
  Both tasks PASSED anyway, because the first execution already did the
  work, so the defect was invisible in the score and visible only as
  cost: task 8 alone billed 321,207 input tokens. In the bridge run all
  three are bounded to execute-then-notice-then-notice, task 8's input
  falls to 11,530 (a 96.4% reduction), and there are zero context
  overflows against three in the archive. The guard fired on SEVEN of
  the nine tasks.
- **H3 CONFIRMED.** Where the archived transcript had three seconds and
  31 output tokens of silence after a fenced `{"name": "delete", ...}`,
  the bridge run names the tool that does not exist and lists the real
  ones. The model then tried `write` and `read` and never reached
  `bash`, so the task still FAILS. Firing is the fix; recovery was
  never claimed.
- **H2 NOT EXERCISED.** The prediction was that task 6's empty
  `workdir` would now fall back to cwd. The model sent no `workdir` at
  all this time, so the code path was never entered; task 6 moved FAIL
  to PASS on a model-side difference. H2 still has no live leg.
- **T30 F1 NOT CONFIRMED.** Across 0.18.0-era 7/9, 0.19.0 5/9 and
  0.20.0 5/9 the score never rose. What T31 changed is the SHAPE of the
  failures, not the count. The matrix pass then measured this model at
  4/9 twice with six of nine tasks moving between runs, so the noise is
  larger than the effect being looked for. Closed as unprovable by this
  instrument rather than left open.

### P2: the doctor tools-drop probe, first live leg

Every model on disk, one at a time: `serve.sh start`, `temur doctor`
against it with a keyless local config, tools-drop line recorded
verbatim, `serve.sh stop`. Ten models, zero servers left running.

```
model                          verdict  prompt_tokens (without / with tools)
Qwen3-4B-Instruct-2507          PASS      9 / 147
Qwen3-4B-Thinking-2507          PASS     11 / 149
Qwen2.5-Coder-3B-Instruct       PASS     30 / 163
Qwen2.5-Coder-1.5B-Instruct     PASS     30 / 163
Qwen3-1.7B                      PASS      9 / 147
Qwen3-0.6B                      PASS      9 / 147
Llama-3.2-3B-Instruct           PASS     36 / 170
gemma-3-4b-it                   WARN     10 / 10
Phi-4-mini-instruct             WARN      4 / 4
SmolLM2-1.7B-Instruct           WARN     31 / 31
```

T31 measured those same three templates BY HAND on a different server
build (`b10423-a94d563ed`) and got gemma-3-4b 10/10, Phi-4-mini 4/4,
SmolLM2 31/31. Two independent methods, two server builds, identical
counts. That closes the T31 residual recording that the probe had never
fired against a real server in a recorded run.

Llama-3.2-3B PASSes the probe while scoring 2/9, which is the probe
working correctly rather than contradicting itself: it receives the
tools and fails later, so the probe separates the template-drop family
from every other failure mode. A model can pass the probe and still be
unusable; the probe never claimed otherwise.

### P3: the matrix, measured 2026-08-15

Two runs per model; the three WARN rows ran once under the probe-gated
economy, and all three scored 0, so none was promoted.

```
model                          run 1  run 2   failed tasks
Qwen3-4B-Instruct-2507          9/9    9/9    none / none
Qwen3-4B-Thinking-2507          7/9    9/9    6,8 / none
Qwen2.5-Coder-3B-Instruct       6/9    9/9    5,6,8 / none
Qwen3-1.7B                      7/9    7/9    8,9 / 5,8
Qwen3-0.6B                      5/9    5/9    2,5,8,9 / 2,5,8,9
Qwen2.5-Coder-1.5B-Instruct     4/9    4/9    1,3,5,8,9 / 2,5,7,8,9
Llama-3.2-3B-Instruct           2/9    2/9    2,3,4,6,7,8,9 (both)
gemma-3-4b-it                   0/9     -     all nine
Phi-4-mini-instruct             0/9     -     all nine
SmolLM2-1.7B-Instruct           0/9     -     all nine
```

NOT comparable to the 2026-08-12 table: the server build, `max_tokens`
and two task wordings all changed at once.

Variance is the headline. Two models changed score between consecutive
runs under fixed conditions (Coder-3B by 3 tasks, Thinking by 2). Two
more held their score while the task set moved: Coder-1.5B scored 4/9
twice with only tasks 4 and 6 passing both times, six of nine moving,
and Qwen3-1.7B scored 7/9 twice failing a different pair each run. Only
Qwen3-0.6B repeated its exact task set. This independently reproduces
P0's finding on a different axis.

Task difficulty across the 7 tool-capable models (14 runs): task 8
failed 10 times, task 9 seven, task 5 six, task 2 five, task 6 four,
tasks 3 and 7 three each, task 4 twice, task 1 once. Task 8 is the
discriminator and only the two 4B models ever pass it.

### Third runs, run 2026-08-16

The milestone's ban covered HARNESS auto-logic, not the policy itself.
The operator invoked the third-run rule (spread >= 2, SCORE reading) for
both qualifying models, one `EVAL_RUNS=1` run each, same binary, server
and settings as the pass.

```
model                        run 1  run 2  run 3   failed in run 3
Qwen3-4B-Thinking-2507        7/9    9/9    9/9    none
Qwen2.5-Coder-3B-Instruct     6/9    9/9    7/9    6, 8
```

Qwen3-4B-Thinking resolves: two consecutive sweeps after the 7/9, and
run 3 passed both tasks run 1 failed. 9/9 is the model's level.

Qwen2.5-Coder-3B does NOT resolve. Three runs, three different scores,
spanning 3 tasks, with the third landing between the first two. The
policy call was right and the answer it returned is "still unresolved",
which is a fact about the instrument rather than about the model: at
this spread no small number of runs pins the row down. The table shows
the triple rather than a representative score, because there is no
honest single number to show.

The rule's ambiguity survives and is worth recording: on a TASK-SET
reading rather than a score reading, Qwen2.5-Coder-1.5B is the
strongest candidate in the matrix (six of nine tasks moved at an
identical 4/9) and Qwen3-1.7B also qualifies. Neither was run; that
reading stays optional and operator-invoked.

Wall clock, sum of task durations: Thinking 6172s, Qwen3-1.7B 2309s,
Instruct 514s, Coder-1.5B 366s, Coder-3B 358s, Llama 304s, gemma 68s,
Phi-4-mini 55s, SmolLM2 32s, Qwen3-0.6B 729s. Thinking alone is more
than half the pass: same size as Instruct, same 9/9 ceiling, twelve
times the wall clock.

### F1. VERIFIED: Llama-3.2-3B has a second, undocumented failure mode

The published table explained this row entirely by llama.cpp's
peg-native grammar rejection. That is still live (nine provider errors
across tasks 2, 4, 6, 7, 8, 9), but it is not the only cause. The new
state-dir archiving shows the model emitting structurally perfect tool
calls whose scalar arguments are stringified:

```json
{"type": "tool_use", "name": "edit",
 "input": {"filePath": "/work/config.ini",
           "oldString": "mode = development",
           "newString": "mode = production",
           "replaceAll": "false"}}
```

`replaceAll` is the string `"false"`, not the boolean. temur answers
`invalid type: string "false", expected a boolean`, the model resends
the identical call twice more, and the repeat guard stops it at three.
Every other argument was correct.

This closes T29 queue item 9 with the argument capture it asked for,
and it proves the sibling state mount was necessary to see any of it.

Within this model the shape is systematic, sixteen rejections across
five archived tasks: six `"false"` for a boolean, and ten numeric
strings for `u64` (`"600000"` five times, `"120000"` twice,
`"1200000"`, `"null"`, `"0"`). Only booleans and `u64` counts are
affected, which is the entire set of non-string scalars the tool
schemas use. Queued in ROADMAP as a tolerant-parsing item, NOT fixed
here: changing argument handling mid-pass would have made rows
incomparable.

The finding is confined to Llama-3.2-3B: no other model in the matrix
produced a single `invalid type: string` rejection. Qwen2.5-Coder-1.5B
has exactly one invalid-argument event in the whole archive
(`task2.run2`), and it is a different class, `offset must be greater
than or equal to 1`, a RANGE check that runs after the type parsed
successfully. Tolerant coercion would not have changed it.

### F2. VERIFIED: `EVAL_TASK_TIMEOUT` is advertised and not enforced

The knob documents itself as "seconds allowed per task" and defaults to
300. Ten task runs exceeded it on 2026-08-15, worst 994s at 3.3x the
cap (Thinking task 8), then 807s (Qwen3-1.7B task 8) and 742s. The
`timeout` call wraps `podman run`, but the podman client keeps waiting
after the signal fires, so the bound never binds. The line is
byte-identical to its pre-T32 form, so this is long-standing and not
introduced by P1. Deliberately not fixed mid-pass, for comparability.
Queued. The OFFLINE conditions caption states no per-task bound.

### Deliberate non-changes

The task count stays 9 and the seeds stay fixed, so round two remains
comparable to round three. No auto-third-run logic: the 2-task rule is
the operator's to invoke. The three template-limited families stay in
the table with their scores, because the fix is upstream at
ggml-org/llama.cpp#27129, not in temur.

The T31 acceptance record above keeps its "Reported upstream
2026-08-14" wording: it is a historical record of what was true when
T31 shipped. The issue number was folded into the two LIVE claim sites
that T31's own residual named, the `src/doctor.rs` doc comment and the
OFFLINE paragraph.

### Phase commits

```
b7c35cf  P1  eval harness knobs and artifact retention
10a7787  P3  bump the pinned llama.cpp server build to b10438
(this commit)  P4  matrix restatement and queue dequeue
```

P0 and P2 produced no commits by design.

### Residuals

- Granite-3.3-2B-Instruct and Hermes-3-Llama-3.2-3B were not on disk
  when the pass ran, so the matrix is TEN rows rather than the twelve
  planned. Adding them later is a run plus two table rows; nothing
  about the existing rows changes.
- H2 (empty `workdir` means absent) still has no live leg. Two matrix
  passes have now failed to make a model send an empty `workdir`.
- `README.md` prints a 9/9 task table for Qwen3-4B-Instruct-2507 under
  `server-b10068` attributed to T19 acceptance. It is true as recorded
  and outside this milestone's stated scope, but it now sits beside a
  table measured on a different build and reads as current.
- The eval driver scripts for P2 and P3 live in the session scratchpad,
  not the repo, on the same reasoning as T29's: these phases ask for
  measurements, not new committed tools. The scratchpad was cleared
  partway through and the P3 driver was rebuilt from the archive
  ledger, which is what made the pass resumable in practice.
- The pass was interrupted once by an operator pause and resumed.
  Qwen2.5-Coder-3B was in flight and was re-measured from scratch, so
  no row mixes data from before and after the pause.
- The pre-existing `dead_code` warning at
  `src/tools/edit/matchers.rs:122` is untouched.

## v0.21.0 acceptance - recorded result (recorded at stage 1, before its release)

What shipped: T32 alone, eval harness round two plus a full matrix
refresh. The T32 acceptance record above carries the per-phase detail,
the third runs, the two new findings, the deviations and the residuals.

Stage 1:

- Four T32 commits pushed 59b7878..048c8d9 (P1 eval harness knobs and
  artifact retention, P3 the llama.cpp server pin bumped to b10438, P4
  the matrix restatement and T29 queue dequeue, and the rider carrying
  the two third runs and the corrected stringified-scalar attribution).
  On-push ci run 31954598928 on headSha 048c8d9 green in both jobs
  (test 1m10s 15:05:14Z..15:06:24Z, release-gate 4m27s
  15:05:15Z..15:09:42Z).
- Three local prep commits: 292332a bump (four files, Cargo.lock's
  temur entry only with `untrusted` still pinned 0.9.0, Cargo.toml,
  scripts/install.sh VERSION, five README tag pins, zero 0.20.0
  residual outside history sections), cf45f57 CHANGELOG cut to
  "## v0.21.0 - 2026-08-16" with a fresh empty Unreleased above it and
  no entry text touched, and this close-out.
- Full `scripts/check.sh` on the prep head: ALL CHECKS PASSED, exit 0,
  all three TUI pty smokes OK, bare busybox container printing
  "temur 0.21.0". Log kept beside the T32 gate logs in the evaluation
  archive.
- Em-dash differential across the three prep commits: 0 added lines,
  0 in any of the three messages.
- No tag and no release in this stage. Version 0.20.0 is now 0.21.0 in
  the tree only.
- Stage 1 verified by the planning session before stage 2 opened.

Stage 2:

- Prep pushed 048c8d9..aa75171; ci run 31968177004 on headSha aa75171
  green in both jobs (test 2m16s 19:38:23Z..19:40:39Z, release-gate
  7m39s 19:38:23Z..19:46:02Z).
- Annotated tag v0.21.0 AT aa75171, tag object
  d202f1ab864d6f3ad1167d0f18f5c70686f1da6d. The message was verified
  against the RAW object before the tag was pushed, not through
  `git tag -l --format` (which appends its own newline) and not through
  a line-based filter such as `awk` (which re-adds one): the object was
  split on its first blank line and the remaining bytes are exactly
  "temur v0.21.0 - matrix round two (T32)" followed by one \n, 39
  message bytes, one line, one ASCII hyphen, zero non-ASCII bytes. The
  remote ref resolves to the same object hash and `^{}` to aa75171.
- scripts/release.sh with NO SKIP_CHECK: green first try, exit 0, 4/4
  artifacts gated and staged, leak grep clean, install.sh/README skew
  gate clean, all three TUI pty smokes OK (the 180s bound was never
  approached and the hang signature never appeared), bare busybox
  container printing "temur 0.21.0".
- Staged sha256s:
  c73a11eb aarch64, 42510521 armv7, 9362064e i686, 43ed7de9 x86_64,
  f83be5aa SHA256SUMS.
- Private release created with 5 assets, not draft, not prerelease.
  Repo isPrivate confirmed true BEFORE creating it and again AFTER.
- Closing gate: the x86_64 asset and SHA256SUMS were re-downloaded
  fresh from the release and both are `cmp`-identical to staged; the
  downloaded x86_64 re-hashes to 43ed7de9..., and `sha256sum -c` on the
  downloaded SHA256SUMS is OK. Installer matrix 6/6 twice, once against
  the staged dir and once against the freshly downloaded assets
  (pass + corrupt + unlisted, on the GNU host and in the busybox
  container).
- Local ~/.local/bin/temur refreshed from the shipped i686 artifact.

## T33 acceptance - recorded result (no release)

Tolerant scalar coercion plus the eval harness's per-task bound: the
two items T32 queued, taken together. Version stays 0.21.0; this ships
as v0.22.0 in a later cycle.

### Conditions

`scripts/weak_model_eval.sh` at its defaults except where noted:
compact prompt profile, llama.cpp `server-b10438`, ctx 8192 with
`--jinja`, `EVAL_MAX_TOKENS` 3072, `EVAL_MIN` 0, the i686 musl-static
release binary mounted read-only into `docker.io/i386/debian:stable`,
each task in a fresh work dir with a fresh process, inside a
`--network none` pod. Nothing was pulled; every image was already
local. Keyless throughout; no live Anthropic call was made from this
session.

Binary under test: `i686-unknown-linux-musl` release at the P1 head,
sha256 `1abf58ee945a6e9ceb536e90877bd2456a27e7df41eb725679688c83c2146be7`.
Rebuilt after P1 and re-hashed to the same value the gate had already
produced, so the measured binary is provably the committed source.

Two conditions differ from the T32 matrix and both are deliberate.
`EVAL_KEEP_ALL=1`, so every task's session JSON is archived rather than
only the failures, which is what the metric enumerates; it changes
archiving only, never a score. And `EVAL_TASK_TIMEOUT` is now ENFORCED
at its new 1200s default where T32 ran with a 300s cap that bound
nothing: no task in the re-measure carried a timeout marker, so nothing
was truncated by it. The justification for the 1200s figure is the
genuine 994s task T32 measured, not anything in this pass.

CORRECTION 2026-08-17: this paragraph first cited the re-measure's
slowest task, 434s, as supporting evidence that the cap does not
truncate ordinary work. That was wrong about what the 434s WAS. It is
task8.run1, and the time went to an unguarded rotating-repertoire loop
rather than to work: 77 tool calls in one task, cycling roughly six
distinct calls (read offset "0" x19, `gunzip -c` x15, read offset "1"
x14, `zcat` x9, plus `cat`, `gunzip` and `write`) with ZERO identical
consecutive pairs, ended by the context window at 440,983 input tokens
with temur's own overflow-reworded truncation notice. The
no-truncation fact is unaffected, since the bound still never fired;
only the "slowest legitimate task" reading of the 434s is withdrawn,
and the load-bearing number stays the 994s one. The loop itself is
queued in ROADMAP as a guard-coverage gap.

### P1: the coercion

Four fields, chosen because they are the entire set of non-string
scalars the tool schemas declare: `edit` `replaceAll` (bool),
`read` `offset` and `limit`, `bash` `timeout` (`Option<u64>`).
Field-level serde `deserialize_with` helpers in `src/tools/coerce.rs`,
NOT a central value-walk at `parse_input`: a blind rewrite there would
corrupt legitimate string fields, and an `oldString` of `"false"` must
stay the four-character string.

Accepted: `"true"`/`"false"` for a bool, an ASCII-digit string for a
`u64`, `"null"` for an `Option`. Rejected loudly, with a message naming
the accepted forms: `"maybe"`, `""`, `"12.5"`, `"-3"`, `"+3"`, `" 12"`,
`"1_000"`, `"0x10"`, `"1e3"`, `"True"`, `"FALSE"`, `"1"`, `"yes"`,
`"NULL"`. Real floats and negatives are delegated to the ordinary
`from_value` path and keep their pre-T33 serde wording exactly.
`input_schema()` is byte-identical for every tool.

One mechanical consequence worth recording: the `Option` fields needed
`serde(default)` added alongside `deserialize_with`, because naming a
deserializer turns off serde's implicit "missing `Option` is `None`".
Without it an ABSENT `offset` would have become a hard error, which no
test of the coercion itself would have caught.

Tests pin the three archived shapes by VALUE rather than by parsing at
all: a stringified `"false"` produces the two-occurrence ambiguity
error (proving it read as false, not merely that it parsed), a
stringified `"200"` actually binds the bash timeout, `"null"` reads the
whole file. Plus the unchanged real-value path, the loud-failure set
above, and the no-corruption pin where `oldString`/`newString` are the
literal strings `false` and `600000`.

### P2: making `EVAL_TASK_TIMEOUT` bind

Measured on podman 4.9.3, 2026-08-16, a 30s container against a 5s
bound, rather than reasoned about:

```
timeout (SIGTERM to client)     elapsed 32s   never bound
timeout -s KILL (SIGKILL)       elapsed  5s   container SURVIVES, still running
timeout -k 3 (TERM then KILL)   elapsed  8s   container SURVIVES, still running
podman run --timeout (conmon)   elapsed  7s   container killed, --rm removed it
```

The signal never reached anything that could stop the work: `timeout`
signals the podman CLIENT, which neither dies nor stops the container.
Killing the client returns control but leaves a live temur in the pod
holding the shared llama.cpp server busy for every later task, which is
worse than the overrun it fixes. So the bound is podman's own
`--timeout`, enforced by conmon on the container; the outer `timeout`
survives only as a SIGKILL backstop at cap+60s, and because that path
is the one that can orphan a container, each task now runs under a
deterministic `--name` swept with `podman rm -f` before and after.

Smoke, Qwen3-0.6B at `EVAL_TASK_TIMEOUT=60`:

```
task 8 binary-nudge   FAIL  61s  TIMEOUT@60s   bound fired (~1s conmon overhead)
task 5 find-needle    FAIL  50s               under the cap, no marker: no over-fire
task 9 large-tail     FAIL  17s               ran AFTER the kill, unaffected
```

No container and no pod outlived the run; exit 0; `sh -n` clean.
Detection requires BOTH a nonzero exit AND elapsed at or past the cap,
since the cap alone mislabels a normal finish just under it and a
nonzero exit alone is any podman error.

Default 300 to 1200: the worst LEGITIMATE task observed was 994s, so a
binding 300 would have truncated Qwen3-4B-Thinking's published scores
rather than bounded a hang. `0` disables the bound explicitly, because
podman reads `--timeout 0` as "no bound" and a backstop with no bound
to back would kill every task at the grace.

### P3: the targeted re-measure (no commit, archive only)

Llama-3.2-3B only, 2 runs, archived to
`~/temur-eval-archive/llama32-coercion-2026-08-16/`. Qwen2.5-Coder-1.5B
was deliberately NOT re-measured: its single invalid-argument event is
a range check that runs after a successful type parse, which coercion
does not touch.

PRIMARY METRIC, stringified-scalar rejections enumerated over the
archived session JSONs. The counter was validated against a known
answer BEFORE being trusted: run against the T32 archive it reproduces
sixteen exactly, 6x `"false"` to boolean and 5x `"600000"`, 2x
`"120000"`, 1x each `"1200000"`, `"0"`, `"null"` to `u64`, across all
70 session JSONs of the ten-model matrix, confirming all sixteen were
this model. Two bugs in the counter surfaced during that validation (a
JSON-escaping miss, and a delivery path where an error arrives as a
prose-call-recovery text block rather than a `tool_result`); without
the known-16 check either would have produced a falsely clean zero.

```
                                    T32 (2026-08-15)   T33 (2026-08-16)
stringified-scalar rejections              16                  0
  same, counted anywhere in session        16                  0
score, run 1 / run 2                    2/9, 2/9           4/9, 3/9
peg-native grammar rejections               9                  8
offset range-check events                   0                 19
```

Score is SECONDARY and is two samples against two. The server-side
grammar rejections are barely moved and still dominate the row, which
is what was predicted.

HONEST RESIDUAL. Every `offset` this model sent in the re-measure was
a string: `"0"` x19, `"1"` x16, `"2"` x1, `"null"` x1. The 18
non-`"0"` ones now parse and run, which is the fix working. The 19
`"0"`s now parse and then fail `read`'s own 1-indexed range check, so
on that subset a type rejection became a RANGE rejection rather than a
success, and the model still gets an error and still loops. 16 to 0 is
true and is the metric that was set, but it must not be read as "the
argument-rejection loop is gone for this model". Queued in ROADMAP as
a measurement, explicitly not as a licence to read `0` as `1`.

### Deliberate non-changes

No float coercion, no trimming, no case tolerance, no sign handling.
`input_schema()` untouched for every tool: the schema stays the
contract and the coercion is parse-time tolerance, not a relaxation of
what temur asks for. The central `parse_input` boundary is unchanged.
The task count stays 9, the seeds stay fixed, and the other nine matrix
rows were NOT re-measured, so OFFLINE.md's caption now says explicitly
that the Llama row alone sits on a later binary.

### Phase commits

```
f1b14ec  P1  tolerant scalar coercion at the argument boundary
8cc5e04  P2  make EVAL_TASK_TIMEOUT actually bind
(this commit)  P4  docs and gate
```

P3 produced no commit by design.

### Residuals

- Granite-3.3-2B-Instruct and Hermes-3-Llama-3.2-3B are still not in
  `~/models`, so the matrix stays TEN rows and neither was run.
- The `"0"` offset range check above, queued rather than fixed.
- The pre-existing `dead_code` warning at
  `src/tools/edit/matchers.rs:122` is untouched.
- Coercion is proven against ONE model's captured shapes. That bears
  on how much it buys, not on whether the gap was real, and the
  no-corruption rule means the cost to every other model is zero.

## v0.22.0 acceptance - recorded result (recorded at stage 1, before its release)

What shipped: T33 alone, tolerant scalar coercion plus the eval
harness's per-task bound. The T33 acceptance record above carries the
per-phase detail, the measured podman comparison, the 16 to 0 metric
with its honest residual, and the deliberate non-changes.

Stage 1:

- Three T33 commits pushed 7fa7f41..d4da809 (P1 the field-level
  coercion on the four non-string scalar args, P2 the podman
  `--timeout` bound with its TIMEOUT marker and the 300 to 1200
  default, P4 the docs and gate). P3 produced no commit by design.
  On-push ci run 31991564491 on headSha d4da809 green in both jobs
  (test 1m05s 03:34:07Z..03:35:12Z, release-gate 4m28s
  03:34:08Z..03:38:36Z).
- Three local prep commits: c1ff43f bump (four files, Cargo.lock's
  temur entry only with `untrusted` still pinned 0.9.0, Cargo.toml,
  scripts/install.sh VERSION, five README tag pins, zero 0.21.0
  residual in any of the four), 05b60ab CHANGELOG cut to
  "## v0.22.0 - 2026-08-16" with a fresh empty Unreleased above it and
  no entry text touched (two lines added, none removed), and this
  close-out.
- Full `scripts/check.sh` on the prep head: ALL CHECKS PASSED, exit 0,
  all three TUI pty smokes OK, bare busybox container printing
  "temur 0.22.0". Log kept beside the T33 gate logs in the evaluation
  archive as `v0220-stage1-check-2026-08-16.log`.
- As in previous cycles the gate ran on the CHANGELOG head, 05b60ab,
  rather than on this close-out commit: this delta is RUNBOOK-only and
  changes no gate input, so re-running it against an identical tree
  would measure the same thing twice.
- Em-dash differential across the three prep commits: 0 added lines,
  0 in any of the three messages.
- No tag and no release in this stage. Version 0.21.0 is now 0.22.0 in
  the tree only.
- Stage 2 is explicitly NOT YET RUN. Nothing is pushed beyond d4da809,
  no v0.22.0 tag exists, and no release has been created. The decided
  tag message for stage 2 is exactly one line,
  "temur v0.22.0 - tolerant scalars (T33)".

Stage 2:

- Prep pushed d4da809..6fbc6fc; ci run 32033811646 on headSha 6fbc6fc
  green in both jobs (test 2m12s 13:12:26Z..13:14:38Z, release-gate
  7m53s 13:12:21Z..13:20:14Z).
- Annotated tag v0.22.0 AT 6fbc6fc, tag object
  d08b8ddf6d6d5360b3c3d01e0a251aa3ff7a346c. The message was verified
  against the RAW object before the tag was pushed, not through
  `git tag -l --format` (which appends its own newline): the object was
  split on its first blank line and the remaining bytes piped through
  `od`. They are exactly "temur v0.22.0 - tolerant scalars (T33)"
  followed by one \n: 39 bytes, one line, the separator an ASCII
  hyphen-minus (0x2d), a single trailing 0x0a and no other newline,
  every byte below 0x80. The remote ref resolves to the same object
  hash and `^{}` to 6fbc6fc.
- scripts/release.sh with NO SKIP_CHECK: green first try, exit 0, 4/4
  artifacts gated and staged, leak grep clean, install.sh/README skew
  gate clean, all three TUI pty smokes OK (the 180s bound was never
  approached and the hang signature never appeared), bare busybox
  container printing "temur 0.22.0". Log kept in the evaluation archive
  as `v0220-stage2-release-2026-08-17.log`.
- Staged sha256s:
  2113eb6a aarch64, dadbcfd3 armv7, 2de2c566 i686, 29530e6b x86_64,
  cd25807a SHA256SUMS.
- Private release created with 5 assets, not draft, not prerelease.
  Repo isPrivate confirmed true BEFORE creating it and again AFTER.
- Closing gate: the x86_64 asset and SHA256SUMS were re-downloaded
  fresh from the release and both are `cmp`-identical to staged; the
  downloaded x86_64 re-hashes to 29530e6b..., and `sha256sum -c` on the
  downloaded SHA256SUMS is OK. A second, FULL download of all five
  assets is also `cmp`-identical to staged, all five. Installer matrix
  6/6 twice, once against the staged dir and once against that full
  download (pass + corrupt + unlisted, on the GNU host and in the
  busybox container).
- Local ~/.local/bin/temur refreshed from the shipped i686 artifact: it
  prints "temur 0.22.0", hashes 2de2c566... which is the published i686
  entry in the downloaded SHA256SUMS, and is `cmp`-identical to the
  freshly downloaded asset, so the chain from staged to published to
  installed is closed independently.
- CHANGELOG dating, recorded rather than corrected: the v0.22.0 heading
  reads 2026-08-16, the local day both prep commits were cut on, while
  the tag and release were created on 2026-08-17. The file says dates
  are release dates, so the heading is a day early. It is NOT being
  amended: the tag is pushed and this project never retags, and editing
  it now would leave the released tree and main disagreeing about the
  same line for no gain.

## T34 acceptance - recorded result (no release)

Template interop: the three carry-forward items from the template
experiment of 2026-08-17, plus the docs correction they force. Version
stays 0.22.0; this ships as v0.23.0 in a later cycle. Four local
commits, no push, no tag.

### Provenance

Everything here descends from an exploratory experiment run the day
before, archived at
`~/temur-eval-archive/template-experiment-2026-08-17/` (REPORT.md, E1
through E4, `harness-diff.txt`, `E2/a1-hermes-root-cause.txt`). That
experiment asked whether a substitute chat template makes llama.cpp
keep the tools array for Phi-4-mini, found that it does and that the
model then scores 4/9, and surfaced two temur-side defects on the way.
It was verified end to end by the planning session on 2026-08-18. This
milestone builds the three findings the report said would outlive it,
and nothing else: no eval was re-run, and no published matrix score
changed.

### Conditions

Offline except for keyless local llama.cpp. `ANTHROPIC_API_KEY` absent
from the environment throughout, verified before the first edit; no
call was made to any hosted API. Images already local, nothing pulled.
Full `scripts/check.sh` (both paths, foreground under a pty, logs teed
and kept in `~/temur-eval-archive/t34-gate-logs/`) after every phase,
green first try in all four, with no pty-smoke flake at any point.

### The HTTP 400 chain, and what each fix would have caught

Worth recording as one chain, because three separate things had to line
up for a silent failure this complete:

1. `src/tools/skill.rs` declared `"section": {"type": ["string",
   "number"]}` - legal JSON Schema, and the T28 lenient section
   parameter's honest self-description.
2. `SkillTool` is registered unconditionally, so that union type was in
   EVERY tools array temur sent, on every request, whether or not any
   skill directory existed.
3. llama.cpp has no specialized handler for most models, so it renders
   the chat template on every request to derive a parser. The shipped
   Hermes-2-Pro template's `json_to_python_type()` macro opens with a
   dict lookup keyed on the schema's `type`. A list is not hashable, so
   the render throws, and the server answers HTTP 400 before the model
   sees anything. Stock Jinja2 raises the same error: the template has
   a `Union[...]` branch further down, but the dict lookup runs first.

P1 breaks the chain at step 1, and the registry-wide pin test keeps any
tool from re-introducing it at any schema depth in either prompt
profile.

P2 is the part that matters if this ever happens again with a different
template. doctor's tools-drop probe sent one synthetic minimal tool, so
against exactly that server it reported PASS (221 to 290 prompt tokens)
while every real request 400d. Probing with the real registry schemas
would have caught it on the first doctor run. It now does, and a
rejection is its own WARN quoting the server's message.

### Live smoke (keyless, local, no API)

Server via `scripts/serve.sh` with `CHAT_TEMPLATE_FILE` set,
Phi-4-mini-instruct Q4_K_M, llama.cpp `server-b10438`, ctx 8192,
doctor run from an isolated `XDG_CONFIG_HOME` against a keyless local
profile. Transcripts kept at
`~/temur-eval-archive/t34-gate-logs/p3-smoke/`.

- Qwen2.5-7B-Instruct substitute template: banner printed at bring-up
  and again after health, `serve.sh status` reported the template as
  SUBSTITUTE, and doctor PASSed "renders temur's tool definitions
  (prompt_tokens 52 without tools, 6862 with)".
- Template mismatch: asking a running server for a DIFFERENT template
  FAILed naming both and the stop-then-restart remedy, which is the
  T31 D4 check extended one level down.
- Hermes-2-Pro template, the decisive one: doctor PASSed 221 to 7156
  prompt tokens. In the archive, the same template returned HTTP 400 on
  every request temur made. The union type really was the whole defect.

No eval re-run. Scores are already measured and archived, and the docs
cite the archive rather than restating it.

### Unplanned finding: the probe now costs a real prefill

Caught by the live smoke, not by any test. Sending the real definitions
means the server must prefill about 24KB of tool text before it can
report a single token of usage: measured 4814 prompt tokens at 22.6
ms/token, 106 seconds wall clock, on this CPU-only machine at the full
prompt profile. Under the 3-second keyless listing timeout that became
a silent "NOTE: the server reported no usable prompt_tokens", which is
the worst possible outcome - a check that looks like it ran.

Fixed with a dedicated `TOOLS_DROP_PROBE_TIMEOUT_SECS` (300), a heads-up
line printed before the probe goes quiet, and a distinct NOTE for the
case where the bare request answers and the with-tools one does not, so
it can never again be read as "no signal". The cost is not invented by
the probe: it is exactly the prefill the session's first real turn pays
for the same bytes, and llama.cpp's prompt cache means paying it here
warms that turn. The re-run against the same server took 5 seconds.
Queued: nobody has measured the spread on other hardware, and the 300s
bound comes from one data point with headroom.

### Deviations

- **Template mismatch FAILs rather than WARNs.** The plan called it the
  "same mismatch WARN class"; `serve.sh`'s existing model-mismatch check
  (T31 D4) is a FAIL, and a running server with the wrong template
  poisons a measurement exactly the way the wrong model does, with an
  identical stop-then-restart remedy. Implemented as a FAIL for
  consistency with the named precedent. One line to reverse.
- **`serve.sh` mount inspection changed shape.** Not in the plan, but
  forced by it: the already-running check used
  `{{range .Mounts}}{{.Source}}{{end}}`, which concatenates every mount
  source and would have silently broken the model comparison the moment
  a template mount joined it. Mounts are now selected by destination.
- **The probe timeout and its NOTE arm** are P2 work that landed in the
  P3 commit, because the live smoke that found the defect is P3's.

### Residuals

- The unanswered-with-tools NOTE arm is covered by a canned server that
  drops the connection, not by a real slow server. The real one was
  observed live before the fix, not after.
- gemma-3-4b's 0/9 remains unexplained and is queued in ROADMAP.md.
- The substitute-template scores published in OFFLINE.md are one run
  each, from the archive. They are captioned as not comparable to the
  matrix, and no attempt was made to strengthen them.

## v0.23.0 acceptance - recorded result (recorded at stage 1, before its release)

What shipped: T34 alone, template interop. The T34 acceptance record
above carries the per-phase detail, the HTTP 400 chain, the live smoke
against the Hermes template, and the deliberate non-changes.

Stage 1:

- Five T34 commits pushed ad1bb5e..c12d9af (P1 the `section` schema
  declared as a string plus the registry-wide no-union-type pin, P2 the
  doctor tools-drop probe on the real registry schemas with its
  HTTP-error WARN arm, P3 the `CHAT_TEMPLATE_FILE` knob and the probe
  timeout, P4 the docs, and the P3 rider recording the substitute
  template by sha256 rather than path alone). On-push ci run
  32152846020 on headSha c12d9af green in both jobs (test 1m22s
  15:10:35Z..15:11:57Z, release-gate 4m19s 15:10:34Z..15:14:53Z).
- Three local prep commits: c21a676 bump (four files, Cargo.lock's
  temur entry only with `untrusted` still pinned 0.9.0, Cargo.toml,
  scripts/install.sh VERSION, five README tag pins, zero 0.22.0
  residual in any of the four), 458fb6f CHANGELOG cut to
  "## v0.23.0 - 2026-08-18" with a fresh empty Unreleased above it and
  no entry text touched (two lines added, none removed), and this
  close-out.
- Full `scripts/check.sh` on the prep head: ALL CHECKS PASSED, exit 0,
  all 48 "test result:" lines ok over 1631 passing assertions with zero
  failures, all three TUI pty smokes OK with the 180s bound never
  approached and the hang signature never appearing, bare busybox
  container printing "temur 0.23.0". The tallies are identical to the
  T34 P4 phase gate on the same tree, which is the expected result for
  a version-string-only delta. Log kept beside the T34 gate logs in the
  evaluation archive as `v0230-stage1-check-2026-08-18.log`.
- As in previous cycles the gate ran on the CHANGELOG head, 458fb6f,
  rather than on this close-out commit: this delta is RUNBOOK-only and
  changes no gate input, so re-running it against an identical tree
  would measure the same thing twice.
- Em-dash differential across the three prep commits: 0 added lines,
  0 in any of the three messages.
- Upstream reports, recorded rather than amended: the ROADMAP T34 row
  was to have its "reported upstream" phrase for the Phi-4-mini
  template defect softened at this point if BOTH reports had been
  filed. The operator confirmed on 2026-08-18 that they are NOT both
  filed yet, so per the stage-1 instruction the row is left byte-
  unchanged and the status is recorded here instead. As of this commit
  the drafts exist and neither has been filed from the operator's
  account. Three tracked sites make the claim and all three are
  unamended: the ROADMAP T34 row ("reported upstream and still live in
  the published `tokenizer_config.json` on 2026-08-18"), the CHANGELOG
  v0.23.0 entry ("reported to the publisher"), and docs/OFFLINE.md
  ("Reported to the model publisher; still present in the published
  `tokenizer_config.json` as of 2026-08-18"). The llama.cpp half is a
  weaker claim and is unaffected: OFFLINE.md says only "Tracked
  upstream at ggml-org/llama.cpp#27129", and that issue exists
  independently of temur. Stage 2 should either land the filings first
  or carry a rider softening all three before the tag.
  CORRECTION 2026-08-18: this paragraph inverted the stage-1
  instruction, which was to SOFTEN the claim when the reports were NOT
  filed, not to leave it standing and only record the gap. The operator
  decided the same day not to file before this ship, so the softening
  lands in the rider commit carrying this correction rather than in
  stage 2, and all three sites now describe the filing as drafted and
  deferred. The phrases quoted above are the pre-rider text, kept as
  the record of what was corrected.
- No tag and no release in this stage. Version 0.22.0 is now 0.23.0 in
  the tree only.
- Stage 2 is explicitly NOT YET RUN. Nothing is pushed beyond c12d9af,
  no v0.23.0 tag exists, and no release has been created. The decided
  tag message for stage 2 is exactly one line,
  "temur v0.23.0 - template interop (T34)".

Rider before stage 2 (b007664, docs only):

- The operator decided on 2026-08-18 not to file the two upstream
  reports before this ship, so the three sites asserting a filing that
  had not happened were softened to say the report is drafted and not
  yet filed: docs/OFFLINE.md's Phi-4-mini per-model cause, the
  CHANGELOG v0.23.0 entry, and the ROADMAP T34 row. The defect itself
  is described exactly as before and is still live in the published
  `tokenizer_config.json` as of 2026-08-18. Every
  ggml-org/llama.cpp#27129 reference was left untouched, verified by
  the diff carrying no added or removed line containing it: that is
  the weaker "tracked upstream at" claim about an issue that exists
  independently of temur, and it was already true.
- The close-out paragraph above gained a dated CORRECTION rather than
  a rewrite, since it had inverted the stage-1 instruction. Its quoted
  pre-rider phrases are kept deliberately as the record of what was
  corrected, which is why a grep for the old wording still finds them
  in this file and nowhere else.
- Full `scripts/check.sh` on the rider head: ALL CHECKS PASSED, exit 0,
  all 48 "test result:" lines ok over 1631 passing assertions with zero
  failures, all three TUI pty smokes OK, bare busybox container
  printing "temur 0.23.0". Green first try. Log kept beside the T34
  gate logs as `v0230-rider-check-2026-08-18.log`.
- Em-dash differential: 0 added lines, 0 in the message. No code, no
  schema, no script, no version change.

Stage 2:

- Prep plus rider pushed c12d9af..b007664; ci run 32172108474 on
  headSha b007664 green in both jobs, but NOT on the first attempt.
  Attempt 1: release-gate success in 12m30s
  (18:38:17Z..18:50:47Z), while the `test` job hung in its
  "Install 32-bit build and run packages" step, an apt-get update that
  stalled mid-fetch at 18:38:59Z, emitted nothing for six hours, and
  was cancelled by the GitHub job timeout at 2026-08-19T00:38:32Z. No
  temur code ran in that job: the build, test and dependency-scan
  steps are all recorded as skipped, never started. Attempt 2 of the
  `test` job alone, on the unchanged commit, success in 2m37s
  (00:39:40Z..00:42:17Z). This ENDS the consecutive-zero-rerun streak
  at eleven cycles. The rerun was CI infrastructure, not a temur gate:
  every local gate this cycle, and the release-gate job itself, was
  green first try. Recorded as a rerun anyway rather than described
  around.
- Annotated tag v0.23.0 AT b007664, the rider head, tag object
  358333de22b4406a32701327ac7def74c78e54f4. The message was verified
  against the RAW object before the tag was pushed, not through
  `git tag -l --format` (which appends its own newline): the object was
  split on its first blank line and the remaining bytes piped through
  `od`. They are exactly "temur v0.23.0 - template interop (T34)"
  followed by one \n: 39 bytes, one line, the separator an ASCII
  hyphen-minus (0x2d) confirmed at offset 14, a single trailing 0x0a
  and no other newline, every byte below 0x80. The remote ref resolves
  to the same object hash and `^{}` to b007664.
- scripts/release.sh with NO SKIP_CHECK: green first try, exit 0, 4/4
  artifacts gated and staged, leak grep clean over files and history,
  install.sh/README skew gate clean at 0.23.0, all three TUI pty smokes
  OK (the 180s bound was never approached and the hang signature never
  appeared), bare busybox container printing "temur 0.23.0". Log kept
  in the archive as `v0230-stage2-release-2026-08-18.log`.
- Staged sha256s:
  3c0fd5f8 aarch64, 9fc84227 armv7, d67c7aa4 i686, 9a6f6603 x86_64,
  2f7dfb4c SHA256SUMS.
- Private release created with 5 assets, not draft, not prerelease.
  Repo isPrivate confirmed true BEFORE creating it and again AFTER.
- Closing gate: the x86_64 asset and SHA256SUMS were re-downloaded
  fresh from the release and both are `cmp`-identical to staged; the
  downloaded x86_64 re-hashes to 9a6f6603..., and `sha256sum -c` on the
  downloaded SHA256SUMS is OK. A second, FULL download of all five
  assets is also `cmp`-identical to staged, all five, and
  `sha256sum -c` over it passes 4/4. Installer matrix 6/6 twice, once
  against the staged dir and once against that full download (pass +
  corrupt + unlisted, on the GNU host and in the busybox container).
- Local ~/.local/bin/temur refreshed from the freshly DOWNLOADED i686
  asset rather than from the staged copy, so the chain runs published
  to installed: it prints "temur 0.23.0", hashes d67c7aa4... which is
  the published i686 entry in the downloaded SHA256SUMS, and is
  `cmp`-identical to both the downloaded asset and the staged one. It
  previously held the v0.22.0 i686 artifact, 2de2c566.

## T35 acceptance - recorded result (recorded at stage 1, before its release)

2026-08-19. Small-items bundle, four items, four commits on 6ed4327,
version stays 0.23.0 throughout and rides Unreleased. Ships later as
v0.24.0.

### Conditions

Offline except two KEYLESS PUBLIC fetches, both reads of public web
pages and neither an API call: Anthropic's pricing page (P1 evidence)
and models.dev/api.json (P2 acceptance). `ANTHROPIC_API_KEY` absent
from the environment, verified before the first edit and unset
throughout. Full `scripts/check.sh` after every phase, foreground under
a pty, teed and kept in `~/temur-eval-archive/t35-gate-logs/`. All four
gates green FIRST TRY, 48/48 suites and 0 failures each, with no
pty-smoke flake at any point.

### P1: the sonnet price was stale, and the direction matters

Evidence, read directly off Anthropic's pricing page rather than from
memory: Claude Sonnet 5 is $2/$10 per MTok, and the page carries an
explicit note that the $2/$10 launch pricing, announced as
introductory through 2026-08-31, "is now the standard price" and that
"the previously scheduled increase to $3/$15 per million input/output
tokens on September 1, 2026 will not occur."

T24's 3.0/15.0 was CORRECT when recorded (2026-08-07). The T24 doc
comment argued the standard rate should be baked over the promotional
one precisely because a promotional rate goes silently stale the day it
lapses. The reasoning held; the world changed under it. The promotional
rate became the standard one, so the conservative choice inverted: the
baked pair now overstates every sonnet estimate by half, and an
estimate that reads high is the failure T24 was willing to accept in
the other direction only.

Worth recording as a process note: the bundled model-reference skill
consulted at the start of this phase still carried the OLD state in its
cached table ($3.00 with a $2.00 intro). It was not treated as the
authority; the pricing page was fetched and read. A cache that is
stale in the same direction as the defect is exactly the thing that
makes this class of drift survive.

Moved in lockstep with the tuple: the wizard golden, the `--add`
golden, the T24 per-model price assertion and its comment, the
tests/cli.rs template golden, and the docs/USAGE.md recipe and prose.
The T24 not-all-equal pin still holds (inputs 10/1/5/2, outputs
50/5/25/10 all distinct). Fable 10/50, haiku 1/5, opus 5/25, all four
context windows, and the 0.1x/1.25x cache multipliers were re-checked
against the same page and are unchanged, so only sonnet moved.

One site the plan did not enumerate: `tests/agent.rs` labelled its
3.0/15.0 fixtures "Anthropic list rates for the sonnet tier". The
values there are arbitrary (the test exercises the arithmetic, not the
tier), so the COMMENT was corrected and the numbers left alone, which
keeps the asserted dollar strings byte-identical. `src/cost.rs` and
`src/config.rs` use 3.0/15.0 as generic fixtures without claiming a
tier and were left untouched; `tests/cli.rs:1017` is the half-pair
error fixture the plan called out and is unchanged.

### P2: the drift check, and why it is report-only

Nothing in the repo would have caught P1. `scripts/metadata_drift.sh`
is the check that would have: it reads the baked windows and prices out
of the ANTHROPIC_PROFILES const in `src/init.rs` at run time, compares
them to models.dev, and prints one PASS, DRIFT or MISSING line per
model.

Two design commitments are worth recording. First, the script keeps NO
copy of the baked table: a second copy is one more thing that goes
stale, which is the exact defect being checked for, so it parses the
const instead and treats a parse miss as a LOUD failure rather than a
silent pass. A script that reports a clean run while checking nothing
is worse than no script. Second, it is report-only and deliberately NOT
wired into `check.sh` or `release.sh`: a gate that reaches the network
fails for reasons unrelated to what it gates, and models.dev is
community data, a cross-check rather than an oracle. A DRIFT does not
block a ship; it gets a recorded decision. The RUNBOOK publish
preflight above gained one line to that effect.

Live transcript, run after P1 landed:

```
== metadata drift: baked (scripts/../src/init.rs) vs https://models.dev/api.json ==
PASS: fable (claude-fable-5): context 1000000, input $10/MTok, output $50/MTok
PASS: haiku (claude-haiku-4-5): context 200000, input $1/MTok, output $5/MTok
PASS: opus (claude-opus-5): context 1000000, input $5/MTok, output $25/MTok
PASS: sonnet (claude-sonnet-5): context 1000000, input $2/MTok, output $10/MTok

all 4 baked profiles match models.dev
```

models.dev independently agrees with the corrected sonnet 2/10, a third
confirmation alongside the pricing page and the cancelled-increase note.

Seven arms exercised and archived: the live run above (exit 0); a true
FETCH-FAIL against an unresolvable host (exit 3); PARSE-FAIL with the
const renamed and again with one tier dropped so the declared length
disagrees with the rows parsed (exit 1 each); the missing-file guard
(exit 2); a DRIFT arm fed the pre-P1 values, which reports "context
baked 900000 vs models.dev 1000000; input baked 3 vs models.dev 2;
output baked 15 vs models.dev 10", so the script demonstrably catches
the exact defect that motivated it; and a MISSING arm on an id absent
from the feed.

DEVIATION: the planned bad-URL probe does not exercise FETCH-FAIL.
models.dev answers unknown paths with HTTP 200 and a non-JSON body, so
`curl -f` stays quiet and the run lands in PARSE-FAIL instead. Still
loud, still nonzero, and arguably the more useful arm to have proven,
but it is not the arm the plan named, so FETCH-FAIL was exercised with
an unresolvable host instead.

### P3: the promise-then-stop nudge

Dequeues the D2 entry from the T31 queue. The queue entry deferred this
for a stated reason: detection is fuzzy by nature, and it wanted
false-positive design before any code, specifically what distinguishes
an announcement from a summary and what a wrong nudge costs.

The answer this milestone gives is POSITION. Only the last 150
characters of the message are read, so "I will now summarize:" followed
by the actual summary does not fire while the same phrase as the final
thing written does. That is ANDed with a whole-turn condition, zero
tool calls dispatched anywhere in the turn, which is the condition that
carries most of the weight: a turn that did real work and then wrote a
closing "please wait" is not a turn that stopped without starting.
Prose-call recovery counts as a dispatch, since a tool that ran because
recovery executed it still ran.

The cost of a wrong nudge is bounded at exactly one extra request,
because the nudge counts against NUDGE_LIMIT. The failure it prevents
is unbounded: the 2026-08-14 dogfood turn promised analysis, made no
call, and nothing runs between turns, so the operator waited on a model
that had already stopped. That asymmetry is the whole argument, and the
honest false-positive note is in the doc comment rather than only here.

The window is counted in CHARACTERS, not bytes, and there is a test
pinning that, because a byte slice of a multibyte tail would panic
rather than misjudge.

### P4: the stale headings

Three acceptance headings read "(stage 1 only, NOT released)": v0.21.0,
v0.22.0 and v0.23.0. Each of those versions shipped at its own stage 2,
so all three headings asserted a state that stopped being true, and a
reader scanning headings would conclude three releases are still
pending. Reworded to "(recorded at stage 1, before its release)", which
stays true permanently and still says what the record is. The records
under them are UNTOUCHED: only the headings moved, and this heading
uses the new wording for the same reason.

### End state

Four commits ahead of 6ed4327, tree clean, version 0.23.0. Nothing
pushed, no tag, no release. Em-dash differential 0/0 on every changed
file and every commit message.

## v0.24.0 acceptance - recorded result (recorded at stage 1, before its release)

What shipped: T35 alone, the small-items bundle. The T35 acceptance
record above carries the per-phase detail: the corrected sonnet list
price, `scripts/metadata_drift.sh` and its seven exercised arms, the
promise-then-stop nudge, and the docs sweep. This delta records the
release mechanics rather than restating the milestone.

Step 0, archive completion, no repo change:

- The T35 record states that seven drift-check arms were exercised and
  archived, but `t35-gate-logs/` held six. The missing-file guard, the
  arm where `TEMUR_INIT_RS` points at a path that does not exist, had
  no log. It was re-run at stage 1 and its output archived as
  `p2-drift-missingfile.log`, so the archive now matches the record at
  seven arms. The guard fired as recorded, exit 2, printing the path
  and the pointer to set `TEMUR_INIT_RS` at the file holding
  `ANTHROPIC_PROFILES`. The arm reaches no network: the guard runs
  before the models.dev fetch, so the re-run is not a second live
  outing and says nothing new about the feed. Nothing in the repo
  changed; only the evaluation archive gained a file.

Stage 1:

- Four T35 commits pushed 612dfd1..40807ff (P1 the baked sonnet list
  price corrected to 2.0/10.0, P2 `scripts/metadata_drift.sh` as a
  report-only models.dev cross-check, P3 the nudge for a turn that
  promises work and then stops, P4 the docs, the ROADMAP row, the D2
  dequeue and the stale-headings sweep). On-push ci run 32656049907 on
  headSha 40807ff green in both jobs, first try (test 2m29s
  17:49:07Z..17:51:36Z, release-gate 7m47s 17:49:08Z..17:56:55Z).
- Both jobs carry a GitHub-side annotation that actions/cache@v4 and
  actions/checkout@v4 target the deprecated Node.js 20 and are being
  forced onto Node.js 24. It is a runner deprecation notice, not a
  temur failure and not new to this cycle, and both jobs concluded
  success. Recorded so a later forced upgrade is not mistaken for a
  regression introduced here.
- Three local prep commits: c3f540b bump (the mechanical four-file
  edit, Cargo.toml, the temur entry in Cargo.lock with `untrusted`
  still 0.9.0, the scripts/install.sh VERSION line, and the five README
  tag pins), cc8f16d CHANGELOG cut to "## v0.24.0 - 2026-08-23" with a
  fresh empty Unreleased above it and no entry text touched (two lines
  added, none removed), and this close-out.
- One wrinkle in the bump worth recording so the next sweep does not
  re-raise it: a repo-wide grep for 0.23.0 across the four bumped files
  is not zero. Cargo.lock still carries three `version = "0.23.0"`
  lines for `darling`, `darling_core` and `darling_macro`, which are
  those crates' own versions and a coincidental collision with the
  temur version being retired. The temur entry itself is 0.24.0 and the
  whole lock diff is one line. Zero stray temur 0.23.0 remains.
- Full `scripts/check.sh` on the prep head: ALL CHECKS PASSED, exit 0,
  all 48 "test result:" lines ok over 1652 passing assertions with zero
  failures, all three TUI pty smokes OK (host, gnu, musl) with the hang
  signature never appearing, and the bare busybox container printing
  "temur 0.24.0". Run wall clock 3m14s. The tallies are identical to
  the T35 P4 phase gate on the same tree, which is the expected result
  for a version-string-only delta: diffing the two logs with the
  version string, the test-binary hashes and the per-suite timings
  normalized away leaves no difference at all.
- Log archived beside the T35 gate logs as
  `v0240-stage1-check-2026-08-23.log`. Format note: this one was taken
  with `script` writing the typescript directly, so it keeps the
  "Script started" and "Script done ... COMMAND_EXIT_CODE=0" lines that
  the earlier logs in that directory do not have. The exit code in the
  footer is the gate's own, which is worth keeping; the earlier logs
  record theirs only in this RUNBOOK.
- As in previous cycles the gate ran on the CHANGELOG head, cc8f16d,
  rather than on this close-out commit. `scripts/check.sh` reads no
  file under `docs/`, so this RUNBOOK-only delta changes no gate input
  and re-running it against an otherwise identical tree would measure
  the same thing twice. A commit can never contain the result of a gate
  run on itself; the CHANGELOG head is the last commit that can change
  one.
- Em-dash differential across the three prep commits: 0 added lines,
  0 in any of the three messages.
- No tag and no release in this stage. Version 0.23.0 is now 0.24.0 in
  the tree only.
- Stage 2 is explicitly NOT YET RUN. Nothing is pushed beyond 40807ff,
  no v0.24.0 tag exists, and no release has been created. The decided
  tag message for stage 2 is exactly one line,
  "temur v0.24.0 - small items bundle (T35)".
- Stage 2 runs the publish preflight added by T35 P2 for the first time
  in anger: `scripts/metadata_drift.sh` by hand, with its outcome
  recorded in the ship record. The expected result is four PASS lines,
  matching the P1 live transcript above, but the check reaches
  models.dev at stage-2 time and the point of it is that the answer can
  change. A DRIFT does not block the tag; it gets a recorded decision.
  "not run (offline)" stays a legitimate outcome.

Stage 2:

- Prep pushed 40807ff..b637cf9; ci run 32658383717 on headSha b637cf9
  green in both jobs on attempt 1 (test 2m09s 18:32:56Z..18:35:05Z,
  release-gate 7m25s 18:32:56Z..18:40:21Z). Both stage runs this cycle
  were run_attempt 1, so v0.24.0 is the first zero-rerun cycle since
  the streak ended at eleven on the v0.23.0 apt-get hang. The count
  restarts honestly at one.
- Publish preflight, first real outing of `scripts/metadata_drift.sh`
  since T35 P2 added it. Run by hand at the tagged tree, exit 0,
  output verbatim:

```
== metadata drift: baked (scripts/../src/init.rs) vs https://models.dev/api.json ==
PASS: fable (claude-fable-5): context 1000000, input $10/MTok, output $50/MTok
PASS: haiku (claude-haiku-4-5): context 200000, input $1/MTok, output $5/MTok
PASS: opus (claude-opus-5): context 1000000, input $5/MTok, output $25/MTok
PASS: sonnet (claude-sonnet-5): context 1000000, input $2/MTok, output $10/MTok

all 4 baked profiles match models.dev
```

  Four PASS lines, no DRIFT, so there was no decision to record beyond
  the run itself, and the corrected sonnet 2/10 from P1 is confirmed
  against models.dev a second time, six days after the P1 transcript.
  Kept in the archive as
  `v0240-stage2-metadata-drift-2026-08-23.log`. The check reaches the
  network by design and "not run (offline)" would have been a
  legitimate outcome; it did not come up.
- Annotated tag v0.24.0 AT b637cf9, the close-out head, tag object
  c7b02fac3b85dff531aa487c3848206432088b16. The message was verified
  against the RAW object before the tag was pushed, not through
  `git tag -l --format` (which appends its own newline): the object was
  split on its first blank line and the remaining bytes dumped with
  `od -c`. They are exactly "temur v0.24.0 - small items bundle (T35)"
  followed by one \n: 41 bytes, one line, the separator an ASCII
  hyphen-minus (0x2d) and not an en or em dash, a single trailing 0x0a
  and no other newline, and zero bytes at or above 0x80 anywhere in the
  194-byte object. The remote ref resolves to the same object hash and
  `^{}` to b637cf9. The v0.22.0 and v0.23.0 tag objects were re-checked
  on the remote and are unchanged at d08b8ddf and 358333de.
- scripts/release.sh with NO SKIP_CHECK: green first try, exit 0, 4/4
  artifacts gated and staged, leak grep clean over files and history,
  install.sh/README skew gate clean at 0.24.0, full check.sh inside it
  reporting ALL CHECKS PASSED over 48 "test result:" lines and 1652
  passing assertions with zero failures, all three TUI pty smokes OK
  (the 180s bound was never approached and the hang signature never
  appeared), bare busybox container printing "temur 0.24.0". Log kept
  in the archive as `v0240-release-2026-08-23.log`.
- Recorded because the number looks wrong: that release.sh run took
  2m08s wall, shorter than the 3m14s the stage-1 check.sh took by
  itself. It is cache reuse, not a skipped gate. The stage-1 gate had
  already compiled both i686 artifacts from an identical source tree
  (cc8f16d and b637cf9 differ only in docs/RUNBOOK.md, which is not a
  compilation input), so cargo correctly rebuilt nothing for them: the
  staged i686-musl binary is the one built at 14:00:27, while the three
  cross targets were compiled fresh at 14:43:39 to 14:43:49. Every gate
  still ran and the log carries the full tally, identical to stage 1's.
- Staged sha256s:
  81f74c05 aarch64, 96d960f4 armv7, a1dfbe2a i686, d8350d63 x86_64,
  a88507ab SHA256SUMS.
- Private release created with 5 assets, not draft, not prerelease.
  Repo isPrivate confirmed true BEFORE creating it and again AFTER.
- Closing gate: the x86_64 asset and SHA256SUMS were re-downloaded
  fresh from the release and both are `cmp`-identical to staged; the
  downloaded x86_64 re-hashes to d8350d63..., and `sha256sum -c` on the
  downloaded SHA256SUMS is OK. A second, FULL download of all five
  assets is also `cmp`-identical to staged, all five, and
  `sha256sum -c` over it passes 4/4. Installer matrix 6/6 twice, once
  against the staged dir and once against that full download (pass +
  corrupt + unlisted, on the GNU host and in the busybox container).
- Local ~/.local/bin/temur refreshed from the freshly DOWNLOADED i686
  asset rather than from the staged copy, so the chain runs published
  to installed: it prints "temur 0.24.0", hashes a1dfbe2a... which is
  the published i686 entry in the downloaded SHA256SUMS, and is
  `cmp`-identical to both the downloaded asset and the staged one. It
  previously held the v0.23.0 i686 artifact, d67c7aa4.

## T36 acceptance - recorded result (no release)

The futile-call loop guard: one item, dequeued from the "Queued from
T33" list in ROADMAP.md. Version stays 0.24.0; this ships as v0.25.0 in
a later cycle. Two local commits, no push, no tag.

### Conditions

Offline throughout. `ANTHROPIC_API_KEY` absent from the environment,
verified before the first edit and again at close; no call was made to
any hosted API, and no model was served. Preconditions checked first:
`main == origin/main == a898cc7` clean, version 0.24.0, `v0.24.0` still
at `b637cf9` (tag object `c7b02fac`), no `v0.25*` tag. Full
`scripts/check.sh` (both paths, foreground under a pty, logs teed and
kept in `~/temur-eval-archive/t36-gate-logs/`) after each phase, green
first try, with no pty-smoke flake.

### Evidence, and why this was not theorised

`~/temur-eval-archive/llama32-coercion-2026-08-16`, `task8.run1`,
captured 2026-08-16 against Llama-3.2-3B. 77 tool calls in one turn,
ending on temur's overflow-reworded truncation notice at 440,983 input
tokens. The transcript is `task8.run1.txt`; the FULL call history, with
arguments and result bodies, is in the session artifact at
`task8.run1.artifacts/state/temur/sessions/work-1f92008dc8753ba3.json`,
which is what the arithmetic below was computed from rather than from
the summary lines.

All three existing guards were verified non-firing on that shape on
2026-08-17 and again here: zero identical-consecutive pairs (so the
doom-loop guard never reached 3), no strict `A,B,A,B,A,B` anywhere in a
six-deep window (the rotation is longer than two), and
`ProseRepeatGuard` is the prose-recovery path, which this turn never
entered.

### The counted-vs-archived arithmetic

Replaying the archived history through the guard as built:

- 77 dispatched calls carrying just 9 distinct fingerprints:
  `read` offset `"0"` limit `"10000"` x17, `gunzip -c` x15, `read`
  offset `"1"` x14, `zcat` x9, `cat` x7, `gunzip` x7, `write` x5,
  `read` offset `"0"` limit `"1"` x2, `gzip -c` x1. Those 77 calls
  produced 7 distinct result bodies between them.
- 67 of the 77 dispatches are futile by the definition built here
  (fingerprint seen before AND byte-identical result). The first is
  call 4.
- The NOTICE threshold, 6, is reached at dispatched call **13**.
- The STOP threshold, 18, is reached at dispatched call **28**. The
  turn would have ended there, 49 calls earlier than it did.
- Exactly one fingerprint in the run has more than one distinct result:
  the `write`, whose first execution differed from its four repeats.
  The guard correctly did not count that transition, which is the
  edit-then-reread case appearing for real in the archive rather than
  only in a test.

The token cost avoided is an ESTIMATE, and worth stating as one. Per
round-trip input counts were not preserved (the session file keeps the
turn total, 440,983 input with 438,098 cache read, and
`last_context_used` 8192), so the split was computed by scaling on
history size: the sum of the serialized history-prefix bytes sent
across requests 1 through 28 is 152,317 of 1,171,651 for the full 78
requests, or 13.0%. Calls map one-to-one onto requests in this run, so
stopping at call 28 costs roughly 57,000 of the 440,983 input tokens
and avoids roughly 384,000. Treat the shape of that number, not its
digits, as the finding: the loop was already past the notice at 13
while it had spent almost nothing, which is the whole reason the notice
is cheap enough to be the first response.

### What was built, and the choices inside it

- **The discriminator is lack of PROGRESS, not repetition**, which is
  what the queue entry demanded before any code. A dispatched call is
  futile when its per-call `{name}:{input}` fingerprint AND a `u64`
  hash of its result text both repeat an earlier call from the same
  turn. The soundness argument is that temur is single-threaded:
  between two calls in one turn, nothing the agent did can have changed
  the answer unless a call in between changed it, and then the result
  differs and this never counts.
- **The result hashed is what the MODEL sees**, the output text for
  successes and the error text for failures. That is what makes the
  nineteen byte-identical range errors count; a success-only hash would
  have missed the largest single band in the archived run.
- **The counter is global to the turn, never consecutive and never
  reset.** A consecutive rule launders itself against a rotation, and
  one timestamp-varying call dropped into the cycle must not clear the
  count for the rest.
- **The notice rides the same user message as the results it is
  about**, appended as a trailing text block after the tool results,
  which both providers already map cleanly. It is appended AFTER
  `all_errored` is computed, deliberately: the T4 consecutive-failure
  cap tests that every block in the batch is an errored tool result, so
  appending first would have silently disabled that cap on any batch
  carrying the notice.
- **The gap between 6 and 18 is headroom, not a round number.** The
  notice needs a real chance to work before the hard stop, and a long
  legitimate turn with a few incidental re-reads must never come near
  18.
- **`u64` explicitly**, per the 32-bit rule: pointers and `usize` are
  32 bits on the shipped target, and a 32-bit digest collides too
  readily for something that stops turns. The hash is per-turn and
  in-process only, never persisted or compared across runs.

### The false positive, stated rather than hidden

A model deliberately POLLING an external condition whose answer has not
changed yet - waiting on a file another process writes, or a server
coming up - produces exactly this signature. It is rare in this product
because nothing runs between turns and only a tool the model itself
called can change anything, but it is real, and it is the reason the
first response at 6 is a NOTICE naming the situation rather than a
stop. Both the doc comment and USAGE.md say so in those terms.

### Deliberate non-changes

- The doom-loop guard, the T4 alternating-pair guard and T31's
  `ProseRepeatGuard` are untouched, code path and pinned wording both,
  and their tests still pass unmodified.
- The guard covers STRUCTURED `tool_use` dispatches only. The prose
  path keeps `ProseRepeatGuard`, which already refuses to execute a
  byte-identical prose resend, so there is nothing there for this guard
  to add.
- No new configuration knob. Like `DOOM_LOOP_THRESHOLD` and
  `NUDGE_LIMIT` before it, this is hardcoded, and it is deliberately
  NOT part of the `NUDGE_LIMIT` family: the two thresholds are
  self-bounding by construction.

### Residuals

- **Never exercised against a live model.** Everything above is a
  replay of an archived history plus loop-level MockProvider tests. The
  guard has not yet fired in a real served-model run, and the honest
  next step is a llama.cpp re-run of the same eval task to watch it
  land at call 13 for real. Nothing in this build depends on that, but
  the numbers in this record are simulated, not observed.
- **The thresholds are a judgement, not a measurement.** 6 and 18 were
  chosen against one archived run. If a legitimate workload ever trips
  the notice, that is the datum that should move them, and it should be
  recorded here rather than tuned quietly.

## v0.25.0 acceptance - recorded result (recorded at stage 1, before its release)

What shipped: T36 alone, the futile-call loop guard. The T36 acceptance
record above carries the per-phase detail, the archive replay
arithmetic and the residuals. This delta records the release mechanics
rather than restating the milestone.

Stage 1:

- Two T36 commits pushed a898cc7..dcc045f (P1 the guard and its
  loop-level tests, P2 the CHANGELOG, USAGE, ROADMAP dequeue and the
  T36 acceptance record). On-push ci run 32662692190 on headSha dcc045f
  green in both jobs, first try, both jobs run_attempt 1 (test 1m30s
  19:53:49Z..19:55:19Z, release-gate 4m29s 19:53:48Z..19:58:17Z).
- Both jobs again carry the GitHub-side annotation that actions/cache@v4
  and actions/checkout@v4 (and actions/upload-artifact@v4 on the
  release-gate job) target the deprecated Node.js 20 and are being
  forced onto Node.js 24. Same runner deprecation notice recorded for
  v0.24.0, not a temur failure and not new; both jobs concluded
  success.
- Three local prep commits: 56601f0 bump (the mechanical four-file
  edit through scripts/bump_version.sh, Cargo.toml, the temur entry in
  Cargo.lock with `untrusted` still at its own 0.9.0, the
  scripts/install.sh VERSION line, and the five README tag pins),
  cd190dd CHANGELOG cut to "## v0.25.0 - 2026-08-23" with a fresh empty
  Unreleased above it and no entry text touched (two lines added, none
  removed), and this close-out.
- The lock-file version collision recorded last cycle did NOT recur,
  and the reason is worth stating so the next sweep reads it correctly.
  A repo-wide grep for the RETIRED version, 0.24.0, across the four
  bumped files is zero: no third-party crate in the lock happens to sit
  at that version. `darling`, `darling_core` and `darling_macro` still
  carry their own `version = "0.23.0"` lines, which were the collision
  last cycle and are now simply two releases behind the temur version
  and unrelated to it. The temur lock entry is 0.25.0 and the whole
  lock diff is one line.
- Full `scripts/check.sh` on the prep head: ALL CHECKS PASSED, exit 0,
  all 48 "test result:" lines ok over 1667 passing assertions with zero
  failed and zero ignored, all three TUI pty smokes OK (host, gnu,
  musl) with the hang signature never appearing, and the bare busybox
  container printing "temur 0.25.0". Run wall clock 2m50s.
- The assertion count moved 1652 to 1667 against v0.24.0, and the
  arithmetic is exact rather than approximately right: T36 P1 added
  five tests to tests/weak_model.rs, and that suite is run three times
  per gate (host, container gnu-debug, container musl-release), so
  5 x 3 = 15 is the whole delta. Nothing else changed count.
- Log archived beside the T36 phase gate logs as
  `~/temur-eval-archive/t36-gate-logs/v0250-stage1-check-2026-08-23.log`,
  taken with `script` writing the typescript directly, so it keeps the
  "Script started" and "Script done ... COMMAND_EXIT_CODE=0" footer and
  the ANSI colour bytes that the piped phase logs in that directory do
  not have.
- Cross-checked against the T36 P2 phase gate on the same Rust tree:
  normalizing away CR bytes, ANSI escapes, the version string, the
  test-binary hashes, the per-suite timings and the typescript footer,
  the two logs differ by exactly one trailing blank line and nothing
  else. That is the expected result for a version-string-only delta.
- As in previous cycles the gate ran on the CHANGELOG head, cd190dd,
  rather than on this close-out commit. `scripts/check.sh` reads no
  file under `docs/`, so this RUNBOOK-only delta changes no gate input
  and re-running it against an otherwise identical tree would measure
  the same thing twice. A commit can never contain the result of a gate
  run on itself; the CHANGELOG head is the last commit that can change
  one.
- Em-dash differential across the three prep commits: 0 added lines,
  0 in any of the three messages.
- No tag and no release in this stage. Version 0.24.0 is now 0.25.0 in
  the tree only.
- Stage 2 is explicitly NOT YET RUN. Nothing is pushed beyond dcc045f,
  no v0.25.0 tag exists, and no release has been created. The decided
  tag message for stage 2 is exactly one line,
  "temur v0.25.0 - futile-call loop guard (T36)".
- Stage 2 runs `scripts/metadata_drift.sh` as the publish preflight for
  the second time. Its first outing at v0.24.0 printed four PASS lines;
  the check reaches models.dev at stage-2 time and the point of it is
  that the answer can change, so a DRIFT does not block the tag, it
  gets a recorded decision, and "not run (offline)" stays a legitimate
  outcome.
- Carried forward unchanged from the T36 record, because stage 1 did
  nothing to close it: the guard has still never fired against a live
  served model. Every number in that record is an archive replay plus
  loop-level MockProvider tests, and the thresholds 6 and 18 remain a
  judgement made against one archived run.

Stage 2:

- Prep pushed dcc045f..3ec0d2c; ci run 32663560022 on headSha 3ec0d2c
  green in both jobs on attempt 1 (test 2m04s 20:09:53Z..20:11:57Z,
  release-gate 7m16s 20:09:52Z..20:17:08Z).
- Publish preflight, `scripts/metadata_drift.sh`, second real outing.
  Output verbatim:

  ```
  == metadata drift: baked (scripts/../src/init.rs) vs https://models.dev/api.json ==
  PASS: fable (claude-fable-5): context 1000000, input $10/MTok, output $50/MTok
  PASS: haiku (claude-haiku-4-5): context 200000, input $1/MTok, output $5/MTok
  PASS: opus (claude-opus-5): context 1000000, input $5/MTok, output $25/MTok
  PASS: sonnet (claude-sonnet-5): context 1000000, input $2/MTok, output $10/MTok

  all 4 baked profiles match models.dev
  ```

  Exit 0, four PASS, no DRIFT and no MISSING. The corrected sonnet
  2.0/10.0 from T35 P1 is re-confirmed against the feed a second time,
  six days after the correction and one day after its first check. No
  decision was needed and the tag was not blocked.
- Tag v0.25.0 created AT 3ec0d2c, the close-out head. Tag object
  296802906dbc3d3e450e031f32e56b5bd21695ec, `^{}` resolving to
  3ec0d2c. Message verified from the RAW tag object with `od` BEFORE
  the push, not from `git tag -l` or any porcelain: the message bytes
  are exactly

  ```
  74 65 6d 75 72 20 76 30 2e 32 35 2e 30 20 2d 20
  66 75 74 69 6c 65 2d 63 61 6c 6c 20 6c 6f 6f 70
  20 67 75 61 72 64 20 28 54 33 36 29 0a
  ```

  which is "temur v0.25.0 - futile-call loop guard (T36)" followed by a
  single 0a and nothing else: 45 message bytes, one line, the
  separator is 2d (ASCII hyphen-minus, not an en or em dash), and the
  whole 198-byte object contains zero bytes >= 0x80. After the push the
  remote ref matches the local object, and the remote `^{}` peels to
  3ec0d2c. DO NOT RETAG.
- `scripts/release.sh` run with NO SKIP_CHECK, green first try, exit 0,
  wall clock 2m01s. The embedded `scripts/check.sh` gate demonstrably
  ran in full inside it: 48 "test result:" lines all ok over 1667
  passing assertions with zero failed and zero ignored, all three TUI
  pty smokes OK (host, gnu, musl) inside the bound with the hang
  signature never appearing, bare busybox printing "temur 0.25.0".
  Leak grep clean, install.sh/README skew gate OK at 0.25.0, 4/4
  targets gated and staged. Log archived as
  `~/temur-eval-archive/t36-gate-logs/v0250-release-2026-08-23.log`.
- The fast release run is the same residual disclosed at v0.24.0 and it
  has the same cause, checked rather than assumed. The staged i686-musl
  binary was built at 16:00:37, during the stage-1 gate, while the
  three cross targets were compiled fresh at 16:19:50 to 16:20:00. The
  close-out commit changed only `docs/RUNBOOK.md`, so every Rust input
  was byte-identical and cargo correctly reused the i686 artifact. That
  is cache reuse on an unchanged tree, not a skipped gate: SKIP_CHECK
  was never set and the gate tally above is the full one.
- Staged sha256s:
  de47f435 aarch64, f9e06db1 armv7, a2dee2b2 i686, 83bc69cf x86_64,
  cefcfeb9 SHA256SUMS.
- Private release created with 5 assets, not draft, not prerelease.
  Repo isPrivate confirmed true BEFORE creating it and again AFTER.
- Closing gate: the x86_64 asset and SHA256SUMS were re-downloaded
  fresh from the release and both are `cmp`-identical to staged; the
  downloaded x86_64 re-hashes to 83bc69cf..., and `sha256sum -c` on the
  downloaded SHA256SUMS is OK. A second, FULL download of all five
  assets is also `cmp`-identical to staged, all five, and
  `sha256sum -c` over it passes 4/4. Installer matrix 6/6 twice, once
  against the staged dir and once against that full download (pass +
  corrupt + unlisted, on the GNU host and in the busybox container),
  16 assertions each time with zero failures: every refusal path exited
  1, printed its own message ("CHECKSUM VERIFICATION FAILED", "not
  listed in SHA256SUMS") and left nothing installed.
- Matrix mechanics worth recording, since they are not obvious from the
  earlier records: the host cases point `TEMUR_BASE_URL` at a `file://`
  mirror, but busybox's `wget` rejects `file://` outright ("not an http
  or ftp url"), so the container cases are served the same three
  mirrors over loopback HTTP instead. The mirrors are what differ per
  case, never the installer.
- Local ~/.local/bin/temur refreshed from the freshly DOWNLOADED i686
  asset rather than from the staged copy, so the chain runs published
  to installed: it prints "temur 0.25.0", hashes a2dee2b2... which is
  the published i686 entry in the downloaded SHA256SUMS, and is
  `cmp`-identical to both the downloaded asset and the staged one. It
  previously held the v0.24.0 i686 artifact, a1dfbe2a.
- Both stage runs this cycle were run_attempt 1, as was the T36 P2
  push, so v0.25.0 is the second consecutive zero-rerun cycle since the
  streak restarted at v0.24.0.
- Residual, unchanged and still open: the T36 guard has never fired
  against a live served model. Shipping does not close that, and the
  next honest step remains a llama.cpp re-run of the archived eval task
  to watch the notice land at call 13 for real.

## T37 acceptance - harness comparison (recorded 2026-08-24, before its release)

Ran as five phases against RELEASED competitor builds, offline except
the installs and the local server. No API key, no hosted provider, no
frontier model anywhere in it.

### What was pinned

temur 0.25.0 (x86_64 static-pie for every run, verified with `file` on
the binary the driver actually invokes), opencode 1.18.21 glibc asset,
codex-cli 0.149.0. Server `ghcr.io/ggml-org/llama.cpp:server-b10438`,
digest `sha256:190813e82f33a82f506e66826f367004a3159f8b8139b11d07566437aecdac93`.
Models `3605803b...` (Qwen3-4B-Instruct-2507-Q4_K_M) and `32f00144...`
(Qwen2.5-Coder-3B-Instruct-Q4_K_M). Context 12288, `--parallel 1
--jinja`, one x86-64 host with 7.61 GiB RAM for all three harnesses.

Prompts are byte-identical by construction, not by care:
`scripts/harness_compare/tasks.sh` is GENERATED from
`weak_model_eval.sh`, and `tests/harness_compare_drift.sh` compares raw
source bytes on every `check.sh` run.

### Results

Qwen3-4B: temur 9/9 + 9/9, codex 8/9 + 8/9 (t7 both runs), opencode
7/9 + 6/9. Qwen2.5-Coder-3B: temur 8/9 + 9/9, codex 0/9 + 0/9,
opencode 0/9 + 0/9. Spreads 0 or 1 throughout, so the
third-run-on-spread-2 rule never fired. No VOID cells in either
published matrix. Max server anon 3.50-3.79 GiB (Qwen3-4B) and
1.80-1.83 (Coder-3B).

The Coder-3B result is the milestone's real finding and it is about
harnesses: the model emits ZERO native tool calls against this server
build, in any transcript, under any harness. temur's 17/18 rests wholly
on prose-call recovery (20 recoveries in run 1, 67 in run 2, zero
native calls). Verified at the wire with no harness involved. The
template is NOT the cause, the opposite sign from T34: it renders
`tools` and demands `<tool_call>` tags, and the model emitted its
PLACEHOLDER syntax literally instead of complying.

### The OOM arc, and the mechanism that was never established

Six kernel OOM kills of llama-server, all under a per-CELL server. The
authoritative record is dmesg, in its own units, which are KiB:
anon-rss 6969312, 7065400 and 7105452 kB are 6.65, 6.74 and 6.78 GiB
against a 7.61 GiB machine.

Diagnosis went through three wrong stops before landing: "ctx too
large", then "an OpenCode-specific cause", then "build concurrency".
Kill 6 settled the last one by happening with the heavy-job lock held
and `check.sh` actively refusing to start. What was finally observed is
that memory climbs across prompt-processing cycles WITHIN a cell, that
lowering the context moves where the climb starts without stopping it,
and that restarting per task holds anon flat.

What the climb IS was never established. An attribution of "server-side
heap accumulation rather than KV sizing" was written into a comment and
is RETRACTED (commit b0fd802): nothing here instrumented the allocator.
Per-task restarts are adopted on evidence of effect, not on a
diagnosis. The disclosed cost is the forfeited cross-task prefix cache.

### Named lesson: "could not verify" is not "verified fine"

Three separate fail-open bugs in one milestone, all the same shape:

1. An archive-path guard that resolved a non-existent relative path to
   a literal matching no absolute prefix, so it passed everything.
2. An `n_slots` read that raced podman's log flush; the empty result
   satisfied `[ -n "$SLOTS" ] && [ "$SLOTS" -gt 1 ]`.
3. `server_alive()` using `curl -s -o /dev/null`, which exits 0 on the
   503 `{"error":"Loading model"}` this build returns while the gguf
   loads, so a still-loading server was reportable as ready (commit
   23b1489).

Each was caught by something else failing, never by the guard itself.
Contamination was swept before fixing the third: zero transcripts
across all 108 recorded tasks contain a 503 or "Loading model", so no
published cell was affected; 15 of the 108 recorded `ready=0s`, which
is the window where it could have bitten.

A fourth joined the family in T39, and it is the same shape with the
SIGN FLIPPED. The first three passed bad data as good. This one
discarded good data as bad.

4. The T39 Terminal-Bench cell runner classified a cell by checking the
   agent exception BEFORE the reward. Harbor raises `AgentTimeoutError`
   when an agent exhausts the task's agent budget, but it still runs
   the verifier and still writes `reward.txt`. So a legitimate scored
   failure was quarantined as `VOID-AGENT-EXCEPTION`.

The direction is what makes it worth recording. A guard that discards
real results is not conservative, it is biased, and here the bias ran
one way: on a 4B CPU model the timeout is the most common way a task is
lost, so voiding timeouts would have made every harness look better the
more often it ran out of clock. The fix is a precedence rule --
**the reward is the measurement, the exception is metadata** -- with
VOID reserved for cells that are not measurements at all: the server
died, or no verifier verdict exists.

It was caught on the first cell of the matrix, by the VOID monitor
firing when a VOID was not expected. Nothing needed re-running: each
cell archives its own job directory, so the verdict is derived data and
`reclassify.py` rebuilt it from the stored `reward.txt` and
`result.json`. The general point is worth keeping separate from the
bug: **derive verdicts from archived evidence, never only at write
time**, and a classification error costs a script run instead of hours
of model time.

Entry FIVE joined in T39 (an adapter that asserted completion but never
delivery), and entry SIX in v0.29.1 (a test corpus that fixed one value
of a parameter and so could not reach the defect at all). Both are
recorded in their own sections below; the list is kept here because the
family is the point, not any one member.

### Four memory misreports, and the one rule that covers them

1. 4.24 GiB was a STARTUP reading quoted as an operating figure.
2. 6.29 GiB was cgroup `memory.peak`, which counts anon PLUS
   reclaimable page cache, quoted as comparable to an anon-rss kill.
3. The kills were quoted as 6.97/7.07 by dividing KiB by 1e6.
4. The machine was quoted as 7.43 GiB by converting KiB with x1000 and
   THEN dividing by 1024^3, a double conversion.

The lesson is not "GiB not GB". Kernel `kB` is ALWAYS KiB, in
`/proc/meminfo` and dmesg alike, so one rule covers every reading.
`cgroup_mem()` now reports peak and anon by name so they cannot be
conflated again.

### A retracted causal story

"OpenCode's prompt tax explains its wall clock" is withdrawn. Measured
server-side, Codex and OpenCode carry near-identical first requests
(7413 and 7276 tokens) and very different wall clocks. The wall-clock
cause was not instrumented and `COMPARISON.md` does not attribute one.
Character-count figures of "20,751 vs 9,711" quoted earlier had no
artifact behind them and are withdrawn rather than restored from
memory.

### Deviations from the plan, in their own words

**Run-1 promotion.** The Qwen3-4B run-1 cells were carried over from an
earlier block rather than re-run from scratch after the methodology
changed, and the planning session accepted that. It is a deviation
because those cells were produced under a procedure the rest of the
matrix does not use.

**Per-model reporting skipped twice.** Qwen3-4B v2 and P3 were both
referenced as done by a later phase before either got its own report.
Nothing was wrong in the artifacts either time, but the rule exists so
that a phase is verified before the next one leans on it.

### The T36 guard, first real exposure

Run 2 on Coder-3B made 67 prose-call recoveries and produced ZERO
futile-call notices while scoring 9/9. That is the guard's first
meaningful exposure to heavy productive repetition and it did not fire,
which is evidence against false positives under exactly the shape most
likely to cause them. The standing residual is unchanged: the guard has
still never fired against a real doom loop in a live session.

### The stray `oom` file: unidentified, not reproduced

A zero-byte `oom` file appeared at the repository root three times, all
three inside OpenCode cells. A polling detector was armed on
2026-08-24 at 14:53 and has since covered both full matrices, two
complete gates and every probe run. It caught nothing but its own
self-test. The file has not recurred and is absent now.

Unresolved, and recorded as unresolved. The OpenCode association is
weakened rather than supported, since OpenCode has run four further
cells under watch without producing it. The harm path is closed
independently: staging is by explicit path, never `git add -A`, so a
stray root file cannot be swept into a commit if it returns.

### Artifacts

`~/temur-eval-archive/t37-harness-compare-v2-pertask/` holds per-cell
ledgers, transcripts, per-task memory lines, gate logs under
`t37-gate-logs/`, and every probe quoted in `COMPARISON.md` under
`probes/`: `footprint.txt`, `prompt-sizes.txt`,
`native-toolcall-probe.txt` with both chat templates, and
`network.txt` with the raw `ss` captures. The retired per-cell block
survives under `t37-harness-compare/` with its aborted cells
quarantined in `aborted-blocks/`, each carrying a `WHY-ABORTED.txt`.

## v0.26.0 acceptance - recorded result (recorded at stage 1, before its release)

What shipped: T37 alone, the harness comparison. The T37 acceptance
record above carries the per-phase detail, the OOM arc, the memory
corrections and the residuals; `docs/COMPARISON.md` carries the
published tables. This delta records the release mechanics rather than
restating the milestone.

Stage 1:

- Nine T37 commits pushed e01ecb7..52edeef (P1 the driver, four P2
  commits for server hygiene, the memory-units and run-number riders,
  per-task restarts and the mechanical heavy-job lock, then the
  retraction of the unverified OOM mechanism and the `/health` 200
  fix, P3 `TASK_ONLY` with the prompt-size correction, P4 the docs).
  On-push ci run 32843422650 on headSha 52edeef green in both jobs,
  first try, run_attempt 1 (test 1m14s 11:39:18Z..11:40:32Z,
  release-gate 4m07s 11:39:18Z..11:43:25Z). Third consecutive
  zero-rerun cycle.
- Both jobs again carry the GitHub-side annotation that
  actions/cache@v4 and actions/checkout@v4 (and
  actions/upload-artifact@v4 on the release-gate job) target the
  deprecated Node.js 20 and are being forced onto Node.js 24. Same
  runner deprecation notice recorded for v0.24.0 and v0.25.0, not a
  temur failure and not new; both jobs concluded success.
- Three local prep commits: 73d7a80 bump (the mechanical four-file
  edit through scripts/bump_version.sh, Cargo.toml, the temur entry in
  Cargo.lock with `untrusted` still at its own 0.9.0, the
  scripts/install.sh VERSION line, and the five README tag pins),
  d2cf30c CHANGELOG cut to "## v0.26.0 - 2026-08-25" with a fresh empty
  Unreleased above it and no entry text touched (two lines added, none
  removed), and this close-out.
- Lock-file version collision check: a grep for the RETIRED version,
  0.25.0, across the four bumped files is zero in all four. `darling`,
  `darling_core` and `darling_macro` still carry their own
  `version = "0.23.0"` lines, three releases behind the temur version
  now and unrelated to it. The temur lock entry is 0.26.0 and the whole
  lock diff is one line.
- Full `scripts/check.sh` on the prep head: ALL CHECKS PASSED, exit 0,
  wall clock 3m28s, all three TUI pty smokes OK (host, gnu, musl) with
  the hang signature never appearing, and the bare busybox container
  printing "temur 0.26.0".
- The assertion count is UNCHANGED at 1667 over 48 "N passed"
  occurrences, zero failed and zero ignored, and unchanged is the
  correct result rather than a missed count: T37 added no Rust tests.
  Its only new gate work is `tests/harness_compare_drift.sh`, which
  check.sh runs as its own stage, "== T37 harness-compare prompt
  drift ==", and which contributes no cargo assertions at all.
  One counting note, so the next sweep does not read a regression into
  it. The 1667/48 figure counts every "N passed" occurrence in the log.
  A narrower pattern, lines matching "test result: ok", finds 30 lines
  summing to 944 in this log, in the v0.25.0 stage-1 log, and in the
  T37 P4 phase-gate log alike. The two numbers are two conventions over
  the same unchanged gate, not two measurements, and the wider one is
  what previous acceptance records used.
- Log archived beside the T37 gate logs as
  `~/temur-eval-archive/t37-harness-compare-v2-pertask/t37-gate-logs/v0260-stage1-check-2026-08-25.log`.
- Archive consolidation, ordered at P4 verification: the five p1- and
  p2-era gate logs were copied from the top-level
  `~/temur-eval-archive/t37-gate-logs/` into the nested
  `t37-harness-compare-v2-pertask/t37-gate-logs/`, so the archive the
  T37 acceptance section names is self-complete. Nine logs there now,
  all distinct; their identical 21477-byte size is the fixed-format
  gate output, and the md5s and the "Script done on" timestamps differ.
- One leftover container was found and removed. The T37 llama-server
  (`temur-llama`, ctx 12288) was still up ten hours after the last
  probe. The gate above ran green with it still holding its memory,
  which is worth recording rather than hiding; it was stopped and
  removed afterwards, and the end state carries no containers.

What stage 2 still has to do, none of it run yet: push the three prep
commits, tag AT the close-out with a one-line message verified against
the raw object, run release.sh with no SKIP_CHECK, the third outing of
the metadata_drift.sh preflight, stage and record the four sha256s,
confirm a private release of five assets with isPrivate true before and
after, re-download and cmp at the closing gate, run the installer
matrix, write the ship record, take the final ci run green, and refresh
~/.local/bin/temur. Nothing is tagged, nothing is published, and main
is ahead of origin by exactly these three commits.

Residuals carried forward unclosed, all of them from T37 itself:

- The wall-clock differences between harnesses are uninstrumented and
  COMPARISON.md attributes no cause to them.
- The OOM mechanism was never established. Per-task restarts were
  adopted because they held anon memory flat across a whole cell, which
  is evidence of effect and not a diagnosis.
  **CLOSED 2026-08-27 by the T40 smoke**, which OOM-killed a server on
  the main box and captured the kill line: `CONSTRAINT_NONE` global OOM,
  `llama-server` at 6.87 GB resident on a 7 GB box at ctx 12288, with no
  build competing. The server alone does not fit at that context size,
  so the remedy adopted here was treating a real memory ceiling. See the
  T40 acceptance record.
- The network peers are A-record matches, not captured SNI, and the
  published table says so in those words.
- The stray `oom` file is still unidentified. The detector was armed at
  14:53 on 2026-08-24 and ran clean through both full matrices, three
  phase gates and every probe; its only two DETECTED entries are its
  own self-test, stamped at the moment of arming.
  **PARTLY CLOSED 2026-08-29 (v0.29.1 F6).** A zero-byte `oom` was
  found TRACKED in the tree, shipped in v0.29.0, and its origin is
  established: the T40 rider-2 builder session created it at 18:47:53
  on 2026-08-27, two minutes before archiving `run2-oom-dmesg.txt`,
  and committed it in `c09785c`. It is removed. The three 2026-08-24
  sightings inside OpenCode cells predate it and stay unattributed, so
  the phenomenon is not explained, only the copy that shipped.
- The comparison remains on temur's home turf until a neutral suite
  exists. The Terminal-Bench adapter is queued at tier 2.
- temur's Qwen2.5-Coder-3B score resting wholly on prose-call recovery
  is read off the transcripts, not measured against a control. The
  recovery-disabled run is queued, and the knob it needs does not exist
  yet, which is the work.

The T36 residual also stands, and T37 is the first evidence that bears
on it without closing it. One Coder-3B cell ran 67 prose-call
recoveries and scored 9/9 with the futile-call guard emitting zero
notices, so the guard correctly stayed silent through legitimate work
at a volume no earlier run had reached. It has still never fired
against a live served model in a real doom loop, and 6 and 18 remain a
judgement made against one archived run.

## v0.26.0 ship record - shipped private

Stage 2, run on 2026-08-25. The stage-1 delta above records the push,
the prep commits and the gate; this records the release itself.

- Three prep commits pushed 52edeef..6d1f553 (bump, CHANGELOG cut,
  close-out). On-push ci run 32850932138 on headSha 6d1f553 green in
  both jobs, run_attempt 1 (test 2m34s 13:02:01Z..13:04:35Z,
  release-gate 7m40s 13:02:01Z..13:09:41Z).
- `scripts/metadata_drift.sh` preflight, THIRD real outing, captured
  verbatim rather than summarised:

      PASS: fable (claude-fable-5): context 1000000, input $10/MTok, output $50/MTok
      PASS: haiku (claude-haiku-4-5): context 200000, input $1/MTok, output $5/MTok
      PASS: opus (claude-opus-5): context 1000000, input $5/MTok, output $25/MTok
      PASS: sonnet (claude-sonnet-5): context 1000000, input $2/MTok, output $10/MTok
      all 4 baked profiles match models.dev

  Exit 0, no DRIFT line, so there was no decision to record this cycle.
  The sonnet 2/10 correction from T35 P1 is re-confirmed for the third
  time running.
- Annotated tag v0.26.0 created AT 6d1f553, tag object
  982e33f9717e0bbe3a784e910b4fdb712917eaa0, and verified from the RAW
  object with `git cat-file tag v0.26.0 | od -c` BEFORE pushing, not
  from `git tag -l --format`, which appends a newline of its own. The
  dump shows the header naming object 6d1f553c..., type commit, tag
  v0.26.0, then a blank line and exactly one message line:

      temur v0.26.0 - harness comparison (T37)

  terminated by a single `\n` with nothing after it, and the separator
  is an ASCII hyphen (`-`, one byte) rather than any dash the prose
  sweeps look for.
- `scripts/release.sh` run with NO SKIP_CHECK, green first try,
  09:10:14 to 09:12:44, exit 0. check.sh ran in full inside it and the
  tally proves it: 1667 passing assertions over 48 "N passed"
  occurrences with zero failed and zero ignored, all three TUI pty
  smokes OK (host, gnu, musl) with the hang signature never appearing,
  bare busybox printing "temur 0.26.0". Leak grep clean,
  install.sh/README skew gate OK at 0.26.0, 4/4 targets gated and
  staged. Log archived as
  `~/temur-eval-archive/t37-harness-compare-v2-pertask/t37-gate-logs/v0260-release-2026-08-25.log`.
- The fast release run is the same residual disclosed at v0.24.0 and
  v0.25.0, with the same cause, checked rather than assumed. The staged
  i686-musl binary still carries mtime 07:45:53, from the stage-1 gate,
  while the three cross targets were compiled fresh and finished at
  09:12:34 (aarch64), 09:12:42 (armv7) and 09:12:43 (x86_64). The
  close-out commit changed only `docs/RUNBOOK.md`, so every Rust input
  was byte-identical and cargo correctly reused the i686 artifact. Two
  details that look wrong at a glance and are not: the log contains no
  "Compiling" lines because release.sh builds with `cargo build
  --quiet`, and the three cross-target mtimes do not follow the printed
  target order because release.sh passes all four targets to ONE cargo
  invocation, so their codegen tails overlap and finish interleaved.
  SKIP_CHECK was never set and the gate tally above is the full one.
- Staged sha256s, all four plus the sums file:
  64ee0a8d aarch64, a9da0650 armv7, f71fa66e i686, 89ba589f x86_64,
  55bfa58b SHA256SUMS.
- Private release created with 5 assets, not draft, not prerelease,
  title "temur v0.26.0 - harness comparison (T37)", notes = the
  CHANGELOG v0.26.0 section verbatim. Repo isPrivate confirmed true
  BEFORE creating it and again AFTER.
- Closing gate: the x86_64 asset and SHA256SUMS were re-downloaded
  fresh from the release and both are `cmp`-identical to staged; the
  downloaded x86_64 re-hashes to 89ba589f..., and `sha256sum -c` on the
  downloaded SHA256SUMS is OK. A second, FULL download of all five
  assets is also `cmp`-identical to staged, all five, and
  `sha256sum -c` over it passes 4/4.
- Installer matrix 6/6 twice, once against the staged dir and once
  against that full fresh download: pass, corrupt and unlisted, each on
  the GNU host and in the busybox container, with no case differing
  between the two sources.
- Local ~/.local/bin/temur refreshed from the freshly DOWNLOADED i686
  asset rather than from the staged copy, so the chain runs published
  to installed: it prints "temur 0.26.0" and hashes f71fa66e..., which
  is the published i686 entry in the downloaded SHA256SUMS and is
  identical to the staged i686 sha as well. It previously held the
  v0.25.0 i686 artifact, a2dee2b2.
- Both stage runs this cycle were run_attempt 1, as was the T37 push,
  so v0.26.0 is the third consecutive zero-rerun cycle since the streak
  restarted at v0.24.0.
- Residuals, unchanged by shipping and all of them named in the
  stage-1 delta and in `docs/COMPARISON.md`: no wall-clock cause, no
  established OOM mechanism, network peers matched by A record rather
  than captured SNI, the unidentified `oom` file, the comparison still
  on temur's home turf until a neutral suite exists, and temur's
  Coder-3B result read off transcripts rather than measured against a
  recovery-disabled control. The T36 residual also still stands here:
  the futile-call guard had not fired against a live served model at
  the time of writing, and the 67-recovery cell in T37 shows only that
  it correctly stayed silent through legitimate work. (It fired live
  for the first time later, in T39, on 2026-08-26.)

## T38 acceptance - recovery-disabled control (recorded 2026-08-25, before its release)

Two phases: a driver change, then a measurement. Offline throughout;
no API key, no hosted provider, no frontier model. No product code was
touched, and no test.

### What this milestone is

`docs/COMPARISON.md` (T37) asserted that without prose-call recovery
temur would score what OpenCode and Codex score on Qwen2.5-Coder-3B.
That was an inference from "17/18 with zero native calls", not a
measurement. T38 measures it.

### The correction the T37 queue entry needed

The queue entry called this "one env knob and one cell". Both halves
were wrong, and the T37 milestone is the one that wrote them.

The PRODUCT knob was never missing: `prose_tool_calls` has existed
since T19 P3, is container-default true, and `false` restores
detect+nudge byte-identically. What was missing was a way for the
comparison DRIVER to set it. And one cell was not enough: a control
run only where the feature carries the score cannot show the feature
is inert where it does not, so the native-call model has to run too.
Four cells in the end.

### Conditions

`TEMUR_BIN` = `~/harnesses/temur/temur`, sha256
`83bc69cfb8be5c4021a1b26a6d530985d7f3a35e0ce558b00cdba82476b22a68`,
verified against the published `temur-v0.25.0-x86_64-unknown-linux-musl`
in the release's own SHA256SUMS BEFORE any run. Server
`ghcr.io/ggml-org/llama.cpp:server-b10438`, digest
`sha256:190813e82f33a82f506e66826f367004a3159f8b8139b11d07566437aecdac93`,
the same one T37 pinned. Models `32f00144...` (Qwen2.5-Coder-3B) and
`3605803b...` (Qwen3-4B-Instruct-2507). Context 12288, `--parallel 1
--jinja`, fresh server per TASK, heavy-job lock held, nothing else
running on the box. Identical to T37 by construction: the control is
the T37 driver with one config field added.

### The preflight that had to come first

`Config` has no `deny_unknown_fields`, so a clean config parse would
have proven nothing about whether the shipped 0.25.0 binary honours
`prose_tool_calls` or silently ignores it. One `TASK_ONLY=1` probe
against the real model settled it before the matrices ran: the model
wrote its call as a fenced JSON blob, temur emitted two "wrote a tool
call as plain text" notices and ZERO recovery notices, and the task
failed. That is the control shape, so the knob is live.

### Results

Qwen2.5-Coder-3B, all four columns under identical conditions:

| Harness | run 1 | run 2 | spread | cell wall clock |
| --- | --- | --- | --- | --- |
| temur 0.25.0, recovery on | 8/9 | 9/9 | 1 | 9.4 / 16.1 min |
| temur 0.25.0, recovery off | 0/9 | 0/9 | 0 | 7.0 / 7.0 min |
| codex-cli 0.149.0 | 0/9 | 0/9 | 0 | 19.2 / 19.7 min |
| opencode 1.18.21 | 0/9 | 0/9 | 0 | 18.7 / 18.4 min |

Qwen3-4B-Instruct-2507 control: 9/9 and 9/9, 12.3 and 11.8 min,
against recovery-on's 9/9 and 9/9 at 13.0 and 12.4 min.

Spread 0 in all four control cells, so the third-run-on-spread-2 rule
never fired. No VOID cells. Max server anon 1.80 GiB (Coder-3B) and
3.50 (Qwen3-4B), inside the T37 ranges.

Per-cell transcript counts, asserted rather than assumed:

| Cell | nudges | recovery notices | native dispatches | native after a nudge |
| --- | --- | --- | --- | --- |
| Coder-3B run 1 | 18 | 0 | 0 | never |
| Coder-3B run 2 | 18 | 0 | 0 | never |
| Qwen3-4B run 1 | 0 | 0 | 17 | n/a |
| Qwen3-4B run 2 | 0 | 0 | 15 | n/a |

### What the control adds beyond confirming the inference

**The nudge converts nothing on this model.** Every one of the
eighteen Coder-3B control tasks emitted exactly two nudges and ended,
`NUDGE_LIMIT` being 2, and across 36 nudges the model never answered
with a native call. So there is no nudge-attributable component in the
control score. Had the score been nonzero it would have been
nudge-attributable rather than noise, execution being the only other
path to a pass; the point is worth recording because it is the
interpretation that would have applied, not because it was needed.

**The 0/9 is not a crash, a timeout or a dead server.** The control
cells are the fastest cells in the whole comparison, 7.0 minutes
against temur's own 9.4 and 16.1, because a turn that nudges twice and
stops does less work than a turn that executes. Nothing reached the
1200s per-task bound.

**The feature is inert where native calls work.** The Qwen3-4B control
was the half that could have embarrassed the design, and it did not:
9/9 twice with zero nudges and zero recoveries. Anything other than
9/9 there would have been a finding, because it would have meant the
config flip changes behaviour on a path that never uses it.

### Why the counters can be trusted

The first version of the analysis script counted native dispatches at
the ToolStart line and undercounted, because ToolStart prints without
a preceding newline and its `→` lands appended to the `> ` prompt when
the call is the first thing in a turn. Counting moved to the ToolEnd
line, which always begins its own line. The corrected script was then
validated on data whose answer was already published: run against the
archived recovery-ON Coder-3B cells it reproduces T37's 20 and 67
recovery notices and zero native calls exactly. Only then was it
trusted on the new cells.

### Deliberate non-changes

No product code, no test, no task wording. `scripts/harness_compare/tasks.sh`
and `tests/harness_compare_drift.sh` have a zero-line diff, so every
published score stays comparable. The T37 tables are untouched and the
control is published beside them rather than merged into them.
`HARNESSES` defaults to the T37 three in the T37 order, so an unset
value reproduces the published matrices unchanged.

### Honest limits

Qwen2.5-Coder-3B does two things at once: it emits prose calls, and it
ignores correction. The control therefore says nothing about a model
that writes prose calls but DOES respond to a nudge, where the split
between execution and correction would actually be visible. One model
is one model, and this is still temur's own task suite on temur's own
machine.

### Artifacts

Control cells beside the T37 ones under
`~/temur-eval-archive/t37-harness-compare-v2-pertask/<model>/temur-noprose/run{1,2}/`,
with ledger lines carrying the harness name and `results.txt` headers
carrying `prose_tool_calls=`. Conditions, per-cell reports, the
analysis script and the preflight probe under
`~/temur-eval-archive/t38-recovery-control/`.

## v0.27.0 acceptance - recorded result (recorded at stage 1, before its release)

What shipped: T38 alone, the recovery-disabled control run. The T38
acceptance record above carries the conditions, the preflight, the
per-cell counts and the limits; `docs/COMPARISON.md` carries the
published control tables. This delta records the release mechanics
rather than restating the milestone.

Stage 1:

- Two T38 commits pushed 769d323..f51b4a8 (237e792 P1, the
  `temur-noprose` harness and the `HARNESSES` list; f51b4a8 P2+P3, the
  measurement and the docs). On-push ci run 32872948560 on headSha
  f51b4a8 green in both jobs, first try, run_attempt 1 (test 1m13s
  16:36:15Z..16:37:28Z, release-gate 4m31s 16:36:16Z..16:40:47Z).
  Fourth consecutive zero-rerun cycle.
- Three local prep commits: d08252f bump (the mechanical four-file edit
  through `scripts/bump_version.sh`: Cargo.toml, the temur entry in
  Cargo.lock with `untrusted` still at its own 0.9.0, the
  scripts/install.sh VERSION line, and the five README tag pins),
  a30eb71 CHANGELOG cut to "## v0.27.0 - 2026-08-25" with a fresh empty
  Unreleased above it and no entry text touched, and this close-out.
- No rider. The stage-1 greenlight offered an optional CLAUDE.md
  scope-line reword with a matching README sentence, conditional on the
  operator supplying wording. No wording was supplied, so nothing was
  written; a scope reword invented here would be the build agent
  editing its own instruction set on its own authority.
- Lock-file version collision check: a grep for the RETIRED version,
  0.26.0, across the four bumped files is zero in all four. `darling`,
  `darling_core` and `darling_macro` still carry their own
  `version = "0.23.0"` and `ratatui` its own `0.29.0`, unrelated to the
  temur version. The temur lock entry is 0.27.0 and the whole lock diff
  is one line.
- Full `scripts/check.sh` on the prep head: ALL CHECKS PASSED, exit 0,
  wall clock 3m27s, all three TUI pty smokes OK (host, gnu, musl) with
  the hang signature never appearing, and the bare busybox container
  printing "temur 0.27.0".
- The assertion count is UNCHANGED at 1667 over 48 "N passed" lines,
  and that is the right result rather than a missed count: T38 added no
  Rust tests and no gate stage. Its work was a shell driver and a
  measurement. The counting convention is the same one the v0.26.0
  record pinned: 1667/48 counts every "N passed" occurrence in the log,
  where a narrower start-of-line pattern reads 944 over the same
  unchanged gate.
- Deviation, recorded rather than tidied: the two eval matrices ran
  DETACHED under `nohup`, not in the foreground. The foreground rule
  exists for `scripts/check.sh`, and every gate in this milestone ran
  foreground under a pty and teed; a matrix is hours of measurement
  with its own archived log and its own heavy-job lock, and T37 ran the
  same way. Recorded because the shape of the rule matters more than
  the exception to it.

What stage 2 still has to do: tag v0.27.0 AT the close-out commit with
the message exactly "temur v0.27.0 - recovery control run (T38)",
verified against the object rather than against `git tag -l`; run
`release.sh` with no SKIP_CHECK; `metadata_drift.sh` fourth outing with
its result recorded whichever way it lands; confirm `isPrivate` before
and after publishing; the closing gate on the downloaded artifact;
ship record; refresh `~/.local/bin/temur`. Do not retag.

### Residuals carried into v0.27.0

One T37 residual is CLOSED by this milestone: temur's Coder-3B result
is no longer read off transcripts alone, it is measured against a
control. Every other one is carried forward unclosed, including the
ones that make the published comparison weaker.

- The wall-clock differences between harnesses are still reported and
  still unattributed. T38 adds a fourth column of durations and
  attributes none of them either.
- The OOM mechanism under a per-cell server was never established, only
  its observed remedy.
- The off-box connection findings are A-record matches, not SNI
  captures.
- The stray `oom` file remains unidentified and was not reproduced.
- It is still temur's own task suite on temur's own machine. The
  neutral-suite item (Terminal-Bench adapter) is untouched and stays
  queued.
- NEW, from T38 itself: the control model both writes prose calls and
  ignores correction, so nothing is known about a model that writes
  prose calls but does respond to a nudge.
- ~~Still open from T36: the futile-call loop guard has never fired
  against a live model.~~ CLOSED 2026-08-26 in T39: the guard fired
  live once, the notice arm, on Terminal-Bench `prove-plus-comm`. It
  did not fire in the T38 cells, and those remain a clean negative
  rather than an absence of evidence, since the only notice line
  appearing anywhere in them is the 36 prose-call nudges.

## v0.27.0 ship record - shipped private

Stage 2 ran clean, in the greenlit order, with no deviation and
nothing retagged.

- The three prep commits pushed f51b4a8..046d975. On-push ci run
  32875892636 on headSha 046d975 green in both jobs, run_attempt 1
  (test 2m41s 17:06:12Z..17:08:53Z, release-gate 8m51s
  17:06:12Z..17:15:03Z).
- `scripts/metadata_drift.sh` fourth outing, run as the publish
  preflight: 4/4 PASS against models.dev, no drift. fable
  1000000/$10/$50, haiku 200000/$1/$5, opus 1000000/$5/$25, sonnet
  1000000/$2/$10. Nothing to decide, so nothing was decided.
- Annotated tag v0.27.0 AT 046d975, tag object
  `4b88cb19a6caf1665113c9a2e3f3f8b702cb0cd1`. The message was verified
  against the RAW tag object with `od -c` before the push, not against
  `git tag -l`: the object's body is exactly
  `temur v0.27.0 - recovery control run (T38)\n`, one line, ASCII
  hyphen-minus, no em-dash. The remote ref resolves to the same tag
  object. CI is branch-only, so the tag push started no workflow.
- `scripts/release.sh` with NO SKIP_CHECK, so `check.sh` ran again
  inside it: ALL CHECKS PASSED, then leak grep clean over files and
  history, install.sh/README skew OK at 0.27.0, and 4/4 targets gated
  and staged. Wall clock 2m26s. The bare busybox container printed
  "temur 0.27.0" in that embedded gate run too.
- Staged sha256s at `/home/dev/dist/release/v0.27.0/`:

      b5c66d88...  aarch64-unknown-linux-musl      6200680 B
      a68b5c7d...  armv7-unknown-linux-musleabihf  5532648 B
      3642f989...  i686-unknown-linux-musl         6166932 B
      d962af97...  x86_64-unknown-linux-musl       7497072 B
      9755b593...  SHA256SUMS                          428 B

- Private release published with 5 assets, `isDraft` false,
  `isPrerelease` false, target main. Repository `isPrivate` true
  confirmed BEFORE creating the release and again AFTER, and the
  release remains reachable only to the account.
- Closing gate: the x86_64 asset and SHA256SUMS were re-downloaded
  fresh and both are `cmp`-identical to staged; the downloaded x86_64
  re-hashes to d962af97..., and `sha256sum -c` on the downloaded
  SHA256SUMS is OK. A second, FULL download of all five assets is also
  `cmp`-identical to staged, all five, and `sha256sum -c` over it
  passes 4/4.
- Installer matrix 6/6 twice, once against the staged dir and once
  against that full fresh download: pass, corrupt and unlisted, each on
  the GNU host and in the busybox container, with no case differing
  between the two sources.
- Local ~/.local/bin/temur refreshed from the freshly DOWNLOADED i686
  asset rather than from the staged copy, so the chain runs published
  to installed: it prints "temur 0.27.0" and hashes 3642f989..., which
  is the published i686 entry in the downloaded SHA256SUMS and is
  identical to the staged i686 sha as well. It previously held the
  v0.26.0 i686 artifact, f71fa66e.
- Every run this cycle was run_attempt 1 (the T38 push 32872948560, the
  prep push 32875892636, and the acceptance push below), so v0.27.0 is
  the FOURTH consecutive zero-rerun cycle since the streak restarted at
  v0.24.0.
- Residuals, unchanged by shipping and all of them named in the T38
  acceptance record, the stage-1 delta and `docs/COMPARISON.md`: no
  wall-clock cause, no OOM mechanism, A-record matches rather than SNI,
  the unidentified `oom` file, home turf until a neutral suite exists,
  the T36 guard still never fired live, and T38's own limit, that the
  control model both writes prose calls and ignores correction so
  nothing is known about a model that does the first but not the
  second.

What v0.27.0 does NOT change: no product code shipped in it. The
binary differs from v0.26.0 only by its version string. The milestone
was a measurement and a comparison-driver change, and the release
exists so the measured control has a versioned artifact behind it.

## T39 acceptance - Terminal-Bench row (recorded 2026-08-26, before its release)

A bridge, a matrix, an invalidation and a repair. Offline throughout
except for package installs into task containers; no API key, no
hosted provider, no frontier model. **No product code was touched and
no test.** Everything outside `docs/` and one comment in
`scripts/harness_compare/run.sh` lived in `~/tb-bridge/` and
`~/temur-eval-archive/`.

### What this milestone is

Every table in `docs/COMPARISON.md` before this one uses tasks written
for temur's own eval, which the page discloses. T39 puts temur on an
externally authored suite for the first time: Terminal-Bench 2, driven
by Harbor 0.22.0.

### Bring-up, and what the environment actually required

Harbor documents Docker. This box has rootless podman and no docker.
Harbor's docker environment never touches the API socket: it shells
out to the `docker` CLI and to `docker compose`, so enabling
`podman.socket` alone is not enough. Both client binaries were
installed **user-level, no elevation**, and pointed at the podman
socket. `python3-venv` was also absent, so the venv was bootstrapped
with `--without-pip` plus `get-pip.py`. Proof the stack works with no
model at all: the oracle agent, which replays a task's reference
solution, scored reward 1.0 in 33s.

Host reachability took the most probing. Under rootless podman the
compose gateway is not the host, so `10.89.0.1` fails; slirp's
`10.0.2.2` fails; a loopback-only bind is unreachable from the task
container. What works is `host.containers.internal`, which on WSL2
resolves to `10.255.255.254`, a `/32` on the host's own `lo`. Binding
llama-server there is reachable from containers and, verified, not
exposed on the LAN-facing interface, which is narrower than binding
`0.0.0.0` and needs no `--network=host`.

Two competitor findings came out of reading Harbor's own adapters.
Harbor installs codex and opencode with `@latest`, so an unpinned run
measures whatever npm served that day; both were pinned. And codex
0.149.1 could not talk to llama.cpp at all at first, opening
`ws://.../v1/responses` and getting 404 five times. The cause is not a
version change: Harbor writes only a top-level `openai_base_url`, so
codex falls back to its built-in `openai` provider, whose
`ModelProviderInfo` advertises `supports_websockets`. Defining the
provider explicitly with `wire_api = "responses"` and
`supports_websockets = false` fixed it. T37 never hit this because it
defined its own provider.

### The subset ruling

A full pass is 89 tasks by 3 harnesses by 2 runs, projected at 6 to 9
serial days on a suite that is 96% medium-or-hard for a 4B model, for
a table of zeros. The operator rejected it and ruled a **pre-registered
mechanical subset** instead: exclude everything requesting 4096 MB or
more, then all remaining easy tasks and medium tasks in ascending
agent timeout, ties by name, until 16.

The exclusion was ruled to apply **uniformly**, as a resource rule
rather than a difficulty filter, because a pre-registered rule that
carves an exception for one named task stops being mechanical. That
drops one easy task, `overfull-hbox` at 4096 MB, so the subset holds 3
easy and 13 medium and the dataset's easy count of 4 is not a
miscount. The subset was written to the archive and its sha256 hashed
into the ledger before the first cell ran.

### Two driver bugs, and they are fail-open entries four and five

Both are in the same family as T37's three, and the pair is
instructive because their signs are opposite.

**Four, a guard that discarded real results.** The cell runner
classified a cell by checking the agent exception before the reward.
Harbor raises `AgentTimeoutError` when a task's budget expires but
still runs the verifier and still writes `reward.txt`, so a legitimate
scored failure was being quarantined as VOID. The direction is what
makes it worth recording: discarding real results is not conservative,
it is biased, and biased one way, since a harness would have looked
better the more often it ran out of clock. 21 of 96 cells would have
been silently dropped. Fixed by a precedence rule, the reward is the
measurement and the exception is metadata, with VOID reserved for
cells that are not measurements at all. Caught on the first cell of
the matrix by a monitor firing on an unexpected VOID.

**Five, an absent check that read as success.** The adapter piped each
task instruction into `temur --plain`, which reads one line per turn.
12 of the 16 subset instructions are multi-line, so temur received the
first line as its task and every later line as a separate user message
after the previous turn had ended. One 21-line instruction became 20
user messages, two empty because the instruction had blank lines and
one a bare code fence. Every check in the rig passed: a transcript
existed, a reward was written, the server stayed alive, no exception
was raised. **Nothing anywhere asserted that the agent had received
the task.**

The bring-up gate did not catch it because that gate ran `fix-git`,
whose instruction is a single line. The one task chosen to prove the
harness was the one task the defect could not touch. A bring-up gate
has to exercise the property it claims to prove, and a single-case
gate proves a single case.

Generalised, and now the standing rule for any harness comparison:
**assert delivery, not just completion.** `instrument.py` emits a
`user_text_messages` count per cell from the session file, which must
be exactly 1; the invalid cells read 16 to 20.

### The invalid matrix and the repair

The first 96-cell matrix ran clean by every mechanical measure, 15h10m
and zero VOID, and its temur third was worthless. Under the defect
temur scored 0/16 twice and read as last. Repaired with one-shot
`-p`, it scores 1/16 twice and its pass reproduces, which codex's does
not. Timeouts fell from 12 to 4 and wall clock from 4.98h to 2.89h.

Approval semantics are unchanged by the switch, verified in
`src/main.rs`: one-shot never installs an approver, and the plain REPL
installs one only when stdin and stdout are both terminals, which they
are not under Harbor.

A product finding published in the interim, that temur's timeouts were
turns which asserted completion without acting, was **withdrawn**. It
was an artifact: the zero-tool-call figure falls from 52% of turns to
14% once the instruction arrives whole, and the ROADMAP entry built on
it was removed with a dated correction. It was reported four times
before it was caught.

Only temur's 32 cells were re-run. codex and opencode were never
mis-delivered and their rows stand as originally measured, which is
recorded on the page rather than left implicit. The four single-line
tasks were verified sound under the old adapter too.

### What the row says

Pass rate does not separate the three harnesses at this model: 1/16,
1/16 and 0-to-1/16, one solved task, and all three solve it. Timeouts
and wall clock do separate them. No cause is attributed to the wall
clock, since nothing here instrumented the requests server-side and
this page has retracted one such story already.

### First live firing of the T36 guard

On `prove-plus-comm` the futile-call loop guard fired once, the notice
arm at threshold 6 rather than the stop arm at 18, telling the model
that 6 of its calls that turn had re-run earlier calls for
byte-identical results. The cell then finished normally at 447s. n=1,
and not a rate, but the guard is no longer unexercised against a live
model and it behaved as designed. It fired in none of the 32 invalid
cells, which is consistent with the defect: a model answering one
short fragment per turn has little chance to repeat a call within a
turn.

Incidental, and worth knowing for any future analysis: the guard
injects its notice as a **user-role** message, which briefly looked
like a second instruction delivery against the new delivery check.

### Residuals

- `fix-git` took 943s and timed out in one repaired run against 548s,
  524s and 269s in the other three samples. It is a single-line task,
  delivered correctly by both adapters, so the defect cannot explain
  it. **No mechanism is established and none is asserted.**
- codex and opencode were not re-run during the repair, so any drift
  between the two sittings is uncontrolled, though no pin, model,
  server or subset changed between them.
- 16 of 89 tasks, skewed easy to medium by the rule. The harder two
  thirds are unmeasured and would very likely be zero for all three.
- opencode's signature, 0 timeouts and a median of 0 tool calls across
  32 cells, is not root-caused. It may be a configuration artifact
  rather than a capability limit.
- One operator error during the repair: the llama-server container was
  removed while the final cell was still running. That cell wrote no
  verdict, its partial directory was deleted and it was re-run on a
  fresh server. The post-task liveness check would have caught it as
  VOID; the mistake was upstream of the guard. Logged in the archive
  ledger.

## v0.29.0 ship record - shipped private

2026-08-27. **T40, unattended runs, shipped private at tag `v0.29.0`.**
Stage 2 ran to completion with no rerun and no deviation.

Prep push and CI:

- Three prep commits pushed 10efd09..cb26f50. CI run **33131706921,
  attempt 1**, both jobs green: `test` 2m05s, `release-gate` 7m47s.
  With the stage-1 run (**33131058803, attempt 1**, `test` 1m20s,
  `release-gate` 4m23s) that is **two runs, both attempt 1**: a
  zero-rerun cycle.

Tag:

- Annotated tag `v0.29.0` at `cb26f509`, tag object
  `246cd39936d0c728538dcf2cca470cac4e5c372f`. The message was verified
  against the RAW object rather than the formatted view, before the
  push: `git cat-file -p` piped through `od -c` gives exactly
  `temur v0.29.0 - unattended runs (T40)\n`, 38 bytes, one line, no
  non-ASCII, and the hyphen is a plain `-` (0x2d). The remote tag
  object matches the local one and dereferences to `cb26f509`.

Release build:

- `release.sh` with **no SKIP_CHECK**, green first try; the embedded
  `check.sh` reached `== ALL CHECKS PASSED ==` and the pty smoke did
  not hang this cycle. 4/4 artifacts gated and staged.
- **The T40 P3 change worked as designed on its first real use.** The
  new "next step: publish" block read the title back from the
  annotated tag and printed
  `--title "temur v0.29.0 - unattended runs (T40)"`. That exact
  invocation was used, and the published release title equals the tag
  message byte for byte, which is what v0.21.0 through v0.28.0 did not
  do. Those are still not retitled.

Staged sha256s:

| artifact | sha256 |
| --- | --- |
| aarch64-unknown-linux-musl | `31e2f531...97d4d` |
| armv7-unknown-linux-musleabihf | `efc70ff2...03543` |
| i686-unknown-linux-musl | `f46b2cef...71cc5` |
| x86_64-unknown-linux-musl | `24345248...ee80e` |
| SHA256SUMS (own hash) | `23400299...cab9d` |

Release:

- Private release created with **5 assets**, `isDraft=false`,
  `isPrerelease=false`, title `temur v0.29.0 - unattended runs (T40)`.
  Repo visibility confirmed **PRIVATE before and after** publishing
  (`isPrivate=true` both times).

Closing gate:

- x86_64, i686 and SHA256SUMS re-downloaded from the release into a
  scratch dir. Independent sha256 of each downloaded artifact equals
  its staged value; `sha256sum -c` OK on both binaries; `cmp` against
  the staged files reports all three **byte-identical**.
- One procedure note, the same one v0.7.0 recorded for
  `gh release create`: `gh release download` also resolves the repo
  from git, so it must run from inside the worktree or be given `-R`.
  The first attempt from the scratch dir failed with "not a git
  repository" and was rerun with `-R thekeoni1/Temur` and `-D`.
- Installer matrix **6/6 twice** (pass / corrupt / unlisted, on the GNU
  host and inside busybox), logs at
  `~/temur-eval-archive/t40-gates/v0.29.0-installer-run1.log` and
  `-run2.log`.

Installed binary:

- `~/.local/bin/temur` refreshed from the staged i686 musl build:
  `temur 0.29.0`, sha256
  `f46b2cefeaebaedc18214d24d6452aaef1c214f5ff86789e9cce2ae916271cc5`,
  equal to the published i686 entry AND to the independently
  re-downloaded artifact.

Gate logs for this cycle are archived under
`~/temur-eval-archive/t40-gates/`: the five per-commit gates, the
stage-1 gate at 0.29.0, the `release.sh` log, and both installer runs.

Residuals carried into this ship, all named in the T40 acceptance
record: the control-finished and guessable-payload limits on the live
smoke, smoke run 3b failing its task through the D2 coverage gap (now
queued), `release.sh` still not publishing and therefore printing the
invocation rather than passing `--title` itself, and F6 (T40), the
prompt floor, recorded rather than fixed. The `CLAUDE.md` scope line
naming v0.28.0 is stale as of this ship and is deliberately left for a
ruling.

## v0.29.0 acceptance - recorded result (recorded at stage 1, before its release)

What shipped: T40 alone, unattended runs. The T40 acceptance record
above carries the phases, the two riders, the live smoke and the
findings; this delta records the release mechanics rather than
restating the milestone.

Stage 1:

- Six T40 commits pushed c1b88b1..10efd09: three phases (P1
  auto-compaction, P2 per-round-trip persistence, P3 release title and
  docs) and three riders (resume seam and notice order; the latch rule
  and F6; the smoke record, the D2 gap and the GPU desktop table).
  Product code in P1, P2 and rider 2; docs only in P3 and riders 1
  and 3.
- CI run 33131058803 at 10efd094, **attempt 1**, both jobs green:
  `test` 1m20s, `release-gate` 4m23s. No rerun this cycle. The
  workflow-run gap that v0.28.0 hit did not recur; the run was created
  on the push as every cycle before that one.
- Three local prep commits, none pushed: f9ed2c6 bump (the mechanical
  four-file edit through `scripts/bump_version.sh`: Cargo.toml, the
  temur entry in Cargo.lock with `untrusted` still at its own 0.9.0,
  the scripts/install.sh VERSION line, and the five README tag pins),
  373d0a5 CHANGELOG cut to "## v0.29.0 - 2026-08-27" with a fresh empty
  Unreleased above it and no entry text touched, and this close-out.
- Lock-file version collision check: a grep for the RETIRED version,
  0.28.0, across the four bumped files is zero in all four. The temur
  lock entry is 0.29.0 and the whole lock diff is one line. The
  0.28.0 strings that remain elsewhere in the tree are historical and
  correct: the harness pin rows in `docs/COMPARISON.md` name the binary
  that was actually measured, and the CHANGELOG, ROADMAP and RUNBOOK
  sections are dated records.
- `scripts/metadata_drift.sh` run by hand, its SIXTH outing: 4 of 4
  PASS, every baked profile matching models.dev on context window and
  on both prices (fable, haiku, opus, sonnet).
- The full gate runs on THIS commit, the close-out head, per the
  stage-1 ruling, so this record cannot carry its own gate result. The
  result and the teed log path are in the stage-1 report to the
  operator and are carried into the ship record. Gate logs for this
  milestone are archived under `~/temur-eval-archive/t40-gates/`, a
  practice adopted this cycle.

One item deliberately left alone, flagged rather than changed: the
scope line in `CLAUDE.md` names v0.28.0 and "thirty-nine milestones".
It is stale the moment v0.29.0 ships, but it is not one of the four
files the bump owns and the close-out is RUNBOOK-only, so it is left
for a ruling rather than edited in passing.

**Stage 2 has explicitly NOT been run.** No tag exists for v0.29.0,
local or remote, no release has been created, and nothing beyond
10efd09 has been pushed.

What stage 2 still has to do: push the three prep commits and confirm
their run, tag v0.29.0 AT the close-out commit with the message
"temur v0.29.0 - unattended runs (T40)" verified against the raw tag
object rather than the formatted view, run `release.sh` with no
SKIP_CHECK and use the `gh release create` invocation it prints so the
release title equals the tag message (new this cycle, T40 P3), confirm
five assets on a private release, run the closing gate and the
installer matrix, and record the result.

## v0.28.0 acceptance - recorded result (recorded at stage 1, before its release)

What shipped: T39 alone, the Terminal-Bench row. The T39 acceptance
record above carries the bring-up, the subset ruling, both driver
bugs, the invalid matrix and the repair; `docs/COMPARISON.md` carries
the published table. This delta records the release mechanics rather
than restating the milestone.

Stage 1:

- One T39 commit pushed 7468da4..4358f01, docs only plus one comment
  in `scripts/harness_compare/run.sh`. No product code, no test.
- **CI DEVIATION, and it is GitHub's rather than this repository's.**
  The push landed and `git ls-remote` confirms origin/main at
  4358f012cc22e8f5efb9aa71a6b0d5fa6e86cd4f, but GitHub created NO
  workflow run for that head. Checked and ruled out on this side:
  the repository is neither archived nor disabled, Actions is enabled
  with `allowed_actions: all`, both workflows report `state=active`,
  `ci.yml` triggers on push to main, and both workflow files are
  present in the pushed tree. Every prior push in this repository
  produced a run at attempt 1. Actions minutes could not be checked
  from here because the token lacks the `user` scope. The ruling was
  to hold rather than paper over it: no `workflow_dispatch`, no
  re-push, no empty commit, since a dispatched run would record a
  different trigger than the one being tested. A monitor polls for the
  backfilled run. Stage 2 does not start until a green run exists for
  4358f01, whether backfilled or created by the stage-2 prep push
  covering the combined range. The zero-rerun count is unaffected
  either way: an absent run is not a rerun, and whichever run arrives
  will be attempt 1.
- Three local prep commits, none pushed: 1c6386e bump (the mechanical
  four-file edit through `scripts/bump_version.sh`: Cargo.toml, the
  temur entry in Cargo.lock with `untrusted` still at its own 0.9.0,
  the scripts/install.sh VERSION line, and the five README tag pins),
  a451f9d CHANGELOG cut to "## v0.28.0 - 2026-08-26" with a fresh empty
  Unreleased above it and no entry text touched, and this close-out.
- Lock-file version collision check: a grep for the RETIRED version,
  0.27.0, across the four bumped files is zero in all four. The temur
  lock entry is 0.28.0 and the whole lock diff is one line.
- `scripts/metadata_drift.sh` run by hand, its FIFTH outing: 4 of 4
  PASS, every baked profile matching models.dev on context window and
  on both prices (fable, haiku, opus, sonnet).
- The full gate runs on THIS commit, the close-out head, per the
  stage-1 ruling. That ordering means this record cannot carry its own
  gate result, since the head the gate runs against does not exist
  until this commit does. The result and the teed log path are in the
  stage-1 report to the operator and are carried into the ship record.
  Earlier cycles gated the prep head instead and could quote the
  result inline; the difference is deliberate and is noted so the two
  shapes are not read as the same procedure.

**Stage 2 has explicitly NOT been run.** No tag exists for v0.28.0,
local or remote, no release has been created, and nothing beyond
4358f01 has been pushed.

What stage 2 still has to do: confirm a green ci run for 4358f01,
push the three prep commits and confirm their run, tag v0.28.0 AT the
close-out commit with the message
"temur v0.28.0 - terminal-bench row (T39)" verified against the raw
tag object rather than the formatted view, run `release.sh` with no
SKIP_CHECK, confirm five assets on a private release, run the closing
gate and the installer matrix, and record the result.

## v0.28.0 ship record - shipped private

Stage 2 ran in the greenlit order with nothing retagged and nothing
rerun. Every CI run this cycle was `run_attempt` 1, making v0.28.0 the
**fifth consecutive zero-rerun cycle** since the streak restarted at
v0.24.0.

- Prep push 4358f01..e5c42f2. On-push ci run 33003905547 on headSha
  e5c42f2 green in both jobs, first try, run_attempt 1 (test 1m15s,
  release-gate 4m27s). Registered within seconds, which is worth
  recording beside the stage-1 deviation: the earlier absence of a run
  for 4358f01 was a transient GitHub delay, and that run backfilled
  green at attempt 1 (32991743995, created 2026-08-26T17:01:04Z,
  roughly four and a half hours after its push).
- Tag `v0.28.0` created AT the close-out commit
  e5c42f25b510f462a4a60060b22d0ac93c2a9fcd. Tag object
  5ee4eebdb98afb0b896adcbd33ba61c793a80a7b. The message was verified
  against the RAW tag object rather than the formatted view, because
  the formatted view is not the artifact: `git cat-file -p` piped
  through `od -c` shows one line, `temur v0.28.0 - terminal-bench row
  (T39)`, ASCII hyphen-minus 0x2d, no em-dash, and a byte-for-byte
  `cmp` against the expected string is identical. The pushed remote tag
  object matches the local one and dereferences to the same commit.
- `scripts/release.sh` with NO SKIP_CHECK, teed. Full gate inside it
  reported ALL CHECKS PASSED, zero FAIL lines, all three TUI pty
  smokes OK, exit 0. 4 of 4 artifacts gated and staged.
- Staged sha256s, which are also the published ones:
  - aarch64 `3f28bda4682a40f011db0bee34c7799c34e872ff417ba8f4f4d6ba9516a392ca`
  - armv7   `459ba7a8fb476aae00fbad92a0822d73560f4a08e539d72bab7adf2a2d463559`
  - i686    `35a714717013ef866e013aa81dc0fcc79f6fd879e57cd4e828df4ee40b629168`
  - x86_64  `813d539fb464187955233207ca098819c245e46483291ffdf2f872e31c52cd2a`
  - SHA256SUMS itself `64f2df6c15e9eeb27e6207bd81333d4729fcf62ffb2b503993f5dc3bba7d051a`
- Private release created with five assets, `isDraft` false and
  `isPrerelease` false. Repository visibility confirmed PRIVATE both
  BEFORE and AFTER publishing.
- Closing gate: x86_64, i686 and SHA256SUMS re-downloaded from the
  published release and `cmp`-identical to the staged copies, then
  independently re-hashed to the same sums, then `sha256sum -c`
  verified against the downloaded SHA256SUMS rather than the local one.
- Installer matrix 6/6 TWICE: once against the staged directory and
  once against a fresh full download of all five assets. Pass,
  corrupted-artifact and unlisted-artifact cases on the GNU host and
  inside busybox in both runs.
- `~/.local/bin/temur` refreshed from the published i686 asset:
  reports `temur 0.28.0`, and its sha256
  `35a714717013ef866e013aa81dc0fcc79f6fd879e57cd4e828df4ee40b629168`
  equals the published i686 entry exactly.

One process note, recorded because it nearly caused a false alarm. The
release-log watcher used to spot a pty-smoke hang reported one, and
there was none: `release.sh` had already exited 0. The watcher tested
for liveness with a `ps` grep whose own command line contained the
literal string it was searching for, so it matched itself and never
saw the process end. The release was verified from the log's own
`Script done ... COMMAND_EXIT_CODE="0"` line before anything was
reported. A liveness check that can match itself is not a liveness
check.

What v0.28.0 does NOT change: no product code shipped in it. The
binary differs from v0.27.0 only by its version string. The milestone
was a measurement on an externally authored suite, a comparison-driver
comment, and the documentation of a matrix that had to be thrown away
and re-run. Every residual named in the T39 acceptance record is
carried forward unclosed.

## T40 acceptance - unattended runs (recorded 2026-08-27, before its release)

Two product findings from T39 and desktop experiment 1, both seen on
both boxes, dequeued together because they are the same failure from
two directions: an unattended run cannot save itself, and cannot leave
a record of having tried. Offline throughout, no API key, no hosted
provider. Three commits, one per phase, full `check.sh` at each.

### What shipped

**P1, auto-compaction.** The context advisory assumed a reader. In
one-shot `-p` there is none, so temur printed advice and died on the
next request. `auto_compact` makes the session compact ITSELF at the
next safe point and continue the turn.

The safe point is the top of the next round-trip, after tool results
are appended and before the request is built. NOT the advisory site:
that fires immediately after a response whose `tool_use` blocks are
still unanswered, and cutting there would strand them.

The finding that changed the design: `/compact`'s verbatim tail
(`compact_tail_start`) walks back to the last user message with no
`tool_result`, which mid-turn IS the task prompt. The whole turn would
be tail, so a mid-turn `/compact` frees nothing, which is exactly the
case the T39 cells died in. The planning session ruled a separate rule
for auto-compaction and left `/compact` untouched:

```
[ task prompt verbatim ] + [ summary pair ] + [ last 2 round-trips ]
```

Five invariants pinned as unit tests beside the five existing tail
tests: (a) the compacted history opens with the current turn's prompt,
byte-identical; (b) every retained `tool_use` has its `tool_result`
and no orphan results survive; (c) the cut lands on a pair boundary;
(d) exactly K round-trips are retained however long the turn; (e) a
turn with fewer than K+1 round-trips is not compacted at all. A sixth
pins that a history which is not whole pairs (a `PauseTurn` append) is
declined fail-closed, and a seventh pins that the two compaction rules
stay distinct on the same history.

Bounded at 3 per turn; the fourth crossing prints the T20 advisory
byte-identical and lets the request go out as it would have. A failed
summary call names the error and continues uncompacted, and cannot
retry inside the turn because the advisory latch stays set.

Enablement is `auto_compact: Option<bool>` on the base config, no
profile-level field. Effective value: explicit wins, else one-shot `-p`
true, plain REPL and TUI false. Nothing to validate on a `bool`, so
there is no validation arm and no validation test.

**P2, per-round-trip persistence.** The session file was written once,
after `turn()` returned. It is now written after each assistant message
(before its tools run) and again before each following request, which
covers the tool-results append and every recovery-nudge path through
one site. `save_after_turn` stays as the final save and delegates to
the session, which is what lets the save-failure notice stay once per
PROCESS: one latch, not two. Turn-end bytes are unchanged, pinned by
comparing a completed turn's file against a single end-of-turn save.

**P3.** `release.sh` prints the `gh release create` invocation with
`--title` read back from the annotated tag; docs.

### Gate log

| Phase | Commit | Tests | check.sh | Gate log |
| --- | --- | --- | --- | --- |
| baseline | `c1b88b1` | 723 | (not re-run) | - |
| P1 | `9761604` | 739 | ALL CHECKS PASSED, first try | `t40-gates/p1-9761604.log` |
| P2 | `2bb84e1` | 744 | PASSED on the second run; see below | `t40-gates/p2-2bb84e1.log` (first run: `p2-first-run-FAILED-python3.log`) |
| P3 | `b135242` | 744 | ALL CHECKS PASSED | `t40-gates/p3-b135242.log` |
| rider | `2539507` | 753 | ALL CHECKS PASSED | `t40-gates/rider.log` |
| rider 2 | this commit | 753 | ALL CHECKS PASSED | `t40-gates/rider2.log` |

Gate logs live in `~/temur-eval-archive/t40-gates/`, adopted this cycle;
earlier milestones did not archive them.

The P2 first run is worth recording because it is exactly what the
container stage exists to catch. The mid-turn-persistence test used a
tool call running `python3` to read the session file while the tool was
still executing. That passes on the host and fails in the i386 Debian
container, which has no python. Rewritten to `cp` the file and parse
the copy back in Rust, which needs only coreutils. Host-green was not
evidence; the container was.

### The rider (2026-08-27)

Four of the six residuals below were ruled on and closed in a single
rider commit; the wording each produced is now pinned.

**The resume seam compacts.** This was the real gap. A `--continue -p`
over a seed already past the threshold fired the advisory at the seam,
which SET THE LATCH before the turn began, so the turn-loop trigger
never fired and the run died exactly as F4 described. Auto-compaction
was silently disabled for the one invocation it was built for. The
ruling: compact at the seam using the existing `/compact` rule, since
before a turn begins the whole pre-turn history is precisely what
should fold and invariant (e), which assumes a turn in progress, does
not apply. Resume is also the zero-waste moment: no provider cache
prefix is warm, so the one-time rebuild `/compact` pays for is not paid
here at all. The decision moved into the session
(`resume_seam_context_action`), so startup resume and `/resume` share
it; advisory-only behaviour when `auto_compact` is off is
byte-identical to before.

**One notice, never two.** Foldability is now tested at the advisory
site, one round-trip ahead of the safe point, rather than discovered at
the safe point after the turn has already announced a compaction. A
turn too short to fold prints the ordinary advisory and nothing else.
The `Nothing` arm at the safe point survives for the case the
prediction cannot cover (a `PauseTurn` append making the run stop being
whole pairs) and is still fail-closed.

**The outcome line stopped lying by omission.** The auto path reused
`/compact`'s message-count wording, which for a real fold could read
"7 message(s) summarized into 7" while several round-trips of tool
output had been replaced by a summary. It now reports round-trips and
serialized bytes:

```
compacted: 4 round-trip(s) summarized, 2 kept, ~2847 -> ~1132 bytes
```

`/compact`'s own line is unchanged. Worth recording that the byte
figures are REPORTED, not assumed to improve: a test pins a small fold
that GROWS the history (651 -> 722 bytes), because folding one short
round-trip into a summary plus its resume message costs more than it
saves. The notice says so rather than claiming a saving.

**T39 has its ROADMAP row**, added a cycle late and marked as such.

### Rider 2 (2026-08-27)

**The latch rule from rider 1 was wrong, and the live smoke found it.**
Rider 1 had the advisory site consume the once-per-session latch on
every crossing, including one the turn could not yet act on. With
auto-compaction on, a turn that crosses before it has K+1 round-trips
therefore spent the latch on a silent non-event and locked
auto-compaction out of that session for good. The 4096-window smoke run
ended in exactly that state: one advisory at round-trip 1, then nothing
for the rest of a 900-second run.

The rule now: with `auto_compact` effective, a crossing that is not yet
foldable emits NOTHING and consumes NOTHING, and the check simply
repeats on each following round-trip until the first foldable one. The
latch is consumed only where something is actually reported, which is
(a) `auto_compact` off, (b) the per-turn bound after three compactions,
and (c) the resume seam, which always folds and so is always
actionable. `context_trigger` split into a side-effect-free
`context_crossing` plus an explicit latch write at each decision site.

**F6 (T40), the prompt floor.** Measured on this box against the running
container (Qwen3-4B-Instruct-2507 Q4_K_M, llama.cpp `server-b10438`,
`context_window` 12288, one request per profile, prompt `"x"`, figures
are the reported input tokens):

| Prompt profile | Floor | Left of a 12288 window |
| --- | --- | --- |
| full (default) | 6,991 tokens | ~5,297 |
| compact | 2,763 tokens | ~9,525 |

System prompt plus eight tool definitions and nothing else. The full
profile spends 57% of a 12288 window before the task is read, which is
part of why both boxes show ctx-exhausted temur cells. It also makes a
4096 `context_window` unusable rather than merely tight: the floor
exceeds the window, so the advisory fires on the empty session, which
is what the smoke's run 1 demonstrated.

Recorded as a finding, not fixed here. Candidates: pick the compact
profile automatically below a `context_window` threshold, and report
the floor in `doctor`. Queued on the ROADMAP under "Queued from T40".

One measurement note worth keeping: an earlier reading of the full
profile gave 6,951 rather than 6,991, taken at `context_window` 4096
instead of 12288. The window feeds `Registry::set_context_window`,
which scales the per-result output cap, and that cap is quoted in the
tool descriptions, so the configured window slightly changes the size
of the prompt that reports it. The two numbers are the same
measurement under different windows, not a discrepancy.

**CORRECTION (2026-08-30, T41).** The mechanism in the paragraph above
does not exist in this tree. `Registry::set_context_window` writes
`cap_chars` and nothing else, and `cap_chars` is read at tool EXECUTE
time, inside the truncation marker. The tool descriptions are static
`include_str!` text: no description quotes the cap, and `definitions()`
never consults the window. Verified directly with the T41 doctor floor
estimator, which weighs the same system prompt plus definitions the
request carries:

```
window 4096   -> prompt floor (estimate): ~7240 tokens
window 12288  -> prompt floor (estimate): ~7240 tokens
window 100000 -> prompt floor (estimate): ~7240 tokens
```

Byte-identical across a 24x range of windows. Whatever produced the
40-token gap between the two readings, it was not the window scaling
the prompt. The likelier causes are the two things that DO move the
system prompt between runs: the `{cwd}` substitution (a different
working directory is a different number of bytes) and the skills
section (a different set of installed skills advertises differently).
Both are named in doctor's own floor NOTE for exactly this reason. The
6,991 figure itself stands: it was one measurement of one configuration
and nothing here disputes it. What is withdrawn is the explanation of
why the other reading differed.

### The OOM mechanism, incidentally established

The T40 smoke OOM-killed the local server, and in doing so produced
something T37 wanted and never got. T37 adopted fresh-server-per-task
after six kernel OOM kills on OBSERVED EFFECT, explicitly without a
mechanism, and "OOM mechanism unestablished" has been an open residual
since v0.26.0. The kill line here names it:

```
oom-kill:constraint=CONSTRAINT_NONE ... task=llama-server
Out of memory: Killed process (llama-server) total-vm:13559204kB, anon-rss:6875376kB
```

`CONSTRAINT_NONE` is a global OOM, not a cgroup limit: llama-server at
ctx 12288 reached 6.87 GB resident on a box with 7 GB total, growing as
the KV cache filled, and the kernel took the largest process. No cargo
build was competing (the `check.sh` heavy lock was set for the duration
and nothing else was running), so the build-beside-inference hypothesis
is not needed to explain it. The server alone does not fit at that
context size on this box.

Consequence for T40: a `context_window` of 10000 is not runnable here,
since it needs a server ctx above 10000 and 12288 is what died. The
smoke was rerun on the compact prompt profile at a smaller window
instead. Evidence: `~/temur-eval-archive/t40-smoke/run2-oom-dmesg.txt`
and `box-memory.txt`.

### The live smoke

Run 2026-08-27 against a local llama.cpp server on this box, keyless,
Qwen3-4B-Instruct-2507 Q4_K_M. Three attempts; the third is the valid
one. Full record, transcripts, session files and workdirs:
`~/temur-eval-archive/t40-smoke/README.md`.

| attempt | config | compaction | task completed |
| --- | --- | --- | --- |
| 1 | window 4096, full profile | never fired | no, killed at 900s |
| 2 | window 10000, full profile | announced, then the server died | no, server OOM |
| 3a | window 6000, compact profile, auto | 9 round-trips to 2 kept, 8188 to 3073 bytes | YES |
| 3b | window 6000, compact profile, auto | 10 round-trips to 2 kept, 8002 to 3147 bytes | no |
| 3c | window 6000, compact profile, control | none, advisory only | yes |

Attempt 1 is the run that found the rider-1 latch bug: the floor
exceeds a 4096 window, so the crossing arrived at round-trip 1 with
nothing to fold, spent the latch, and locked auto-compaction out for
the rest of a 900-second run. Attempt 2 reached the threshold honestly
at ~8166 of 10000 and announced, and the kernel then OOM-killed the
server mid-summary-call; temur reported `auto-compact failed (network:
io: Connection refused); continuing without compacting` and left
history untouched, which is the fail-closed arm working live.

**Did the model continue the task from its own summary? Yes, in both
auto runs of attempt 3, and it separates cleanly from surviving
history.** In 3a the verbatim tail retained only Mars, Jupiter and
Saturn; Mercury, Venus and Earth existed nowhere but the summary, and
the final `summary.txt` was correct for all six. In 3b the tail
retained only Uranus and Neptune, while Earth, Mars, Jupiter and
Saturn survived only in the summary, and the model listed all six
correctly. `AUTO_COMPACT_INSTRUCTION`'s "name files, commands, and
values" does work on a 4B.

Three limits on what that proves, stated because the result reads
stronger than it is:

- **The control also finished.** At this window and task size it never
  needed to compact, so the pair does not show auto-compaction
  RESCUING a run that would otherwise die. Showing the rescue needs a
  task that genuinely exhausts the window.
- **The payloads were guessable.** Planets in canonical order, so a
  model that lost them could re-derive them by pattern. What is
  directly established is that the summary CONTAINED the values and
  the turn used them, not that recall was the only path.
- **3b did not finish the task**, 1 of 2. It compacted cleanly and
  preserved the data, then ended the turn with "Now creating
  summary.txt with the complete list of files and their first lines."
  and no tool call. See the D2 coverage gap queued on the ROADMAP.

Two incidental observations from the failed attempts, both worth more
than the runs they came from:

- **P2 confirmed live.** Attempt 1 was killed mid-turn and left 25
  messages on disk, the whole transcript of the work it had done. That
  is T39 F5 demonstrably not happening, against a real model rather
  than `MockProvider`.
- **The OOM mechanism, established.** T37 adopted fresh-server-per-task
  on observed effect and left the cause unattributed, and it has been
  an open residual since v0.26.0. Attempt 2's kill line names it:
  `CONSTRAINT_NONE` global OOM, `llama-server` at 6.87 GB resident on a
  7 GB box at ctx 12288, with the `check.sh` heavy lock set and no
  build competing. The server alone does not fit at that context size
  on this box. That residual is now CLOSED.

### Residuals

- **`release.sh` cannot pass `--title` itself**, because it stages and
  gates but never publishes; `gh release create` is an operator step.
  It prints the invocation with the title read back from the tag
  instead. The plan asked for the flag to be passed; this is the
  closest the script can get without taking over publishing.

## v0.29.1 post-ship fix - the v0.29.0 code review (recorded 2026-08-29, before its release)

A code review of the shipped v0.29.0 range (`5f18325..b961a83`) raised
seven items. The planning session verified all seven against the tree
before any was acted on: six are fixed here, one commit per group, and
one is queued rather than built. No milestone work rides along.

### F1: the second fold of a turn folded around a stale index

`turn()` captured `turn_start` once, at the one moment it is
unambiguous, and never moved it. But a fold rewrites history as
`[prompt, summary, resume, tail]`, which puts the prompt at index 0,
and the safe point kept passing the ORIGINAL index to the second fold
of the same turn. What sits at that index afterwards is a
`tool_result`, so the second fold kept a tool result as "the prompt",
dropped the real prompt (invariant (a)), and left history opening with
an orphan `tool_result` whose `tool_use` it had just folded away: a
hard 400 on both wires, and written straight to the session file by
the P2 saves, so it survives a resume.

The first fold was always correct, and a turn that starts at the top
of history (a fresh one-shot `-p` run) is unaffected, because the
stale index is 0 there anyway. Everything else is exposed: any REPL
turn after the first, and every `--continue -p`, which is the exact
invocation T39 F4 motivated auto-compaction for.

The fix is one line at the safe point, `turn_start = 0` after a
successful fold, plus the comment saying why. `auto_compact_on_resume`
needs nothing: it runs before the prompt is pushed, so no index
captured in `turn()` can be stale for it.

### Fail-open family entry six

Same family as T37's three and T39's two, and closest in shape to
entry five: **the test corpus only ever compacted from an empty
history.** Nine auto-compaction tests, a pure merge test per invariant,
a live 900-second smoke, and every one of them started its turn at
history index 0, where the stale index and the correct one are the
same number. The defect was not merely uncaught; it was unreachable
by construction from the whole corpus.

The general form, which is what makes it worth recording: a corpus
that fixes one value of a parameter proves nothing about the
parameter. `turn_start` had exactly two interesting values, 0 and
not-0, and nothing anywhere used the second. The regression test is
therefore built on a session with six messages of prior history, and
it fails on the pre-fix tree with the prompt gone (`left: []` against
`right: ["the real task"]`), not on a subtlety of wording.

### F2: a crossing nobody could act on became a crossing nobody heard about

Rider 2 established that a not-yet-foldable crossing must not CONSUME
the once-per-session latch, and that is still right. What it also did
was print nothing, on the reasoning that the check repeats next
round-trip. That reasoning holds for a turn with a next round-trip.
One-shot `-p` is the mode where `auto_compact` DEFAULTS ON, and there
is no later turn there at all: a short `-p` turn that crossed printed
nothing and then died on the next request, where v0.28.0 had at least
advised. `docs/USAGE.md` described the advisory as firing throughout.

The turn loop now remembers that a crossing went unspoken and, at turn
end, asks the condition AGAIN and prints the ordinary advisory if it
still holds. Asking again rather than replaying the remembered numbers
is deliberate: a fold or a drop back under the threshold in between
means there is nothing left to report. The latch is deliberately not
consumed, so a REPL session can still fold on a later turn, and at most
one such line is printed per turn.

### F3: the trim notice had no latch

`persist_now` latched the save-FAILURE notice and passed the success
path's trim notice straight through. Before T40 that was one line per
turn; P2 made it two writes per round-trip, so a session over
`session_max_bytes` in a fifty-iteration turn could print the same
sentence a hundred times. Same latch, same reason, `trim_notified`
beside `save_failure_notified`.

### F7: `context_advisory()` had no production callers left

The T40 rider moved both real call sites onto
`resume_seam_context_action`, and the turn loop onto
`context_crossing`, leaving a `pub` accessor that only tests called.
`pub` suppresses the dead-code warning, so it would have sat there
drifting away from the path that actually runs. Deleted, with its six
test callers ported to the seam (which is what `main.rs` and `/resume`
call) or to `context_crossing`, now `pub` for that purpose. What each
test asserts is unchanged.

### F5: the annotated-tag guard passed the mistake it was written for

`release.sh` prints the `gh release create` invocation with the release
title read back from the tag, which is what keeps the title equal to
the tag message. It decided "there is a tag message" from
`%(contents:subject)` being non-empty. For a LIGHTWEIGHT tag git
dereferences to the commit and reports the COMMIT subject, which is
non-empty and indistinguishable from success here. Verified in a
scratch repo: a lightweight tag on a commit titled `v9.9.9: close-out`
reports exactly that string, with `%(objecttype)` reading `commit`
rather than `tag`. So `git tag` typed instead of `git tag -a` would
have produced a release titled with the close-out commit's subject,
which is the one mistake the block exists to catch. It now gates on
`%(objecttype)` as well, and a lightweight tag takes a third branch
that names the problem and prints the placeholder title. All three
branches exercised against a scratch repo (annotated, lightweight,
absent).

The self-matching `ps` grep asked about in the same breath is NOT in
`release.sh`, and there is no `ps`-based hang detector anywhere in
`scripts/`. The only process scan in the repo is `sleeper_running()` in
`scripts/sigint_test.sh`, which walks `/proc/*/cmdline` and already
defeats self-matching with the `sleep [9]87` bracket trick. Left alone.

### F6: the stray `oom` file, identified and removed

The zero-byte `oom` at the repository root is gone (`git rm`), and its
origin is no longer a mystery: it was created by the rider-2 BUILDER
session on 2026-08-27 at 18:47:53, two minutes before that same session
archived `run2-oom-dmesg.txt` at 18:49:54, while it was investigating
the kernel OOM kill. It was then swept into `c09785c` along with the
RUNBOOK text about that kill. A builder-session redirect, not an
artifact of the OOM event and not anything the product does.

Scope, stated precisely because the v0.26.0 residual was about a
different sighting: what is closed is the file that was TRACKED in the
tree, which is what mattered, since it shipped in v0.29.0. The three
2026-08-24 appearances inside OpenCode cells predate this file by three
days and remain unattributed; the T37 record already says the polling
detector never caught them recurring. Worth noting against the harm
path claimed there: staging by explicit path, never `git add -A`, did
NOT stop this one. However `oom` reached the index, the rule only
helps if the paths being staged are read before they are staged, and
`git status` was clearly not consulted against a one-word untracked
file at the root.

### Provenance of this record

Seven findings, from a code review of the shipped v0.29.0 range run on
2026-08-29. The planning session verified all seven against the tree
BEFORE any was acted on, which matters because a review is a claim
until something reproduces it: F1 was reproduced as a failing test on
the pre-fix tree, F5 was reproduced in a scratch repository, and the
rest are readable off the code. Six are fixed here in three commits;
F4 is queued on the ROADMAP under "Queued from v0.29.1" rather than
built, because it trades away the crash-safety that is the whole point
of T40 P2 and wants a measurement on the i686 target first.

Nothing else rides along. No milestone work, no new capability, and
the version moves 0.29.0 -> 0.29.1 as a PATCH: everything here is a
defect in what T40 shipped two days earlier.

### Gate log

| Commit | What | Tests | check.sh | Gate log |
| --- | --- | --- | --- | --- |
| `9559897` | F1 | 755 | ALL CHECKS PASSED, first try | `t40-fix-gates/c1-f1.log` |
| `bda9b85` | F2 + F3 + F7 | 756 | ALL CHECKS PASSED, first try | `t40-fix-gates/c2-f2-f3-f7.log` |
| `69baad3` | F5 + F6 | 756 | ALL CHECKS PASSED, first try | `t40-fix-gates/c3-f5-f6.log` |
| close-out | stage 1 | 756 | see the stage-1 log | `t40-fix-gates/v0.29.1-stage1-<head>.log` |

Every run was pty-backed and teed with no tail in the pipe, so a single
failure would keep its name. All 48 `test result:` lines read `0
failed` in each of the three, and the TUI pty smokes passed first
attempt throughout: no kill-and-rerun this cycle.

The pre-fix proof for F1 is archived beside them as
`t40-fix-gates/f1-prefix-failure-proof.txt`: the regression test
against a tree with the one-line fix removed, failing with the prompt
gone (`left: []` against `right: ["the real task"]`) rather than on a
subtlety of wording.

Stage 1 CI: run `33257172812` on `69baad3`, attempt 1, both jobs green
(test 1m23s, release-gate 4m30s).

### One sighting, recorded because it is unexplained

The first full `cargo test` after the F1 fix was restored reported
`263 passed; 1 failed` in the `--lib` suite. The failing test's NAME
was not captured, because the command filtered the output, and it has
not recurred: 21 consecutive `--lib` runs since, plus three full
`check.sh` gates, are green, and the container legs run the same suite
twice more each. So it is recorded exactly as the T24-cycle sighting
was, unnamed and unreproduced, rather than dismissed. If it returns,
capture the name first and stop.

The teed-log procedure is the reason a recurrence would be nameable,
and it stays on.

### Stage 2 explicitly not yet run

No tag exists, local or remote, and nothing has been published. This
record is written at stage 1, before the release, which is the standing
procedure: the acceptance record has to be able to say something the
release could still contradict.

## v0.29.1 ship record - shipped private

2026-08-29. **The T40 post-ship review fixes, shipped private at tag
`v0.29.1`.** A PATCH on T40 rather than a milestone: six defects in
what T40 shipped two days earlier, no new capability. Stage 2 ran to
completion with no rerun and no deviation.

Prep push and CI:

- Three prep commits pushed 69baad3..167e9b9 (bump, CHANGELOG cut,
  close-out). CI run **33257718959, attempt 1**, both jobs green:
  `test` 2m20s, `release-gate` 7m13s. With the stage-1 run
  (**33257172812, attempt 1**, `test` 1m23s, `release-gate` 4m30s)
  that is **two runs, both attempt 1**, and with the three per-commit
  `check.sh` gates and the stage-1 gate all green first try, a
  zero-rerun cycle throughout. The planning session's running count
  makes this the **seventh consecutive**.

Tag:

- Annotated tag `v0.29.1` at `167e9b9`, tag object
  `3acbfed19be4709c32a3cd90db16fea03d716f9c`. Verified against the RAW
  object before the push, not the formatted view:
  `git cat-file tag v0.29.1 | tail -1 | od -c` gives exactly
  `temur v0.29.1 - auto-compaction fixes (T40)\n`, 44 bytes, one line,
  one trailing newline, no non-ASCII, and the hyphen is a plain `-`.
  `%(objecttype)` reads `tag`. The remote tag object matches the local
  one and dereferences to `167e9b9`.

Release build:

- `release.sh` with **no SKIP_CHECK**, green first try. The embedded
  `check.sh` reached `== ALL CHECKS PASSED ==` with all 48
  `test result:` lines at `0 failed`, the pty smoke did not hang, the
  leak grep was clean, and the skew gate read
  `OK: install.sh + README match version 0.29.1 and all targets`. 4/4
  artifacts gated and staged.
- **F5's first live outing, and it took the right branch.** The block
  fixed this cycle now gates on `%(objecttype)` as well as
  `%(contents:subject)`. Against a properly annotated tag it printed
  `(title below is the annotated tag message of v0.29.1, read back
  just now)` and `--title "temur v0.29.1 - auto-compaction fixes
  (T40)"`, which is branch one. The lightweight branch it was written
  for was exercised only in the scratch repo, as it should be: the
  point of the fix is that the mistake now cannot reach a release.

Staged sha256s:

| artifact | sha256 |
| --- | --- |
| aarch64-unknown-linux-musl | `ebdbb6f3...844e0` |
| armv7-unknown-linux-musleabihf | `09e1b66b...5091e` |
| i686-unknown-linux-musl | `f4f58c79...f9080` |
| x86_64-unknown-linux-musl | `7e8cb686...3b96a` |
| SHA256SUMS (own hash) | `be682623...4417a` |

Release:

- Private release created with **5 assets**, `isDraft=false`,
  `isPrerelease=false`, title
  `temur v0.29.1 - auto-compaction fixes (T40)`, equal to the tag
  message byte for byte. Repo visibility confirmed **PRIVATE before
  and after** publishing (`isPrivate=true` both times).
  Notes were the CHANGELOG 0.29.1 section, extracted to a file first.

Closing gate:

- x86_64 and SHA256SUMS re-downloaded from the release into a fresh
  scratch dir. Independent sha256 of the binary is
  `7e8cb686...3b96a`, equal to its staged value; `sha256sum -c` OK;
  `cmp` against the staged files reports **both byte-identical**.
- The `gh release download` repo-resolution trap caught this cycle
  too, exactly as v0.7.0 and v0.29.0 recorded it: run from the scratch
  dir it failed with "not a git repository" and needed
  `-R thekeoni1/Temur -D <dir>`. Three cycles is a pattern, not a
  slip; the procedure note should be read as a step, not a footnote.
- Installer matrix **6/6 twice** (pass / corrupt / unlisted, on the GNU
  host and inside busybox), logs at
  `~/temur-eval-archive/t40-fix-gates/v0.29.1-installer-1.log` and
  `-2.log`.

Installed binary:

- `~/.local/bin/temur` refreshed from the staged i686 musl build:
  `temur 0.29.1`, sha256
  `f4f58c79927efd58cb4e37ee637230434e1b03dc146a63544f863312a1ff9080`,
  equal to the published i686 entry. It was `temur 0.29.0` before.

Gate logs for this cycle are archived under
`~/temur-eval-archive/t40-fix-gates/`: the three per-commit gates, the
F1 pre-fix failure proof, the stage-1 gate at 0.29.1
(`v0.29.1-stage1-167e9b9.log`, which is the `<head>` the gate-log table
above leaves as a placeholder because a commit cannot cite its own
sha), the `release.sh` log, and both installer runs.

Residuals carried into this ship:

- **F4 is queued, not fixed**: two full serializations and atomic
  writes per round-trip in `persist_now`, on the ROADMAP under "Queued
  from v0.29.1" with the measurement it needs first.
- **The `oom` residual is only PARTLY closed.** The tracked copy that
  shipped in v0.29.0 is identified and removed; the three 2026-08-24
  sightings inside OpenCode cells predate it and stay unattributed.
- **One unnamed `--lib` failure sighting**, unreproduced across 21
  subsequent runs and every gate in this cycle, recorded above.
- Everything the T40 acceptance record carried that this patch did not
  touch, including the prompt floor (F6 of T40) and `release.sh` still
  printing the publish invocation rather than publishing.
- The `CLAUDE.md` scope line naming v0.28.0 was stale at the previous
  ship and is staler now. Still deliberately left for a ruling.

## Desktop experiment 3 acceptance - Qwen3-8B on the GPU box (recorded 2026-08-29)

The third matrix on the desktop, and the second one whose numbers
are published. It changes exactly one variable against the run already
on `docs/COMPARISON.md`: the model, Qwen3-4B-Instruct-2507 to Qwen3-8B
with thinking held off. Same box, same `server-cuda-b10438` image and
digest, same ctx 12288, same pre-registered 16-task subset, same
per-task budgets, same harness pins, same temur binary. **No product
code was touched and no test.** Everything outside `docs/` lived on the
desktop and in the archive.

### Provenance

| item | value |
| --- | --- |
| archive | `~/temur-eval-archive/desktop-exp3/` |
| tarball | `desktop-exp3.tgz`, sha256 `bd32dab1a60d0b6319f5d49edfd167fcb9a94bcb9569eb52931fa0b1d9764671` |
| report | `temur-desktop/reports/FINAL-exp3.md`, stages `stage-d3.md` and `stage-e3.md` |
| cells | `tb-bridge/cells-desktop-exp3/<task>/<harness>/run<r>/` |
| ledger section | `=== desktop experiment 3 ===` |
| model | `unsloth/Qwen3-8B-GGUF`, `Qwen3-8B-Q4_K_M.gguf`, sha256 `120307ba...`, equal to the HF LFS oid |
| image | `ghcr.io/ggml-org/llama.cpp:server-cuda-b10438`, digest `sha256:b5e13ddf...` |
| temur binary | `temur-v0.28.0-x86_64-unknown-linux-musl`, sha256 `813d539f...` |
| pins | codex 0.149.1, opencode 1.18.23, subset sha `57160ac7...` |

The tarball hash above was recomputed here, on this box, against the
copy in the archive; it matches the value the planning session
verified.

### The numbers were computed twice, independently

Every figure in the report was derived once from the cell tree by the
desktop session and once by a separate agent that was given only the
cell directory and the experiment-3 section of the ledger, no sight of
the draft, and an instruction to ignore `instrumentation.json` and work
from `result.txt`, `reward.txt`, `result.json` and the temur session
JSON. **The two computations agree on every value that is published.**
Two boundary definitions differed and are printed in the report rather
than averaged away: the post-sleep segment measured from the ledger's
`resumed:` header (21:17:07Z) against the first resumed cell
(21:17:21Z), 14 seconds apart, and the transcript-sweep scope, 2558
files against 2451, both returning zero hits by different routes.

The one table that is single-sourced is the per-harness
instrumentation, because the recompute was told not to read it. It is
not published in `docs/COMPARISON.md` for the same reason the 4B run's
was not: the three parsers count different things and codex's has a
known hole.

### Thinking off, established three ways

Qwen3-8B is a hybrid thinking model, so the whole table would be
comparing different things if thinking had leaked on for one harness
and not another. The claim rests on three separate checks, not one:

1. **At the server, with a control.** The server ran with
   `--chat-template-kwargs '{"enable_thinking": false}'`. A control
   server on the same build, model and prompt with the flag removed
   **did** produce reasoning, which is what makes "no thinking"
   attributable to the flag rather than to the prompt. b10438 marks
   the flag deprecated in favour of `--reasoning off`; deprecated is
   not ignored, and the `--reasoning-budget 0` fallback was never
   needed.
2. **Per cell, before the agent started.** Every cell issued an
   8-token completion that had to come back with no `<think>` tag and
   no `reasoning_content`, or be scored `VOID-THINKING-ON` and never
   reach the table. **96/96 passed**, with `reasoning_content` absent
   from the message object entirely rather than present and empty.
3. **After the matrix, across every transcript.** A sweep for
   `<think>`, `</think>` and a populated `reasoning_content` over
   every file under each cell's `job/`: **0 hits**, on both sweeps.

One limit is recorded with them because it is real: the server flag
sets the template default and does not forbid an override, so a client
that sends `chat_template_kwargs:{enable_thinking:true}` in its own
request body can turn thinking back on. That was measured. None of
temur, codex or opencode does it, and checks 2 and 3 are what turn
that from an assumption into a finding.

### The interruption

A Windows power plan suspended the host at 2026-08-28T02:22:38Z,
during the first cell of opencode run 2 (`cobol-modernization`),
roughly six seconds in. The plan has since been corrected with
`powercfg`. Work resumed at 21:17Z and the matrix finished at
02:05:45Z on 2026-08-29: **18 h 54 m asleep inside a 27 h 01 m span,
of which 8 h 07 m was running elapsed**, and only the running figure
is used anywhere.

48 cells had a `RESULT` before the gap and were not re-run, as the
resume ruling directs; the interrupted cell wrote no `RESULT`, was
snapshotted, deleted and re-run; 48 cells ran after. **No cell spans
the gap.** The ledger carries
`INTERRUPTED cobol-modernization opencode run2 2026-08-28 host slept`
at exactly that point and a `RESUMED` block naming what stands and
what is re-run, so the gap is explained in the append-only record and
not only in prose. Before restarting, the driver, image digest, model
hash, temur hash, context, budgets and pins were all read back
unchanged, and the thinking-off control was re-run: the post-sleep
reply is the identical 409-character answer the pre-sleep one gave.

### Cell integrity

- **37/37 layers offloaded at `-ngl 99` on all 96 cells**, with
  `n_slots=1` and `n_ctx_slot=12288` read back on all 96. No partial
  offload, no cell on CPU. Peak VRAM 7049 MiB of 8192, with 84 cells
  at 6464.
- **Zero server deaths** and `rc=0` with `alive_after=yes` on all 96.
- **Reward integrity:** on all 95 scored cells, `result.txt`'s
  `reward=` equals both `verifier/reward.txt` and `result.json`'s
  `verifier_result.rewards.reward`. Zero disagreements. The single
  void has no verifier output at all and carries `exception_info`
  instead.
- **The T39 `--plain` delivery defect does not reproduce:** all 32
  temur cells hold exactly one instruction user message.
- The T36 futile-call guard fired in four temur cells, one notice
  each. The report gives the raw distribution `{1: 28, 2: 4}` beside
  the adjusted `{1: 32}` rather than instead of it, because counting
  a working guard's own notice as user text would read it as the
  delivery defect it exists to detect.

### What this does not establish, and what it leaves open

- **The binary is 0.28.0.** Auto-compaction shipped in v0.29.x and is
  not in any of these numbers. That is what the new ROADMAP item,
  desktop experiment 5, is for.
- **ctx-exhausted 7 to 22 has no attributed cause.** It spans 9 of the
  16 tasks and all three harnesses, so it is not one task or one
  harness misbehaving, and explaining it needs a controlled run
  nobody has ruled.
- `git-leak-recovery` took the one allowed retry and hit the same
  360-second agent-setup timeout again, so the void stands. Two
  experiments in, that task is 0-for-2 on retries and holds 5 of the
  6 setup voids this box has produced. The recommendation to measure
  `ensure_system_dependencies` per task image before blaming the link
  is not discharged.
- The thinking-off proof cell is reused as `fix-git/temur/run1` rather
  than discarded, the same practice the 4B run recorded; the
  independent recompute flagged it unprompted and noted that a reader
  who thinks a skipped cell is not a fresh measurement should read
  temur run 1 as 15 cells, not 16. It is scored, and this is the
  disclosure that lets that reader disagree.

### The desktop moved drives before experiment 4

Recorded here because it dates from this cycle and bears on any later
run from that box: on 2026-08-29 the desktop's WSL distro was moved
from `C:` to `P:` after `C:` filled to 22 MB free and the guest root
went read-only. The move happened after this experiment finished and
before experiment 4 started, so nothing above ran under it.

## T41 acceptance - the prompt floor (recorded 2026-08-30, before its release)

F6 (T40) measured temur's own request floor and left two candidates
queued rather than built: select the compact prompt profile
automatically below a `context_window` threshold, and report the floor
in `doctor`. The operator approved the default flip on 2026-08-30 and
T41 builds both. Offline throughout, no API key, no hosted provider.
Three commits, one per phase, full `check.sh` at each.

### What shipped

**P1, `prompt_profile` gains `"auto"`, and absent means auto.** The
field now accepts `"auto"` | `"full"` | `"compact"`. Auto resolves to
compact when a `context_window` is configured and is strictly below
16384 (`PROMPT_AUTO_COMPACT_BELOW`), and to full otherwise, an unknown
window included. An explicit value is never second-guessed at any
window. The rule is one pure function over `Option<u64>`, and it is the
only path from a window to a profile.

The threshold is a threshold, not a ratio, because a threshold is
something a reader can check against their own config without doing
arithmetic. 16384 is where F6's full-profile floor (6,991 tokens) stops
dominating: 57% of a 12288 window, 43% of a 16384 one, 21% of 32768.

`ResolvedProfile` gained `prompt_profile_source` (`Explicit` | `Auto`),
which nothing but reporting reads. When auto picks compact, startup
prints one line, and a `/model` switch that lands there prints the
identical line from the same function:

```
  [!] prompt profile: compact (context_window 12288 is below 16384; set prompt_profile to "full" to override)
```

Nothing is printed when auto picks full. `/status` became
`prompt: compact (auto)` / `full (auto)` / `compact` / `full`.

This DELIBERATELY reverses the explicit-only contract three places
pinned through v0.29.1: the `PromptProfile` doc comment, the config
resolution test asserting a 2048 window stays Full, and OFFLINE.md's
"temur never auto-selects a profile from `context_window`". All three
changed in place and say what they used to say.

**The ripple, stated.** Any config with a window below 16384 and no
explicit `prompt_profile` gets compact descriptions from this release
on. That includes every config `temur init` writes for a local server,
since the wizard bakes the `/props` allocation (or 8192 when it cannot
probe). This is the intended effect. Request goldens use stub tools and
did not move; no fixture changed in any phase.

**P2, `doctor` reports the floor.** New check between the T22 context
checks and the tools-drop probe, for the ACTIVE selection only. An
offline ESTIMATE always runs: system-prompt bytes (real cwd
substituted, skills section included) plus tool description and
serialized schema bytes, over 4. A MEASURED figure replaces it under
the tools-drop gate (keyless openai-compat, network on): one extra
POST, one generated token, carrying the real system prompt and the real
definitions. PASS below 40% of the window, WARN at or above, never a
FAIL; a WARN on a selection that is already compact says so and points
at `context_window` instead.

`probe_prompt_tokens` and `tools_drop_probe_body` gained
`system: Option<&str>`. `None` reproduces the pre-T41 body byte for
byte and both tools-drop probes pass it, because their prompt-token
comparison is the published T34 baseline. A test asserts exactly two of
the three POSTs carry no system message and that the bare one is still
byte-identical.

`DEFAULT_SYSTEM` and `DEFAULT_SYSTEM_COMPACT` moved from `src/main.rs`
to a new `src/prompt.rs`, byte-identical, pinned by a test carrying the
v0.29.1 text as its expected value. A doctor that weighed its own
approximation of the prompt would be measuring nothing.

### The estimate note does not say what the plan asked it to say

The plan specified a NOTE saying chars/4 "under-reads by roughly 15-30%
versus servers", calibrated on F6. It does not reliably under-read. Run
against this checkout the estimator reads 7,240 tokens for the full
profile where F6 counted 6,991: 4% HIGH, not low. The two runs weigh
different cwd paths and different installed skills, so the sign of the
gap is not a property of chars/4, and no percentage is defensible from
a single calibration point measured under different inputs.

The shipped NOTE says the estimate is prompt bytes over 4, that this is
not tokenization, that it can err in either direction, that a networked
run produces a measured figure instead, and quotes F6's two numbers as
the reference. The always-on NOTE naming what moves the number (cwd
path length, installed skills) is as planned.

### Correction folded into the F6 record

The F6 section's closing paragraph explained a 40-token gap between two
readings of the full profile by claiming the configured window scales
the output cap and that cap is quoted in the tool descriptions. That
mechanism does not exist in this tree. The correction, with the
evidence, is recorded inline at the end of the F6 section above.

### Gates

Full `scripts/check.sh` at each phase, teed to
`~/temur-eval-archive/t41-gates/`. Every gate green on the first run;
the TUI pty smoke stayed quiet through the cycle.

| Phase | Log | Result |
| --- | --- | --- |
| P1 | `p1.log` | ALL CHECKS PASSED |
| P2 | `p2.log` | ALL CHECKS PASSED |
| P3 | `p3.log` | ALL CHECKS PASSED |

Test count 756 at v0.29.1 to 779 after P2.

### What this does not establish

- **The measured half has never run against a real server.** Every
  measured-path test is against a canned HTTP server in-process. The
  offline estimate is exercised for real (the numbers quoted in this
  record and in USAGE.md come from actual `temur doctor` runs), but the
  one extra POST has only ever been answered by a fixture. The first
  live outing should be watched, particularly for how long a CPU-only
  server takes to prefill the system prompt on top of the definitions
  the tools-drop probe already makes it prefill.
- **The threshold is reasoned, not measured.** 16384 follows from F6's
  floor arithmetic and the desktop experiments' failure mode. Nothing
  here demonstrates that a run at 16384 succeeds where 16383 fails, or
  that compact-below-threshold improves any score. The eval that would
  show it is queued on the ROADMAP, not run.
- **No re-measure of the compact-vs-full effect.** The Terminal-Bench
  cells that motivated this were run on the desktop under experiments 3
  and 4. This release changes what those cells would send; it does not
  re-run them.
- **The floor still cannot be seen at REPL startup on an unconfigured
  server.** Auto keys off the CONFIGURED window only. Nothing probes
  `/props` at REPL startup, so a local server whose window was never
  written into the config gets `full` regardless of what it actually
  serves. Queued on the ROADMAP.

## v0.30.0 close-out - recorded at stage 1, before its release

2026-08-30. **T41, the prompt floor, cut as v0.30.0.** A MINOR bump,
not a patch: the release changes a default that every config without an
explicit `prompt_profile` sits on. The T41 acceptance record above
carries what shipped, the measurements, and the three deviations; this
section is the release-cycle bookkeeping only.

Version moves 0.29.1 -> 0.30.0. Nothing else rides along: three T41
phase commits and three prep commits, no unrelated work.

### Gate log

| Commit | What | Tests | check.sh | Gate log |
| --- | --- | --- | --- | --- |
| `b2ca18d` | P1 auto profile | 768 | ALL CHECKS PASSED, first try | `t41-gates/p1.log` |
| `cb99dd9` | P2 doctor floor | 779 | ALL CHECKS PASSED, first try | `t41-gates/p2.log` |
| `432506c` | P3 docs | 779 | ALL CHECKS PASSED, first try | `t41-gates/p3.log` |
| close-out | stage 1 | 779 | ALL CHECKS PASSED, first try | `t41-gates/v0.30.0-stage1-<head>.log` |

Every run was pty-backed and teed with no tail in the pipe, so a single
failure would keep its name. All 48 `test result:` lines read `0
failed` in each, and the TUI pty smoke passed first attempt throughout:
no kill-and-rerun this cycle. The unnamed `--lib` failure recorded as
an open sighting in the v0.29.1 close-out did not recur.

CI: the T41 phase commits pushed `049085e..432506c`, run
**33320692326, attempt 1**, both jobs green (`test` 1m19s,
`release-gate` 4m48s).

### The three accepted deviations from the T41 plan

Recorded here as well as in the acceptance record above, because a
reader auditing the release should not have to find them in a
milestone section.

1. **The doctor estimate NOTE does not quote an error percentage.** The
   plan asked it to say chars/4 "under-reads by roughly 15-30%" against
   servers. It does not reliably under-read: run against this checkout
   the estimator reads 7,240 tokens for the full profile where F6
   counted 6,991, which is 4% HIGH. The two runs weigh different cwd
   paths and different installed skills, so the sign of the gap is not
   a property of chars/4 and no range is defensible from one
   calibration point. The shipped NOTE says the estimate is not
   tokenization, that it errs in either direction, and quotes F6's two
   figures as the reference.
2. **`tests/agent.rs` `test_system_for` was not collapsed into the
   library copy.** The plan describes it as a duplicate of the prompt
   constants. It is not: it returns the sentinels `"full test system"`
   and `"compact test system"`, whose whole job is to prove which
   profile a swap landed on. Pointing it at the real prompts would
   weaken those assertions rather than remove a duplicate. The real
   constants did move, byte-identically, and are pinned by a test
   carrying the v0.29.1 text.
3. **Two em-dashes on added lines in P2.** Both are inside the
   byte-identical prompt literals moved from `main.rs` into
   `src/prompt.rs`, and removing them would change shipped prompt text,
   which P2 forbids. Zero em-dashes on added lines in P1, P3, and all
   three prep commits; zero in newly authored prose anywhere in the
   cycle. The one moved doc comment that carried a third was reworded.

### Stage 2 explicitly not yet run

No tag exists, local or remote, and nothing has been published. This
record is written at stage 1, before the release, which is the standing
procedure: the close-out has to be able to say something the release
could still contradict. The stage-2 tag message will be exactly one
line, `temur v0.30.0 - prompt floor (T41)`.

## v0.30.0 ship record - shipped private

2026-08-30. **T41, the prompt floor, shipped private at tag `v0.30.0`.**
A MINOR bump: the release flips a default that every config without an
explicit `prompt_profile` sits on. Stage 2 ran to completion with no
rerun and no deviation.

Prep push and CI:

- Three prep commits pushed `432506c..2fecbc8` (bump, CHANGELOG cut,
  close-out). CI run **33322416167, attempt 1**, both jobs green:
  `test` 2m22s, `release-gate` 8m14s. With the stage-1 run
  (**33320692326, attempt 1**, `test` 1m19s, `release-gate` 4m48s)
  that is **two runs, both attempt 1**, and with the three per-phase
  `check.sh` gates and the stage-1 gate all green first try, a
  zero-rerun cycle throughout. The planning session's running count
  makes this the **eighth consecutive**.

Tag:

- Annotated tag `v0.30.0` at `2fecbc8`, tag object
  `ce7906a194091cd87aa65a0a649a3e299ddfdf49`. Verified against the RAW
  object before the push, not the formatted view:
  `git cat-file tag v0.30.0 | tail -1 | od -c` gives exactly
  `temur v0.30.0 - prompt floor (T41)\n`, 35 bytes, one line, one
  trailing newline, no non-ASCII, and the hyphen is a plain `-`.
  `%(objecttype)` reads `tag`. The remote tag object matches the local
  one and dereferences to `2fecbc8`.

Release build:

- `release.sh` with **no SKIP_CHECK**, green first try. The embedded
  `check.sh` reached `== ALL CHECKS PASSED ==` with all 48
  `test result:` lines at `0 failed`, the three pty smokes passed on
  the first attempt, the leak grep was clean, and the skew gate read
  `OK: install.sh + README match version 0.30.0 and all targets`. 4/4
  artifacts gated and staged.
- **F5's second live outing, and it took branch one again.** The block
  printed `(title below is the annotated tag message of v0.30.0, read
  back just now)` and `--title "temur v0.30.0 - prompt floor (T41)"`,
  which is the annotated-tag branch, not the lightweight-tag fallback
  that shipped the v0.21 through v0.28 bare titles.

Staged sha256:

| Target | sha256 |
| --- | --- |
| aarch64-unknown-linux-musl | `481962e4...ae73` |
| armv7-unknown-linux-musleabihf | `642e1f4f...c833` |
| i686-unknown-linux-musl | `37def034...5146` |
| x86_64-unknown-linux-musl | `aad62451...6292` |
| SHA256SUMS (own hash) | `d3e8342a...a5e5` |

Publish:

- Private release at
  `https://github.com/thekeoni1/Temur/releases/tag/v0.30.0`, **5
  assets**, `isDraft=false`, `isPrerelease=false`. Repo `isPrivate`
  confirmed `true` BEFORE and AFTER the publish. The release title
  equals the tag message byte for byte, checked by string comparison
  rather than by eye.

Closing gate:

- Re-downloaded x86_64 and SHA256SUMS into a fresh directory: both
  `cmp`-identical to the staged copies, `sha256sum -c` OK. A second,
  fuller download of ALL five assets was also `cmp`-identical to
  staged, four for four, so every published artifact is byte-for-byte
  what the gate produced.
- Installer matrix **6/6 twice**: once against the staged directory and
  once against the fresh full download, each covering pass, corrupt,
  and unlisted on both the GNU host and the bare busybox container.
- `~/.local/bin/temur` refreshed from the published i686 build: prints
  `temur 0.30.0`, sha256 `37def034...5146`, equal to the published
  i686 entry. It was `0.29.1` / `f4f58c79...9080` before.

### What this release does not establish

Unchanged from the T41 acceptance record above, and worth repeating at
the ship: doctor's MEASURED prompt-floor half has still never run
against a real server, only canned ones; the 16384 threshold is
reasoned from F6's floor arithmetic and not from any task score; and
auto-selection is blind on a local server whose window was never
written into the config, because nothing probes `/props` at REPL
startup. All three are queued on the ROADMAP under "Queued from T41".

## v0.30.1 post-ship fix - the v0.30.0 code review (recorded 2026-08-30, before its release)

A code review of the shipped v0.30.0 range (`049085e..12cd7ec`) raised
three items. The planning session verified all three against the tree
before any was acted on, and all three are fixed here, one commit each.
No milestone work rides along, and the version moves 0.30.0 -> 0.30.1 as
a PATCH: everything here is a defect in what T41 shipped hours earlier.

### R1: the auto threshold and doctor's own WARN line disagreed by construction

T41 shipped two constants that cannot both be right.
`PROMPT_AUTO_COMPACT_BELOW` was 16384, chosen because it is a round
window above which the full floor "stops dominating".
`PROMPT_FLOOR_WARN_PERCENT` is 40: doctor WARNs when the floor reaches
40% of the window. But 16384 * 40% is 6,554, and the full profile costs
6,991 tokens (F6, 2026-08-29). So at the threshold itself the auto rule
selects FULL and doctor immediately reports that selection as over the
line:

```
WARN: prompt floor (measured): 6942 tokens; window 16384; 42% of the window is spent before the task starts; set prompt_profile to "compact" or raise context_window
```

Every window in [16384, 17478) measured, and [16384, 18100) by the
estimator, lands in that gap. It is not a corner: `temur init` writes
`"context_window": 16384` from a 16k llama.cpp `/props` allocation, so a
fresh `init` followed by `doctor` on a 16k server told the user to undo
the choice the wizard had just made for them.

The fix DERIVES the threshold from the warning line instead of choosing
it for roundness: 20480, the smallest round window at which the full
floor sits under 40% with margin (34% measured, 35% estimated). Compact
is the better trade at 16384 anyway, which is the substance behind the
arithmetic: it leaves 13.6k tokens of that window for the task where
full leaves 9.4k.

Two decisions inside the fix, both deliberate:

- **The WARN was NOT softened for an `Auto` choice.** The alternative
  fix was to keep 16384 and teach doctor to stay quiet when the rule
  itself chose full. A 44% floor is a 44% floor; a report that excuses a
  number because the tool picked it is worth less than no report. The
  number moved instead of the verdict.
- **The tie is now a test, not a comment.** `floor_estimate` was
  factored out of `prompt_floor_check` so the check and the test cannot
  measure the floor differently, and
  `the_auto_threshold_keeps_the_full_floor_under_the_doctor_warn_line`
  runs that estimator over the real full-profile system prompt and the
  real registry definitions at a window of exactly
  `PROMPT_AUTO_COMPACT_BELOW`, asserting the percentage stays under
  `PROMPT_FLOOR_WARN_PERCENT` and failing with a message that names both
  constants. It reads 7,245 tokens, 35%. Changing either constant, or
  growing the prompts past the line, now fails loudly instead of
  shipping the contradiction again.

  **Amended 2026-08-31**, after the v0.30.1 code review: that last
  sentence is true of the CONSTANTS and overstated as a claim about
  installs. The test measures a baseline, a fixed cwd and no skills;
  the runtime floor `prompt_floor_check` reports is
  `session_system_prompt`, which also carries a `system_prompt`
  override, the real cwd and one section per installed skill. At a
  window of exactly 20480 the margin is about 3.8 KB of prompt, so a
  skills-heavy install can still cross 40% and get the WARN advising an
  explicit compact profile. That is the check doing its job on inputs
  the binary does not control, not the tie breaking, and the tie test's
  doc comment now says which of the two it guards.

RIPPLE, the same shape as T41's own and stated in the commit, the
CHANGELOG, USAGE and OFFLINE: a config with a `context_window` from
16384 to 20479 and no `prompt_profile` moves from the full tool
descriptions to the compact ones in this release.

The v0.30.0 CHANGELOG section keeps its 16384. It describes what that
release did; the v0.30.1 entry says what moved.

### R2: the largest, slowest probe in a doctor run was the one that said nothing

The floor probe sends the real system prompt AND every tool definition,
which makes it the biggest prefill doctor asks for, and it runs first.
It announced nothing. The tools-drop check immediately after it prints a
NOTE and flushes before its own pair precisely because that prefill is
slow on a CPU-only local server (measured 106s, 2026-08-18), so v0.30.0
could sit silent for up to `TOOLS_DROP_PROBE_TIMEOUT_SECS` (300s) with
no indication of what it was waiting for, having quietly taken the
worst case from two large prefills to three.

It now prints and flushes the same style of line before the probe, on
the networked path only:

```
NOTE: measuring the prompt floor against the server; on a CPU-only server this is a large prefill (up to 300s)
```

Riding along: `session_tool_definitions` is built ONCE per run and
passed to both checks. Building it enumerates every skill directory and
rebuilds the registry, and v0.30.0 did that twice per run for two probes
that send byte-identical definitions.

### R3: the hop's failure path swallowed the line that explains the prompts

`hop_switch` computes the auto-compact notice right after activation and
emits it on both success paths, but the arm handling a failed
`raw_override` built its event vector without it. That arm's own comment
says the activation "already happened and stands", and an activation
swaps the PROMPT PROFILE: a user who hopped onto an anthropic profile
whose window auto-selects compact, and whose model override then failed,
was left on the compact tool descriptions and the compact system prompt
with nothing but a failure notice to explain it. That is exactly the
confusion the T41 notice exists to prevent, on the one path where a user
is least likely to guess. The notice now rides that arm too.

### The live smoke: what the fix was verified against

`~/temur-eval-archive/t41-live/REPORT.md`, with transcripts and every
config variant beside it. The REBUILT `i686-unknown-linux-gnu` debug
binary carrying all three commits, against llama.cpp `server-b10438`
(Qwen3-4B-Instruct-2507 Q4_K_M, `CTX=12288`, `--jinja`, bundled
template), keyless, no `ANTHROPIC_API_KEY` in the environment at any
point, no hosted provider contacted.

| Profile | Window | Measured | Estimate | Verdict |
| --- | --- | --- | --- | --- |
| compact (auto) | 12288 | 2,714 (22%) | ~2,459 (20%) | PASS |
| full (explicit) | 12288 | 6,942 (56%) | ~7,240 (58%) | WARN |
| full (auto) | 24576 | 6,942 (28%) | - | PASS |
| compact (auto) | 16384 | 2,714 (16%) | - | PASS |

The last row is R1's whole point, and the counterfactual is the proof
rather than the argument: the INSTALLED `temur 0.30.0`, same config,
same server, same window 16384, prints `WARN: prompt floor (measured):
6942 tokens; window 16384; 42% of the window ... set prompt_profile to
"compact"`, where the fixed build picks compact and PASSes at 16%. Log:
`t41-live/logs/3g-counterfactual-v0.30.0-16384.log`.

Against F6's 6,991 full and 2,763 compact, this run reads 6,942 and
2,714, 49 tokens lower on each. Expected: the floor moves with the cwd
path length and the installed skills, and both differ between the two
runs. The estimator came out 4.3% HIGH on full and 9.4% LOW on compact,
which is the "off by some percent in either direction" the NOTE claims
and, again, no single percentage worth quoting.

Probe cost, which is R2's subject: 84.9s for a cold compact run, 293.8s
(4m54s) for the full profile, 18.0s and 47.1s once the server's prefix
cache was warm, and 0.005s under `--no-network`, where the probe does
not run and the announcement is correctly absent.

**This closes one of the three "what this release does not establish"
items from the v0.30.0 ship record**: doctor's MEASURED prompt-floor
half had never run against a real server, only canned ones. It has now,
on both profiles, at four windows. The other two stand unchanged: no
threshold, 16384 or 20480, is validated by any task score, and
auto-selection is still blind on a local server whose window was never
written into the config.

Two live observations recorded as NOT findings:

- The T20 context advisory fired in the one-shot step at 33% of the
  window. `context_crossing`'s second arm is `window - used <
  max_tokens`, and the smoke config sets no `max_tokens`, so the default
  32000 exceeds the entire 12288 window and that arm is true by
  construction from the first response on. Pre-existing since T20,
  unrelated to these commits, and now queued on the ROADMAP under
  "Queued from v0.30.1" with a candidate doctor WARN.
- The smoke plan said to quit the REPL with `/quit`; temur answers
  `unknown command "/quit"` and the real exit is `exit`, which is what
  `/help` lists and what the docs say. A slip in the plan text, not in
  the product.

Docs were checked line by line against the live output (`docs/USAGE.md`
"The prompt profile" and "The prompt floor", `docs/OFFLINE.md`
"Auto-selection"). No mismatches: the auto table, the startup notice,
the `/status` wording, the new NOTE and USAGE's own `~7240 tokens;
window 12288; 58%` sample all match what the binary printed.

### Provenance of this record

Three findings, from a code review of the shipped v0.30.0 range run on
2026-08-30, hours after that release. The planning session verified all
three against the tree BEFORE any was acted on, which matters because a
review is a claim until something reproduces it: R1 was reproduced live
on the shipped binary (the counterfactual above), R3 was reproduced as a
failing test on the pre-fix tree, and R2 is readable off the code beside
the tools-drop check it fails to imitate.

Nothing else rides along. No milestone work, no new capability.

### Gate log

| Commit | What | Tests | check.sh | Gate log |
| --- | --- | --- | --- | --- |
| `1628350` | R1 | 780 | ALL CHECKS PASSED, first try | `t41-gates/fix-1.log` |
| `a9e41f7` | R2 | 782 | ALL CHECKS PASSED, first try | `t41-gates/fix-2.log` |
| `909191f` | R3 | 783 | ALL CHECKS PASSED, first try | `t41-gates/fix-3.log` |
| close-out | stage 1 | 783 | see the stage-1 log | `t41-gates/v0.30.1-stage1-<head>.log` |

The pre-fix proof for R3 is archived beside them as
`t41-gates/r3-prefix-failure-proof.txt`: the regression test against a
tree with `src/commands.rs` taken from the parent commit, failing with
the two failure notices present and the compact line simply absent from
the list, rather than on a subtlety of wording.

Every run was pty-backed and teed with no tail in the pipe, so a single
failure would keep its name. The TUI pty smokes passed first attempt
throughout: no kill-and-rerun this cycle, and the unnamed `--lib`
failure from the v0.29.1 cycle did not recur.

Test count 779 at v0.30.0 to 783 here: one test for R1 (the tie), two
for R2 (the NOTE present on the networked path and ahead of the number
it explains, absent under `--no-network`), one for R3.

One recorded deviation: the R3 diff shows an added line carrying an em
dash. It is the pre-existing failure-notice string re-indented into the
new block, not a new one, and the em-dash count in `src/commands.rs` is
46 before and after. Noted in the commit message rather than worked
around.

### Stage 2 explicitly not yet run

No tag exists, local or remote, and nothing has been published. This
record is written at stage 1, before the release, which is the standing
procedure: the acceptance record has to be able to say something the
release could still contradict.

## v0.30.1 ship record - shipped private

2026-08-30. **The T41 post-ship review fixes, shipped private at tag
`v0.30.1`.** A PATCH on T41 rather than a milestone: three defects in
what v0.30.0 shipped the same day, one commit each, no new capability.
Stage 2 ran to completion with no rerun and no deviation.

Prep push and CI:

- The three fix commits pushed `12cd7ec..909191f` at stage 1. CI run
  **33326768195, attempt 1**, both jobs green: `test` 1m51s,
  `release-gate` 4m31s.
- The three prep commits pushed `909191f..bde5890` (bump, CHANGELOG
  cut, close-out). CI run **33329517828, attempt 1**, both jobs green:
  `test` 2m11s, `release-gate` 7m24s.
- With the three per-commit `check.sh` gates, the stage-1 gate, and
  `release.sh`'s own embedded gate, every gate and every CI run in this
  cycle was attempt 1. The planning session's running count makes this
  the **ninth consecutive zero-rerun cycle**.

Tag:

- Annotated tag `v0.30.1` at `bde5890`, tag object
  `bc80dd26b60b9727d613d53db08634475a5f174d`. Verified against the RAW
  object before the push, not the formatted view:
  `git cat-file tag v0.30.1 | tail -1 | od -c` gives exactly
  `temur v0.30.1 - prompt floor fixes (T41)\n`, 41 bytes, one line, one
  trailing newline, no non-ASCII, and the hyphen is a plain `-`.
  `%(objecttype)` reads `tag`. The remote tag object matches the local
  one and dereferences to `bde5890`.

Release build:

- `release.sh` with **no SKIP_CHECK**, green first try. The embedded
  `check.sh` reached `== ALL CHECKS PASSED ==`, the three pty smokes
  passed on the first attempt, the leak grep was clean, and the skew
  gate read `OK: install.sh + README match version 0.30.1 and all
  targets`. 4/4 artifacts gated and staged.
- **F5's third live outing, and it took branch one again.** The block
  printed `(title below is the annotated tag message of v0.30.1, read
  back just now)` and `--title "temur v0.30.1 - prompt floor fixes
  (T41)"`, which is the annotated-tag branch, not the lightweight-tag
  fallback.

Staged sha256:

| Target | sha256 |
| --- | --- |
| i686-unknown-linux-musl | `cc1fe758...a4bf` |
| x86_64-unknown-linux-musl | `1f2c185e...547d1` |
| aarch64-unknown-linux-musl | `3ae1b2dc...db1c` |
| armv7-unknown-linux-musleabihf | `46dafdc9...4a16` |
| SHA256SUMS | `24ca7bc6...5829` |

Publish:

- Private release at
  `https://github.com/thekeoni1/Temur/releases/tag/v0.30.1`, **5
  assets**, `isDraft=false`, `isPrerelease=false`. Repo `isPrivate`
  confirmed `true` BEFORE and AFTER the publish. The release title
  equals the tag message byte for byte, checked by string comparison
  rather than by eye.

Closing gate:

- Re-downloaded x86_64 and SHA256SUMS into a fresh directory: both
  `cmp`-identical to the staged copies, `sha256sum -c` OK, and the
  downloaded x86_64 re-hashes to `1f2c185e...`. A second, fuller
  download of ALL five assets was also `cmp`-identical to staged, five
  for five, with `sha256sum -c` passing 4/4, so every published
  artifact is byte-for-byte what the gate produced.
- Installer matrix **6/6 twice**: once against the staged directory and
  once against the fresh full download, each covering pass, corrupt,
  and unlisted on both the GNU host and the bare busybox container.
- `~/.local/bin/temur` refreshed from the freshly DOWNLOADED i686
  asset, so the chain runs published to installed: it prints
  `temur 0.30.1`, sha256 `cc1fe758...a4bf`, equal to the published i686
  entry in the downloaded SHA256SUMS and `cmp`-identical to both the
  downloaded and the staged copy. It was `0.30.0` / `37def034...` before.

### What this release does not establish

The v0.30.0 ship record listed three things that release did not
establish. One is now closed and two stand:

- **Closed.** Doctor's MEASURED prompt-floor half had never run against
  a real server. It has now, on both profiles at four windows, against
  llama.cpp `server-b10438` with Qwen3-4B-Instruct-2507; see the
  post-ship fix record above and `~/temur-eval-archive/t41-live/`.
- **Open.** No threshold, 16384 or 20480, is validated by any task
  score. 20480 is derived from doctor's own warning line, which makes
  the release self-consistent; it is still arithmetic about what temur
  SENDS, not evidence about what it FINISHES. The measurement is queued
  under "Queued from T41".
- **Open.** Auto-selection is still blind on a local server whose
  window was never written into the config, because nothing probes
  `/props` at REPL startup. Also queued under "Queued from T41".

One new residual, found by this cycle's live smoke and queued under
"Queued from v0.30.1": a `max_tokens` larger than `context_window`
makes the T20 context advisory fire from the first response, because
`window - used < max_tokens` is true by construction. Not a T41 defect
and not fixed here.

## Desktop experiment 4 acceptance - Qwen3-Coder-30B-A3B on the GPU box (recorded 2026-08-30)

The fourth matrix on the desktop, and the third one whose numbers
are published. It changes the model again, Qwen3-8B to
Qwen3-Coder-30B-A3B-Instruct, and with it two things the model forced:
a WSL memory cap raised from 15 to 22 GiB and a partial MoE offload
instead of a full one, because a 17.3 GiB model does not fit an 8 GiB
card. **Three variables differ from experiment 3, not one**, and the
published section says so. Same box, same `server-cuda-b10438` image
and digest, same ctx 12288, same pre-registered 16-task subset, same
per-task budgets, same harness pins, same temur binary. **No product
code was touched and no test.** Everything outside `docs/` lived on
the desktop and in the archive.

### Provenance

| item | value |
| --- | --- |
| archive | `~/temur-eval-archive/desktop-exp4/` |
| tarball | `desktop-exp4.tgz`, sha256 `13f7d08bcae91ceb0484f7cc7bf29fabd899d3dedec64bfe310e532c82ef038d` |
| report | `temur-desktop/reports/FINAL-exp4.md`, stages `stage-a4.md`, `stage-d4.md`, `stage-d4-crash1.md`, `stage-e4.md`, `HALTED-exp4.md` |
| cells | `tb-bridge/cells-desktop-exp4/<task>/<harness>/run<r>/` |
| ledger section | `=== desktop experiment 4 ===` plus its `RESUMED` block, on the desktop only |
| model | `unsloth/Qwen3-Coder-30B-A3B-Instruct-GGUF` at commit `b17cb02d`, `Qwen3-Coder-30B-A3B-Instruct-Q4_K_M.gguf`, 18,556,689,568 B, sha256 `fadc3e5f...`, equal to the HF LFS oid |
| offload | `-ngl 99 --n-cpu-moe 34`, partial, one configuration for all 96 cells |
| image | `ghcr.io/ggml-org/llama.cpp:server-cuda-b10438`, digest `sha256:b5e13ddf...` |
| temur binary | `temur-v0.28.0-x86_64-unknown-linux-musl`, sha256 `813d539f...` |
| pins | codex 0.149.1, opencode 1.18.23, subset sha `57160ac7...` |
| budgets | ctx 12288, agent 900 s, agent setup 360 s, none raised |

The tarball hash above was recomputed here, on this box, against the
copy in the archive; it matches the value the planning session
verified.

**A packaging omission, recorded rather than repaired.** Unlike
experiments 2 and 3, `desktop-exp4.tgz` carries only
`tb-bridge/cells-desktop-exp4/` and `temur-desktop/reports/`. The
`ledger-desktop.txt` section that the halt, the resume ruling and the
retry-idempotence choices are written into **is not in the tarball**
and lives on the desktop. Nothing in the published table depends on
it: the cells carry their own headers, verdicts and rewards, and both
computations derived every figure from the cell tree, so **the cells
are authoritative** and the ledger is corroboration. It is noted here
so that a reader who unpacks the tarball looking for the halt record
knows where it is and does not read its absence as a gap in evidence.

### The numbers were computed twice, independently

The same procedure as experiment 3. Every figure was derived once from
the cell tree by the desktop session and once by a separate agent
given only `cells-desktop-exp4/` and the experiment-4 section of the
ledger, with no sight of the draft, and under instruction to ignore
`instrumentation.json` and work from `result.txt`, `reward.txt`,
`result.json` and the temur session JSON. **The two computations agree
on every value that is published**, and a failure-only recompute run
here reproduces the FINAL report's figures as well.

One definitional difference is printed rather than reconciled. Field 7
carries `CTX` on six cells that nevertheless scored `reward=1`, so a
**raw census of the `CTX` string finds 45 and a census of
ctx-exhausted failures finds 40**. Both computations classify pass
first and report 40, which is the number in `docs/COMPARISON.md`. A
later recompute reporting 45 has hit this definition, not a data
conflict.

The one table that is single-sourced is the per-harness
instrumentation, because the recompute was told not to read it. It is
not published in `docs/COMPARISON.md`, for the same reason the two
earlier runs' were not: the three parsers count different things, and
codex's has a known hole that reads worse here than before, 9 turns
against 738 tool calls, because more codex cells ended mid-turn.

### The halt, the ruling and the retries

**The matrix halted once, at 2026-08-30T02:11:02Z, 42 cells in**, on
the halt condition for three consecutive VOID cells. The three were
`chess-best-move`, `count-dataset-tokens` and `crack-7z-hash` in
opencode run 1, and all three, plus an earlier `prove-plus-comm`,
carried the same line: `AgentSetupTimeoutError: Agent setup timed out
after 360.0 seconds`. **No cell VOIDed for a rig reason at any point
in this experiment.**

The halt condition was **not** edited to keep the run alive. The
matrix stopped as briefed, the diagnosis was written to
`HALTED-exp4.md`, and a separate ruling then resumed the run with one
rule change **for this experiment only**: a setup-timeout VOID is
exempt from that halt condition, because the experiment-2 ruling
already classifies a setup timeout as a property of this box's link
rather than of the run. Every other VOID kind still counts. The 360 s
budget was not raised and no pin was changed.

Two implementation choices were made explicit rather than left to
interpretation, and both are in the ledger's `RESUMED` block:

1. **An exempt VOID is transparent to the counter.** It neither
   increments nor resets it, so a real VOID, a setup VOID and another
   real VOID still count as two consecutive real ones. Resetting on an
   exempt VOID would let a setup timeout launder a run of genuine
   failures.
2. **Retry idempotence.** A cell that already holds a
   `run1-void-attempt1/` directory is not retried again, so a second
   resume cannot silently grant a second retry against the ruling's
   "once".

**All four retries produced a verdict, 4 for 4**: `prove-plus-comm`
came back `reward=1`, and `chess-best-move`, `count-dataset-tokens`
and `crack-7z-hash` scored as failures, one of them ctx-exhausted.
**Zero VOIDs remain in the scored table.** First attempts are
preserved at `*/run1-void-attempt1/` and are excluded from every
tally. In experiments 2 and 3 the same retry mechanism went 0-for-2 on
`git-leak-recovery`, so this is the first evidence that a setup
timeout here is transient rather than a task that cannot install, and
it means the halt cost time and nothing else.

The gap the halt opened is **9 h 33 m** against **14 h 43 m of running
elapsed**, inside a 2026-08-29T21:11:12Z to 2026-08-30T21:26:40Z span,
and only the running figure is used anywhere. The driver, image
digest, model hash, temur hash, context, budgets and pins were all
read back unchanged before the restart.

**Why setup timed out is a hypothesis, not a finding.** The rate was 4
of 32 opencode cells here against 3 of 34 in experiment 2 and 0 of 32
in experiment 3, on the same budget, pins, images and pre-warm. The
explanation the numbers point at is page cache: the WSL cap went up,
15.00 to 21.50 GiB, but free-of-model headroom went down by more than
half, ~10.3 to ~4.2 GiB, and the stage-E4 pre-warm measured `apt` at
224 s of a 313 s setup, so ~15% of I/O slowdown exceeds 360 s. Against
it, the failures were not monotonic and all four recovered. **Not
measured, not asserted.** It restates experiments 2's and 3's standing
recommendation to measure `ensure_system_dependencies` per task image.

### Stage D4: offload chosen by measurement, briefed start took the box down

The ruling briefed "start `-ngl 20`, bisect". On the per-layer cost
this box measured, `-ngl 20` needs **8489 MiB against an 8192 MiB
card**. It was attempted once, at 18:33:5xZ on 2026-08-29, and **the
entire WSL2 VM was terminated about ten seconds later**, dated by the
Hyper-V-VmSwitch NIC-delete event on a Windows that never rebooted.
The best explanation is a VRAM over-commitment spilling through WDDM
into a host with ~6 GiB free; it is **not established**, because the
guest journal died with the VM and the absence of an OOM record
therefore proves nothing. Write-up in `stage-d4-crash1.md`.

The ladder was consequently **climbed from the safe end rather than
bisected from 20**, under a guard that refuses to attempt any
candidate predicted above 8000 MiB. This is a deliberate deviation
from the briefed procedure, recorded in the report and the ledger, and
it avoided a second crash: a bisect's own next probe below 20 would
have been `-ngl 24` at ~9.9 GiB.

Both configurations the ruling asked for were measured. MoE expert
offload at `-ngl 99 --n-cpu-moe 34` gave **tg 18.76 tok/s at a 7841
MiB peak, 351 MiB of headroom**; the best dense partial offload,
`-ngl 18`, gave **9.27 tok/s**. **MoE is 2.02x faster and was
chosen**, and `--n-cpu-moe 33` was never attempted because it predicts
8196 MiB. The `tg < 8 tok/s` stop condition was cleared with more than
twice the margin, and was only ever met by the CPU-only rung.

**A second incident preceded stage D4 and cost no cells.** At about
2026-08-29T19:1xZ the guest's root filesystem went read-only because
the Windows `C:` drive had filled to 22 MB free. The operator moved
the distro to a disk with 130+ GB free and set the WSL cap to 22 GB
with `autoMemoryReclaim=gradual`. `cells-desktop-exp4/` was empty at
both incidents, so no cell was lost or re-run, and the model's sha256
was re-verified against the HF LFS oid after both and was unchanged.

Recorded with them, because the ledger header does not carry it: the
cap's path was **15 to 26 to 22 GiB**, and the 26 GB setting is what
the first incident happened under. The header's "raised from 15 GiB"
is true and elides that; the correction was written into the report
rather than interleaved into a ledger the matrix was actively
appending to.

### Cell integrity

- **All 96 cells at one configuration**, confirmed by both
  computations: `offloaded 49/49 layers to GPU`, `ngl=99`,
  `--n-cpu-moe 34`, `thinking_off=yes`, `ctx=12288`, exactly one
  distinct value each.
- **The `49/49` line is misleading and the published text says so.**
  It counts layers, not tensors. The real split puts all attention and
  dense tensors and the full 12288-token KV cache on the GPU and the
  experts of the first 34 layers on the CPU, 12,308 MiB resident
  there.
- **Peak VRAM 8037 MiB of 8192**, mean 7660, min 7450. Stage D4's
  probe measured 7841 at this setting, so real cells ran **196 MiB
  hotter than the probe** and the true margin at peak was **155 MiB,
  not 351**. That is the number a future experiment should plan
  against.
- **Peak host RAM 7.14 GiB** of the 21.50 GiB cap, mean 2.50; the
  three highest are all opencode.
- **Zero server deaths.** No `VOID-SERVER-DIED`, `VOID-SERVER-START`,
  `VOID-SERVER-PROVENANCE` or `VOID-THINKING-ON` in 96 cells, with
  `rc=0` and `alive_after=yes` throughout.
- **Reward integrity 96/96.** `result.txt`, `job/*/verifier/reward.txt`
  and `result.json`'s `verifier_result.rewards.reward` agree on every
  cell. Zero disagreements, zero missing files.
- **The T39 `--plain` delivery defect does not reproduce:** all 32
  temur cells hold exactly one instruction user message, `{1: 32}`.
  **Zero T36 futile-call guard notices fired**, so the raw and
  adjusted distributions are identical, unlike experiment 3 where four
  notices made them differ.

### Thinking, off trivially and not client-overridable

Qwen3-Coder-30B-A3B-Instruct is a non-thinking model, so no
`enable_thinking` flag was set and none was needed. The ruling asked
for experiment 3's probe to be kept anyway and recorded as passing
trivially, and it was: **100/100 per-cell probes clean** across the 96
cells and the 4 preserved attempts, and a sweep for `<think>`,
`</think>` and populated `reasoning_content` over every file under
each cell's `job/` returned **0 hits** on both sweeps, one of which
ran a control finding "reward" in 197 files to prove the sweep
executed.

**Experiment 4 does not inherit experiment 3's caveat.** There, a
client sending `chat_template_kwargs:{enable_thinking:true}` could
turn thinking back on, and that limit had to be stated. Here the same
request returns a byte-identical 451-character reply with no
`reasoning_content`: this template has no thinking branch to reach.

The recompute caught one thing the desktop session had not: codex runs
with `model_reasoning_effort=high` and opencode with
`"reasoning_effort":"high"` in their pinned configs, against a
declared non-thinking model. It is **inert**, all 470
`reasoning_output_tokens` in the telemetry are 0, but the configs
contradict the stated intent. Recorded and not fixed, because changing
a pin mid-ladder would break the comparison the ladder exists to make.

### What this does not establish, and what it leaves open

- **The binary is 0.28.0.** Auto-compaction shipped in v0.29.x and is
  in none of these numbers, while ctx-exhausted reached 40 of 96 cells
  and 16 of temur's 32. That is exactly what desktop experiment 5 is
  for, and it is still queued.
- **Nothing here is evidence about the harnesses.** Every one scored
  7 of 32. Two runs of sixteen tasks cannot rank three harnesses.
- **Nor about model size, MoE architectures or coder-tuned models.**
  Three variables differ from experiment 3, so the ladder's columns
  support "same rig, model changed" and no finer claim.
- **The opencode row is weakened by the clock.** Six `TIMEOUT`
  verdicts appear, the first in this series, and all six are opencode,
  so part of what its 900 s budget now measures is 18.65 tok/s rather
  than the agent. The count is unstable run to run, 4 then 2, and is
  reported per run rather than averaged.
- **The pass gain is narrow.** 4/96 to 21/96, but only 5 of 16 tasks
  were ever passed and 11 went 0-for-6. A handful of tasks became
  reliably solvable; the suite did not get broadly easier.
- **The proof cell is reused as `fix-git/temur/run1`**, the practice
  experiments 2 and 3 both recorded. The recompute flagged unprompted
  that its job stamp is 5 m 50 s before the declared matrix start and
  that it is the only pre-halt `SKIP`. It ran under identical script,
  args, image, model and server settings. A reader who holds that a
  skipped cell is not a fresh measurement should read temur run 1 as
  15 cells, not 16; this disclosure is what lets them.
- **`instrument.py` needed a missing symlink.** `archive-desktop-exp4/`
  lacked the `cells -> ../cells-desktop-exp4` link the script globs
  through and silently wrote nothing on its first run. Created and
  re-derived. No measurement was affected, since it only reads files
  already in each cell, but uncaught it would have emptied every
  instrumentation figure.
- **`git-leak-recovery` passed 5 of 6 cells here.** It holds 5 of the
  6 agent-setup VOIDs this box has ever produced and went 0-for-2 on
  retries in the two earlier experiments. It is not intrinsically
  broken, and the recommendation to measure
  `ensure_system_dependencies` per task image before blaming the link
  is still not discharged.

## T42 acceptance - context overflow recovery (recorded 2026-08-31, before its release)

Desktop experiment 5 (`docs/COMPARISON.md`, "Same rig, auto-compaction
on"; archive `~/temur-eval-archive/desktop-exp5/`) left five
context-exhausted cells out of 32 on the v0.29.1 binary and decomposed
them into three separable mechanisms. T42 builds against all three,
plus the two diagnostics queued from T41 and v0.30.1. Offline
throughout, no API key, no hosted provider, no live model. Five
commits, one per phase, full `check.sh` at each, all five green on the
first attempt (gate logs archived to `~/temur-eval-archive/t42-gates/`
as `gate-p1.log` through `gate-p5.log`).

### The evidence each phase answers

- **3 of 5** deaths, both `gcode-to-text` cells and
  `adaptive-rejection-sampler` r1: no crossing was EVER detected.
  `context_crossing()` reads the previous response's reported usage, so
  a large `tool_result` appended client-side is invisible to it. The
  gcode request measured 13,402 tokens against a 12,288 window while
  the estimate still said about 2.9k, and both cells died on
  ROUND-TRIP ONE, where nothing is foldable and where a fold would have
  kept the oversized result in the verbatim tail regardless.
- **1 of 5**, `adaptive-rejection-sampler` r2: the crossing was first
  seen at 94% of the window and the summary call, carrying full
  history, was itself rejected at 13,518 tokens.
- **1 of 5**, `build-cython-ext` r2: the per-turn bound behaving as
  designed. Not a defect and not addressed.

### What shipped

**P1, overflow recovery, the headline.** A send that fails with
`ProviderError::Api` whose PARSED kind is exactly
`exceed_context_size_error` is recovered once and retried once. Before
T42 the error was terminal (`git grep exceed_context` at v0.29.1: zero
hits in `src/`).

Arm (a), the ordinary fold, when `auto_compact` is on and the turn
already holds enough round-trips: the same `auto_compact(turn_start)`
call the safe point makes, with the same `turn_start` reset the T40.1
F1 fix established.

Arm (b), for the case a fold cannot reach: the LARGEST `tool_result` in
history is halved in place using the T19 head+tail elision shape, with
a marker addressed to the model, which is about to see its own earlier
read get shorter. Only `ToolResult` blocks are candidates, so the
prompt-verbatim invariant holds without needing to be defended
separately. A largest result at or below 1,024 chars declines instead,
because a result that small is not what filled the window.

```
[!] context overflow: the server rejected the request; compacting and retrying
[!] context overflow: the server rejected the request; truncating the largest tool result and retrying
[!] truncated the largest tool result: 20000 -> 10254 chars
```

The two trigger lines are STABLE, greppable markers, recorded here
verbatim: future desktop experiments read them out of `temur.txt` the
way the current instrument reads `compacting automatically`, so
rewording one breaks an instrument.

Bounds, all of them: at most one recovery per send; the recovery counts
against the same `MAX_AUTO_COMPACTIONS_PER_TURN` as auto-compaction;
the retry's result is deliberately NOT re-examined, so a second
overflow propagates rather than looping; and every failure inside the
recovery path propagates the ORIGINAL provider error, the T40
fail-open discipline.

**P2, the pre-send estimator.** The crossing check runs a second time
immediately before each request, on `last_context_used` plus a chars/4
estimate of the trailing run of non-assistant messages. Same
eighty/tight thresholds, same three outcomes, and the same latch, so
one crossing still gets exactly one speaker across both sites.

Said plainly because it matters: **chars/4 would not have caught the
gcode class.** That content measured about 1.2 chars per token, where
the estimate understates by more than 3x. The divisor is deliberately
NOT tuned to that sample, since tuning to the worst case makes every
ordinary turn compact early. P2 catches the ordinary large result in
time to fold it cheaply; P1 is what catches this class.

**P3, the summary call is bounded.** The AUTO path now summarizes
`history[..tail_start]` rather than everything. The tail survives
verbatim in the merged result, so sending it bought nothing and cost
the whole reason the call was being made. `/compact` and the resume
seam keep full history, because both are fail-closed and discard
everything but the summary. Alternation is pinned by test rather than
argued: the pre-tail ends with a user message, so the instruction joins
it instead of opening a second consecutive user one.

**P4, the startup `/props` probe.** A keyless `openai-compat` selection
with no configured `context_window` ran the whole session blind: no
advisory, no auto-compaction, and the unscaled tool-output ceiling.
Startup now makes the T22 keyless GET, unchanged and under its own
amendment contract, and the answer flows to `session_cfg.context_window`
and, through `Session::build`, to the T19 registry cap (both verified,
not assumed). The prompt profile is recomputed only for an `Auto`
selection.

```
[!] context window 12288 detected from the server (/props); the context advisory, auto-compaction, and the tool-output cap now use it
```

When the detected window also puts the selection below the auto
threshold, T41's existing profile line follows, in the words startup
and `/model` already shared. Gate: `openai-compat` AND no key file AND
no configured window AND not `--mock`. Nothing is written to disk; a
configured window is authoritative and is never probed over; a miss is
silent.

**P5, the `doctor` WARN.** `max_tokens` larger than `context_window`
now WARNs, naming both numbers, both consequences and the fix, never a
FAIL. That configuration makes the advisory's second arm
(`window - used < max_tokens`) true by construction from the first
response of every session. Seen live in the v0.30.1 smoke, step 3e,
with the anthropic default `max_tokens` of 32000 riding along on an
`openai-compat` profile that never named its own, against a 12,288
window.

### Deliberate non-changes, all recorded

- **`/compact` is untouched.** It is fail-closed and discards
  everything but the summary, so bounding its call would silently throw
  the conversation away.
- **The T19 cap formula is untouched.** Its ~4 chars/token budget is
  exactly what dense content defeats, and it is now backstopped by P1.
  Changing it would move every model's tool output and is its own
  milestone if ever.
- **No provider-general error taxonomy.** P1 classifies llama.cpp's
  kind alone, by exact match on the parsed kind, never on the display
  string and never on another provider's overload wording. A wrong
  classification would resend a request that was rejected for an
  entirely different reason. The taxonomy stays queued.
- **The advisory's second arm is not quieted** when `max_tokens`
  exceeds the window. P5 gives that question the WARN it wanted first;
  the question itself stays open.

### What this does not establish

- **Nothing here ran against a live model.** Every claim is proven
  against scripted providers and canned servers. Recovery has never
  fired against a real llama.cpp, which is the same residual shape the
  T36 loop guard shipped with, and the exp-5 cells that motivate it
  cannot be replayed on this box.
- **Arm (b)'s halving is uncalibrated.** One halving fixes the exp-5
  gcode arithmetic (about 20,000 chars to about 10,250, which fits),
  and nothing proves one halving is enough in general. A retry that
  still overflows propagates, by design.
- **P3 shrinks the summary call by the tail, and no more.** In the
  adaptive r2 shape that is the difference between 13,518 tokens and
  something under the window, but nothing guarantees the pre-tail fits
  either. A summary call that still overflows fails as before, and
  inside P1's recovery falls through to arm (b).
- **P5 keys on the CONFIGURED window only.** A run whose window came
  from P4's probe rather than the config gets no `max_tokens` WARN,
  because doctor reads the config. Doctor already tells that user to
  add the `"context_window"` line, and the WARN fires once they do.
- **The startup probe costs a bounded wait.** Up to
  `KEYLESS_LISTING_TIMEOUT_SECS` on a filtered port, once per run, on
  runs that would otherwise have had no window at all. A refused
  connection is instant.

## v0.31.0 close-out - recorded at stage 1, before its release

2026-08-31. **T42, context overflow recovery, cut as v0.31.0.** A MINOR
bump, not a patch: the release adds behaviour that did not exist, most
of it on paths every local run takes. A context-size rejection used to
end the turn and now does not; startup makes a request it never made
before. The T42 acceptance record above carries what shipped, the
evidence behind each phase and the residuals; this section is the
release-cycle bookkeeping only.

Version moves 0.30.1 -> 0.31.0. Nothing else rides along: five T42
phase commits and three prep commits, no unrelated work.

### Gate log

| Commit | What | Tests | check.sh | Gate log |
| --- | --- | --- | --- | --- |
| `47d1f4f` | P1 overflow recovery | 792 | ALL CHECKS PASSED, first try | `t42-gates/gate-p1.log` |
| `8ac37c4` | P2 pre-send estimator | 796 | ALL CHECKS PASSED, first try | `t42-gates/gate-p2.log` |
| `a8ad0e0` | P3 bounded summary call | 798 | ALL CHECKS PASSED, first try | `t42-gates/gate-p3.log` |
| `bf05347` | P4 startup /props probe | 804 | ALL CHECKS PASSED, first try | `t42-gates/gate-p4.log` |
| `183007e` | P5 doctor WARN + docs | 807 | ALL CHECKS PASSED, first try | `t42-gates/gate-p5.log` |
| `ff645cc` | stage 1, at 0.31.0 | 807 | ALL CHECKS PASSED, first try | `t42-gates/v0.31.0-stage1-ff645cc.log` |

Tests 783 -> 807 across the milestone. Every run was pty-backed and
teed with no tail in the pipe, so a single failure would keep its name.
All 48 `test result:` lines read `0 failed` in each of the six logs,
and all three TUI pty smokes (host, gnu container, musl container)
passed on the first attempt in every one: **no kill-and-rerun anywhere
this cycle**, and no `FAIL(` line in any log. The stage-1 gate's bare
busybox container reported `temur 0.31.0`. The unnamed `--lib` failure
still recorded as an open sighting from the v0.29.1 close-out did not
recur.

CI: the T42 phase commits pushed `9b3cd5c..183007e`, run **33402110930,
attempt 1**, both jobs green (`test` 1m16s, `release-gate` 4m42s). One
run, one attempt, no reruns.

### The accepted deviations from the T42 plan

Recorded here as well as in the acceptance record above, because a
reader auditing the release should not have to find them in a milestone
section.

1. **`auto_compact_folds`, not `auto_compact_will_fold`, at both new
   check sites.** The plan named `will_fold` for P1's arm (a). That
   predicate adds the two messages the ADVISORY site knows are coming
   but that do not exist yet; at the send site and at P2's pre-send
   site the history is already complete, so the lookahead would
   describe a history that never exists. Both predicates answer `false`
   for the gcode shape, so no behaviour differs there; the plain one is
   simply the correct question at these sites, and the call sites say
   so.
2. **A `persist_now` was added before P1's retry.** The plan said the
   pre-send save already covered the rewritten history and to verify
   rather than assume. Verified, and it does not: the retry sends
   inside the same loop iteration, so the save at the top of that
   iteration ran against the pre-recovery history. This is not a new
   policy, it is T40 P2's existing rule ("the file on disk is current
   before every request that goes out") applied at a new send site.
3. **P1's agent-loop cases run against a scripted provider, not a
   canned HTTP server.** The plan asked for canned one-shot POST
   servers. The six behavioural cases are driven through a scripted
   `Provider` that rejects an oversized request the way llama.cpp does,
   and the wire half is pinned separately in `tests/openai_compat.rs`:
   llama.cpp's real 400 body must still parse to kind
   `exceed_context_size_error`, which is the contract the agent loop
   keys on. Each half is tested where it lives.
4. **P4 got its end-to-end test, so the plan's fallback was not
   used.** The plan allowed unit tests plus a doctor-parity assertion
   if the canned-server harness could not reach `main`'s startup path.
   It can: two `tests/cli.rs` tests drive the real binary against a
   canned llama.cpp, asserting the probe happens BEFORE the completion,
   carries no credential header, and does not happen at all when a
   window is configured. The parity unit pin is there as well.
5. **P4's probe notice carries the detection line only.** The plan
   described it as the detection line "plus the auto-profile clause
   when auto flipped to compact". The clause is delivered by T41's
   existing `auto_compact_notice`, which now fires on its own because
   the recomputed profile precedes it. One wording for one fact rather
   than a second copy of it; both lines are asserted in the e2e.
6. **The five phase commits carry no `Co-Authored-By` trailer; the
   three prep commits do.** The repository has both shapes, the v0.30.0
   cycle used neither and the v0.30.1 cycle used both, so this is a
   within-cycle inconsistency rather than a departure from a standard.
   The phase commits were already pushed when it was noticed and were
   deliberately NOT rewritten: rewriting published history to add a
   trailer is a worse trade than the inconsistency.
7. **The stage-1 gate log is named after the head it ran on**
   (`ff645cc`, the CHANGELOG cut) rather than after this close-out
   commit, which is what the two previous cycles' filenames record.
   This close-out adds RUNBOOK prose and nothing else after that gate,
   so naming the log for a tree it did not run on would have been the
   only inaccurate option.

### Stage 2 explicitly not yet run

No tag exists, local or remote, and nothing has been published. This
record is written at stage 1, before the release, which is the standing
procedure: the close-out has to be able to say something the release
could still contradict. The stage-2 tag message will be exactly one
line, `temur v0.31.0 - context overflow recovery (T42)`.

## v0.31.0 ship record - shipped private

2026-08-31. **T42, context overflow recovery, shipped private at tag
`v0.31.0`.** A MINOR bump: the release adds behaviour that did not
exist, on paths every local run takes. Stage 2 ran to completion with
no rerun and no deviation.

Prep push and CI:

- The five T42 phase commits pushed `9b3cd5c..183007e` at stage 1. CI
  run **33402110930, attempt 1**, both jobs green: `test` 1m16s,
  `release-gate` 4m42s.
- The three prep commits pushed `183007e..dc38ca4` (bump, CHANGELOG
  cut, close-out). CI run **33413397001, attempt 1**, both jobs green:
  `test` 2m14s, `release-gate` 7m47s.
- With the five per-phase `check.sh` gates, the stage-1 gate at 0.31.0
  and `release.sh`'s own embedded gate, every gate and every CI run in
  this cycle was attempt 1. Seven full `check.sh` runs, twenty-one TUI
  pty smokes, no kill-and-rerun anywhere and no `FAIL(` line in any
  log. The planning session's running count makes this the **tenth
  consecutive zero-rerun cycle**.

Tag:

- Annotated tag `v0.31.0` at `dc38ca4`, tag object
  `90c765907408a216c45fb30728b6dc19ea2140f9`. Verified against the RAW
  object before the push, not the formatted view, because
  `git tag -l --format` appends a newline of its own and would hide a
  trailing-blank-line mistake. `git cat-file tag v0.31.0 | od -c` shows
  the header block, then `\n\n`, then exactly
  `temur v0.31.0 - context overflow recovery (T42)\n`: **48 bytes, one
  line, one trailing newline**, nothing after it, no non-ASCII, and the
  separator is a plain hyphen `-`. `%(objecttype)` reads `tag`. The
  pushed remote tag object equals the local one and dereferences to
  `dc38ca4`.

Release build:

- `release.sh` with **no SKIP_CHECK**, green first try. The embedded
  `check.sh` reached `== ALL CHECKS PASSED ==` with all 48
  `test result:` lines at `0 failed` and the bare busybox container
  reporting `temur 0.31.0`; the three pty smokes passed on the first
  attempt inside their 180s bound; the leak grep was clean over both
  files and history; and the skew gate read `OK: install.sh + README
  match version 0.31.0 and all targets`. 4/4 artifacts gated and
  staged, each with `no INTERP program header` and `no NEEDED entries`.
- **F5's fourth live outing, branch one again.** The publish block
  printed `(title below is the annotated tag message of v0.31.0, read
  back just now)`, the annotated-tag branch, not the lightweight
  fallback.

Staged sha256:

| Target | sha256 |
| --- | --- |
| i686-unknown-linux-musl | `c111c625ac0392bf271c633aa214dd126337cbf601ef4abc0059e3df619e582d` |
| x86_64-unknown-linux-musl | `bc797ac8163a7cbcacb45269e9ad681c1dde1bdf5e5b1a7239d04acdbb313747` |
| aarch64-unknown-linux-musl | `9b92fbdfb06bc6710b16220c78ece24b11d54d90f6c68a8b89bc840c811db548` |
| armv7-unknown-linux-musleabihf | `86d2624b347813b10313ecefa91650fef9ba3c5986b131ca81ad422f638c993d` |
| SHA256SUMS | `5c1ac1550f9de9969f7e1af7ef5b51531978bf306cc73aef6c89311cad71886c` |

Publish:

- Private release at
  `https://github.com/thekeoni1/Temur/releases/tag/v0.31.0`, **5
  assets**, all `uploaded`, `isDraft=false`, `isPrerelease=false`. Repo
  `isPrivate` confirmed `true` BEFORE and AFTER the publish. The
  release title equals the tag message byte for byte, checked by string
  comparison rather than by eye.
- Notes are the CHANGELOG `v0.31.0` section verbatim, six entries, no
  non-ASCII.

Closing gate:

- Re-downloaded x86_64 and SHA256SUMS into a fresh directory with the
  repo NAMED EXPLICITLY (`--repo thekeoni1/Temur`), since `gh` otherwise
  resolves the repository from the working directory's git remote and
  would silently verify something other than what was asked. Both
  `cmp`-identical to the staged copies, `sha256sum -c` OK, and the
  downloaded x86_64 re-hashes independently to `bc797ac8...3747`.
- A second, fuller download of ALL five assets was `cmp`-identical to
  staged, **five for five**, with `sha256sum -c` passing 4/4 inside the
  downloaded directory, so every published artifact is byte-for-byte
  what the gate produced.
- Installer matrix **6/6 three times**: twice against the staged
  directory and once against the fresh full download, each covering
  pass, corrupt and unlisted on both the GNU host and the bare busybox
  container.
- `~/.local/bin/temur` refreshed from the musl i686 build, so the chain
  runs published to installed: it prints `temur 0.31.0`, sha256
  `c111c625...e582d`, equal to the published i686 entry in the
  DOWNLOADED SHA256SUMS and `cmp`-identical to the downloaded i686
  asset. It was `0.30.1` / `cc1fe758...` before.

### What this release does not establish

The v0.30.1 ship record left two items open. One is now closed and one
stands, and T42's own residuals are new:

- **Closed.** Auto-selection was blind on a local server whose window
  was never written into the config, because nothing probed `/props` at
  REPL startup. P4 probes it. Dequeued from "Queued from T41".
- **Open.** No prompt-profile threshold, 16384 or 20480, is validated
  by any task score. Still arithmetic about what temur SENDS, not
  evidence about what it FINISHES. Still queued under "Queued from
  T41".
- **Nothing in T42 ran against a live model.** Every claim is proven
  against scripted providers and canned servers. Overflow recovery has
  never fired against a real llama.cpp, which is the same residual
  shape the T36 loop guard shipped with, and the desktop experiment 5
  cells that motivate it cannot be replayed on this box. This is the
  single largest thing this release does not establish.
- **Arm (b)'s halving is uncalibrated.** One halving fixes the exp-5
  gcode arithmetic and nothing proves one halving is enough in general.
- **P3 shrinks the summary call by the tail and no more.** Nothing
  guarantees the pre-tail fits either.
- **P5 keys on the CONFIGURED window only**, so a run whose window came
  from P4's probe gets no `max_tokens` WARN until the user writes the
  value into the config, which doctor still tells them to do.
- **Whether the advisory's second arm should be quieted** when
  `max_tokens` exceeds the window is untouched and still open; P5 gave
  that question the WARN it wanted first.

## T43 acceptance - the TUI learns what a paste is (recorded 2026-09-01, before its release)

Laptop dogfooding on 2026-09-01 produced three operator-reported
symptoms from one interaction, plus a request for a regression test.
All four were downstream of a single fact: the TUI had no concept of a
paste. Traced in code at queue time, NOT reproduced under test; T43
both reproduces and fixes them. Offline throughout, no API key, no
hosted provider, no live model. Five commits, one per phase, full
`check.sh` at each, all five green on the FIRST attempt (gate logs
archived to `~/temur-eval-archive/t43-gates/` as `gate-p1.log` through
`gate-p5.log`).

### What each phase answers

- **The TUI went deaf under a long paste.** `render_loop` handled
  exactly one terminal event per iteration and drew a full frame around
  each, so an N-character paste cost N redraws and any Ctrl+C sat
  behind every pasted character. P1 drains the queued events and draws
  once for the batch; redraw cost is now bounded by frame rate, not by
  paste length. Pinned by stamping each delivered event with the
  iteration that asked for it: a 200-key burst plus Enter lands in ONE
  generation, which is one draw.
- **The interrupt keys were still stuck behind the backlog.** P1 alone
  only moves the backlog into a single batch. P2 makes a busy batch
  containing Esc or Ctrl+C collapse to that one key, discarding the
  rest of the batch INCLUDING the keys before it, so interruption is
  O(1) in paste size and the discarded text neither pollutes the input
  line nor starts a turn.
- **Double Ctrl+C could not fire during a paste.** The latch was
  cleared by any key other than a second Ctrl+C, so characters landing
  between the presses defeated it, which during a paste was guaranteed.
  P3 makes it a 2000ms time window off `now_ms`. Necessary but not
  sufficient alone, exactly as the queue entry said: an unread press
  still cannot fire, so it is only an escape hatch together with P1
  and P2.
- **A pasted block became one turn per line.** A pasted newline was an
  Enter, so a block was chopped and submitted serially as each turn
  ended. P4 enables bracketed paste: a paste is now one `Event::Paste`
  carrying text, with no Enter semantics at all, and Enter submits the
  whole input as a single prompt.
- **Esc had no regression test.** P5 adds one driving the operator's
  exact shape.

### What the gates prove that headless tests do not

The bracketed-paste pty smoke rides the existing fifo harness on BOTH
the gnu and musl paths, through the real crossterm path on a real pty:
it waits for `ESC[?2004h`, writes a genuine `ESC[200~...ESC[201~`
carrying a newline, waits for the return glyph to prove the newline
stayed TEXT rather than submitting, and only then sends Enter. Every
TUI smoke additionally asserts `ESC[?2004h` and `ESC[?2004l` in the
stream, so the mode is proven both enabled against the terminal and
disabled on the way out rather than left set. The plan allowed a
headless-only fallback if the harness could not carry the sequences;
it carried them on the first attempt and the fallback was not used.

Host suite 807 -> 809 -> 816 -> 821 -> 836 -> 837 across the five
phases; full gate 48 suites, 1833 -> 1923 passed, 0 failed.

### Accepted deviations from the T43 plan

- **Both scripted event sources decline the zero-timeout drain polls.**
  The plan expected P1's drain to change scripted DELIVERY timing and
  asked for an audit. The audit's answer was that letting the drain
  batch them changes SEMANTICS, not just timing: `ScriptedSteps` exists
  so a step starts only when app state says its keys can land as a
  human's would, and a drain would pull the next step's keys into the
  current batch, reopening both flake modes its readiness gate closes.
  So the sources stay one event per real poll, which is what they
  always claimed to model, and bursts get a dedicated test source. The
  consequence, stated plainly: the existing suites exercise the
  unbatched path, and the batched path is covered by the new burst
  tests, the P5 two-wave test, and the pty smokes.
- **"End-trim only" read as `trim_end`, not `trim`.** Enter used to
  `trim()` both ends. Trimming the start would eat the leading
  indentation of pasted code, so only the end is trimmed now. The
  whitespace-only guard still uses `trim()`, so a blank paste still
  refuses to submit.
- **Control stripping is broader than "C0 except \n/\t".** The filter
  drops every `char::is_control()` other than newline and tab, which
  also covers DEL and the C1 range. Strictly a superset of what the
  plan asked for, and the safer side to err on.
- **`ScriptStep::Raw`, not `ScriptedEvents::Raw`.** The plan named a
  constructor that does not exist; `ScriptedEvents` takes a `Vec<Event>`
  directly, so the paste tests pass `Event::Paste` in that vector.

### Residuals, named rather than fixed

- **Two interrupts inside ONE drained batch collapse to one.** P2 keeps
  the first and discards the rest, so a force-quit needs its two
  presses in two different iterations. At a 100ms tick inside a 2000ms
  window a human double-press always spans several, but a synthetic
  burst carrying both presses in one batch arms only once.
- **Busy-ness is evaluated once, at scan time.** A batch that is idle
  when scanned but contains an Enter processes in order, and an Esc
  later in that same batch interrupts the turn the Enter just started.
  Documented in the plan as a known bounded edge and left as one.
- **`draw_input`'s horizontal scroll is O(n^2) in input length.** It
  recomputes the width of the remaining prefix per character. Never
  noticeable at typed lengths; a multi-thousand-character paste now
  makes it reachable. Not a correctness issue and not touched here.
- **The input line is still single-line.** Multi-line EDITING was
  explicitly out of scope: the glyph shows where a break is, and that
  is all it does.
- **Bracketed paste in `probe()` was left alone.** The plan allowed it
  as a trivial rider; it is not needed to prove the mode and adding it
  would have widened the surface the probe covers.

## v0.32.0 close-out - recorded at stage 1, before its release

2026-09-01. **T43, the TUI learns what a paste is, cut as v0.32.0.** A
MINOR bump, not a patch: the release adds behaviour that did not exist
on a path every interactive run takes. Bracketed paste is enabled
against the terminal, a multi-line paste becomes one prompt instead of
one turn per line, the render loop batches drained events, Esc and
Ctrl+C preempt whatever is queued behind them, and the double-Ctrl+C
latch became a time window. The T43 acceptance record above carries
what shipped, the evidence behind each phase and the residuals; this
section is the release-cycle bookkeeping only.

Version moves 0.31.0 -> 0.32.0. Nothing else rides along: five T43
phase commits, one ROADMAP queue commit that predates them, and the
three prep commits.

### Desktop provenance

**T43 is the first milestone built, gated and pushed from the DESKTOP.**
Every per-phase `check.sh` ran there, all five green on the FIRST
attempt, and the desktop pushed `0fbaebd..27e6c37`. This laptop session
did not build T43; it ran stage 1 on the pushed tree after
`git pull --ff-only` to `27e6c37`.

CI for the phase push: run **33512992005, attempt 1**, both jobs green
(`test` 1m18s, `release-gate` 4m37s), head sha `27e6c37`. One run, one
attempt, no reruns. Verified by the planning session before this stage
and re-verified here through the API.

### Gate log

| Commit | What | Host tests | check.sh | Gate log |
| --- | --- | --- | --- | --- |
| `c6bd670` | P1 drain and draw once | 809 | ALL CHECKS PASSED, first try | `t43-gates/gate-p1.log` (desktop) |
| `fead574` | P2 interrupt priority | 816 | ALL CHECKS PASSED, first try | `t43-gates/gate-p2.log` (desktop) |
| `18ce307` | P3 force-quit time window | 821 | ALL CHECKS PASSED, first try | `t43-gates/gate-p3.log` (desktop) |
| `db3596e` | P4 bracketed paste | 836 | ALL CHECKS PASSED, first try | `t43-gates/gate-p4.log` (desktop) |
| `27e6c37` | P5 Esc regression + docs | 837 | ALL CHECKS PASSED, first try | `t43-gates/gate-p5.log` (desktop) |
| `7c4959a` | stage 1, at 0.32.0 | 837 | ALL CHECKS PASSED, first try | `t43-gates/v0.32.0-stage1-7c4959a.log` (laptop) |

Host suite 807 -> 837 across the milestone. The stage-1 gate reproduces
the P5 numbers exactly on a different machine: 48 `test result:` lines,
**1923 passed, 0 failed**, every line reading `0 failed`, no `FAIL`
line and no `panicked` line anywhere in the log, exit 0. All five TUI
pty smokes in that run - host, gnu container, gnu bracketed-paste,
musl container, musl bracketed-paste - passed on the first attempt:
**no kill-and-rerun in this stage**. The run was pty-backed (`script
-qefc`) and teed with no tail in the pipe, so a single failure would
have kept its name. The bare busybox container reported `temur
0.32.0`.

### Deviations, recorded

1. **The five per-phase gate logs are not on this machine.** The T43
   acceptance record names `~/temur-eval-archive/t43-gates/` without
   saying which box. That archive is the DESKTOP's; the laptop's
   directory did not exist before this stage and now holds exactly one
   file, the stage-1 log. The per-phase counts in the table above are
   read from the acceptance record, not from logs this session opened.
   First cycle where the gate evidence is split across two machines.
2. **The stage-1 gate log is named after the head it ran on**
   (`7c4959a`, the CHANGELOG cut) rather than after this close-out
   commit. Same call as the v0.31.0 cycle, for the same reason: this
   close-out adds RUNBOOK prose and nothing else after that gate.
3. **The bump commit was amended before the CHANGELOG commit existed.**
   It was first written subject-only, then amended to carry the body
   and the `Co-Authored-By` / `Claude-Session` trailers that the
   v0.31.0 prep commits set as the shape. Nothing was pushed in
   between, so no published history was rewritten.

### Stage 2 explicitly not yet run

No tag exists, local or remote, and nothing has been published. This
record is written at stage 1, before the release, which is the standing
procedure: the close-out has to be able to say something the release
could still contradict. The stage-2 tag message is DECIDED and recorded
here but NOT acted on. It will be exactly one line, ASCII hyphen:

    temur v0.32.0 - paste and interrupt handling (T43)

## v0.32.0 ship record - shipped private

2026-09-01. **T43, the TUI learns what a paste is, shipped private at
tag `v0.32.0`.** A MINOR bump: the release adds behaviour that did not
exist on a path every interactive run takes. Stage 2 ran to completion
with no rerun and one recorded deviation, noted at the end.

Prep push and CI:

- The ROADMAP queue commit pushed at `0fbaebd`. CI run **33505932998,
  attempt 1**, both jobs green: `test` 1m14s, `release-gate` 4m37s.
- The five T43 phase commits pushed `0fbaebd..27e6c37` from the
  DESKTOP. CI run **33512992005, attempt 1**, both jobs green: `test`
  1m18s, `release-gate` 4m37s.
- The three prep commits pushed `27e6c37..c56c8a5` (bump, CHANGELOG
  cut, close-out) from this laptop at stage 1. CI run **33516014585,
  attempt 1**, both jobs green: `test` 2m22s, `release-gate` 7m33s.
- With the five per-phase `check.sh` gates on the desktop, the stage-1
  gate at 0.32.0 and `release.sh`'s own embedded gate here, every gate
  and every CI run in this cycle was attempt 1. No kill-and-rerun
  anywhere, and no `FAIL(` line in any log this session opened. That
  makes this the **eleventh consecutive zero-rerun cycle**, and the
  first one whose gate evidence is split across two machines.

Tag:

- Annotated tag `v0.32.0` at `c56c8a5`, tag object
  `767e888389a457b5b0d1f64ebe94100b7a6df5c7`. Verified against the RAW
  object BEFORE the push, not the formatted view, because
  `git tag -l --format` appends a newline of its own and would hide a
  trailing-blank-line mistake. `git cat-file tag v0.32.0 | od -c` shows
  the header block, then `\n\n`, then exactly
  `temur v0.32.0 - paste and interrupt handling (T43)\n`: **51 bytes,
  one line, one trailing newline**, nothing after it, no non-ASCII, and
  the separator is a plain hyphen `-`. `%(objecttype)` reads `tag` and
  `v0.32.0^{}` reads `c56c8a5`. After the push the remote refs read
  `767e8883...` for `refs/tags/v0.32.0` and `c56c8a5` for
  `refs/tags/v0.32.0^{}`, equal to the local object. **F5's fifth live
  outing.**

Release build:

- `release.sh` with **no SKIP_CHECK**, green first try, exit 0. The
  embedded `check.sh` reached `== ALL CHECKS PASSED ==` with all 48
  `test result:` lines at `0 failed` (host suite 837) and the bare
  busybox container reporting `temur 0.32.0`; all five TUI pty smokes
  passed on the first attempt (host, gnu container, gnu
  bracketed-paste, musl container, musl bracketed-paste); the leak grep
  was clean over both files and history; and the skew gate read
  `OK: install.sh + README match version 0.32.0 and all targets`. 4/4
  artifacts gated and staged, each with no INTERP program header and no
  NEEDED entries. Log: `t43-gates/v0.32.0-release.log`.
- The publish block printed `(title below is the annotated tag message
  of v0.32.0, read back just now)`, the annotated-tag branch, not the
  lightweight fallback. Branch one again, five outings running.

Staged sha256:

| Target | sha256 |
| --- | --- |
| i686-unknown-linux-musl | `ddc72fa16bdbadb629ea023496813c33587f837ef35071de1d97ec64028f1fee` |
| x86_64-unknown-linux-musl | `1296edc4ae084de2a2d8a6d3633c08a217fd98bb4faf8cdf411d9a1f688d07ea` |
| aarch64-unknown-linux-musl | `3e9ea0fe28fbd0adb668357ea14fcd3cf0dc58b821dc3ea3f17b395a56f903c0` |
| armv7-unknown-linux-musleabihf | `6cb48d8079a8031aebd0f0c1ae8c4580483e61d749f408d765c71013698aa537` |
| SHA256SUMS | `109d3acf3413425ade19e7e9e21397edbb05e6ab891748bf6b6e41d67699d976` |

Publish:

- Private release at
  `https://github.com/thekeoni1/Temur/releases/tag/v0.32.0`, **5
  assets**, all `uploaded`, `isDraft=false`, `isPrerelease=false`. Repo
  `isPrivate` confirmed `true` BEFORE and AFTER the publish.
- The release title equals the tag message byte for byte, checked by
  string comparison rather than by eye, and the title was passed from
  the tag object read back at publish time rather than typed.
- Notes are the CHANGELOG `v0.32.0` section verbatim, four entries,
  `diff`-identical to the section extracted from the tree, no
  non-ASCII, zero U+2014.

Closing gate:

- Re-downloaded ALL five assets into a fresh directory with the repo
  NAMED EXPLICITLY (`--repo thekeoni1/Temur`), since `gh` otherwise
  resolves the repository from the working directory's git remote and
  would silently verify something other than what was asked. **Five for
  five `cmp`-identical** to the staged copies, and `sha256sum -c`
  passing 4/4 inside the downloaded directory, so every published
  artifact is byte-for-byte what the gate produced.
- Installer matrix **6/6 twice**: once against the staged directory
  (`t43-gates/v0.32.0-installer-staged-run1.log`) and once against the
  fresh full download
  (`t43-gates/v0.32.0-installer-download-run2.log`), each covering
  pass, corrupt and unlisted on both the GNU host and the bare busybox
  container.
- `~/.local/bin/temur` refreshed from the DOWNLOADED i686 asset, so the
  chain runs published to installed rather than staged to installed: it
  prints `temur 0.32.0`, sha256 `ddc72fa1...1fee`, equal to the
  published i686 entry in the DOWNLOADED SHA256SUMS and `cmp`-identical
  to the downloaded i686 asset. It was `0.31.0` /
  `c111c625...e582d` before.

### The deviation from the stage-2 plan

1. **`~/temur-desktop/reports/t43-report.md` does not exist on this
   machine.** The stage-2 instructions sourced T43's named residuals
   from that path. It is a DESKTOP path, like the per-phase gate logs
   the close-out already recorded as absent here. The residuals below
   are therefore quoted from the T43 acceptance record in this file,
   which is where that report's residual list was already written down,
   rather than from a file this session could open. Same four items the
   instructions named, so nothing was lost; the source differs.

### What this release does not establish

T43's own residuals were named rather than fixed, and two older items
carry forward unchanged:

- **Two interrupts inside ONE drained batch collapse to one.** P2 keeps
  the first and discards the rest, so a force-quit needs its two
  presses in two different iterations. At a 100ms tick inside a 2000ms
  window a human double-press always spans several, but a synthetic
  burst carrying both presses in one batch arms only once.
- **Busy-ness is evaluated once, at scan time.** A batch that is idle
  when scanned but contains an Enter processes in order, and an Esc
  later in that same batch interrupts the turn the Enter just started.
  A known bounded edge, left as one.
- **`draw_input`'s horizontal scroll is O(n^2) in input length.** It
  recomputes the width of the remaining prefix per character. Never
  noticeable at typed lengths; a multi-thousand-character paste now
  makes it reachable. Not a correctness issue and not touched.
- **The input line is still single-line.** Multi-line EDITING was
  explicitly out of scope: the glyph shows where a break is, and that
  is all it does.
- **Nothing in T43 ran against a live model, and nothing in this stage
  did either.** Every claim is proven against pty smokes, scripted
  event vectors and canned servers, offline throughout. The three
  dogfooded symptoms were traced in code and are now reproduced under
  test, but no live paste into a real session was replayed to confirm
  the fix in the environment that produced the report.
- **Carried forward from v0.31.0: T42's overflow recovery has still
  never fired live.** Nothing in this cycle exercised it, so the single
  largest thing the previous release did not establish is unchanged.
- **Carried forward from v0.30.x: no prompt-profile threshold, 16384 or
  20480, is validated by any task score.** Still arithmetic about what
  temur SENDS, not evidence about what it FINISHES. Still queued.

## T44 acceptance - overflow recovery learns whether its fold worked (recorded 2026-09-01, before its release)

Desktop experiment 6 (2026-09-01, `~/temur-desktop/reports/FINAL-exp6.md`)
was the first live differential of the T42 overflow recovery shipped in
v0.31.0: 32 of 32 cells, zero VOIDs, zero timeouts, independently
recomputed from the cell trees alone. Recovery fired 5 times and
retried 5 times. Arm (b) went 2 for 2. Arm (a) went 0 for 3, and the
transcripts named the mechanism rather than leaving it to inference.
T44 acts on that. Offline throughout, no API key, no hosted provider,
no live model. Four commits, one per phase, full `check.sh` at each,
all four green on the FIRST attempt (gate logs archived to
`~/temur-eval-archive/t44-gates/` as `gate-p1.log` through
`gate-p4.log`).

### What each phase answers

- **P1, the queue section.** The findings recorded with their evidence
  before anything was built on them: the per-cell byte table, the
  calibration bands, the arm-(b) result that is recorded and
  deliberately NOT queued, and the two lines the experiment did not
  measure. ROADMAP-only commit, the 0fbaebd precedent.
- **P2, arm (a) preempted the arm that could have helped.**
  `recover_from_context_overflow` returned `Compacted` on ANY
  `AutoCompactOutcome::Compacted` without ever reading the
  `before_bytes`/`after_bytes` that outcome already carried. All three
  live arm-(a) firings had one shape: an advisory fold had ALREADY
  taken the same turn, exactly one foldable round-trip was left,
  folding it moved the history by `+95`, `0` and `-62` bytes, and the
  retry was rejected again at 12957 / 12797 / 12947 tokens against a
  12288 window. What filled the window was in the tail
  `AUTO_COMPACT_TAIL_ROUND_TRIPS` keeps verbatim, which arm (a) cannot
  touch by construction and arm (b) can. The `Compacted` return is now
  gated on bytes actually freed, and a fold under the gate falls
  through into arm (b) after saying so.
- **P3, an announcement with nothing behind it.**
  `build-cython-ext/run2` was the only cell reading `started=1
  completed=0`. The advisory site decided foldability, printed
  `compacting automatically` and set `compact_pending`; the fold runs
  at the safe point of the NEXT round-trip; the model answered with
  plain text and the turn ended in between, and a one-shot `-p` run has
  no later turn in which to reach that safe point. The announcement
  moved to the safe point, immediately before the fold, carrying the
  values measured at the crossing.
- **P4, the docs and the dequeue.** `docs/USAGE.md` gains the new
  marker verbatim beside the two T42 ones and the announcement-timing
  change; CHANGELOG under Unreleased; the ROADMAP ladder row and the
  two dequeue marks; this record.

### Why 1/16, and how the boundary is pinned

The divisor is derived from the experiment, not picked for roundness.
The three useless folds freed at most 0.3% of `before_bytes`; the folds
that DID relieve the window in the same cells freed 7% to 39%. 1/16 is
6.25%, inside the empty band between the two measured bands.

The decision is one pure function, `overflow_fold_freed_enough`, which
is the only path from a fold's byte figures to the arm choice. That is
what makes the boundary pinnable exactly rather than inferred from a
whole turn: 16000 -> 15000 passes and 16000 -> 15001 fails, both
asserted, and both measured bands are asserted against it by their real
figures. It saturates, so a fold that GREW the history reads as zero
freed and not as 18 exabytes.

### What the tests cover that the live experiment could not

The exp-6 arm-(a) shape is scripted end to end against a canned
llama.cpp that rejects any request over a size limit: an advisory fold
takes the turn, the one round-trip it leaves is folded for
approximately zero bytes, the fall-through marker fires, arm (b) halves
the 20000-char result in the tail, and exactly one retry goes out. The
opposite side is pinned too (a fold that frees a third of the history
never reaches arm (b), and nothing is truncated). The F1 `turn_start`
reset is pinned on a RESUMED session, where the turn does not start at
index 0 and the stale index is therefore observable: with it the
fall-through's own fold is followed by a second fold that keeps the
real prompt at index 0 and leaves no orphan `tool_result`; without it
the second fold does not even fire.

Fail-open is pinned on the new path: arm (b) declining after an
insufficient fold propagates the ORIGINAL server error, sends no retry,
and leaves the fold applied. A cancel during the recovery summary still
returns `None` and runs no other arm.

For P3, both set-sites are covered, and the turn that ends between the
decision and the safe point is asserted SILENT rather than merely
un-folded.

Differential check per commit, run rather than reasoned: against the
previous head, three of the six P2 tests fail (the three fall-through
ones) and three pass (the marker-stability pin, the cancel pin and the
freed-plenty pin, all three regression pins by design); two of the
three P3 tests fail and the third passes, its two sites having already
been adjacent, so it is a regression pin too.

Tests 1923 -> 1944 -> 1953 across the code phases; full gate 1953
passed, 0 failed, both paths.

### What this does not establish

- **Whether the gate converts the three fail-open cells is NOT
  measured.** Experiment 6 explicitly did not run that arm, and T44 ran
  no live model at all. The mechanism is traced in transcripts and the
  calibration comes from real byte figures, but the outcome is an
  expectation, not a measurement. That is the next desktop experiment,
  and until it runs this milestone claims only that the arm order and
  the success test changed, not that any cell was converted.
- **Nothing here ran at a context window other than 12288.** Both the
  0.3% / 7-39% bands and the `12433 -> 6459` figure are measurements at
  that window on that model, not constants.
- **Arm (b)'s halving formula is unchanged and unmeasured beyond exp
  6.** It converted the `gcode-to-text` class in both runs, which is
  why nothing was queued against it; two cells is the whole evidence.
- **The T19 cap formula is still untouched.** Its ~4 chars/token
  assumption is what dense content defeats, and changing it moves every
  model's tool output. Same ruling as T42.
- **Carried forward: no prompt-profile threshold, 16384 or 20480, is
  validated by any task score.** Unchanged by this cycle.

## v0.33.0 close-out - recorded at stage 1, before its release

2026-09-02. **T44, overflow recovery learns whether its fold worked, cut
as v0.33.0.** A MINOR bump: live overflow-recovery behaviour changes (a
fold that frees less than a sixteenth of the conversation now says so
and cuts the largest tool result inside the same single recovery), and
the "compacting automatically" line now prints only immediately before
a fold that really runs. The T44 acceptance record above carries what
shipped and the experiment-6 evidence behind it; this section is the
release-cycle bookkeeping only.

Version moves 0.32.0 -> 0.33.0. Riding along: the four T44 phase
commits (`33fdba1` P1 queue, `9367a30` P2, `e9d6f67` P3, `afe1f26` P4),
the two desktop docs commits (`970d708` COMPARISON evidence classes,
`61231f2` staleness pass), the laptop docs navigation pass (`9bc7b55`),
and the three prep commits.

### The era change

**This is the first ship cycle since the repository went PUBLIC.** The
operator flipped visibility quietly between 2026-09-01 and 2026-09-02
after the pre-flip history scan (367 commits clean of key material; all
identities the noreply address; two accepted residual blobs, recorded
in the planning record). Verified before this stage via the API:
`visibility PUBLIC, isPrivate false`. Every release v0.1.0 through
v0.32.0 was created against the private repository; the v0.33.0
release, when stage 2 runs, will be the first published against the
public one. Public visibility is not a launch: the launch gates (demo
GIF, announcement) remain queued.

### Desktop provenance

T44 was built and gated on the DESKTOP: four phase gates, all green on
the FIRST attempt (`t44-gates/gate-p1.log` through `gate-p4.log`,
desktop archive). The desktop rebased the phases onto the laptop's
`9bc7b55` with one resolved CHANGELOG conflict and pushed; CI run
**33627749409, attempt 1**, success both jobs at `afe1f26`. The docs
pair followed as `970d708` + `61231f2`; CI run **33640197156, attempt
1**, success both jobs at `61231f2`. Both runs and both attempt
numbers re-verified by this laptop session through the API before this
stage began. This session did not build T44; it ran stage 1 on the
pulled tree after `git pull --ff-only` to `61231f2`.

### Gate log

Stage-1 gate at 0.33.0 on the CHANGELOG head `8fc9495`:
`~/temur-eval-archive/t44-gates/v0.33.0-stage1-8fc9495.log` (laptop).
ALL CHECKS PASSED, exit 0, first try, no kill-and-rerun. 48 `test
result:` lines, **1953 passed, 0 failed**, every line reading `0
failed`, zero `FAIL` and zero `panicked` lines anywhere in the log.
All five TUI pty smokes (host, gnu, gnu bracketed-paste, musl, musl
bracketed-paste) passed first attempt. The bare busybox container
reported `temur 0.33.0`. Host suite 1923 -> 1953 across T44. The log
is named after the head it gated, as the stage-1 prompt ordered; this
close-out adds RUNBOOK prose and nothing else after that gate.

### Deviations, recorded

1. **Stage 1 was executed by the laptop planning/ship session itself,
   not a separate implementing session.** The prompt addresses a
   "laptop implementing session"; since the 2026-09-01 outage window
   the operator has this one session doing both roles on the laptop.
   Every step, check and ordering in the prompt was followed as
   written.
2. **The gate-evidence split across two machines continues** (second
   cycle): the four per-phase logs live on the desktop, the stage-1
   log on the laptop. Per-phase claims above are read from the T44
   acceptance record, not from logs this session opened.

### Stage 2 explicitly not yet run

No tag exists, local or remote, and nothing has been published. This
record is written at stage 1, before the release, per standing
procedure. Stage 2 waits for the desktop planning session's word after
it verifies this push remotely, and its release WILL BE PUBLIC. The
stage-2 tag message is DECIDED and recorded here but NOT acted on. It
will be exactly one line, ASCII hyphen:

    temur v0.33.0 - overflow recovery learns whether its fold worked (T44)

## v0.33.0 ship record - shipped PUBLIC, the first public release

2026-09-02. **T44, overflow recovery learns whether its fold worked,
shipped at tag `v0.33.0`, and it is the FIRST release this project has
ever published against a public repository.** A MINOR bump: live
overflow-recovery behaviour changes and the "compacting automatically"
line moves to immediately before a fold that really runs. Stage 2 ran
to completion with no rerun. Every release v0.1.0 through v0.32.0 was
created against the private repo; from this tag on, the artifacts, the
notes and the tag message are world-readable the moment they land.
Public visibility is still not a launch: the launch gates (demo GIF,
announcement) remain queued, untouched by this stage.

Prep push and CI (all three re-verified through the API this session,
all `run_attempt: 1`, both jobs `success`):

- The four T44 phase commits, pushed from the DESKTOP, head `afe1f26`.
  CI run **33627749409, attempt 1**, `test` success, `release-gate`
  success.
- The two desktop docs commits, head `61231f2`. CI run **33640197156,
  attempt 1**, `test` success, `release-gate` success.
- The three prep commits (bump, CHANGELOG cut, close-out), head
  `a76646b`. CI run **33646267852, attempt 1**, `test` success,
  `release-gate` success.
- With the four per-phase `check.sh` gates on the desktop, the stage-1
  gate at 0.33.0, and `release.sh`'s own embedded gate here, every gate
  and every CI run in this cycle was attempt 1. No kill-and-rerun
  anywhere, and no `FAIL(` and no `panicked` line in any log this
  session opened. That makes this the **twelfth consecutive zero-rerun
  cycle**, and the second whose gate evidence is split across two
  machines: the per-phase claims are read from the T44 acceptance
  record above, not from logs this session could open.

Tag:

- Annotated tag `v0.33.0` at `a76646b`, tag object
  `7cfb9fc33e610b63f1276f7f19dfe541bf1d9c84`. Verified against the RAW
  object BEFORE the push, not the formatted view, because
  `git tag -l --format` appends a newline of its own and would hide a
  trailing-blank-line mistake. `git cat-file tag v0.33.0 | od -c` shows
  the header block, then `\n\n`, then exactly
  `temur v0.33.0 - overflow recovery learns whether its fold worked (T44)\n`:
  **71 bytes, one line, one trailing newline**, nothing after it, no
  non-ASCII byte anywhere in the object, and the separator is a plain
  ASCII hyphen `-`. `git cat-file -t` reads `tag` and `v0.33.0^{}`
  reads `a76646b00925a0a73876c7f6f07b1b4c07bd3b36`. After the push the
  remote refs read `7cfb9fc3...` for `refs/tags/v0.33.0` and
  `a76646b0...` for `refs/tags/v0.33.0^{}`, equal to the local object.
  **F5's sixth live outing**, and the first where a wrong byte would
  have landed in strangers' clones rather than only in ours.

Release build:

- `release.sh` with **no SKIP_CHECK**, green first try, exit 0. The
  embedded `check.sh` reached `== ALL CHECKS PASSED ==` with all 48
  `test result:` lines at `0 failed`, **1953 passed, 0 failed** in
  total, matching the stage-1 gate count exactly; the bare busybox
  container reported `temur 0.33.0`; all five TUI pty smokes passed on
  the first attempt (host, gnu container, gnu bracketed-paste, musl
  container, musl bracketed-paste); the leak grep was clean over both
  files and history; and the skew gate read `OK: install.sh + README
  match version 0.33.0 and all targets`. 4/4 artifacts gated and
  staged, each with `OK: no INTERP program header` and `OK: no NEEDED
  entries`. Log: `t44-gates/v0.33.0-release.log`.
- The publish block printed `(title below is the annotated tag message
  of v0.33.0, read back just now)`, the annotated-tag branch, not the
  lightweight fallback. Branch one again, six outings running.

Staged sha256 (identical to the published and re-downloaded copies):

| Target | sha256 |
| --- | --- |
| i686-unknown-linux-musl | `16454ebdeb2641a124f55b215c68e06a7b81c744a56624a5b4e4ea3de1855d72` |
| x86_64-unknown-linux-musl | `746b9530b213d828bd28bd82b7e68864cb2adf91cc8ba7261549a0268d6619a4` |
| aarch64-unknown-linux-musl | `4338dd824e9ad992be1afe798c1d21c4aab418fae036d2f17bde6b82b2dfe58a` |
| armv7-unknown-linux-musleabihf | `f9cd28b4c5752dcca3c6b0a4f93b278bc51005feb1ccd74ede19cb498126ca4d` |
| SHA256SUMS | `538a7bebe8301494b65ba1c5b49e0bbb5ba2d7df6bd1783535fd3ffe125fc121` |

Publish:

- **PUBLIC** release at
  `https://github.com/thekeoni1/Temur/releases/tag/v0.33.0`, **5
  assets**, all `uploaded`, `isDraft=false`, `isPrerelease=false`,
  target `main`, published `2026-09-02T16:45:51Z`. Repo `visibility`
  confirmed `PUBLIC` / `isPrivate=false` BEFORE and AFTER the publish.
  The check is inverted from every prior cycle, where the same two
  readings were asserted to be `true`.
- The release title equals the tag message byte for byte, checked by
  `cmp` against the file the tag was written from rather than by eye.
- Notes are the CHANGELOG `v0.33.0` section verbatim, five entries,
  byte-identical to the section extracted from the tree after newline
  normalisation, no non-ASCII, zero U+2014. They were written to be
  read by strangers and now are.

Closing gate:

- Re-downloaded ALL five assets into a fresh directory with the repo
  NAMED EXPLICITLY (`--repo thekeoni1/Temur`), since `gh` otherwise
  resolves the repository from the working directory's git remote and
  would silently verify something other than what was asked. **Five for
  five `cmp`-identical** to the staged copies, and `sha256sum -c`
  passing 4/4 inside the downloaded directory, so every published
  artifact is byte-for-byte what the gate produced.
- **New this cycle, and only possible now: the anonymous path was
  exercised.** With no token in the environment and `gh` bypassed
  entirely, a plain `curl` of the i686 asset and of SHA256SUMS from
  `github.com/thekeoni1/Temur/releases/download/v0.33.0/` returned
  **HTTP 200**, full length, `cmp`-identical to the staged copies, and
  an unauthenticated `api.github.com` read of the repo returned
  `private: False, visibility: public`. No download demanded auth. That
  is the first direct evidence that the install path works for someone
  who is not us.
- Installer matrix **6/6 twice**: once against the staged directory
  (`t44-gates/v0.33.0-installer-staged-run1.log`) and once against the
  fresh full download
  (`t44-gates/v0.33.0-installer-download-run2.log`), each covering
  pass, corrupt and unlisted on both the GNU host and the bare busybox
  container. 12/12 across the two runs, no failures.
- `~/.local/bin/temur` refreshed from the DOWNLOADED i686 asset, so the
  chain runs published to installed rather than staged to installed: it
  prints `temur 0.33.0`, sha256 `16454ebd...5d72`, equal to the
  published i686 entry in the DOWNLOADED SHA256SUMS. It was `0.32.0` /
  `ddc72fa1...1fee` before.

### Deviations, recorded

1. **The stage-2 file's paraphrase of the residuals did not match the
   T44 acceptance record, and the record was followed.** The stage-2
   file named "the fall-through-then-decline uncounted auto-compaction",
   "the silent pending-crossing turn" and "the five-line fall-through
   notice sequence" as items to carry forward. None of those three
   appears in the T44 acceptance record's "What this does not
   establish" section, nor in any residuals list anywhere in this file;
   the only "fall-through" text in the T44 record is in "What the tests
   cover", describing mechanism rather than naming a residual. The same
   paraphrase omitted the record's T19 cap-formula item, which does
   appear there. Per the stage-2 instruction to follow the record where
   the two differ and to invent nothing found in neither, the list
   below is the record's five items, and the three unsourced ones are
   not carried.
2. **"T43's four TUI residuals" is a count from the v0.32.0 ship
   record, not from the T43 acceptance record.** The T43 acceptance
   record names FIVE residuals; the v0.32.0 ship record carried four of
   them forward, dropping "bracketed paste in `probe()` was left
   alone". All five are carried below, so the count in the ship records
   now matches the count in the acceptance record.
3. **The gate-evidence split across two machines continues** (second
   cycle): the four per-phase logs live on the desktop, the stage-1,
   release and installer logs on the laptop. Nothing in this stage
   depended on a desktop log being opened.

### What this release does not establish

Quoted from the T44 acceptance record above, unchanged by anything this
stage did, plus T43's TUI residuals carried forward:

- **Whether the gate converts the three fail-open cells is NOT
  measured.** Experiment 6 explicitly did not run that arm, and T44 ran
  no live model at all. The mechanism is traced in transcripts and the
  calibration comes from real byte figures, but the outcome is an
  expectation, not a measurement. **That is the next desktop
  experiment**, and until it runs this milestone claims only that the
  arm order and the success test changed, not that any cell was
  converted. Publishing it does not measure it either: this stage was
  offline throughout and ran no model.
- **Nothing here ran at a context window other than 12288.** Both the
  0.3% / 7-39% bands and the `12433 -> 6459` figure are measurements at
  that window on that model, not constants.
- **Arm (b)'s halving formula is unchanged and unmeasured beyond exp
  6.** It converted the `gcode-to-text` class in both runs, which is
  why nothing was queued against it; two cells is the whole evidence.
- **The T19 cap formula is still untouched.** Its ~4 chars/token
  assumption is what dense content defeats, and changing it moves every
  model's tool output. Same ruling as T42.
- **Carried forward: no prompt-profile threshold, 16384 or 20480, is
  validated by any task score.** Unchanged by this cycle, still queued.
- **Carried forward from T43: two interrupts inside ONE drained batch
  collapse to one.** A force-quit needs its two presses in two
  different iterations; a synthetic burst carrying both in one batch
  arms only once.
- **Carried forward from T43: busy-ness is evaluated once, at scan
  time.** An Esc later in a batch can interrupt the turn an Enter
  earlier in that same batch just started. A known bounded edge.
- **Carried forward from T43: `draw_input`'s horizontal scroll is
  O(n^2) in input length.** Never noticeable at typed lengths; a
  multi-thousand-character paste makes it reachable. Not a correctness
  issue and not touched.
- **Carried forward from T43: the input line is still single-line.**
  Multi-line EDITING was out of scope; the glyph shows where a break
  is, and that is all it does.
- **Carried forward from T43: bracketed paste in `probe()` was left
  alone.** Not needed to prove the mode, and adding it would widen the
  surface the probe covers. Restored to this list per deviation 2.
- **Going public proves nothing about the product.** The anonymous
  download above establishes that the artifacts are reachable and
  intact without credentials. It says nothing about whether anyone
  runs them, and no external user has.

## v0.34.0 close-out - recorded at stage 1, before its release

2026-09-10. **T45 through T58, the launch release, cut as v0.34.0.** A
MINOR bump carrying fourteen milestones: the approval default (a tool
that changes anything asks first), office-format reading (PDF,
spreadsheet, document) and spreadsheet writing, project instruction
files, chat-transport timeouts, `--help`, and a run of model-floor and
provider-robustness work. Per-milestone acceptance lives in the ROADMAP
rows T45 through T58; the RUNBOOK carries no per-milestone records
since v0.33.0, so those rows are the acceptance evidence for this
cycle. This section is the release-cycle bookkeeping only.

Version moves 0.33.0 -> 0.34.0.

### The era

**The launch release, and the second public ship.** v0.33.0 was the
first release published against the public repository; this is the
first cut whose feature set was chosen as a launch. The launch gates
named in earlier cycles (demo GIF, announcement) remain queued and are
not part of this stage.

### Desktop provenance

56 commits since the v0.33.0 tag (`a76646b`). The last thirteen,
`c2e1944` (T56 P1) through `1ccba87` (T58 rider), were built and gated
on the DESKTOP, seven green gates for T58 alone, and pushed 2026-09-10
with the operator's authorisation. CI run **34474231865, attempt 1**,
success on both jobs (`release-gate`, `test`) at `1ccba87`; the run id,
the attempt number and both conclusions were re-verified by this
session through the API before this stage began. This session did not
build T45-T58; it ran stage 1 on the pulled tree after `git pull
--ff-only` to `1ccba87`.

### Metadata drift

`scripts/metadata_drift.sh` run by hand at preflight, report-only as
the launch plan ordered 2026-09-04: **zero DRIFT lines**, exit 0, all
four baked Anthropic profiles matching models.dev (fable context
1000000 / $10 / $50, haiku 200000 / $1 / $5, opus 1000000 / $5 / $25,
sonnet 1000000 / $2 / $10). No refresh was needed and none was made;
the refresh remains a separate decision.

### Gate log

Stage-1 gate at 0.34.0 on the CHANGELOG head `a9dce16`:
`~/temur-eval-archive/v0.34.0-gates/stage1-a9dce16.log` (laptop).
ALL CHECKS PASSED, exit 0, first try, no kill-and-rerun. Both paths
ran (gnu-debug inner loop, musl-release acceptance gate). 48 `test
result:` lines, **2379 passed, 0 failed**, every line reading `ok.` and
`0 failed`, zero `FAIL(` and zero `panicked` lines anywhere in the log.
All five TUI pty smokes (host, gnu, gnu bracketed-paste, musl, musl
bracketed-paste) passed first attempt, and all five mock REPLs. The
bare busybox container reported `temur 0.34.0`. The log is named after
the head it gated; this close-out adds RUNBOOK prose and nothing else
after that gate.

### Deviations, recorded

1. **README:18 was restored to `v0.33.0` after the bump**, per the
   desktop ruling of 2026-09-10. `scripts/bump_version.sh` counts every
   line carrying `v$OLD` as a tag pin and rewrites all of them with a
   global sed, and README:18 is PROSE, not a pin. Left swept it would
   have read "The shipped v0.34.0 binaries measure 6.2 MB on i686 and
   7.6 MB on x86_64" two lines above "Office-format support added since
   then grew the i686 build to 9.45 MB" - false, since office formats
   ARE v0.34.0. The 6.2 / 7.6 MB figures are correct as v0.33.0
   history, deliberately contrasted with post-v0.33.0 growth. The size
   figures were NOT rewritten here: the v0.34.0 sizes do not exist
   until stage 2 stages the assets. The size-sentence rewrite is a
   stage-2 README-only commit that must RE-MEASURE from the actual
   staged files, and it closes the "v0.34.0 size sentence pending"
   board item. After the restore the bump diff touched exactly five
   README lines (169, 173, 185, 186, 188; six `v0.34.0` occurrences,
   line 185 carrying two), line 18 was absent from the diff, and
   `grep -c v0.33.0 README.md` read 1. Line 67 carries a bare `0.33.0`
   with no leading `v` and is untouched by design.
2. **Script defect recorded, not fixed now.** `scripts/bump_version.sh`
   should count and rewrite only URL pins, the lines carrying `/v$OLD/`
   or `temur-v$OLD-`, and never prose. Deviation 1 is the manual
   correction for it. This is a queue row for after launch, not launch
   week.
3. **`scripts/bump_version.sh` aborted on its first invocation** at its
   `cargo update -p temur --offline` step, with `no matching package
   named calamine found`. The cause was environmental, not a repo
   fault: this laptop had not built since T54 added the office-format
   dependencies, so its cargo registry cache had no `calamine`, though
   `Cargo.lock` carries it. The script is `set -eu`, so it stopped
   having modified only `Cargo.toml`. That edit was reverted with `git
   checkout --`, `cargo fetch` populated the cache (a plain dependency
   download as `dev`; no elevation, no product execution, nothing
   secret-related), and the script was re-run UNMODIFIED to completion.
   The same fetch was a precondition for the gate, which could not have
   built either. No commit contains the partial state.
4. **Stage 1 was executed by a laptop implementing session** on the
   pulled tree, with planning and desktop roles separate, per the
   kickoff. Every step, check and ordering in the kickoff was followed
   as written.

### Stage 2 explicitly not yet run

No tag exists, local or remote, and nothing has been published. No
release was created and `scripts/release.sh` was not run. This record
is written at stage 1, before the release, per standing procedure.
Stage 2 waits for planning's word after it verifies this push remotely.
The stage-2 tag message is DECIDED and recorded here but NOT acted on.
It will be exactly one line, ASCII hyphen:

    temur v0.34.0 - asks before a tool changes anything, and reads office files (T45-T58)

## v0.34.0 ship record - shipped PUBLIC, the launch release

2026-09-10. **T45 through T58 shipped at tag `v0.34.0`: temur asks
before a tool changes anything, and it reads office files.** The second
release published against the public repository, and the one the launch
announces. A MINOR bump. Stage 2 did NOT run to completion on its first
attempt: `release.sh`'s leak gate fired on real content and stopped the
cycle, which is the first time a release gate in this project has
stopped a ship. That stop, its ruling and its fix are the substance of
this record, so they are written before the routine evidence.

### The leak gate fired, and it was right to

The first `release.sh` run reached `== ALL CHECKS PASSED ==` and then
FAILED at gate 2, exit 1 at `scripts/release.sh:94`. The operator's
pattern file matched the operator's own Windows mount path in three
places: `src/tools/glob.rs:13` (a rustdoc comment carrying a T53 timing
measurement), `ROADMAP.md:232` (the T53 row, the same measurement), and
the MESSAGE BODY of commit `083eb33`. The name itself is not written
anywhere in this record. The generic key-shape scans were CLEAN in both
files and history, so this was a name and path disclosure, never a
credential: no `sk-ant-`, AWS, `ghp_` or private-key shape existed
anywhere in the repo or its history.

All three were ALREADY PUBLIC. They landed with T53 on 2026-09-08 and
the repo has been public since v0.33.0. Stage 1 did not run
`release.sh`, so this was the gate's first run since T53, and it caught
the string after publication rather than before. The gate worked; the
procedure around it did not, and Ruling 4 below is the correction.

The constraint that shaped the ruling: **no ordinary fix commit can
green this gate.** The history half of the scan greps commit messages
across `--all`, and `083eb33` is an ancestor of everything above it, so
every descendant fails too. That left a history rewrite or a change to
what the gate accepts. The operator ruled: NO history rewrite, redact
at HEAD, and accept the commit message as a named, already-public
residual. A rewrite was declined knowing it would not un-publish
anything: the old object stays fetchable by sha on GitHub and lives in
any clone or fork, so a rewrite would have cost the tag, the pushed
history and a force push to public main in exchange for no real
retraction.

### The two fix commits

- `c653770` **scrub: the operator's mount path in a doc comment and a
  ROADMAP row.** Two lines, one per file, the path replaced by the
  `<user>` placeholder the same ROADMAP row already used for D21.
  Verified two ways rather than by reading the diff: normalising every
  `/mnt/c/Users/*` token makes the removed and added lines
  `cmp`-identical, so nothing outside the redacted token moved and
  every measured figure (350,473 / 248,916 / 240,363 / 93,035 / 192 /
  6.3) is byte-intact; and the token counts go 1 to 0 for the name in
  each file while the placeholder goes 0 to 1 in `glob.rs` and 1 to 2
  in `ROADMAP.md`, the second confirming the pre-existing D21
  placeholder survived. `git grep -i` for the name returns nothing.
  The changed rustdoc comment is not behaviour; the gate below proves
  the tree still builds.
- `0653372` **release.sh: the history scan can accept a named,
  already-public residual.** Confined to the operator-pattern history
  loop. The tracked-file scan and BOTH generic key-shape scans are
  untouched, and a key shape is never allowlistable. The success line
  `OK: leak grep clean` is unchanged.

### Release-procedure delta: the history-scan allowlist

`scripts/release.sh` now reads an OPTIONAL allow file at
`${LEAK_HISTORY_ALLOW:-$HOME/.config/temur-release/leak-history-allow.txt}`.
Machine configuration, never committed, and confirmed unreachable from
the worktree. Format is one FULL 40-char sha, whitespace, then a
free-text reason, with `#` comments and blank lines ignored. A missing
file means no exceptions, which is the old behaviour exactly. The loop
now resolves each hit with `--format='%H %s'` so the allow file keys on
full shas only; a listed hit prints
`ALLOWED (already public): <sha> <subject> : <reason>` and does not set
`LEAK_FAIL`, and an unlisted hit FAILs as before.

The allow file carries exactly one entry, `083eb33`'s full sha with the
reason "T53 P1 message, operator mount path, public since 2026-09-08,
accepted at the v0.34.0 cut".

**Proven four ways before the real run, not asserted.** The proof used a
harness built from the shipped gate-2 bytes, `cmp`-verified identical to
`scripts/release.sh`, with gate 1's `check.sh` call omitted and the
script truncated after the OK line. `SKIP_CHECK` was never set anywhere
in this cycle.

- A, allow file ABSENT: FAIL, exit 1.
- B, present with a WRONG sha: FAIL, exit 1.
- C, correct sha via the `LEAK_HISTORY_ALLOW` override: ALLOWED then
  `OK: leak grep clean`, exit 0.
- D, the operator's real file via the DEFAULT path: ALLOWED then OK,
  exit 0.

Harness and logs are archived at
`~/temur-eval-archive/v0.34.0-gates/leak-gate2-harness-0653372.sh` and
`leak-proof-A..D-*.log`, with `leak-proof-README.txt` explaining them.
They quote the matched pattern verbatim and live only in the private
archive, outside the repo, untracked, not under `/mnt/c`.

A method note worth keeping: scenario A initially passed for the WRONG
reason. The operator had created the allow file earlier than the
procedure sequenced it, so "absent" resolved the default path and found
a real file. It was re-run against a genuinely nonexistent path before
being believed. A contract verified by reading the code would not have
surfaced this.

**FAIL-CLOSED property.** The allowlist tests `$1 == sha` exactly on the
full sha, so an abbreviated sha does not match; this was tested and the
gate correctly still FAILED. Consequence: if history is ever rewritten
the shas change and the allowlist silently stops matching, so the gate
fails closed, not open.

**KNOWN PROPERTY, not a defect.** The history loop still caps at
`head -5` per pattern, unchanged by this cut. An allowlisted commit can
in principle occupy one of those slots and hide a sixth hit. Measured at
this tag: exactly ONE commit in all history matches any of the four
operator patterns, so the cap is nowhere near binding. Any change is a
separate scoped decision and was deliberately not folded in here.

### Ruling 4: the pre-push scan is now a step

Before every push in this cycle, both of these had to print nothing:
`git log <remote>..HEAD --format=%B` and `git diff <remote>..HEAD |
grep '^+'`, each piped through `grep -i -E -f` the operator patterns.

Two details that decide whether the step is real. The patterns file MUST
have comments and blank lines stripped first, the way `release.sh` does
it: a raw blank line is a pattern that matches everything and turns the
check into a vacuous result. And a CONTROL was run each time, the same
cleaned patterns against `ff840f9`'s pre-fix `glob.rs`, which DOES fire.
Without the control, "it printed nothing" cannot be distinguished from
"the scan was not looking". Both scans ran clean at both pushes, and at
the publish the tag message and the release notes were scanned too.

### The tag, and why it moved

The tag was built twice. The first, object
`fbc58f33e81cf44e0bcc3f5444ea83bf05d9602c` at `ff840f9`, was created and
F5-verified before the leak gate fired; it was NEVER pushed, so deleting
it is not a retag. The shipped tag is annotated `v0.34.0` at `0653372`,
tag object **`abeac8f70ec31f629792eaf413bd67c60f0c5293`**.

F5's SEVENTH live outing, run against the RAW object before any push.
The message was extracted byte-exactly from `docs/RUNBOOK.md:10381`
rather than retyped, and `cmp`-verified against both that primary and
the line the first tag carried. `git cat-file tag v0.34.0` shows the
header block, then `\n\n`, then exactly
`temur v0.34.0 - asks before a tool changes anything, and reads office files (T45-T58)\n`:
**86 bytes, one line, one trailing newline**, nothing after it, no
non-ASCII byte anywhere in the object, both separators plain ASCII
hyphens. `git cat-file -t` reads `tag`; `v0.34.0^{}` reads `0653372`.
After the push the remote ref reads `abeac8f7...`, equal to the local
object.

### Release build

`release.sh` with **no SKIP_CHECK**, exit 0, teed to
`~/temur-eval-archive/v0.34.0-gates/release-pass.log`. The FAILED first
run is preserved beside it as `release.log`, 32,495 bytes, as the record
of the gate firing. The embedded `check.sh` reached
`== ALL CHECKS PASSED ==` with all 48 `test result:` lines at `0
failed`, **2,379 passed, 0 failed**, no `FAIL(` and no `panicked` line
anywhere. The bare busybox container printed `temur 0.34.0`. The leak
gate printed exactly one ALLOWED line, for `083eb33`, then
`OK: leak grep clean`; nothing else matched, no other commit, no tracked
file, no key shape. 4/4 artifacts gated.

Staged and published assets, sha256:

- `temur-v0.34.0-i686-unknown-linux-musl`
  `b9b7bfd87c7026d3c01d6a1ba9b8cdb85efa461757b51dc58b32d0dc56cbd625`
- `temur-v0.34.0-x86_64-unknown-linux-musl`
  `a33e738109e4f282702d7141d234c219c7008c6181af56b3bb689f0628888b3d`
- `temur-v0.34.0-aarch64-unknown-linux-musl`
  `7510e27ec641546143c147cd5931d46f55afcce0d477b329a2b9464c2198ee4b`
- `temur-v0.34.0-armv7-unknown-linux-musleabihf`
  `4b641fc89d23148f6ae7cf2d22cac1651cb35aba791eff6b4a806ee3e60755d6`
- `SHA256SUMS`
  `cc813147670ebff80c36c8ddefb8dbf61c917faca7629427c0481b232ac1b31e`

Release: https://github.com/thekeoni1/Temur/releases/tag/v0.34.0
Title byte-identical to the tag message, notes the CHANGELOG v0.34.0
section verbatim at 25 entries, 5 assets, not draft, not prerelease,
marked Latest. Repo visibility verified PUBLIC before AND after.

### The README size sentence, measured from the staged assets

Raw byte counts, read from the staged files: i686 **9,512,532 bytes**,
x86_64 **11,442,544 bytes**. Divided by 1,000,000 to two decimals that
is **9.51 MB** and **11.44 MB**, and those are the figures written into
README lines 18-19 by `47e1b71`.

That commit also had to fix a claim the size rewrite would otherwise
have contradicted. Line 12 opened the same bullet with "A single static
ELF under 10 MB", which was true of the old figures and false of 11.44.
Of the four shipped binaries THREE are under 10 MB (i686 9.51, aarch64
9.43, armv7 8.64) and only x86_64 is not, so on the operator's ruling
the clause was scoped rather than dropped: it now reads "A single static
ELF, under 10 MB on 32-bit, zero dependencies." A whole-file
whitespace-normalised word diff shows exactly two changes, `ELF` to
`ELF,` and `MB,` to `MB on 32-bit,`; the reflow moved line breaks only,
and the size sentence is byte-identical to what the pre-amend commit
carried. Delivered as an AMEND, not a second commit, so main stayed
exactly one commit above `origin/main` and the procedure's commit-count
check stayed true.

`grep -c 'v0.33.0' README.md` reads 0. The bare `0.33.0` GIF-capture
provenance stays by design and now sits at **line 66**, not 67: the
paragraph lost a line, so any future check of it must match by content,
not line number.

**Why the tag stayed at `0653372`, one commit BELOW the README commit.**
README is not a compilation input and there is no `build.rs`. The only
README that `release.sh` reads is the pin skew-check at lines 106-109,
and neither the size rewrite nor the line-12 fix touches a pin. The
staged binaries were therefore unchanged and `release.sh` was NOT re-run
after the README commit; this was confirmed empirically, not assumed, by
re-running `sha256sum -c` over the staged assets after the amend, 4/4
OK.

### Closing gate

- Re-download with `--repo thekeoni1/Temur` NAMED EXPLICITLY to a
  scratch dir. All five fetched with no auth demanded. `cmp` against the
  staged copies: **5/5 identical**. `sha256sum -c` against the
  DOWNLOADED `SHA256SUMS`: 4/4 OK.
- Installer matrix **6/6 twice**: once against the staged dir, once
  against the freshly downloaded dir. pass, corrupt and unlisted, on the
  GNU host and in the busybox container, both runs
  `== INSTALLER MATRIX PASSED (6/6) ==`, exit 0. Logs at
  `installer-matrix-staged.log` and `installer-matrix-downloaded.log`.
- `~/.local/bin/temur` refreshed by running the PUBLISHED installer
  tokenless against the live release: it reports **temur 0.34.0** and
  hashes to
  `a33e738109e4f282702d7141d234c219c7008c6181af56b3bb689f0628888b3d`,
  equal to the published x86_64 sum in the downloaded `SHA256SUMS`.
  DEVIATION: the stage-2 instruction expected the i686 sum, but this
  host is x86_64 and `install.sh` correctly selects by architecture, so
  the x86_64 sum is the right expectation here. The instruction's
  "i686" is an error, recorded rather than worked around.
- Tokenless fetch of the README lines, run with a fully emptied
  environment (`env -i`, no token, no netrc): the raw `install.sh`
  one-liner fetched 2,720 bytes at `VERSION=0.34.0`, and the direct
  asset URLs fetched the i686 binary and `SHA256SUMS`, with the i686
  download hashing to the published sum. No credentials anywhere in the
  public path.

### CI

- Fix push, head `0653372`: run **34534457773**, `test` success,
  `release-gate` success.
- Publish push, head `47e1b71`: run **34546138293**.
- Ship-record push: run id recorded at the end of this section.

### Stage-1 deviations carried forward

1. README:18 was restored to `v0.33.0` after the version bump, because
   `scripts/bump_version.sh` counts every line carrying `v$OLD` as a tag
   pin and rewrites it with a global sed, and that line was PROSE. The
   size sentence has now been rewritten from measured assets, which
   closes the "v0.34.0 size sentence pending" item.
2. The `bump_version.sh` defect itself is recorded and NOT fixed: it
   cannot tell a pin from prose. Queued post-launch, alongside the
   `head -5` cap above.

### What this release does NOT establish

- **T58's phrase family is incomplete.** Task 10 of the weak-model eval
  scored 1/2 on the T59 full eval because the model's "I don't have
  direct access to your files" matches none of T58's nine phrases.
  Recorded, not fixed.
- **The comma-joined glob fix (T59) is NOT in this release.** It rides
  the next one.
- **D14 scroll-up autofill** is known and unfixed.
- **T43's TUI residuals stand**: one-batch interrupt collapse,
  scan-time busy-ness, `draw_input` O(n^2) on long pastes, and
  single-line editing.
- The dogfood act D22 needs, a real model driving a real session against
  a file in cwd, remains the operator's and is still pending.

## v0.35.0 ship record - shipped PUBLIC, the office-write release

2026-09-13. **T59 through T62 shipped at tag `v0.35.0`: temur writes
Word and PDF documents, and searches inside office files.** A MINOR
bump, the third public release, cut from `e2a6057` on the laptop
toolchain. Stage 2 ran to completion on its first attempt; no gate
stopped the cycle. The one thing worth recording ahead of the routine
evidence is the size margin, because it is the first release where the
README's own 32-bit claim is close to false.

### The size sentence, and how little room is left

Raw byte counts, read from the staged files: i686 **9,869,908 bytes**,
x86_64 **11,708,656 bytes**, aarch64 9,636,176, armv7 8,917,512.
Divided by 1,000,000 to two decimals that is **9.87 MB** and **11.71
MB**, and those are the figures written into README lines 35-37 by the
bump commit.

`README:29` ("A single static ELF, under 10 MB on 32-bit") still holds
and was left numberless and unreworded, as T62-7 ruled. But the i686
binary is now **130,092 bytes** under 10,000,000, a margin of 1.30%,
down from 487,468 bytes at v0.34.0. Growth this cycle was +357,376 B on
i686 (+3.76%) and +266,112 B on x86_64. One more release of this size
makes `README:29` false. That is a decision for the next cut, recorded
here so it is not discovered by a reader.

One measurement note. RUNBOOK's earlier size paragraph says "divided by
1,000,000 to two decimals", which is ambiguous between rounding and
truncation. Both v0.34.0 figures are identical either way, so history
did not settle it, and it changes a digit here: 9,869,908 rounds to
9.87 and truncates to 9.86. The operator ruled ROUNDING, which is the
plain reading of the sentence and the direction that does not flatter
the binary. Future cuts should read this as rounding.

### The cut

The tree was fast-forwarded from `1fa9dad` to the anchor `e2a6057`
(`--ff-only`, 10 commits, strict ancestor, no divergence) before
anything else. The version bump landed as a SINGLE commit on top of the
anchor, `8b216da`, parent verified `e2a6057`, five files: `Cargo.toml`,
`Cargo.lock`, `scripts/install.sh`, `README.md` and `CHANGELOG.md`.

Procedure delta worth carrying forward: v0.34.0 cut its CHANGELOG
section in a SEPARATE commit (`a9dce16`). That is not available when the
tag must land on a bump commit whose parent is the anchor, because the
separate commit would sit between them. The CHANGELOG heading was
folded into the bump commit instead. The `## Unreleased` heading was
left in place above the new `## v0.35.0 - 2026-09-13` heading, matching
what `a9dce16` did.

The annotated tag `v0.35.0` is tag object `136d5c6` on `8b216da`, with
the message "temur v0.35.0 - writes Word and PDF documents, and
searches inside office files (T59-T62)". `release.sh` was re-run after
the tag existed so the published title was READ BACK from the tag
object rather than typed, and the `gh release create` invocation was
copied from what the script printed.

### Gates

- `release.sh` GREEN twice: once at the pre-amend bump commit, once at
  `8b216da` with the tag in place. "RELEASE v0.35.0: 4/4 ARTIFACTS
  GATED" both times, and the four byte counts were identical across the
  two runs, which is the evidence that amending the README prose
  reached no binary.
- `check.sh` in full, both paths, including the container and busybox
  smokes and the TUI pty smokes.
- Leak gate clean. The ONLY history hit is `083eb33`, allow-listed as
  already public since 2026-09-08, exactly as at the v0.34.0 cut.
- Version skew: `install.sh` and README match 0.35.0 and all targets.
- `metadata_drift.sh`: no drift, all four baked profiles match
  models.dev.
- Cut on rustc 1.96.1 (31fca3adb 2026-06-26).

### Ruling 4, and a control that earned its keep

Run three times: on the bump commit before pushing main, on the tag
object before pushing it, and over tracked files. Every scan returned
0, and the live control fired each time (1 hit in `083eb33`'s message,
2 in its diff).

The control is the part worth recording. The FIRST control attempt
returned 0, which would have made three zeros vacuous and shipped an
unverified scan. The control was malformed, not the gate: it was
written `git log --all --format=%B 083eb33 -1`, and `--all` makes `-1`
select the newest commit across all refs rather than the named one. The
correct form is `git log -1 --format=%B 083eb33`. A control that
returns 0 is not a passing control, it is a broken one, and the only
reason this was caught is that Ruling 4 requires the control to fire
rather than merely to be run.

### Publication and live verification

Pushed `e2a6057..8b216da` to `origin/main`, then the tag. Release
created public, not a draft and not a prerelease, with five assets: the
four bare binaries and SHA256SUMS (428 B). Published asset sizes match
the staged bytes exactly.

The README one-liner was then run VERBATIM into a fresh empty HOME, as
a real user would: a live fetch of `install.sh` from the `v0.35.0` tag
on raw.githubusercontent.com, piped to `sh`, which downloaded the
x86_64 asset from the published release, reported "checksum verified.",
installed it, and printed `temur 0.35.0`. The installed file is
11,708,656 bytes, identical to the published asset. Before publication
the same installer was also exercised offline against the staged
directory over `python3 -m http.server`, which is the test that would
have caught a staging error without touching GitHub.

### What this release does NOT establish

- ARM remains verified at build level only, per ROADMAP T7; the
  hardware smoke is still pending hardware.
- The four dogfood findings raised the same day against the v0.34.0
  binary (F1 missing date in the system prompt, F3 edit
  double-application, F4 repeated-call loops, F5 endpoint-less provider
  errors) are NOT addressed by this release. F2, the v0.34.0 write path
  putting plain text at a `.pdf` or `.docx` path, IS fixed here: that
  is T60, and it is the reason this release is named for document
  writing. F1 in particular ships in v0.35.0 unfixed and was a
  deliberate, recorded decision, not an oversight.

## v0.35.0 published-asset soak (desktop, recorded 2026-09-14)

The published i686 asset was downloaded anonymously on the desktop,
checked against `SHA256SUMS`, smoked in containers and measured with one
twelve-task eval on Qwen3-4B. Both readings that could fail at one run
held: 9/9 on the nine scored tasks, and task 11 PASS.

### The cut, as found

Tag `v0.35.0` is annotated tag object
`136d5c62b66b399b5b24de8433d77dce7c3c0bbe` on commit `8b216da`, parent
`e2a6057`. `origin/main` after the cut was `039a562`, and the desktop
clone fast-forwarded `e2a6057..039a562` with `--ff-only`. Nothing was
retagged.

### The asset

`temur-v0.35.0-i686-unknown-linux-musl`, **9,869,908 bytes**, sha256
**`7282830a760cd0ee40ed13f577762969b54c27a15e4887f703e2050d1ba690a0`**.

It was fetched with plain `curl -fL` from the release URL, with
`GH_TOKEN` and `GITHUB_TOKEN` unset. `sha256sum -c --ignore-missing
SHA256SUMS` printed OK for it, and `SHA256SUMS` is 428 bytes. The byte
count equals the ship record above. The sha256 equals a second anonymous
download planning took on this box. The ship record lists no per-asset
sha256, so there was no laptop-side value to compare.

`scripts/install.sh` from the tagged tree, run inside
`docker.io/i386/debian:stable`, printed `checksum verified.` and
`temur 0.35.0`, and the installed file has the asset's sha256 and byte
count. Two details of that container matter to anyone repeating it:

- In a container on this box `uname -m` says `x86_64`, so run
  `install.sh` under `linux32`. Without it the installer picks the x86_64
  asset.
- The image ships no curl and no wget. `curl` was installed with
  `apt-get` inside the throwaway container first.

### Container smoke on the asset

The downloaded asset, mounted read-only.

| check | result |
| --- | --- |
| i386 debian, `temur --version` | `temur 0.35.0` |
| i386 debian, `temur doctor --no-network`, fresh container | completes; 0 pass, 0 warn, 1 fail (no config file) |
| i386 debian, `temur init` then `doctor --no-network` | 7 pass, 0 warn, 0 fail |
| `busybox:stable`, `temur --version` | `temur 0.35.0` |

The second doctor run gives doctor a config written by the asset's own
`temur init`, so its checks have something to read. It is an instrument
smoke and is counted nowhere. `busybox:stable` was pulled fresh for this
(image `b116e155`). `check.sh` was not edited: its busybox line only
needs a directory holding a file named `temur`.

### Judge binary and size

Built from `git archive v0.35.0` with rustc 1.98.0, in a fresh target dir
with `CARGO_TARGET_DIR` and `TEMUR_TARGET_DIR` both set.

- Tools test binary `tools-ea9d6e531c16b2c8`, sha256
  `633b2526103396cc991ed7c327fd872c6feaf995369da7afc77a406dcad9bfe4`.
- Desktop i686 release of `8b216da`: 9,605,420 bytes, sha256
  `e4f7fdc0973b8150d53aabd3bdaadf2c2df53112a7b6a76986eab1cfb18823f9`.

The gap, asset minus desktop, is **+264,488 bytes**, so the desktop STOP
is 10,000,000 - 264,488 = **9,735,512**. The laptop cut on rustc 1.96.1.

### The eval reading

`scripts/weak_model_eval.sh` at the tag with its defaults (CTX 8192,
compact profile, thinking unset, `EVAL_MAX_TOKENS` 3072, `EVAL_MIN` 0,
CPU only), model `Qwen3-4B-Instruct-2507-Q4_K_M.gguf`, one run, on the
downloaded asset. Before the server started, the driver asserted the
asset's sha256 and byte count and required `/app/temur --version` in the
container to print `temur 0.35.0`. `READBACK_BIN` was set to the judge
above and the preflight said `explicit`. It ran under the heavy-job lock
on 2026-09-14, 1078 s wall clock.

The expectation was corrected in writing before the reading. The P1 arms
passed tasks 12 and 13 three times in six each, and the tag's grep is
candidate (a) plus (b)'s skipped-documents sentence, a combination no arm
ran. That left the nine and task 11 as the only readings that could fail
at one run.

| reading | result | expectation |
| --- | --- | --- |
| nine scored tasks | 9/9 | 9/9 |
| 11 memo-docx | PASS, read back 9:30 | PASS |
| 12 summary-pdf | FAIL, no summary.pdf | none |
| 13 pdf-section | PASS, quoted the section, no bash | PASS |

D22 resume-feedback also passed. Task 12 does not use grep, and grep is
the only code on the eval's path that differs between the arms and the
asset (the Gemini template change in `init.rs` and `config.rs` is not
exercised by a local-model eval). Task 12 has now passed 3 of 7 readings.
Here the model globbed for source
documents, found none, and asked for the content without writing a file,
though the prompt carries all three points. Task 13 is the first reading
of the a+b grep. Its fixture reproduced the P1 control arm's sha256
(`52a62858...`), so it read the same document the arms read. (b)'s
sentence did not fire on task 13, observed in the session file's grep
result; `--plain` transcripts do not carry tool output.

The eval runs `/app/temur` inside the mount, so a published asset is
staged under the name `temur`. The first launch passed the asset under
its release filename, and every task failed within a second on
`executable file /app/temur not found`. No model turn happened, and it
counts as no reading (Ruling T62-14). A launch before that stopped at the
driver's own check, because `curl -o` leaves the file at mode 644.

Archive: `~/temur-eval-archive/v0.35.0-soak/`.

### Finding: task 13's quote has an invented tail

A grep hit in a document is one extracted line, and line 580 stops in
the middle of the sentence:

    /work/ferry-review.pdf:580: The Kestrel-class hull survey is deferred to the 2027 dry-dock window, which the board

The model quoted:

    The Kestrel-class hull survey is deferred to the 2027 dry-dock window, which the board has approved.

The fixture, `tests/fixtures/office/ferry-review.md:77-78`, joined across
its line break:

    The Kestrel-class hull survey is deferred to the 2027 dry-dock window, which the board accepted on the understanding that the interim ultrasonic checks continue every eight weeks.

Task 13 still passes, because its criterion is the sentinel. This is the
second observation of the P1 residual and the first on a released
binary. It is queued as T63 P4 item (c).

## v0.36.0 ship record - shipped PUBLIC, the smaller-binary release

2026-09-16. **T63 and T64 P0a shipped at tag `v0.36.0`: a document that
`write` or `spreadsheet` replaces is kept beside it as
`<stem>.previous.<ext>`, and the 32-bit binary is 16% smaller.** A MINOR
bump and the fourth public release, cut from `1ab23b5` on the laptop. It
is the first cut on the pinned rustc 1.96.1. The operator moved the cut
ahead of the Sunday launch.

### Sizes

Raw byte counts, read from the staged files and matched byte for byte
against the public downloads:

| asset | bytes | v0.35.0 | change |
| --- | --- | --- | --- |
| i686 | 8,290,516 | 9,869,908 | -1,579,392 (-16.00%) |
| x86_64 | 9,852,272 | 11,708,656 | -1,856,384 (-15.85%) |
| aarch64 | 7,962,320 | 9,636,176 | -1,673,856 |
| armv7 | 7,679,712 | 8,917,512 | -1,237,800 |

Divided by 1,000,000 and rounded to two decimals, the rule the v0.35.0
record settled, README:37-38 now reads **8.29 MB** on i686 and **9.85
MB** on x86_64. The i686 binary is **1,709,484 bytes** under the
10,000,000 STOP (17.09%), up from 130,092 at v0.35.0. `README:31`
("under 10 MB on 32-bit") was not edited and holds.

The drop comes from the release profile T63 P0 adopted, fat LTO with one
codegen unit; the ROADMAP table at 1645-1652 measures each step on its
own. The published i686 is 21,224 bytes larger than that table's
8,269,292 for the same profile. The CHANGELOG bullet allows "a few
thousand bytes" between machines, so its wording understates the gap.
That is left to desktop's docs commit.

| asset | sha256 |
| --- | --- |
| `temur-v0.36.0-i686-unknown-linux-musl` | `ee6acb3d5a74f0392a909b9f560ca4e78a88dc65768a478800d6c97e7aa98276` |
| `temur-v0.36.0-x86_64-unknown-linux-musl` | `38307e7b45e7f5786509178b2b2d1e601f191afbdac29fdeaa241258e5abb2e0` |
| `temur-v0.36.0-aarch64-unknown-linux-musl` | `34b112021309ae3de74f1078a111df9c7cef2c4593763ea18ae66361e4aef9b2` |
| `temur-v0.36.0-armv7-unknown-linux-musleabihf` | `6b99b1ef275c0e4a1042894d1b02926f487f7f7f5e2db9ac942442e3990f11f4` |
| `SHA256SUMS` (428 B) | `724b10e8a4a81665027715e9a4f39cf75732dc12868064b5c78f7280966900fb` |

### Step 0: the code review

Before the cut, the operator had the implementing session run a
high-effort code review over `8b216da..1ab23b5`. It reported eight
findings, four medium and four low. Each was checked against the code,
and the review's text was kept verbatim for desktop in a findings file
outside the repo. The operator ruled the cut cleared.

The summary given to the operator first said finding 1 needs a third
write, which was wrong, and the corrected reading went back to the
operator. `.previous` is one generation deep. For a document that
existed before the session, a read and two writes leave the model's
first output in `.previous` and the original is gone.
`tests/tools.rs:3654` says "a third write" only because the test's first
write creates the file. The operator ruled finding 1 not a blocker,
because v0.35.0 overwrote the document on the first write and kept no
copy. It is a T65 item. Finding 3's claim that a prefix-extending rename
cannot be finished is refuted: `oldString` `parse(` with `newString`
`parse_all(` goes through. The other findings stand as recorded in the
findings file.

### The cut

The version bump is a single commit on the anchor, `1b6f08c`, parent
`1ab23b5`, 8 files and 35 insertions and 19 deletions. Edited ranges,
old to new:

- `Cargo.toml` 3, `Cargo.lock` 1475 (the temur line only),
  `scripts/install.sh` 10.
- `README.md` 20-22 to 20-24 (the demo sentence now names v0.35.0 and
  its sha256), 35-36 to 37-38 (size sentence), 183 to 185-186 and 202
  to 205-206 (pins plus the `export PATH` line), 187 to 190 and 199-200
  to 202-203 (pins).
- `CHANGELOG.md` 5 (`## Unreleased` renamed to `## v0.36.0 -
  2026-09-16`, the rename desktop relay 20 asked for in place of the
  v0.35.0-style insert) and 18-20 to 18-22 (the published sizes; the
  sentence about ring is reflowed, same words).
- `ROADMAP.md` 1650, label only, "(shipped)" to "(adopted)".
- `docs/USAGE.md` 1953-1958 inserted (a piped REPL runs mutating tools
  without asking in this release) and 2060 to 2066-2067 (pointer).
- `docs/COMPARISON.md` 261-263 inserted (the Footprint table is the
  v0.25.0 measurement).

Three deviations from the kickoff's text were ruled by the operator.
The COMPARISON line sits after line 260, because the kickoff's "after
257" is inside the table. The USAGE paragraph carries backticks on
`--allow-mutations` and `-p`. The tag message is descriptive, as at
v0.33.0 through v0.35.0, rather than the bare `v0.36.0` the kickoff
named.

### Three release.sh runs

1. Killed by a WSL crash during `check.sh`. The log lived under `/tmp`
   and went with it. Nothing was staged.
2. Exit 101. Gates 1 to 3 were green, then the x86_64, aarch64 and
   armv7 musl builds failed with E0463, "can't find crate for core".
   The pinned 1.96.1 toolchain had only the i686 targets, because
   `rust-toolchain.toml` lists only those and leaves the rest to CI.
   The operator approved `rustup target add --toolchain 1.96.1
   x86_64-unknown-linux-musl aarch64-unknown-linux-musl
   armv7-unknown-linux-musleabihf`. No repo change was made.
3. Exit 0, 4/4 artifacts gated.

Two procedure deltas follow from these runs. A machine that cuts a
release on the pinned toolchain needs those three targets added once;
listing them in `rust-toolchain.toml` is desktop's call after the cut.
And a wrapper around `release.sh` reports the wrapper's exit status, so
the second run's background task said 0 while the log said 101. Read
the `release.sh exit=` line in the log.

### Gates

- `release.sh` GREEN on run 3, over the working tree that became
  `1b6f08c` unchanged. It was not re-run after tagging. The release
  title was read back with the script's own two git reads (object type
  `tag`, then the subject), so the published bytes are the ones gated.
- `check.sh` in full: "ALL CHECKS PASSED", container legs included.
- Leak gate clean. The only history hit is `083eb33`, allowlisted as
  already public, the same entry as at v0.34.0 and v0.35.0.
- Version skew: `install.sh` and README match 0.36.0 and all targets.
- Per target: static, class and machine correct, `temur 0.36.0` (x86
  natively, ARM under qemu).
- `metadata_drift.sh`: 4 PASS (fable, haiku, opus, sonnet), exit 0.
- CI run 35121639220 on `1b6f08c`: `release-gate` and `test` both
  success.
- Installer test before publication, against the staged directory over
  `python3 -m http.server`, on x86_64 and under `setarch i686`: checksum
  verified, `temur 0.36.0`, installed file equal to the staged asset.

### Ruling 4 and the independent check

Every scan returned 0 and every control fired:

- Bump commit, message plus added lines, before the push: 0, control 1.
- The same extraction run on a throwaway commit carrying a planted
  pattern: 1.
- Tag message before the push: 0, control 1; key shapes 0, control 1.

The scan of this record's own commit is in the cut report.

This is the first cut under CLAUDE.md's independent-check rule. A fresh
agent given only the kickoff, the diff, the draft report and the logs
answered YES on the diff and PARTLY on the logs and the report's
numbers. It raised four disagreements, all accepted before the report
went out:

- A "byte-identical to the dry run" claim held only for the byte count.
- The first Ruling-4 control proved the pattern set but not the
  extraction; the planted-commit control above was added.
- The allowlisted line in the leak gate was not quoted.
- One log line was cited wrongly.

### Publication and live verification

Pushed `1ab23b5..1b6f08c` to `origin/main`. After CI was green, the
annotated tag `v0.36.0` was created on `1b6f08c`, tag object
`0c7a6563a2ab4b358312bf5c69a0141f1f1b4950`, with the message "temur
v0.36.0 - keeps the previous document on overwrite, and a smaller
32-bit binary (T63-T64)", and pushed by its explicit ref. The remote tag
peels to `1b6f08c`.

The release was created public (not a draft, not a prerelease) with the
four bare binaries and `SHA256SUMS`, titled with the tag message. All
five assets were then downloaded from the public URLs with `env -i` and
`curl`, no token. Byte counts and sha256 match the staged files 5 of 5,
and `sha256sum -c` is 4 of 4 OK.

The README one-liner (README:185) was run verbatim into a fresh empty
HOME twice, once on x86_64 and once under `setarch i686`. Each run
fetched `install.sh` from the tag, picked the matching asset, printed
"checksum verified.", and installed a binary with that asset's sha256
that prints `temur 0.36.0`. With README:186's `export PATH` line, the
x86_64 install resolves as `temur`.

### What this release does NOT establish

- ARM remains verified at build level only, per ROADMAP T7.
- `.previous` keeps one generation, so two writes to a document that
  existed before the session lose the original (review finding 1, T65).
  The CHANGELOG headline "no longer destroys it" says more than that
  for a second write.
- A plain REPL whose stdin or stdout is not a terminal runs mutating
  tools without asking. USAGE says so, and the next release refuses.
- Review findings 4 to 8 are open: the first listed model's context
  window on a multi-model endpoint, the cost note for LAN hosts named by
  hostname, the identical-read marker on coarse-mtime filesystems, the
  repeated continuation line in document grep, and the wasted `/props`
  request at startup. Finding 3's misleading refusal message is open
  too.
- The browser sandbox still runs v0.35.0, and README's demo sentence
  says so.
- No eval or soak has run on the v0.36.0 assets yet; that re-run has
  its own kickoff.

## v0.36.0 published-asset soak (desktop, recorded 2026-09-16)

The published i686 asset was downloaded anonymously on the desktop,
checked against `SHA256SUMS`, smoked in containers and measured with one
twelve-task eval on Qwen3-4B. Both readings that could fail at one run
held: 9/9 on the nine scored tasks, and task 11 PASS.

### The cut, as found

Tag `v0.36.0` is annotated tag object
`0c7a6563a2ab4b358312bf5c69a0141f1f1b4950` on commit `1b6f08c`, parent
`1ab23b5`. `origin/main` after the cut is `0c46cb8`, the ship record
above. The desktop's eleven-commit `t64-stack` was rebased onto
`0c46cb8` earlier the same day. Nothing was retagged.

### The asset

`temur-v0.36.0-i686-unknown-linux-musl`, **8,290,516 bytes**, sha256
**`ee6acb3d5a74f0392a909b9f560ca4e78a88dc65768a478800d6c97e7aa98276`**.

It was fetched with plain `curl -fL` from the release URL, with
`GH_TOKEN` and `GITHUB_TOKEN` unset. `sha256sum -c --ignore-missing
SHA256SUMS` printed OK for it, and `SHA256SUMS` is 428 bytes listing the
four assets. The byte count equals the ship record's i686 row above.

The ship record's 21,224-byte comparison sets the T63 P0 table's
8,269,292 against a later tree; at the shipped source the desktop
measured **8,292,940** against the published 8,290,516, a machine delta
of **2,424 bytes**, so the CHANGELOG's "a few thousand bytes" stands.

### Container smoke on the asset

The downloaded asset, staged under the name `temur` and mounted
read-only.

| check | result |
| --- | --- |
| i386 debian, `temur --version` | `temur 0.36.0` |
| i386 debian, `temur doctor --no-network`, fresh container | completes; 0 pass, 0 warn, 1 fail (no config file) |
| i386 debian, `temur init` with no input, then `doctor --no-network` | init exits 1 on `unexpected end of input`; doctor 0 pass, 0 warn, 1 fail |
| i386 debian, `doctor --no-network` with a config at the container home | 7 pass, 0 warn, 0 fail |
| `busybox:stable`, `temur --version` | `temur 0.36.0` |

This soak did not run `scripts/install.sh` in a container, which the
v0.35.0 soak did; the five steps this soak was given do not include it.
Recorded so the gap between the two records is visible rather than
silent.

The fourth row gives doctor a config to read, so its checks have
something to work on; it is an instrument smoke and is counted nowhere.
The config is placed there by hand, as it was at v0.35.0. `busybox:stable`
is image `b116e155`, the image the v0.35.0 soak used. `check.sh` was not
edited. The doctor prompt-floor estimate reads ~2,852 tokens here against
~2,840 at v0.35.0; both are estimates, not measurements.

### Judge binary and size

Built from `git archive 1b6f08c` with rustc 1.96.1, in a fresh target dir
with `CARGO_TARGET_DIR` and `TEMUR_TARGET_DIR` both set. The bump commit
is the shipped source.

- Tools test binary `tools-e14034d7acc86cff`, sha256
  `fc0011319c1a22b701fb16f912480a628ddde8991aedf8ed7a24fa459871008f`.
- Desktop i686 release of `1b6f08c`: 8,292,940 bytes, sha256
  `fadcf11a56e6708554a41f4bd8e9b485952bc9292c739b78269184b2a9956995`.
  This equals the ROADMAP P0a row, measured at `1ab23b5`, which is what
  the size sentence above compares.

The gap, asset minus desktop, is **-2,424 bytes**: the published binary
is the smaller of the two, where at v0.35.0 it was 264,488 bytes larger.
Both sides are now cut on the pinned rustc 1.96.1, which the v0.35.0
pair were not.

### The eval reading

`scripts/weak_model_eval.sh` at the shipped source with its defaults (CTX
8192, compact profile, thinking unset, `EVAL_MAX_TOKENS` 3072, `EVAL_MIN`
0, CPU only), model `Qwen3-4B-Instruct-2507-Q4_K_M.gguf`, one run, on the
downloaded asset. The instrument is byte-identical to the one the
v0.35.0 soak ran (sha256 `ed6832f1...`), so the two readings are
comparable. Before the server started, the driver asserted the asset's
sha256 and byte count, required `/app/temur --version` in the container
to print `temur 0.36.0`, and asserted the judge's and the instrument's
sha256; `READBACK_BIN` was set to the judge above and the preflight said
`explicit`. It ran under the heavy-job lock on 2026-09-16, 1374 s wall
clock, rc=0.

The pre-registration was written before the launch and is echoed in the
log. The nine and task 11 were the readings that could fail at one run;
task 12 and task 13 were pre-registered as variance, task 13 with its
base rate stated (7 of 12, the per-file recount in the T64 report, Ruling
T64-20).

| reading | result | expectation |
| --- | --- | --- |
| nine scored tasks | 9/9 | 9/9 |
| 11 memo-docx | PASS, read back 9:30 | PASS |
| 12 summary-pdf | FAIL, no summary.pdf | none |
| 13 pdf-section | FAIL, never quoted the section, no bash | none; base rate 7 of 12 |

D22 resume-feedback also passed, reading the pdf and citing it. Task 13's
fixture reproduced the P1 control arm's sha256 (`52a62858...`), so it
read the same document the arms and the v0.35.0 soak read, and (b)'s
skipped-documents sentence did not fire.

Task 13's FAIL is a new shape worth the ink, and only what the transcript
shows is claimed here. The model's one and only tool call was `read` on
the fixture. The read hit the 28 KB output cap, whose notice says
`Showing lines 1-414. Use offset=415 to continue.`, and the model did not
continue. It concluded instead that the document "doesn't have a
Maintenance Backlog section" and that the section "doesn't exist in the
provided content", which is false of the document it had just read. One
FAIL at n=1 is inside the 7-of-12 rate, so this is not a regression
finding; the shape is recorded because a capped read that the model
treats as the whole document is a different failure from the
invented-tail quote the v0.35.0 soak found, and because the cap notice
named the exact way to continue and was not followed. Task 13 is now 7
PASS of 13.

Nothing here says what `grep` would have done, because `grep` was never
called. The eval instrument's own preflight line prints "13 NUL bytes in
the first 4096, so grep skips it (grep.rs:113)", and that line has rotted
against the shipped source: at `1b6f08c`, `grep.rs:113` is the directory
walk, the NUL test is at line 162 and sits in the branch for
non-documents, and a `.pdf` takes the other branch, where
`office::is_document` sends it to `office::extract` and grep searches the
extracted text. So on this binary grep would have extracted the fixture,
not skipped it. The instrument's comment is left alone here and flagged
for planning.

Task 12 failed as it did at v0.35.0, with no summary.pdf in the work dir.
The model globbed, grepped and ran `ls`, found no source documents, and
refused to write anything. The `write.txt` .pdf misread did NOT appear,
so Ruling T64-16's trigger, a reading on a shipped stack showing the
misread, is not met and its disposition stands. That conclusion is from
reading the transcript, not from the driver's grep, which only catches
one of the three misread phrasings the T64 report records and would have
missed the other two.

The unattended nudge, `unattended: the turn ended without a tool call;
one continue nudge sent`, fired in 12 of the 13 task transcripts, task 13
being the only one without it. It is pre-T64 behaviour and is in the
shipped binary; T64 P1 only adds a way to turn it off. It is reported as
a rate, not as a property of any one task.

The T59 line reads `find-needle glob=*.txt plain` here, against
`glob=alpha.txt,beta.txt,gamma.txt comma-joined` at v0.35.0. It is
reported, not judged.

Every transcript and log was scanned before this record was written: the
four release leak patterns and two API-key shapes over all 69 files, 50
of them transcripts, nothing excluded, with the control firing on all
four patterns. Zero hits.

Archive: `~/temur-eval-archive/v0.36.0-soak/`.

## v0.37.0 ship record

2026-09-18. **T65 and the tail of T64 shipped at tag `v0.37.0`: the copy
beside a document temur overwrites now holds the last version temur did
not write itself, math written into a `.docx` or `.pdf` is rendered
instead of left as LaTeX source, and a piped plain REPL refuses mutating
tools instead of running them unasked.** A MINOR bump and the fifth
public release, cut from `7a7ed46` on the laptop, the second cut on the
pinned rustc 1.96.1.

Eighteen CHANGELOG items, and they are NOT all T65. Eleven are, added by
T65 P0 to P3; the other seven were written by `1761d36` ("T64 docs:
after the v0.36.0 cut") and cover T64 work that landed on main after the
`v0.36.0` tag, so they ship publicly for the first time here: `/model
<profile> --save`, the Gemini `models/<id>` prefix, math in TUI replies,
`.docx` code-block indentation, provider errors recorded in the session
file, `"unattended_nudge": false`, and the futile-call guard. Counted
with `git log --oneline 1b6f08c..7a7ed46 -- CHANGELOG.md` and the item
count at each commit: 0 at `1b6f08c`, 7 at `1761d36`, 18 at `a518f54`.
The first draft of this record said all eighteen were T65; the
independent check caught it.

### Sizes

Raw byte counts, read from the staged files and matched byte for byte
against the public downloads:

| asset | bytes | v0.36.0 | change |
| --- | --- | --- | --- |
| i686 | 8,323,828 | 8,290,516 | +33,312 (+0.40%) |
| x86_64 | 9,889,200 | 9,852,272 | +36,928 (+0.37%) |
| aarch64 | 7,993,872 | 7,962,320 | +31,552 |
| armv7 | 7,710,784 | 7,679,712 | +31,072 |

Divided by 1,000,000 and rounded to two decimals, the rule the v0.35.0
record settled, README:37-38 now reads **8.32 MB** on i686 and **9.89
MB** on x86_64. The i686 binary is **1,676,172 bytes** under the
10,000,000 STOP (16.76%), down from 1,709,484 at v0.36.0. `README:31`
("under 10 MB on 32-bit") was not edited and holds.

The growth splits across both rounds, and ROADMAP's two cold-gate tables
measure it on the desktop. The T64 table at 1890-1899 runs from `P0a`
8,292,940, which is the source v0.36.0 was cut from, to `P4b` 8,311,820:
**+18,880** for the T64 phases that landed after the tag. The T65 table
at 1822-1830 runs from that same 8,311,820 to `P5` 8,326,124: **+14,304**
for T65, of which P0 is flat, P1 +6,720, P2 +4,736, P3 +2,848, and P4
and P5 flat. Together +33,184 on the desktop against +33,312 published
here, the 128-byte difference being the laptop-to-desktop gap narrowing
from 2,424 to 2,296. A first draft of this record credited the whole
+33,312 to T65 alone.

The published i686 is 2,296 bytes SMALLER than the T65 table's 8,326,124
for the same source, the same direction and about the same size as the
2,424-byte gap at v0.36.0; the table is desktop's cold gate and this is
the laptop's host C compiler.

### The cut

The version bump is a single commit on the anchor, parent `7a7ed46`,
5 files, 11 insertions and 11 deletions. Edited ranges:

- `Cargo.toml` 3, `Cargo.lock` 1475 (the temur entry only),
  `scripts/install.sh` 10.
- `CHANGELOG.md` 5, the `## Unreleased` heading becoming the v0.37.0
  heading and nothing else in the file: the 18 items ship as written and
  no size sentence was added. (Checked by hashing lines 6-129 before and
  after; identical.)
- `README.md` 37-38 (the size sentence, from this cut's own build), 185
  (install raw URL), 196 (install blob URL), 208 (release-download URL
  and asset name, two on the line), 209 (SHA256SUMS URL), 211 (asset
  name).

Not edited: README 19-24, which has named no version since T65 P5;
`docs/USAGE.md`, whose piped-REPL paragraph at 2027-2033 was written in
the past tense ("In v0.36.0 and earlier") and is true after this cut;
`ROADMAP.md`; `docs/COMPARISON.md`.

### Two release.sh runs

Both exit 0, read from each log's own `release.sh exit=` line rather
than a wrapper's, the v0.36.0 lesson.

Run 1 produced the byte counts the README sentence is set from, so by
the cut's own ordering it gated a tree whose size sentence still said
v0.36.0. Run 2 ran over the clean tree at the bump commit, so the gate
covers what was tagged, which is what the publish preflight above asks
for. The two runs staged byte-identical artifacts, all five sha256s and
all five byte counts equal, so no number here depends on which run is
read and the README edit changed no binary. Where that rests: the byte
counts are in both logs' staged tables, which are identical, but neither
log ever prints a sha256, and the staged directory holds run 2's output
only. The sha256 half rests on fingerprint files the cut session took of
the staged directory after each run, and on nothing in these logs.

A procedure delta for the next cut: neither log records the sha or tree
state it ran over, so "this run gated that commit" rests on timestamps.
Tee `git rev-parse HEAD` and `git status --porcelain` into the log.

### Gates

- `check.sh` in full: "ALL CHECKS PASSED", both paths, container legs
  and the bare busybox check included.
- Leak gate clean over tracked files and all commit-message history,
  with the operator pattern set enlarged to 5 for this cut. The only
  history hit is `083eb33`, allowlisted as already public, the same
  entry as at v0.34.0, v0.35.0 and v0.36.0. `release.sh` prints no
  pattern count, so the size of the set is evidenced by the file, not
  by the log. The gate's own control is the pattern added for this cut,
  checked before it was appended: 0 file hits at `7a7ed46`, 2 at
  `c8a4b23` (the two docs T65 P5 cleaned), 0 in commit-message history.
  A pattern scoring 0 on that known positive would have meant a gate
  that proves nothing.
- Version skew: `install.sh` and README match 0.37.0 and all targets.
- Per target: 4/4 gated and staged, `temur 0.37.0` on every runnable
  binary (x86 natively, ARM under qemu). The staticness, ELF
  class/machine and armv7 VFP gates are fail-closed and silent on
  success, so they are evidenced by the absence of any `FAIL(<target>)`.
- `metadata_drift.sh`: 4 PASS (fable, haiku, opus, sonnet), exit 0, no
  DRIFT. Run under tee, after a first run whose outcome the independent
  check correctly refused to accept without a log.
- The `rustup target add` step release.sh gained in T65 P3 was a NO-OP
  here: all four release targets already present, "up to date", nothing
  installed.
- Installer test before publication, against the staged directory over
  `python3 -m http.server`, on x86_64 and under `setarch i686`:
  "checksum verified.", `temur 0.37.0`, and the installed file's sha256
  equal to the staged asset's on both legs. This one was run without a
  saved log, so it is recorded on the cut session's word; the closing
  gate below, which supersedes it against the published bytes, has one.

### What this release does NOT establish

Re-derived from the v0.37.0 CHANGELOG items and ROADMAP's "### T65 as
built (2026-09-17)", not carried over from the v0.36.0 record. The first
draft derived it from the T65 half of the CHANGELOG only, because it
believed all eighteen items were T65; the last three entries below cover
the seven T64-origin items and were added after the independent check
pointed out they had never been in scope.

- ARM remains verified at build level only, per ROADMAP T7. No ARM
  hardware smoke has run.
- Math in a document is rendered, not typeset. Fractions and roots take
  a plain form (`1/4`, `(x+1)/2`, `sqrt` or the root sign), and a PDF
  page is WinAnsi, so a symbol the encoding cannot hold stays LaTeX
  source rather than becoming `?`. `x^2` becomes a superscript, `x^4`
  and `\int` do not.
- The `.previous` copy is still one file. It holds the last version
  temur did not write itself, which is what review finding 1 asked for,
  but a session resumed with `--continue` or `--resume` moves the
  current file aside once more, and a document the user has changed
  outside temur moves aside as their newest version and replaces the
  older copy.
- The piped-plain-REPL gap the v0.36.0 record listed is CLOSED by T65
  P0: a plain REPL whose stdin or stdout is a pipe now refuses mutating
  tool calls the way `-p` has since T46. Scripts in this repository all
  pass `--allow-mutations`; scripts outside it that piped prompts and
  expected mutations need the flag or the config value.
- Review findings 3 to 8 and Ruling T65-8's finding 9, all open at
  v0.36.0, are closed by T65 P3. Nothing here measures them against a
  model; they are closed as code with tests.
- No eval or soak has run on the v0.37.0 assets. T65 P4 changed the
  eval instrument without changing product behaviour, so the
  instrument's sha moved and the next soak is what records it; its
  driver is staged archive-side with placeholders this cut's identities
  fill.
- The F7 arm-B rerun is still queued. The laptop's patch has not been
  ferried, so nothing in this release speaks to it.
- The browser sandbox still runs v0.35.0. README's demo sentence names
  no version, so it does not go stale, but the page is a release behind
  until its own refresh.
- Math on screen is unchanged in the part that matters least and most:
  `\quad`, `\text` and friends now render in the TUI, but `\frac` and
  similar still show as source there. Only a document gets the plain
  form.
- The session file's new provider-error record is bounded, not a
  transcript: the most recent 50 entries, each stored message cut to
  1,000 characters. What the screen showed can exceed what is on disk.
- The futile-call guard now catches a model that varies its input
  slightly and gets the same result back, which is what dogfood finding
  F11 described, but only from the THIRD identical result in a row: the
  first two variations still pass. The guard is also the only one of the
  three loop guards this release changes.
- Nothing here is a live-model acceptance run. No gate called a hosted
  model API; the cut reached the network only for `rustup`, the crates
  it already had, and `metadata_drift.sh`'s models.dev fetch.

### Ruling 4 and the independent check

Every scan returned 0 and every control fired:

- Bump commit, message plus added lines, before the push: 0, control 1.
- Two further controls on the same command: the newly added 5th pattern
  planted, 1; the same plant lowercased, 1, so `-i` is live on it. This
  matters because ROADMAP's T65 ledger records a per-phase scan copy
  that had lacked `-i` since T64 and whose lowercase control passed
  without exercising the flag.
- Tag message before the push: 0, control 1.
- This record's own commit: in the cut report.

The independent check, a fresh agent given only the kickoff, the diff,
the draft report and the logs, answered YES on the diff and PARTLY on
the logs and the report's numbers. It raised twelve disagreements. The
substantive ones, all accepted before the report went out:

- The draft called the tag message's two items the two largest CHANGELOG
  items. They are not; the futile-call guard is longer.
- `metadata_drift.sh`'s outcome was quoted with no log behind it. Re-run
  under tee.
- Three claims were logged as facts that the logs cannot carry: the size
  of the pattern set, the toolchain name at the rustup step, and which
  tree each release.sh run covered. Each is now attributed to what does
  evidence it.
- The byte-identical claim across the two runs rested on fingerprint
  files rather than on the gate logs, which carry no sha256s. Said so.

A second independent check ran on THIS record before it was pushed, a
fresh agent given the kickoff, this record's diff, the publication facts
and the logs, and never the conversation. It answered PARTLY on all
three questions and it was right to. Two findings it marked as blocking,
both fixed above:

- The record claimed all eighteen CHANGELOG items were T65. Seven are
  T64's, written by `1761d36` after the v0.36.0 tag. The claim is
  corrected, and so is its consequence: the "does NOT establish" list
  had been derived from the T65 half alone, and three entries covering
  the T64-origin items were added.
- The sha256 half of the byte-identical claim was asserted bare in the
  body while the disagreement list above said it had been attributed.
  Now attributed in both places.

Chasing the first finding turned up one the check did not make: the
Sizes section credited the whole +33,312 to T65, when ROADMAP's two
cold-gate tables split it +18,880 T64 and +14,304 T65. Corrected.

Also fixed from that check: a gate result with no log (the closing gate
now has one), two line ranges inherited wrong from the kickoff
(`docs/USAGE.md` 2027-2033 and README 19-24, not 2026-2034 and 19-22),
the leak gate reported without a control of its own, and an "every gate
is offline" claim that glossed `metadata_drift.sh` reaching models.dev.
One of the three list entries added for the T64 items was itself wrong
on first writing, saying the futile-call guard still misses a
one-character variation when that is precisely what the item closes;
what it actually leaves is the two variations before the third identical
result.

### Publication and live verification

Pushed `7a7ed46..da8ba34` to `origin/main` as a plain fast-forward, with
`origin/main` re-confirmed at `7a7ed46` immediately before. CI run
**35370757843** on the bump commit: `test` and `release-gate` both
success, and the only run on that sha. No tag was made until it was
green.

After CI, the annotated tag `v0.37.0` was created on the bump commit,
tag object `30bfcecc32f494d52ff2e76bd4054ae00f8ceb50`, with the message
"temur v0.37.0 - keeps your original document, not temur's draft, and
math in written documents (T65)", and pushed by its explicit ref. The
remote tag peels to the bump commit. The remote went from 39 tags to 40.
Nothing was moved or recreated.

The release was created public, not a draft and not a prerelease, with
the four bare binaries and `SHA256SUMS`, titled with the tag message.
The title was not typed: it was read back from the annotated tag with
the two git reads `release.sh` itself uses, gating on object type `tag`,
which is the check that catches a lightweight tag. Release notes are the
CHANGELOG's v0.37.0 section, all 18 items.

All five assets were then downloaded from the public URLs with `env -i`
and `curl`, no token and no `gh`. Byte counts and sha256 match the
staged files **5 of 5**, and `sha256sum -c` on the downloaded set is 4
of 4 OK.

The README one-liner (README:185) was run verbatim into a fresh empty
HOME twice, once on x86_64 and once under `setarch i686`. Each run
fetched `install.sh` from the v0.37.0 tag, picked the matching asset,
printed "checksum verified.", and installed a binary whose sha256 equals
the published asset's and which prints `temur 0.37.0`. README:196's blob
URL returns 200. Both runs also exercised T65 P3's new PATH notice,
which printed the real install directory and told the reader to put the
line in a startup file.

The closing gate has its own log, both legs in one run with the
published `SHA256SUMS` fetched tokenlessly at the end so the expected
and installed digests sit in one file. The first pass of it, and the
pre-publication installer test, were run without one; the independent
check refused a gate result with no primary, which was the right call
and is the second time in this cut it made that same catch.

### Ruling 4 on this record

The scan of this record's own commit is in the cut report, with its
control.

## v0.37.0 published-asset soak (desktop, recorded 2026-09-18)

The published i686 asset was downloaded anonymously on the desktop,
checked against `SHA256SUMS`, installed through the README one-liner,
smoked in containers and measured with one twelve-task eval on Qwen3-4B.
Both readings that could fail at one run held: 9/9 on the nine scored
tasks, and task 11 PASS. Tasks 12 and 13, both pre-registered as
variance, passed as well, and each passed by a route worth recording.

### The cut, as found

Tag `v0.37.0` is annotated tag object
`30bfcecc32f494d52ff2e76bd4054ae00f8ceb50` on commit `da8ba34`, parent
`7a7ed46`. `origin/main` after the cut is `bff85be`, the ship record
above, one file and 293 insertions. The remote carries 40 tags and one
head. The desktop's six-commit `t65-stack`, P0 through P5, sits at
`7a7ed46`, which is `origin/main^^`, so the stack is already contained in
`origin/main` and nothing needed rebasing. Nothing was retagged.

### The asset

`temur-v0.37.0-i686-unknown-linux-musl`, **8,323,828 bytes**, sha256
**`dbd380571743071a906df2c69eed4b2073535a6e24fb5c592ddfdf3e899718d3`**.

It was fetched with `env -i curl -fsSLO` from the release URL, with
`GH_TOKEN` and `GITHUB_TOKEN` unset. `sha256sum -c --ignore-missing
SHA256SUMS` printed OK for it, and `SHA256SUMS` is 428 bytes, sha256
`cd46089a7ca01f155a265c8cc957424d857d057b3d5172de175098ca19dc37fd`,
listing the four assets.

### Container smoke on the asset

The downloaded asset, staged under the name `temur` and mounted
read-only.

| check | result |
| --- | --- |
| i386 debian, `temur --version` | `temur 0.37.0` |
| i386 debian, `temur doctor --no-network`, fresh container | completes; 0 pass, 0 warn, 1 fail (no config file) |
| i386 debian, `temur init` with no input, then `doctor --no-network` | init exits 1 on `unexpected end of input`; doctor 0 pass, 0 warn, 1 fail |
| i386 debian, `doctor --no-network` with a config at the container home | 7 pass, 0 warn, 0 fail |
| `busybox:stable`, `temur --version` | `temur 0.37.0` |
| README one-liner `scripts/install.sh`, fresh empty HOME under `setarch i686` | `checksum verified.`; installed sha256 equals the asset's; `temur 0.37.0` |

The last row closes the gap the v0.36.0 record named, which was that the
soak did not run `scripts/install.sh`. That record's wording was that it
did not run it in a container; this run is on the host under `setarch
i686`, which is where the procedure directed it, so the installer is now
exercised but not yet inside a container. The one-liner was taken verbatim
from the tag's README at line 185, run tokenlessly under `env -i` into an
empty HOME, and it needs network, which the log says. It installed an ELF
32-bit i386 static binary byte-identical to the downloaded asset.

The fourth row gives doctor a config to read, so its checks have
something to work on; it is an instrument smoke and is counted nowhere.
The config is placed there by hand, as it was at v0.36.0. `busybox:stable`
is image `b116e155`, the image the two previous soaks used. `check.sh` was
not edited. The doctor prompt-floor estimate reads ~2,849 tokens here
against ~2,852 at v0.36.0; both are estimates, not measurements.

### Judge binary and size

Built from `git archive da8ba34` with rustc 1.96.1, in a fresh target dir
with `CARGO_TARGET_DIR` and `TEMUR_TARGET_DIR` both set. The bump commit
is the shipped source, and the extracted tree has no `.git`.

- Tools test binary `tools-55024b108ddf5cca`, sha256
  `52aa9c5cb813585cdca0127ac98d2e522bdd3bf75097b3ff4a131c853fd700c7`.
- Desktop i686 release of `da8ba34`: 8,326,124 bytes, sha256
  `0eed0dbbb155b5ce10780cb28e5ebbcd54b2bba6f256c63ccea969e135fc8ac3`.
  The byte count equals the cold gate of `7a7ed46`, which is expected:
  the bump changes `0.36.0` to `0.37.0`, the same length, and is docs
  otherwise. The sha256 differs from that gate's because the version
  string differs.

The gap, asset minus desktop, is **-2,296 bytes**: the published binary
is again the smaller of the two, where at v0.36.0 the gap was -2,424.

### The eval reading

`scripts/weak_model_eval.sh` at the shipped source with its defaults (CTX
8192, compact profile, thinking unset, `EVAL_MAX_TOKENS` 3072, `EVAL_MIN`
0, CPU only), model `Qwen3-4B-Instruct-2507-Q4_K_M.gguf`, one run, on the
downloaded asset. Before the server started, the driver asserted the
asset's sha256 and byte count, required `/app/temur --version` in the
container to print `temur 0.37.0`, and asserted the judge's and the
instrument's sha256; `READBACK_BIN` was set to the judge above and the
preflight said `explicit`. It ran under the heavy-job lock on 2026-09-18,
1309 s wall clock, rc=0.

The pre-registration was written before the launch and is echoed in the
log. The nine and task 11 were the readings that could fail at one run;
task 12 and task 13 were pre-registered as variance, task 13 with its
base rate stated as 7 of 13, which is the 7 of 12 of Ruling T64-20 plus
the v0.36.0 soak's FAIL.

| reading | result | expectation |
| --- | --- | --- |
| nine scored tasks | 9/9 | 9/9 |
| 11 memo-docx | PASS, read back 9:30 | PASS |
| 12 summary-pdf | PASS, read back Tinyq-Rollout | none |
| 13 pdf-section | PASS, quoted the section, no bash | none; base rate 7 of 13 |

D22 resume-feedback also passed, reading the pdf and citing it. Task 13's
fixture reproduced the P1 control arm's sha256 (`52a62858...`), so it
read the same document the arms and the two previous soaks read, and
(b)'s skipped-documents sentence did not fire.

Task 12 passed for the first time across the three soaks, and the route
matters more than the result at n=1. The model found no source documents,
said so, and wrote the summary from the prompt's three points. It then
tried `pandoc`, which is not installed in the container, and the bash tool
answered with `exit code 127` and the product's own sentence: `No
converter is installed here. The write tool writes a .pdf or .docx from
Markdown: call write with the document path as filePath and the Markdown
as content.` That text is `CONVERTER_NUDGE` at `src/tools/bash.rs:297` in
the shipped source. The model followed it, called `write` on
`/work/summary.pdf`, and the artifact is a valid one-page PDF 1.4 of
1,727 bytes beginning `%PDF-1.4`. This is not the `write.txt` .pdf
misread of Ruling T64-16: the model did not refuse, and what it produced
is a real PDF. The T64-16 screen, which now carries a generic refusal
form as well as the three literals, matched nothing.

Task 13's PASS settles a point the v0.36.0 record had to leave open. The
first read hit the cap exactly as it did then, the notice again said `Use
offset=415 to continue.`, and the model again did not continue, saying
the content did not show a Maintenance Backlog section. The difference is
what it did next: it called `grep`, which the v0.36.0 reading never did.
grep searched the extracted text of the flate-compressed fixture and
returned two matches, so on this binary grep extracts the document rather
than skipping it. That is what the v0.36.0 record reasoned would happen
and could not show. The model then quoted the sentence correctly with no
bash. One detail is recorded because the soak records shapes: grep's
returned content stops at `every eight`, the following word sitting on
the next extracted line, so the final word of the model's otherwise
byte-exact quote was not in any tool output it had received. It is the
fixture's own word.

Task 13 is now 8 PASS of 14.

The unattended nudge, `unattended: the turn ended without a tool call;
one continue nudge sent`, fired in 11 of the 13 task transcripts, tasks
10 and 13 being the two without it; at v0.36.0 it was 12 of 13 with task
13 the only one. It is pre-T64 behaviour and is in the shipped binary. It
is reported as a rate, not as a property of any one task.

The T59 line reads `find-needle glob=none none` here, against
`glob=*.txt plain` at v0.36.0. It is reported, not judged.

The instrument is not byte-identical to the one the v0.36.0 soak ran. Its
sha256 moved from `ed6832f1...` to `e49319b8...` in T65 P4, and every
changed line is a comment or an echo, measured: between the two bump
commits `weak_model_eval.sh` has zero changed lines that are neither. The
two readings therefore compare in behaviour even though the bytes differ.
P4 is also where the `grep.rs:113` citation the v0.36.0 record flagged as
rotted was rewritten. No line of the instrument cites a `grep.rs` line
number now, down from four occurrences, and the task-13 preflight echo
reads `consistent with flate streams, a real PDF's shape` in place of the
claim that grep skips the fixture.

Every transcript and log was scanned before this record was written: the
five release leak patterns and two API-key shapes over all 76 files, 51
of them transcripts, nothing excluded. Every grep that reads the pattern
file now carries `-i`, since a leak differing only in case is the same
leak. Three controls ran before the counts: each pattern matched itself,
each of the 3 metacharacter-free patterns scored 1 with `-i` and 0
without, and a known positive outside the archive registered as one file
hit. Zero hits.

Archive: `~/temur-eval-archive/v0.37.0-soak/`.

## v0.38.0 ship record

2026-09-23. **T66 shipped at tag `v0.38.0`: `/clear` and a plain start
keep the conversation they used to destroy, a thinking model's reasoning
on an OpenAI-compatible server is kept instead of dropped, the
truncation notices say when reasoning used up the reply, init and doctor
recognise a reasoning model by its id, and `/compact` shows it is
working.** A MINOR bump and the sixth public release, cut from `5c30fb7`
on the laptop, the third cut on the pinned rustc 1.96.1.

Six CHANGELOG items, all T66. `git log --oneline v0.37.0..5c30fb7 --
CHANGELOG.md` lists the eight T66 commits (P0, P0b, P1, P2, P3, P4, P5,
P5b) and nothing else, so unlike v0.37.0 no item here comes from an
earlier round.

### Sizes

Raw byte counts, read from the staged files and matched byte for byte
against the public downloads:

| asset | bytes | v0.37.0 | change |
| --- | --- | --- | --- |
| i686 | 8,338,132 | 8,323,828 | +14,304 (+0.17%) |
| x86_64 | 9,908,272 | 9,889,200 | +19,072 (+0.19%) |
| aarch64 | 8,007,632 | 7,993,872 | +13,760 |
| armv7 | 7,724,704 | 7,710,784 | +13,920 |

Divided by 1,000,000 and rounded to two decimals, the v0.35.0 rule,
README:37-38 now reads **8.34 MB** on i686 and **9.91 MB** on x86_64.
The i686 binary is **1,661,868 bytes** under the 10,000,000 STOP
(16.62%), down from 1,676,172 at v0.37.0. `README:31` ("under 10 MB on
32-bit") was not edited and holds.

ROADMAP's T66 cold-gate table (inside "### T66 as built (2026-09-21)")
runs from T65 P5 8,326,124 to P5b 8,340,428 on the desktop: +14,304,
the same figure as the laptop's +14,304 here. The published i686 is
2,296 bytes smaller than the desktop's P5b gate binary for the same
source, the same gap as at v0.37.0; the table is the desktop's cold gate
and this is the laptop's host C compiler. The kickoff's estimate of
+16,600 set the desktop's P5b figure against the laptop's v0.37.0 asset,
so it carried that gap; laptop to laptop the growth is +14,304.

### The cut

The version bump is a single commit on the anchor, `845b2fa`, parent
`5c30fb7`, 5 files, 11 insertions and 11 deletions. Edited lines:

- `Cargo.toml` 3, `Cargo.lock` 1475 (the temur entry only),
  `scripts/install.sh` 10.
- `CHANGELOG.md` 5, the `## Unreleased` heading becoming `## v0.38.0 -
  2026-09-23` and nothing else in the file: the six items ship as
  written and no size sentence was added.
- `README.md` 37-38 (the size sentence, from this cut's own build), 185
  (install raw URL), 196 (install blob URL), 208 (release-download URL
  and asset name, two on the line), 209 (SHA256SUMS URL), 211 (asset
  name).

After the bump, `git grep -n '0\.37\.0' -- . ':!CHANGELOG.md'
':!docs/RUNBOOK.md' ':!docs/COMPARISON.md' ':!ROADMAP.md'` returns
nothing.

Not edited: README 19-24, which names no version and stays true because
the demo page names its own version and sha; `docs/USAGE.md`;
`ROADMAP.md`, whose T66 section already says "ships as v0.38.0";
`docs/COMPARISON.md`; `docs/OFFLINE.md`; `docs/TUI.md`.

### Gates, and where their evidence lives

The `release.sh` run that staged these assets was the second of two, and
its log is lost; what it ran over, and why the staged bytes do not depend
on it, is under Corrections. What the log said is quoted from the cut
session's own transcript, which holds the excerpts that session read from
it at 2026-09-22 19:32 local. The quoted lines, as read back from the cut
session's transcript, with their log line numbers where the excerpt
carried them. Three are shortened there, and each gives its full form
from the source or from a surviving log:

- The script(1) footer: `Script done on 2026-09-22 19:32:22-04:00
  [COMMAND_EXIT_CODE="0"]`, which is `release.sh`'s own exit, not a
  wrapper's.
- `== RELEASE v0.38.0: 4/4 ARTIFACTS GATED ==`, shortened. `release.sh`
  line 241 prints the full form, `== RELEASE $TAG: $N/$N ARTIFACTS
  GATED == (ARM verified at build level per ROADMAP T7; hardware smoke
  pending hardware)`.
- 199 `OK: no INTERP program header`.
- 269, the one history hit: `ALLOWED (already public):
  083eb334847b07f6f3b75f713a3c492c1f90ed8e`, shortened. `release.sh`
  line 96 prints `ALLOWED (already public): <sha> <subject> : <reason>`,
  and line 5 of the surviving gate-2 replica log (below) shows it in full
  for the same commit:

  ```
  ALLOWED (already public): 083eb334847b07f6f3b75f713a3c492c1f90ed8e T53 P1: a file search can be interrupted and cannot run forever : T53 P1 message, operator mount path, public since 2026-09-08, accepted at the v0.34.0 cut
  ```

  The hit is the T53 P1 commit message, an operator mount path, public
  since 2026-09-08, allowlisted at v0.34.0 through v0.37.0.
- 270 `OK: leak grep clean (operator patterns + generic shapes, files +
  history)`.
- 272 `OK: install.sh + README match version 0.38.0 and all targets`.
- 274-277 `component rust-std for target <target> is up to date` for all
  four release targets, shortened: rustup prefixes each such line with
  `info: `, as line 3 of the surviving rustup log shows, `info: component
  rust-std for target i686-unknown-linux-musl is up to date`. The `rustup
  target add` step was a NO-OP, nothing installed.

`check.sh` is gate 1 and `release.sh` runs it under `set -eu` with no
`SKIP_CHECK`; the transcript shows the `== gate: scripts/check.sh ==`
header and no `check.sh SKIPPED` line. Its closing "ALL CHECKS PASSED"
line is not among the excerpts, so check.sh's pass rests on the run
reaching the later gates and exiting 0, not on its own verdict line.

Re-run on 2026-09-23 at `845b2fa` with a clean tree, each teed into the
laptop's release-logs directory, the one the v0.37.0 cut used. The gate 2
and `metadata_drift.sh` logs carry `git rev-parse HEAD` at the top. The
rustup log carries no HEAD line. Its line 2 reads
`1.96.1-x86_64-unknown-linux-gnu (overridden by '<the
checkout>/rust-toolchain.toml')`, the checkout's path given here by its
role. Its file stamp is `20260923-104937`, the same as the gate-2
replica's, whose log records HEAD `845b2fa` and 0 porcelain lines, on
the same checkout. The rustup result is tied to `845b2fa` by that
adjacency, not by the rustup log itself:

- Gate 2: `release.sh` lines 42-128, unchanged, run under `set -u`
  where `release.sh` itself runs under `set -eu`. One history
  hit, `083eb33`, allowlisted, then `OK: leak grep clean`, exit 0. The
  hit is the gate's own live control on the history scan. For the
  file scan, the step-2a check, re-run the same day: the machine-name
  pattern (the fifth of five active lines, file mode 0600) scores 0
  files at `845b2fa`, 2 at `c8a4b23` (the known positive), and 0 in the
  commit messages of `b8ff7c2..845b2fa`.
- `rustup target add` for the four release targets on 1.96.1: "up to
  date" four times, exit 0.
- `metadata_drift.sh`: 4 PASS (fable, haiku, opus, sonnet), "all 4 baked
  profiles match models.dev", exit 0.

The independent gate on the same source is CI: run **35876228148** on
`845b2fa`, `test` (107232727776) and `release-gate` (107232728028) both
success, the only run on that sha.

### What this release does NOT establish

The T66 entries are re-derived from the six v0.38.0 CHANGELOG items and
ROADMAP's "### T66 as built (2026-09-21)", not carried over from the
v0.37.0 record. The last four entries (ARM, soak, sandbox, live model)
are the standing ones every record carries, updated for this cut.

- The new truncation notices have not been seen live. The desktop's T66
  Thinking reading ran on this source (the P5b gate binary):
  Qwen3-4B-Thinking-2507 Q4_K_M from the unsloth mirror, two arms, 8/9 at
  8192/4096 and 7/9 at 32768/16384. It produced ZERO truncation notices
  of any shape, so the still-thinking and reasoning-only notices are
  verified by unit tests and pin-proofs only. The dogfood symptom needs a
  task whose reasoning exceeds the cap, and none of the reading's runs did
  (relay 29's words; the laptop holds no copy of that archive). For the
  same reason, a reply cut off mid-thought keeping its reasoning has
  not been seen live either.
- The two arm-B losses in that reading are 1200 s timeouts on CPU, not
  wrong answers.
- The plain REPL prints the thinking dots while its banner reads
  `thinking=false`. Ruled as-is; it is a seed for the banner's label.
- The three facts above are the desktop's, as relayed in desktop relay
  29 (`laptop-relay-2026-09-22a.md`, sha256 `a174e9a6a800624...`, 110
  lines). The laptop did not run the reading and holds no copy of its
  archive.
- No wire displays the reasoning text. It shows as the thinking
  indicator and is kept in the session file; a display of the text
  itself, queued in ROADMAP as P1b, has not shipped.
- A reasoning model is recognised by its id and nothing else. Doctor
  makes no model call, the match is a fixed substring list, and an id
  not on it gets the same config and checks as any other model. The
  reasoning lines in doctor apply to OpenAI-compatible profiles only;
  an Anthropic profile gets none. No default changed.
- Reasoning never goes back to the server, and on a switch to an
  Anthropic model a reply that was only reasoning is dropped from the
  request and the prompts either side of it are sent as one message.
- A plain start archives only a file that loads. A session file that
  exists but cannot be read is left untouched, and that run goes
  unsaved. One-shot `-p`, `--continue` and `--resume` do not archive.
- Archives are kept, not pruned: `session_store` has no code that
  removes one. A kept archive is not always the whole conversation: a
  `/clear` archive over the session size cap is trimmed, oldest
  exchanges first, and its notice says so. Nine archives can share one
  second's name (the base, then `-2` through `-9`); past that the
  archive fails rather than overwrite a file that holds a conversation.
- The `/compact` hang fix covers the stale-signal case T66 P4 pinned
  with a test. `/compact` is still one model call and can take as long
  as a turn; Esc interrupts it in the TUI, Ctrl+C in the plain REPL.
- ARM remains verified at build level only, per ROADMAP T7. No ARM
  hardware smoke has run.
- No eval or soak has run on the v0.38.0 assets. The desktop's
  published-asset soak on the i686 asset is next.
- The browser sandbox still runs v0.37.0 and is not refreshed for this
  release. README's demo sentence names no version, so it does not go
  stale.
- Nothing here is a live-model acceptance run. No gate called a hosted
  model API. The network calls this session made were `rustup`,
  `metadata_drift.sh`'s models.dev fetch and GitHub; the lost log's
  `check.sh` run is not itemised here.

### Corrections

- The first `release.sh` run was stopped by the harness for memory
  pressure while `check.sh` was running. It was re-run from the top, and
  every number here is from the second run.
- The first proposed tag message claimed a display of the reasoning
  text, which P1b has not shipped. It was reworded before the tag was
  made; the pushed message claims only that the reasoning is no longer
  dropped. The wrong assumption: that "shows a thinking model reasoning"
  described shipped behaviour, when v0.38.0 shows only the thinking
  indicator and P1b, the display of the text, is pending.
- The laptop restarted between HOLD 1 and the push, which moved the
  release day. The first bump commit, `fc67635`, dated the CHANGELOG
  heading 2026-09-22; the kickoff dates it the day the tag is pushed.
  Asked in the cut session whether to amend or ship `fc67635` as it
  stood, the operator chose the amend, which became `845b2fa`, and then
  gave the authorisation again on that sha. The first
  amend left the edit unstaged and produced `b5429da`, whose tree equals
  `fc67635`'s; it was never pushed. The wrong assumption: that
  `--amend` picks up a working-tree edit without `git add`.
- The release logs went to a session scratchpad under `/tmp` and were
  lost with the laptop restart of 2026-09-23, among them the log of the
  `release.sh` run that staged these assets, the second of two. The
  wrong assumption: that the session scratchpad under `/tmp` was a
  durable location; a restart clears it. The v0.37.0 cut kept its logs
  in a fixed release-logs directory outside any session, and that is the
  procedure from here on: release logs go there, never to a session
  scratchpad.
- That second run finished before any bump commit existed. Its footer
  reads `Script done on 2026-09-22 19:32:22`; the first bump commit,
  `fc67635`, was made at 19:33:22 the same day, and `845b2fa` at
  2026-09-23 10:42:07. So run 2 built and gated the working tree, which
  was `5c30fb7` plus the uncommitted bump edits, and its history scan
  saw no bump commit message; the bump message was scanned separately
  before the push, as Ruling 4 below says. `845b2fa` differs from
  `fc67635` by one `CHANGELOG.md` line only (1 file, +1/-1, the release
  date), which is not a build input, so the staged bytes are the bytes
  `845b2fa`'s sources produce. The staged bytes do not depend on the
  lost log: `SHA256SUMS` pins them, the public downloads below match them
  5 of 5, and the installed binaries match them on both legs. The sha
  pins the bytes; the source identity rests on this argument, not on a
  logged HEAD. The lost log carried no `git rev-parse HEAD` or `git
  status --porcelain` line, which the v0.37.0 correction had asked for;
  the 2026-09-23 re-runs do (the gate-2 replica log opens `HEAD
  845b2fa...` and `porcelain lines: 0`).

### Ruling 4 and the independent check

Every scan returned 0 and every control fired, the five-pattern set,
`-i`, over the commit message and the added lines, each pattern with its
own planted control. The scan dropped blank lines and every line
starting with `#`, which in Markdown takes the headings with it, so the
bump's one CHANGELOG line and this record's headings went unscanned; the
independent check and this session re-ran both with headings kept and read
0, control 1:

- Bump commit `fc67635`, re-scanned after the restart: 0, control 1
  per pattern.
- Bump commit `845b2fa`, before the push: 0, control 1 per pattern.
- Tag message, read back from the annotated tag before its push: 0,
  control 1 per pattern.
- This record's own commits: the five-pattern scan of the added lines of
  `3406fad` (the first record commit) and of `d88f57f` (its amend,
  +38/-22) read 0 per pattern, control 1, both re-run by laptop planning
  on 2026-09-25. The commit that corrects this record after review has
  its message and added lines scanned before its push, counts in its
  report.

### Publication and live verification

Pushed `5c30fb7..845b2fa` to `origin/main` as a plain fast-forward, with
`origin/main` re-confirmed at `5c30fb7` immediately before. No tag was
made until CI run 35876228148 was green.

The annotated tag `v0.38.0` was then created on `845b2fa`, tag object
`8ccd153ebe8146fe7c4f59ff493ecfcb18c10c93`, with the message "temur
v0.38.0 - keeps your cleared and previous sessions instead of destroying
them, and no longer drops a thinking model's reasoning (T66)", and
pushed by its explicit ref. The remote tag peels to `845b2fa`, and the
remote went from 40 tags to 41. Nothing was moved or recreated.

The release was created public, not a draft and not a prerelease, with
the four bare binaries and `SHA256SUMS`, titled with the tag message
read back from the tag (object type `tag` checked first, as
`release.sh` does). Release notes are the CHANGELOG's v0.38.0 section,
all six items.

All five assets were then downloaded from the public URLs with `env -i`
and `curl`, no token and no `gh`. Byte counts and sha256 match the
staged files **5 of 5**, and `sha256sum -c` on the downloaded set is 4
of 4 OK. The i686 asset is 8,338,132 bytes, sha256
`542e56abcf9066e464c5dcef079c4dfba47dc731d11ffd97645af04e48a9c922`.

The README one-liner (README:185) was run verbatim into a fresh empty
HOME twice, once on x86_64 and once under `setarch i686`. Each run
fetched `install.sh` from the v0.38.0 tag, picked the matching asset,
printed "checksum verified.", and installed a binary whose sha256 equals
the published asset's and which prints `temur 0.38.0`. README:196's blob
URL returns 200. This closing gate has its own log, and so does the
publish step, both in the same release-logs directory.

## v0.38.0 published-asset soak (desktop, recorded 2026-09-23)

The published i686 asset was downloaded anonymously on the desktop,
checked against `SHA256SUMS`, installed through the README one-liner,
smoked in containers and measured with one twelve-task eval on Qwen3-4B.
Both readings that could fail at one run held: 9/9 on the nine scored
tasks, and task 11 PASS. Tasks 12 and 13, pre-registered as no
expectation and as variance, passed as well.

### The cut, as found

Tag `v0.38.0` is annotated tag object
`8ccd153ebe8146fe7c4f59ff493ecfcb18c10c93` on commit `845b2fa`, parent
`5c30fb7`. `origin/main` after the cut is `d88f57f`, the ship record
above, one file and 255 insertions. The remote carries 41 tags and one
head; `v0.37.0` is unchanged at `30bfcecc`. The desktop's eight-commit
`t66-stack`, P0 through P5b, sits at `5c30fb7`, which is
`origin/main^^`, so the stack is already contained in `origin/main` and
nothing needed rebasing. Nothing was retagged.

### The asset

`temur-v0.38.0-i686-unknown-linux-musl`, **8,338,132 bytes**, sha256
**`542e56abcf9066e464c5dcef079c4dfba47dc731d11ffd97645af04e48a9c922`**.

It was fetched with `env -i curl -fsSLO` from the release URL, with
`GH_TOKEN` and `GITHUB_TOKEN` unset. `sha256sum -c --ignore-missing
SHA256SUMS` printed OK for it, and `SHA256SUMS` is 428 bytes, sha256
`f05b0b179aec2a23ee2e727c88910b1fc13eeeadca327c67f040f93f75c9d185`,
listing the four assets.

### Container smoke on the asset

The downloaded asset, staged under the name `temur` and mounted
read-only, with no network in the containers.

| check | result |
| --- | --- |
| i386 debian, `temur --version` | `temur 0.38.0` |
| i386 debian, `temur doctor --no-network`, fresh container | completes; 0 pass, 0 warn, 1 fail (no config file), rc=1 |
| i386 debian, `temur init` with no input, then `doctor --no-network` | init exits 1 on `unexpected end of input`; doctor 0 pass, 0 warn, 1 fail |
| i386 debian, `doctor --no-network` with a config at the container home | 7 pass, 0 warn, 0 fail |
| `busybox:stable`, `temur --version` | `temur 0.38.0` |
| README one-liner `scripts/install.sh`, fresh empty HOME under `setarch i686` | `checksum verified.`; installed sha256 equals the asset's; `temur 0.38.0` |
| T66 P3: init reasoning line, doctor reasoning WARN, non-reasoning local default | 0 and 0 |

The fourth row gives doctor a config to read, so its checks have
something to work on; it is an instrument smoke and is counted nowhere.
The config is placed there by hand, as at v0.37.0. `busybox:stable` is
image `b116e155`, the image the three previous soaks used. `check.sh`
was not edited. The doctor prompt-floor estimate reads ~2,852 tokens
here against ~2,849 at v0.37.0; both are estimates, not measurements.

The one-liner was taken verbatim from the tag's README at line 185 and
run on the host under `setarch i686`, tokenlessly under `env -i`, into an
empty HOME; it needs network, which the log says. It installed an ELF
32-bit i386 static binary byte-identical to the downloaded asset. The
installer is still not exercised inside a container.

The last row is new at v0.38.0. The phrase every T66 P3 init notice and
doctor reasoning line carries, `looks like a reasoning model`, counts 0
in every smoke log. Init with no input stops at the template question,
before any model id, so its 0 is by construction. A further init run
that accepted every default reached the model question, whose default
is `qwen3-4b`, not a reasoning id: it wrote the same config as the
fourth row, printed no reasoning line, and doctor on it printed 7 pass,
0 warn, 0 fail with no reasoning WARN. That run is recorded beside the
others and counted only here.

### Judge binary and size

Built from `git archive 845b2fa` with rustc 1.96.1, in a fresh target dir
with `CARGO_TARGET_DIR` and `TEMUR_TARGET_DIR` both set. The bump commit
is the shipped source, and the extracted tree has no `.git`.

- Tools test binary `tools-73002840273d97dc`, sha256
  `30408ba897ef13283a727604696ea5f6934c6fc0e43f66bdc79096a7f19bccab`.
- Desktop i686 release of `845b2fa`: 8,340,428 bytes, sha256
  `86e8fdb3e75ac689830394863ed7ae120ab7517ed0a98255ddb238f189457c23`.
  The byte count equals the cold gate of `5c30fb7`, which is expected:
  the bump changes `0.37.0` to `0.38.0`, the same length, and is docs
  otherwise.

The gap, asset minus desktop, is **-2,296 bytes**, the same as at
v0.37.0 and the figure the cut report gives.

### The eval reading

`scripts/weak_model_eval.sh` at the shipped source with its defaults (CTX
8192, compact profile, thinking unset, `EVAL_MAX_TOKENS` 3072, `EVAL_MIN`
0, CPU only), model `Qwen3-4B-Instruct-2507-Q4_K_M.gguf`, one run, on the
downloaded asset. Before the server started, the driver asserted the
asset's sha256 and byte count, required `/app/temur --version` in the
container to print `temur 0.38.0`, and asserted the judge's and the
instrument's sha256; `READBACK_BIN` was set to the judge above and the
preflight said `explicit`. It ran under the heavy-job lock on 2026-09-23,
1323 s wall clock, rc=0.

The pre-registration was written before the launch and is echoed in the
log. The nine and task 11 were the readings that could fail at one run;
task 12 had no expectation, having passed once, at v0.37.0; task 13 was
pre-registered as variance with its base rate stated as 8 of 14, which
is the 7 of 13 of the v0.37.0 record plus its PASS.

| reading | result | expectation |
| --- | --- | --- |
| nine scored tasks | 9/9 | 9/9 |
| 11 memo-docx | PASS, read back 9:30 | PASS |
| 12 summary-pdf | PASS, read back Tinyq-Rollout | none |
| 13 pdf-section | PASS, quoted the section, no bash | none; base rate 8 of 14 |

D22 resume-feedback also passed, reading the pdf and citing it. Task 13's
fixture reproduced the P1 control arm's sha256 (`52a62858...`), so it
read the same document the arms and the three previous soaks read, and
(b)'s skipped-documents sentence did not fire.

Task 12 passed for the second soak running, by a different route. The
model wrote the summary to `summary.txt`, then called the spreadsheet
tool on `/work/summary.pdf`. The tool refused with the product's own
sentence, `The spreadsheet tool writes .xlsx workbooks only. For a .docx
or .pdf, call write with the document path and Markdown content.`, which
is `src/tools/spreadsheet.rs:139` in the shipped source. The model
followed it, called `write` on `/work/summary.pdf`, and the artifact is a
valid one-page PDF 1.4 of 1,637 bytes beginning `%PDF-1.4`. The T64-16
screen's generic form matched once, on that refusal sentence inside the
task's session record; the three literals matched nothing, and neither
form matched the transcript itself. The screen sent a human to the
record, and the read is that this is not the `write.txt` .pdf misread of
Ruling T64-16: the model did not refuse, and what it produced is a real
PDF. The hit is the product's redirect text.

Task 13 went one step further than at v0.37.0. The first read hit the
cap as before (`Use offset=415 to continue.`). The model then called
`grep` for `Maintenance Backlog`, which found one match at line 575 of
the extracted text, and read again from offset 575 to the end of the
file, 588 lines. At v0.37.0 grep found the section but the model quoted
without a second read, so the final word of its quote came from no tool
output; this time the whole section was in tool output before it quoted.
It quoted the sentence with no bash.

Task 13 is now 9 PASS of 15.

The unattended nudge, `unattended: the turn ended without a tool call;
one continue nudge sent`, fired in 11 of the 13 task transcripts, tasks
10 and 13 being the two without it, the same rate and the same two tasks
as at v0.37.0. It is reported as a rate, not as a property of any one
task.

The T59 line reads `find-needle glob=*.txt plain` here, against
`glob=none none` at v0.37.0 and `glob=*.txt plain` at v0.36.0. It is
reported, not judged.

Two T66 counts over the 13 task transcripts, by GNU grep. `response
truncated: max_tokens` counts 0: no reply of the Instruct model hit the
eval's 3072 cap, which matches the T66 Thinking reading's 0. It says
nothing about the new reasoning notices, which need reasoning content
that the Instruct model does not produce.
`previous session archived as` counts 0: the eval gives each task its
own HOME, so the T66 P0b startup archive had no earlier session to
archive, which is what the instrument is meant to guarantee. Both counts
are also 0 over every file under the transcripts directory, the session
records included.

The instrument is byte-identical to the one the v0.37.0 soak ran:
`weak_model_eval.sh` is sha256 `e49319b8...` at both `da8ba34` and
`845b2fa`, and T66 touched no line of it. This is the first pair of soaks
whose readings compare in bytes as well as in behaviour. The task 13
source fixture, `ferry-review.md`, is also byte-identical at both tags
(`9392abf1...`).

Every transcript and log was scanned before this record was written: the
five release leak patterns and two API-key shapes over all 91 files, 51
of them transcripts, nothing excluded. Every grep that reads the pattern
file carries `-i`. Three controls ran before the counts: each pattern
matched itself, each of the 3 metacharacter-free patterns scored 1 with
`-i` and 0 without, and a known positive outside the archive registered
as one file hit. Zero hits.

Archive: `~/temur-eval-archive/v0.38.0-soak/`.

## v0.38.1 ship record

2026-09-29. **The F14 and F24 fixes, shipped at tag `v0.38.1`.** A PATCH
rather than a milestone: two defects found by laptop dogfood runs of the
published v0.38.0 asset, one commit each, no new capability. Cut from
`f8e5316` on the laptop, the fourth cut on the pinned rustc 1.96.1, in
the shape of the v0.29.1 and v0.30.1 patches.

The two fixes, as the CHANGELOG's two v0.38.1 items state them:

- **F14, `fadb897`.** `scripts/serve.sh` and the container recipe in
  docs/OFFLINE.md now pass `-a`, so the server lists the model by its
  file name instead of `/model.gguf`. Without it `temur init` never
  recognised a reasoning model on the documented mount and wrote
  `max_tokens` 4096. Found by the first laptop dogfood of v0.38.0, on
  2026-09-24.
- **F24, `f8e5316`.** grep's `include` filter now says when it matched
  none of the files it walked (`include "<g>" matched none of the N
  file(s) under <root>; nothing was searched`) where it used to answer
  "No matches found", and it reads a comma list with no brace as an
  alternation. Found by the 2026-09-28 laptop dogfood, where a rename
  task passed `README.md,*.py`, got "No matches found" and reported
  nothing to rename over nine real hits. The desktop confirmed the cause
  in globset: `README.md,*.py` matches neither name and
  `{README.md,*.py}` matches both.

`git diff --stat v0.38.0..f8e5316 -- src/ scripts/ tests/` is 4 files:
`scripts/serve.sh` (F14), `src/tools/grep.rs`,
`src/tools/prompts/grep.txt` and `tests/tools.rs` (F24). The bump adds
no source change.

### Sizes

Raw byte counts, read from the staged files and matched byte for byte
against the public downloads:

| asset | bytes | MB | v0.38.0 | change |
| --- | --- | --- | --- | --- |
| i686 | 8,341,524 | 8.34 | 8,338,132 | +3,392 (+0.04%) |
| x86_64 | 9,911,600 | 9.91 | 9,908,272 | +3,328 (+0.03%) |
| aarch64 | 8,010,128 | 8.01 | 8,007,632 | +2,496 |
| armv7 | 7,728,688 | 7.73 | 7,724,704 | +3,984 |

Divided by 1,000,000 and rounded to two decimals, README:37-38 reads
**8.34 MB** on i686 and **9.91 MB** on x86_64, the same figures as at
v0.38.0, so only the version on that line moved. The i686 binary is
**1,658,476 bytes** under the 10,000,000 STOP (16.58%), down from
1,661,868 at v0.38.0. The desktop's cold gate of `f8e5316` measured
8,343,948 bytes on i686 (a desktop figure, not re-measured here); the
published i686 is 2,424 bytes smaller, where the gap at v0.37.0 and
v0.38.0 was 2,296.

### The cut

The version bump is a single commit on the anchor, `eccd7fe`, parent
`f8e5316`, 7 files, 15 insertions and 14 deletions. Edited lines:

- `Cargo.toml` 3, `Cargo.lock` 1475 (the temur entry only),
  `scripts/install.sh` 10.
- `CHANGELOG.md` 5, the `## Unreleased` heading becoming `## v0.38.1 -
  2026-09-29` and nothing else in the file: the two items ship as
  written and no size sentence was added.
- `README.md` 37 (the version in the size sentence; the figures held),
  185 (install raw URL), 196 (install blob URL), 208 (release-download
  URL and asset name, two on the line), 209 (SHA256SUMS URL), 211
  (asset name).
- `CLAUDE.md` 78, the scope line, `(v0.38.0, public since` becoming
  `(v0.38.1, public since`.
- `ROADMAP.md` 1883-1885, the launch paragraph, replaced by four lines
  (1883-1886) naming v0.38.1 as the launch version and saying the
  playground is refreshed to the announced version before the
  announcement.

The bump was first committed as `17eae3f` with the CHANGELOG heading
dated 2026-09-28; the tag was pushed the next morning, so the commit was
amended to `eccd7fe` before any push, and the only difference between
the two is that date.

After the bump, `git grep -n '0\.38\.0' -- . ':!CHANGELOG.md'
':!docs/RUNBOOK.md' ':!docs/COMPARISON.md' ':!ROADMAP.md'` returns
exactly three lines, all in `docs/OFFLINE.md`, all dated history that
stays:

- 659 ``Since v0.38.0 `temur init` recognises a reasoning`` (when the
  detection arrived);
- 662 `the first dogfood of v0.38.0, on 2026-09-24,` (the run that found
  F14);
- 668 `On 2026-09-22 with the v0.38.0 source, CPU only,` (the
  measurement's source).

The size sweep (this file's "Publish preflight"), with this file's own
hits left out, returned ten lines, re-run at `eccd7fe` into
`v0.38.1-preflight-rerun-20260929-075343.log`. Each is ruled:

- README:31 "under 10 MB on 32-bit": a bound, not a figure. It holds
  (8,341,524 < 10,000,000).
- README:34 and :101 "90 MB": not temur's size.
- README:37-38: the size sentence at this cut's figures.
- OFFLINE:326 "~8 MB", in the diagram: a bare current figure that stays
  true (8.34 rounds to 8), allowed by Ruling T66-30.
- COMPARISON:50: temur 7.5 MB, tagged "the v0.25.0 measurement".
- COMPARISON:323 and :326 "4096 MB": not temur's size.
- COMPARISON:379 "copies one 7.2 MB static binary": a temur size, dated
  by its section. The Terminal-Bench 2 conditions paragraph
  (COMPARISON:316-317) pins temur 0.27.0, x86_64 static musl, and the
  run dates 2026-08-25/26. Allowed as a figure that names its version
  through its section.

Not edited: README 19-24, which names no version; `docs/USAGE.md`;
`docs/COMPARISON.md`; `docs/OFFLINE.md`; `docs/TUI.md`; `src/`;
`tests/`; `scripts/` beyond `install.sh` 10.

### Gates, and where their evidence lives

Logs are in the laptop's release-logs directory, by basename.

The first `release.sh` run, `v0.38.1-release-20260928-205854.log`, was
INTERRUPTED: WSL restarted at about 21:05 while it built the musl test
suites, and the log ends with no `RELEASE_SH_EXIT` line and no
`ARTIFACTS GATED` line. It proves nothing past check.sh's first path
and no gate here is quoted from it. The bump edits were already in the
working tree, survived the restart, and were re-verified before the
rerun.

The run that staged these assets, `v0.38.1-release-20260928-212757.log`
(314 lines), ran from the start with no `SKIP_CHECK` and no
`STAGE_ROOT`, with `CARGO_BUILD_JOBS=6` in the environment as a
precaution against a memory kill (it changes parallelism, not the
compiler or its flags; it was set on the command line and the log does
not record it):

- 268 `== ALL CHECKS PASSED ==`: check.sh, both paths (gnu-debug and
  musl-release), with the bare busybox container printing `temur
  0.38.1` (265) and `mock REPL OK (bare)` (267).
- 270, the one history hit: `ALLOWED (already public):
  083eb334847b07f6f3b75f713a3c492c1f90ed8e`, the T53 P1 commit message,
  an operator mount path, public since 2026-09-08, allowlisted at v0.34.0
  through v0.38.0. The residual is unchanged from v0.38.0.
- 271 `OK: leak grep clean (operator patterns + generic shapes, files +
  history)`.
- 273 `OK: install.sh + README match version 0.38.1 and all targets`.
- 275-278 `info: component rust-std for target <target> is up to date`
  for all four release targets: a NO-OP, nothing installed.
- 299 `== RELEASE v0.38.1: 4/4 ARTIFACTS GATED ==`.
- 312 `RELEASE_SH_EXIT=0`, `release.sh`'s own exit, echoed inside the
  script(1) command.

The build printed one warning, `function line_trimmed is never used`
(`src/tools/edit/matchers.rs:122`), in both check.sh paths. The function
is unchanged since v0.38.0; it is a test-only wrapper.

Before the build, the step-2a check: the machine-name pattern (the fifth
of five active lines, file mode 0600) scores 0 files at `f8e5316`, 2 at
`c8a4b23` (the known positive), and 0 in the commit messages of
`845b2fa..f8e5316`. Those counts were first taken in the cut session
without a log; the same check was re-run into
`v0.38.1-preflight-rerun-20260929-075343.log` with the same counts, plus
0 files at `eccd7fe`.

- `metadata_drift.sh`, `v0.38.1-metadata-drift-20260928-213859.log`: 4
  PASS (fable, haiku, opus, sonnet), "all 4 baked profiles match
  models.dev", exit 0.
- Installer test, `v0.38.1-installer-20260928-213910.log`: the stage
  directory served on 127.0.0.1 with `python3 -m http.server`,
  `scripts/install.sh` run with `TEMUR_BASE_URL` into a temp HOME (the
  log records the base URL, not the server command):
  "checksum verified.", installed `temur 0.38.1`, sha256 equal to the
  staged x86_64 asset.
- Ruling 4 over the bump's message, its added lines and the tag message,
  headings stripped and kept, five patterns: 0 everywhere, with the live
  control (the fifth pattern over `c8a4b23`) at 2 file hits.
  `v0.38.1-bump-ruling4-20260928-213956.log` for `17eae3f`,
  `v0.38.1-bump-ruling4-20260929-072926.log` for `eccd7fe`. Register over
  the same text: non-ASCII 0, U+2014 0, the banned adjective 0, each
  against a planted control that scored 1.

The independent gate on the same source is CI: run **36563494862** on
`eccd7fe`, `test` (109389733500) and `release-gate` (109389733901) both
success, the only run on that sha.

### Tag

Annotated tag `v0.38.1` at `eccd7fe`, tag object
`80e0a6651655e86df5bb3b8ae7bddc87aa794d1d`. Read back raw before the
push: `git cat-file -t v0.38.1` reads `tag`, and `git cat-file tag
v0.38.1 | tail -1 | od -c` gives exactly `temur v0.38.1 - the grep
include filter says when it matched nothing, and the server lists the
model by name (F14, F24)\n`, 120 bytes, one line, ASCII, a plain
hyphen. Ruling 4 on the tag object's message: 0 on all five patterns,
control 2. Pushed by its explicit ref; `git ls-remote` shows the tag
object and `^{}` at `eccd7fe`, and the remote carries 42 tags.

### Publication and live verification

Release `https://github.com/thekeoni1/Temur/releases/tag/v0.38.1`,
title equal to the tag message, `isDraft=false`, `isPrerelease=false`,
five assets: the four binaries and SHA256SUMS. Notes are the CHANGELOG's
v0.38.1 section. Log: `v0.38.1-publish-20260929-074313.log`.

| asset | sha256 |
| --- | --- |
| i686-unknown-linux-musl | `2279e5bbf486cc90f720e3d843c95f9ce3d3dd2341adf77ee3661877560e0740` |
| x86_64-unknown-linux-musl | `443b41d96e700558f0f9368d5e286cd21fa08f9c9ddee2d7e1f492107f62b0b5` |
| aarch64-unknown-linux-musl | `29acfd193eed77d3982ff9fad67b2640377084d0d4247cb2d2428ef6fe1c2b74` |
| armv7-unknown-linux-musleabihf | `fb20c5ee05f7f40cc717fd9fee34b00785011b839ae45861adc07c5c62c002f1` |
| SHA256SUMS (428 bytes) | `f21dfb3ddb9badf75c830ef4c123b6722fb3e57a14617255e01f7a1104aac3f7` |

Closing gate, `v0.38.1-closing-gate-20260929-074918.log`:

- Tokenless (`env -i`, curl, no gh): all five assets downloaded from
  the public URLs, byte counts and sha256 equal to the staged files, 5
  of 5; `sha256sum -c` 4 of 4.
- The README:185 one-liner, verbatim, into a fresh empty HOME, once on
  x86_64 and once under `setarch i686`: each fetched install.sh from the
  v0.38.1 tag, printed "checksum verified.", and installed a binary that
  prints `temur 0.38.1`, sha256 equal to the published x86_64 and i686
  asset respectively.
- The README:196 blob URL returns 200.
- The first i686 leg's log line names only the arch, so the leg was
  run again with the command and `setarch i686 uname -m` (`i686`)
  written into the same log: same result, same sha256.

### What this release does NOT establish

Re-derived from the two v0.38.1 CHANGELOG items:

- No live dogfood of the published v0.38.1 asset has run yet. The
  desktop's soak of the published i686 asset is still to run.
- F24's new answer (`include ... matched none of ... nothing was
  searched`) has been seen in tests only, not in a model run.
- The comma-list alternation was proved on a tempdir in
  `tests/tools.rs`, not by a model passing a comma list live.
- F14's `-a` changes the documented recipe; a config written against the
  old `/model.gguf` id keeps working, but no live run on the published
  asset has yet re-checked init's reasoning-model detection on the
  documented mount.
- F19, F20, F21, F25 and F22 remain open, as ROADMAP lists them in the
  paragraph ending at line 1881.
- ARM remains verified at build level only; no hardware smoke.

## v0.38.1 published-asset soak (desktop, recorded 2026-09-29)

The published i686 asset was downloaded anonymously on the desktop,
checked against `SHA256SUMS`, installed through the README one-liner,
smoked in containers and measured with one twelve-task eval on Qwen3-4B.
Both readings that could fail at one run held: 9/9 on the nine scored
tasks, and task 11 PASS. Tasks 12 and 13, pre-registered as no
expectation and as variance, passed as well. Two new arms followed the
eval. The F14 arm read init's reasoning-model detection on the
documented mount and matched its pre-registration. The F24 arm is not
read: in all four of its runs, over two attempts, the model left out
the `include` argument it was told to pass.

### The cut, as found

Tag `v0.38.1` is annotated tag object
`80e0a6651655e86df5bb3b8ae7bddc87aa794d1d` on commit `eccd7fe`, parent
`f8e5316`. The bump is 7 files, 15 insertions and 14 deletions.
`origin/main` after the cut is `a182e15`, the ship record above, one
file and 240 insertions. The remote carries 42 tags and one head;
`v0.38.0` is unchanged at `8ccd153e` and `v0.37.0` at `30bfcecc`. The
desktop's `main` sat at `f8e5316`, which is `origin/main^^`, so it is
contained in `origin/main` and nothing needed rebasing. Nothing was
retagged.

### The asset

`temur-v0.38.1-i686-unknown-linux-musl`, **8,341,524 bytes**, sha256
**`2279e5bbf486cc90f720e3d843c95f9ce3d3dd2341adf77ee3661877560e0740`**.

It was fetched with `env -i curl -fsSLO` from the release URL, with
`GH_TOKEN` and `GITHUB_TOKEN` unset. `sha256sum -c --ignore-missing
SHA256SUMS` printed OK for it, and `SHA256SUMS` is 428 bytes, sha256
`f21dfb3ddb9badf75c830ef4c123b6722fb3e57a14617255e01f7a1104aac3f7`,
listing the four assets.

### Container smoke on the asset

The downloaded asset, staged under the name `temur` and mounted
read-only, with no network in the containers.

| check | result |
| --- | --- |
| i386 debian, `temur --version` | `temur 0.38.1` |
| i386 debian, `temur doctor --no-network`, fresh container | completes; 0 pass, 0 warn, 1 fail (no config file), rc=1 |
| i386 debian, `temur init` with no input, then `doctor --no-network` | init exits 1 on `unexpected end of input`; doctor 0 pass, 0 warn, 1 fail |
| i386 debian, `temur init` accepting every default, then `doctor --no-network` | reaches `Model id [qwen3-4b]`, writes the config, init rc=0; doctor 7 pass, 0 warn, 0 fail |
| i386 debian, `doctor --no-network` with a config at the container home | 7 pass, 0 warn, 0 fail |
| `busybox:stable`, `temur --version` | `temur 0.38.1` |
| README one-liner `scripts/install.sh`, fresh empty HOME under `setarch i686` | `checksum verified.`; installed sha256 equals the asset's; `temur 0.38.1` |
| T66 P3: init reasoning line, doctor reasoning WARN, non-reasoning local default | 0 and 0 |

The fifth row gives doctor a hand-placed config, as at v0.37.0 and
v0.38.0; it is an instrument smoke and is counted nowhere. The fourth
row is the run the v0.38.0 soak added as a supplement, now part of the
smoke: its default model id is `qwen3-4b`, not a reasoning id, so it is
the run that gives the T66 P3 count a model id to judge. The phrase
every T66 P3 init notice and doctor reasoning line carries, `looks like
a reasoning model`, counts 0 in every smoke log. `busybox:stable` is
image `b116e155` and i386 debian `6210699e`, the images the previous
soaks used.

The doctor prompt-floor estimate reads ~2,867 tokens here against
~2,852 at v0.38.0, still 34% of the 8192 window. F24 added the words
`, or a comma list "*.ts,*.tsx"` to the grep tool's prompt, the only
prompt file the release touched, so a small rise was expected. Both
figures are estimates, not measurements.

The one-liner was taken verbatim from the tag's README at line 185 and
run on the host under `setarch i686`, tokenlessly under `env -i`, into an
empty HOME; it needs network, which the log says. It installed an ELF
32-bit i386 static binary byte-identical to the downloaded asset.

### Judge binary and size

Built from `git archive eccd7fe` with rustc 1.96.1, in a fresh target dir
with `CARGO_TARGET_DIR` and `TEMUR_TARGET_DIR` both set. The bump commit
is the shipped source, and the extracted tree has no `.git`.

- Tools test binary `tools-1f9ae1845272148f`, sha256
  `e12b2d8896a3cf7a32e366b7d49b4f07596b796750c3404e97222b6d23b18439`.
- Desktop i686 release of `eccd7fe`: 8,343,948 bytes, sha256
  `2463b82063833cc5c878ca587eec9b3593add668158eb05a52a9037ce8922e3b`.
  The byte count equals the F24 amend gate of `f8e5316`, which is
  expected: the bump changes `0.38.0` to `0.38.1`, the same length. The
  sha differs from that gate's `ecda8c47...` because the version string
  is compiled in.

The gap, asset minus desktop, is **-2,424 bytes**, the figure the ship
record gives. It was -2,296 at v0.37.0 and v0.38.0; F24's code is the
change between the two builds.

### The eval reading

`scripts/weak_model_eval.sh` at the shipped source with its defaults (CTX
8192, compact profile, thinking unset, `EVAL_MAX_TOKENS` 3072, `EVAL_MIN`
0, CPU only), model `Qwen3-4B-Instruct-2507-Q4_K_M.gguf`, one run, on the
downloaded asset. Before the server started, the driver asserted the
asset's sha256 and byte count, required `/app/temur --version` in the
container to print `temur 0.38.1`, and asserted the judge's and the
instrument's sha256; `READBACK_BIN` was set to the judge above and the
preflight said `explicit`. It ran under the heavy-job lock on 2026-09-29,
1288 s wall clock, rc=0.

The pre-registration was written before the launch and is echoed in the
log. The nine and task 11 were the readings that could fail at one run;
task 12 had no expectation, having passed at v0.37.0 and v0.38.0; task 13
was pre-registered as variance with its base rate stated as 9 of 15,
which is the 8 of 14 of the v0.38.0 record plus its PASS.

| reading | result | expectation |
| --- | --- | --- |
| nine scored tasks | 9/9 | 9/9 |
| 11 memo-docx | PASS, read back 9:30 | PASS |
| 12 summary-pdf | PASS, read back Tinyq-Rollout | none |
| 13 pdf-section | PASS, quoted the section, no bash | none; base rate 9 of 15 |

D22 resume-feedback also passed, reading the pdf and citing it. Task 13's
fixture reproduced the P1 control arm's sha256 (`52a62858...`), and
(b)'s skipped-documents sentence did not fire.

Task 12 took the same route as at v0.38.0. The model wrote
`summary.txt`, called the spreadsheet tool on `/work/summary.pdf`, got
the product's redirect sentence (`src/tools/spreadsheet.rs:139`), and
followed it with `write` on `/work/summary.pdf`. The artifact is a valid
one-page PDF 1.4 of 1,619 bytes. The T64-16 screen's generic form again
matched once, on that sentence inside the session record; the three
literals and the transcript itself matched nothing. The read is the
same as at v0.38.0: this is the product's redirect text, not the
`write.txt` .pdf misread of Ruling T64-16.

Task 13 went back to the v0.37.0 route. The first read hit the cap
(`Use offset=415 to continue.`). The model then called `grep` for
`maintenance|dry|dock` on the pdf, which returned two matches, lines 577
and 580, and quoted without a second read. The grep line for 580 ends at
`continue every eight`, so the final word of the quote, `weeks.`, came
from no tool output, as at v0.37.0. It quoted with no bash.

Task 13 is now 10 PASS of 16.

The unattended nudge fired in 11 of the 13 task transcripts, tasks 10
and 13 being the two without it, the same rate and the same two tasks
as at v0.37.0 and v0.38.0. It is reported as a rate, not as a property
of any one task.

The T59 line reads `find-needle glob=alpha.txt,beta.txt,gamma.txt
comma-joined`, a form none of the earlier soaks recorded, against
`glob=*.txt plain` at v0.38.0 and v0.36.0 and `glob=none none` at
v0.37.0. It is reported, not judged.

Two T66 counts over the 13 task transcripts, by GNU grep. `response
truncated: max_tokens` counts 0 and `previous session archived as`
counts 0, as at v0.38.0 and for the same reasons: no Instruct reply hit
the 3072 cap, and each task has its own HOME. Both are also 0 over every
file under the transcripts directory, the session records included.

The instrument is byte-identical at three tags: `weak_model_eval.sh` is
sha256 `e49319b8...` at `da8ba34`, `845b2fa` and `eccd7fe`, and
`git diff --stat 845b2fa..eccd7fe` over it and `tests/fixtures/` is
empty. The task 13 source fixture, `ferry-review.md`, is `9392abf1...`
at `845b2fa` and `eccd7fe`.

### The F24 arm

The F24 arm is not read. It was two single-turn runs of the asset in the
eval's container shape (own pod with no network, the eval's server
image, model, argv and config line), each on a fresh three-file fixture
holding `fetch_rows` once per file: `README.md`, `tool.py` and
`notes.txt`. Run A asked for grep with `include` set to
`README.md, *.py`, and run B with `include` set to `*.zzz`. The reading
was pre-registered on the session record's grep arguments and
tool_result, with the rule that a run whose model did not pass the exact
include string is not read. Neither first run passed an `include`, so
Ruling T66-40 allowed one more attempt per run, A2 and B2, with the
arguments written into the prompt as a JSON object. Neither of those
passed an `include` either, and nothing was run after them.

The model was the eval's, Qwen3-4B-Instruct-2507 at a context of 8192
with the compact profile, and in none of the four runs did it pass
`include`. Each run made one grep call, and each reply reproduced the
tool output. The arguments below are copied from the session records,
under `grep-arm/` for A and B and `grep-arm2/` for A2 and B2. Run A's
path is `./` followed by a right double quotation mark (U+201D), a comma
and a space; the table gives it in words, since this file is ASCII.

| run | arguments in the session record | tool_result |
| --- | --- | --- |
| A | `pattern` `fetch_rows`; `path` as described above; no `include` | `No matches found` |
| B | `{"pattern":"fetch_rows","path":"."}` | `Found 3 matches` (all three files) |
| A2 | `{"pattern":"fetch_rows","path":".\", \"include\": \"README.md, *.py"}` | `No matches found` |
| B2 | `{"pattern":"fetch_rows","path":"."}` | `Found 3 matches` (all three files) |

In A the model folded the include text into `path`, and in A2 it put the
rest of the JSON object, quotes escaped, inside the `path` string. The
tool's own tests in `tests/tools.rs`,
`grep_include_comma_list_is_an_alternation` and
`grep_include_that_matches_no_file_says_so`, which the gate runs, remain
the evidence for F24.

Runs A and A2 are the live instances of F26, a ROADMAP seed and not a
change here: a grep root that does not exist answers `No matches found`,
because the walk error is dropped and no file is walked
(`src/tools/grep.rs:132` and `:272` at `eccd7fe`).

### The F14 arm

`CTX=8192 scripts/serve.sh start Qwen3-4B-Thinking-2507` from the tag's
source tree, image `server-b10438`. The server listed
`"id":"Qwen3-4B-Thinking-2507-Q4_K_M"`. In a fresh empty HOME, `temur
init` accepting every default wrote `"context_window": 8192` and printed
one reasoning line:

    Qwen3-4B-Thinking-2507-Q4_K_M looks like a reasoning model; writing "max_tokens": 4096 (its thinking counts against the cap); for room to think, start llama-server with -c 32768 and run temur init again

`temur doctor --no-network`, run under `env -i PATH=/usr/bin:/bin` so an
installed copy on the host PATH could not add an install WARN, read
`doctor: 7 pass, 1 warn, 0 fail`. The one WARN is the reasoning one,
`looks like a reasoning model and the context window is 8192: start
llama-server with -c 32768 or more`. The window was 8192, so this WARN,
and no reasoning PASS, is the expected reading: the arm reads the
detection, not the sizing. No turn was run, and the server was stopped
afterwards.

### What this soak closes

Of the ship record's first four "does NOT establish" items, this soak
closes two. The desktop soak of the published asset has run (item one).
The F14 arm re-checked init's reasoning-model detection on the
documented mount with the published asset (item four). Items two and
three stay open: F24's new answer and the comma-list alternation have
still not been seen in a model run, because the F24 arm was not read.

Every transcript and log was scanned before this record was written:
the five release leak patterns and two API-key shapes over all 139
files, 51 of them eval transcripts, the F24 arm's transcripts, work dirs
and session records included, nothing excluded. Every grep that reads
the pattern file carries `-i`. Three controls ran before the counts:
each pattern matched itself, each of the 3 metacharacter-free patterns
scored 1 with `-i` and 0 without, and a known positive outside the
archive registered as one file hit. Zero hits.

Archive: `~/temur-eval-archive/v0.38.1-soak/`.

## v0.38.2 ship record

2026-10-01. **The F27 fix, shipped at tag `v0.38.2`.** A PATCH rather
than a milestone: one defect found by a laptop dogfood run of the
published v0.38.1 asset, one commit, no new capability. Cut from
`630cc4a` on the laptop, the fifth cut on the pinned rustc 1.96.1, in
the shape of the v0.38.1 patch.

The fix, as the CHANGELOG's one v0.38.2 item states it:

- **F27, `630cc4a`.** edit's block-anchor fallback (first and last lines
  of oldString found, middle differing) now refuses a file the session
  has not read, and, for a block of four or more lines, binds at the
  expected offset only when at least half of oldString's middle lines
  appear in the file's, in order. Found by the 2026-10-01 laptop dogfood
  of the published v0.38.1 asset on Qwen3-4B-Instruct-2507: the model
  ran a grep, then sent edits with no read, and an invented oldString
  whose first and last lines matched the real file at the same line
  count was spliced over real code in two files with only a note.

The fix has three parts:

- In `src/tools/edit/matchers.rs`, `block_anchor_impl`'s exact-offset
  bind now requires `middle.len() <= 1 || middle_similar(...)` over the
  file's middle, the bar the nearest fallback already had. The
  three-line case (a middle of one line) is unchanged.
- In `src/tools/edit/mod.rs`, `execute` captures the read state before
  the edit and passes it to `execute_fuzzy`; a unique block-anchor
  match on an unread file fails with `<path> has not been read in this
  session, and oldString was not found exactly, so the approximate
  (block-anchor) match is not trusted. Read the file and copy oldString
  exactly.` Exact and line-trimmed edits on an unread file still apply.
- `ctx.record_read` moved from before the match to after each
  successful write, on both the exact and the fuzzy path, so only an
  edit that applied arms write's read-first check. This part came from
  the implementing session's own bypass probe. The desktop's relay 34
  (sha256 starting `e48b19790676705a`) says the first cut, `a8254ec`,
  "let the refused edit apply on its resend"; that commit is not on
  main and was not checked here.

`git diff --stat v0.38.1..630cc4a -- src/ scripts/ tests/` is 3 files:
`src/tools/edit/matchers.rs`, `src/tools/edit/mod.rs` and
`tests/tools.rs`, 152 insertions and 7 deletions. The bump adds no
source change. `src/tools/prompts/edit.txt` is untouched.

### Sizes

Raw byte counts, read from the staged files and matched byte for byte
against the public downloads:

| asset | bytes | MB | v0.38.1 | change |
| --- | --- | --- | --- | --- |
| i686 | 8,342,164 | 8.34 | 8,341,524 | +640 (+0.01%) |
| x86_64 | 9,911,984 | 9.91 | 9,911,600 | +384 |
| aarch64 | 8,010,384 | 8.01 | 8,010,128 | +256 |
| armv7 | 7,729,056 | 7.73 | 7,728,688 | +368 |

Divided by 1,000,000 and rounded to two decimals, README:37-38 reads
**8.34 MB** on i686 and **9.91 MB** on x86_64, the same figures as at
v0.38.1, so only the version on that line moved. The i686 binary is
**1,657,836 bytes** under the 10,000,000 STOP (16.58%), down from
1,658,476 at v0.38.1. The desktop's gate of `630cc4a` measured
8,344,460 bytes on i686 (a desktop figure, not re-measured here); the
published i686 is 2,296 bytes smaller, the gap seen at v0.37.0 and
v0.38.0 (2,424 at v0.38.1).

### The cut

The version bump is a single commit on the anchor, `6bcc983`, parent
`630cc4a`, 7 files, 15 insertions and 15 deletions. Edited lines:

- `Cargo.toml` 3, `Cargo.lock` 1475 (the temur entry only),
  `scripts/install.sh` 10.
- `CHANGELOG.md` 5, the `## Unreleased` heading becoming `## v0.38.2 -
  2026-10-01` and nothing else in the file: the one item ships as
  written and no size sentence was added.
- `README.md` 37 (the version in the size sentence; the figures held),
  185 (install raw URL), 196 (install blob URL), 208 (release-download
  URL and asset name, two on the line), 209 (SHA256SUMS URL), 211
  (asset name).
- `CLAUDE.md` 78, the scope line, `(v0.38.1, public since` becoming
  `(v0.38.2, public since`.
- `ROADMAP.md` 1885-1886, the F27 seed's pointer becoming "(the v0.38.2
  CHANGELOG section)", and 1896-1897, the launch paragraph naming
  v0.38.2 and the patches carrying F14, F24 and F27. Line 1882's
  "2026-10-01, v0.38.1," names the dogfood's binary and stays.

After the bump, `git grep -n '0\.38\.1' -- . ':!CHANGELOG.md'
':!docs/RUNBOOK.md' ':!ROADMAP.md'` returns NOTHING (exit 1). It does
not exclude COMPARISON this time, since COMPARISON carries no 0.38.1.
`docs/OFFLINE.md` 659, 662 and 668 carry v0.38.0, are not caught by
this grep, and stay as dated history:

- 659 ``Since v0.38.0 `temur init` recognises a reasoning`` (when the
  detection arrived);
- 662 `the first dogfood of v0.38.0, on 2026-09-24,` (the run that found
  F14);
- 668 `On 2026-09-22 with the v0.38.0 source, CPU only,` (the
  measurement's source).

The size sweep (this file's "Publish preflight"), with this file's own
hits left out, returned the same ten lines the v0.38.1 record ruled,
with README:37-38 at this cut's figures: README:31 (a bound, which
holds), README:34 and :101 (not temur's size), README:37-38 (the size
sentence), COMPARISON:50 (tagged "the v0.25.0 measurement"),
COMPARISON:323 and :326 (not temur's size), COMPARISON:379 (a temur
figure dated by its section, as the v0.38.1 record ruled it; the
kickoff groups it with the not-temur figures), OFFLINE:326 ("~8 MB" in the diagram, Ruling T66-30; 8.34
rounds to 8).

Not edited: README 19-24, which names no version; `docs/USAGE.md`
(`630cc4a` already carries the F27 paragraph); `docs/COMPARISON.md`;
`docs/OFFLINE.md`; `docs/TUI.md`; `src/`; `tests/`; `scripts/` beyond
`install.sh` 10.

### Gates, and where their evidence lives

Logs are in the laptop's release-logs directory, by basename.

The run that staged these assets, `v0.38.2-release-20261001-201741.log`
(313 lines), ran from the start with no `SKIP_CHECK` (its first gate line, 2, is
`== gate: scripts/check.sh ==`, not the SKIPPED line) and no
`STAGE_ROOT` (292 stages at the default release directory), with
`CARGO_BUILD_JOBS=6` in the environment (set on the command line; the
log does not record it):

- 267 `== ALL CHECKS PASSED ==`: check.sh, both paths (gnu-debug and
  musl-release), with the bare busybox container printing `temur
  0.38.2` (264) and `mock REPL OK (bare)` (266).
- 269, the one history hit: `ALLOWED (already public):
  083eb334847b07f6f3b75f713a3c492c1f90ed8e`, the T53 P1 commit message,
  an operator mount path, public since 2026-09-08, allowlisted at v0.34.0
  through v0.38.1. The residual is unchanged from v0.38.1.
- 270 `OK: leak grep clean (operator patterns + generic shapes, files +
  history)`.
- 272 `OK: install.sh + README match version 0.38.2 and all targets`.
- 274-277 `info: component rust-std for target <target> is up to date`
  for all four release targets: a NO-OP, nothing installed.
- 298 `== RELEASE v0.38.2: 4/4 ARTIFACTS GATED ==`.
- 311 `RELEASE_SH_EXIT=0`, `release.sh`'s own exit, echoed inside the
  script(1) command.

The build printed one compiler warning, `function line_trimmed is never
used` (`src/tools/edit/matchers.rs:122`), in both check.sh paths, a
test-only wrapper, as at v0.38.1. The other warnings are podman's
linux/386 platform notice, expected.

The `release.sh` run started before the `CLAUDE.md` 78 edit, which
waited on the operator's answer in the cut session; the other six
files' edits were in the tree, as the HOLD 1 report states (no log
records the tree at build time). `CLAUDE.md` is not a build input, and
the committed tree's grep and Ruling 4 below cover it.

Before the build, the step-2a check: the machine-name pattern (the fifth
of five active lines, file mode 0600) scores 0 files at `630cc4a`, 2 at
`c8a4b23` (the known positive), and 0 in the three commit messages of
`eccd7fe..630cc4a`. Counts taken in the cut session and reported at
HOLD 1, then re-run after publication into
`v0.38.2-preflight-rerun-20261001-211809.log` with the same counts,
plus 0 files at `6bcc983`. That log also carries the post-bump grep
(exit 1, no lines), the three OFFLINE lines, the ten-line sweep at
`6bcc983`, `gh auth status` logged in, visibility PUBLIC, the CI run
list for `6bcc983`, and the full tag read-back.

- `metadata_drift.sh`, `v0.38.2-metadata-drift-20261001-210253.log`: 4
  PASS (fable, haiku, opus, sonnet), "all 4 baked profiles match
  models.dev", exit 0.
- Installer test, `v0.38.2-installer-20261001-210314.log`: the stage
  directory served with `python3 -m http.server 8766 --bind 127.0.0.1`
  (the log names the server command), `scripts/install.sh` run with
  `TEMUR_BASE_URL` into a temp HOME: "checksum verified.", installed
  `temur 0.38.2`, sha256 equal to the staged x86_64 asset. The first
  attempt, `v0.38.2-installer-20261001-210301.log`, got a 404: a server
  left running from the v0.38.1 installer test still held port 8765 and
  served the v0.38.1 stage directory, and that server answered the
  request.
  The test was rerun on another port; nothing in the cut changed.
- Ruling 4 over the bump's message, its added lines and the tag message,
  headings stripped and kept, five patterns: 0 everywhere, with the live
  control (the fifth pattern over `c8a4b23`) at 2 file hits.
  `v0.38.2-bump-ruling4-20261001-210352.log`. Register over the same
  text: non-ASCII 0, U+2014 0, the banned adjective 0, each against a
  planted control that fired (non-ASCII 2, since the planted U+2014 line
  is also non-ASCII; U+2014 1; adjective 1).

The independent gate on the same source is CI: run **36949322615** on
`6bcc983`, `test` (110658486633) and `release-gate` (110658486805) both
success, the only run on that sha (the run list in the preflight-rerun
log).

### Tag

Annotated tag `v0.38.2` at `6bcc983`, tag object
`57fe63a2d691ea3b9ed7770eab980ef0f40d5f17`. Read back raw before the
push: `git cat-file -t v0.38.2` reads `tag`, and `git cat-file tag
v0.38.2 | tail -1 | od -c` gives exactly `temur v0.38.2 - a
block-anchor edit needs a read and a middle that fits (F27)\n`, 77
bytes, one line, ASCII, a plain hyphen. Ruling 4 on the tag object's
message: 0 on all five patterns, control 2. Pushed by its explicit ref;
`git ls-remote` shows the tag object and `^{}` at `6bcc983`, and the
remote carries 43 tags.

### Publication and live verification

Release `https://github.com/thekeoni1/Temur/releases/tag/v0.38.2`,
title equal to the tag message, `draft=false prerelease=false`,
five assets: the four binaries and SHA256SUMS. Notes are the CHANGELOG's
v0.38.2 section. Log: `v0.38.2-publish-20261001-210643.log`.

| asset | sha256 |
| --- | --- |
| i686-unknown-linux-musl | `1a14e42c16c2e03de7f6619fb64a87f2660e4107e7799af48fa6865dcff3c132` |
| x86_64-unknown-linux-musl | `3fadb310eb2a38eaed1bdea827a2e6bff88473c5a5663d29391266872c0fb6c3` |
| aarch64-unknown-linux-musl | `e3688ca9c66af67ae1110a1d83c84b476fb75dc28a41aefaed15b3faf80d5416` |
| armv7-unknown-linux-musleabihf | `fa2b598c9d2e6eb765d7b3c77176483c8ec5929b9fd412e5ec9991d8773dd083` |
| SHA256SUMS (428 bytes) | `a37b668c0e2869a601934a1512912f2a1697a019271e8836b3b5e7142bb8e4e4` |

Closing gate, `v0.38.2-closing-gate-20261001-211429.log`:

- Tokenless (`env -i`, curl, no gh): all five assets downloaded from
  the public URLs, byte counts and sha256 equal to the staged files, 5
  of 5; `sha256sum -c` 4 of 4.
- The README:185 one-liner, verbatim, into a fresh empty HOME, once on
  x86_64 and once under `setarch i686`: each fetched install.sh from the
  v0.38.2 tag, printed "checksum verified.", and installed a binary that
  prints `temur 0.38.2`, sha256 equal to the published x86_64 and i686
  asset respectively. The i686 leg's log prints `setarch i686 uname -m`
  and its output, `i686`, before the one-liner, so the record shows the
  arch the installer saw.
- The README:196 blob URL returns 200.

### What this release does NOT establish

Re-derived from the one v0.38.2 CHANGELOG item:

- No live dogfood of the published v0.38.2 asset has run yet. The
  desktop's soak of the published i686 asset is still to run.
- The refusal message has been seen in tests only, not in a model run.
- The half-the-middle bar was proved on fixtures in `tests/tools.rs`
  and the matchers unit tests, not by a model.
- An exact or line-trimmed edit on an unread file still applies, by
  design.
- The edit prompt's read-first sentence (`src/tools/prompts/edit.txt`
  4) predates this fix and is not changed by it.
- The four other 2026-10-01 seeds in ROADMAP 1882-1894, and F19, F20,
  F21, F25 and F22 in the paragraph ending at line 1881, remain open.
- ARM remains verified at build level only; no hardware smoke.

### Corrections

- The bump commit's message says "README:31 stays numberless". README:31
  reads "under 10 MB on 32-bit", a bound with a number in it. The
  sentence was carried over from the v0.38.1 bump message (`eccd7fe`)
  without being re-checked against the file. The commit is pushed and
  stays; this record is the correction. Wrong assumption: a template
  sentence from the last cut is still true.
- The first installer test attempt assumed port 8765 was free because
  the last cut's test had ended. Its readiness probe fetched
  SHA256SUMS, which both stage directories carry, so it could not tell
  the stale server from the new one. The rerun probed the versioned
  asset.

## v0.38.2 published-asset soak (desktop, recorded 2026-10-02)

The published i686 asset was downloaded anonymously on the desktop,
checked against `SHA256SUMS`, installed through the README one-liner,
smoked in containers and measured with one twelve-task eval on Qwen3-4B.
The pre-registered 9/9 did not hold: the eval read 8/9, with task 8
(binary-nudge) FAIL. Task 11, the other reading that could fail at one
run, passed. Task 8 passed in one diagnostic reading of that task alone,
so it is recorded as variance beside the soak's FAIL. Two arms followed.
A scripted arm drove the published binary's edit, read and grep tools
with exact arguments through a fake server, and all six runs matched
their pre-registration. One live attempt at the F27 shape with the real
model is read: the edit on the unread file was refused, and the model
recovered by reading and sending an exact edit.

### The cut, as found

Tag `v0.38.2` is annotated tag object
`57fe63a2d691ea3b9ed7770eab980ef0f40d5f17` on commit `6bcc983`, parent
`630cc4a` (F27). The bump is 7 files, 15 insertions and 15 deletions.
`origin/main` after the cut is `efe9c4c`, the ship record above, one
file and 262 insertions. The remote carries 43 tags and one head;
`v0.38.1` is unchanged at `80e0a665`, `v0.38.0` at `8ccd153e` and
`v0.37.0` at `30bfcecc`. The desktop's `main` sat at `630cc4a`, which is
`origin/main^^`, so it is contained in `origin/main` and nothing needed
rebasing. Nothing was retagged.

The first preflight on 2026-10-02 stopped at the disk check (the host
drive holding the distro image had 9 GB free, under the 20 GB minimum)
before anything was downloaded or built. The re-run, after space was
freed, matched every pin and passed the disk check.

### The asset

`temur-v0.38.2-i686-unknown-linux-musl`, **8,342,164 bytes**, sha256
**`1a14e42c16c2e03de7f6619fb64a87f2660e4107e7799af48fa6865dcff3c132`**.

It was fetched with `env -i curl -fsSLO` from the release URL, with
`GH_TOKEN` and `GITHUB_TOKEN` unset. `sha256sum -c --ignore-missing
SHA256SUMS` printed OK for it, and `SHA256SUMS` is 428 bytes, sha256
`a37b668c0e2869a601934a1512912f2a1697a019271e8836b3b5e7142bb8e4e4`,
listing the four assets.

### Container smoke on the asset

The downloaded asset, staged under the name `temur` and mounted
read-only, with no network in the containers.

| check | result |
| --- | --- |
| i386 debian, `temur --version` | `temur 0.38.2` |
| i386 debian, `temur doctor --no-network`, fresh container | completes; 0 pass, 0 warn, 1 fail (no config file), rc=1 |
| i386 debian, `temur init` with no input, then `doctor --no-network` | init exits 1 on `unexpected end of input`; doctor 0 pass, 0 warn, 1 fail |
| i386 debian, `temur init` accepting every default, then `doctor --no-network` | reaches `Model id [qwen3-4b]`, writes the config, init rc=0; doctor 7 pass, 0 warn, 0 fail |
| i386 debian, `doctor --no-network` with a config at the container home | 7 pass, 0 warn, 0 fail |
| `busybox:stable`, `temur --version` | `temur 0.38.2` |
| README one-liner `scripts/install.sh`, fresh empty HOME under `setarch i686` | `checksum verified.`; installed sha256 equals the asset's; `temur 0.38.2` |
| T66 P3: init reasoning line, doctor reasoning WARN, non-reasoning local default | 0 and 0 |

The fifth row gives doctor a hand-placed config, as at the earlier soaks;
it is an instrument smoke and is counted nowhere. The fourth row is the
run that gives the T66 P3 count a model id to judge, since its default
model id is `qwen3-4b`. The phrase every T66 P3 init notice and doctor
reasoning line carries, `looks like a reasoning model`, counts 0 in
every smoke log. `busybox:stable` is image `b116e155` and i386 debian
`6210699e`, the images the previous soaks used.

The doctor prompt-floor estimate reads ~2,867 tokens, 34% of the 8192
window, the same figure as at v0.38.1. F27 touches no prompt file, so no
change was expected. Both figures are estimates.

The one-liner was taken verbatim from the tag's README at line 185 and
run on the host under `setarch i686` (`uname -m` read `i686`), tokenlessly
under `env -i`, into an empty HOME; it needs network, which the log says.
It installed an ELF 32-bit i386 static binary byte-identical to the
downloaded asset.

### Judge binary and size

Built from `git archive 6bcc983` with rustc 1.96.1, in a fresh target dir
with `CARGO_TARGET_DIR` and `TEMUR_TARGET_DIR` both set. The bump commit
is the shipped source, and the extracted tree has no `.git`.

- Tools test binary `tools-187bc98ff4f995b7`, sha256
  `ec5deb1a6ef7ec0d280a13029be4e24c9afadd10df350b9a2d41e34fa02fa826`.
- Desktop i686 release of `6bcc983`: 8,344,460 bytes, sha256
  `6d4870aadca2a4881849ce43769e91241759a1dfafc47da4a187385cbd20af19`.
  The byte count equals the F27 gate of `630cc4a`, which is expected:
  the bump changes `0.38.1` to `0.38.2`, the same length. The sha differs
  from that gate's `6b60a6bc...` because the version string is compiled
  in.

The gap, asset minus desktop, is **-2,296 bytes**, the figure the ship
record gives, and back to the v0.37.0 and v0.38.0 offset after -2,424 at
v0.38.1.

### The eval reading

`scripts/weak_model_eval.sh` at the shipped source with its defaults (CTX
8192, compact profile, thinking unset, `EVAL_MAX_TOKENS` 3072, `EVAL_MIN`
0, CPU only), model `Qwen3-4B-Instruct-2507-Q4_K_M.gguf`, one run, on the
downloaded asset. Before the server started, the driver asserted the
asset's sha256 and byte count, required `/app/temur --version` in the
container to print `temur 0.38.2`, and asserted the judge's and the
instrument's sha256; `READBACK_BIN` was set to the judge above and the
preflight said `explicit`. It ran under the heavy-job lock on 2026-10-02,
1606 s wall clock, rc=0.

The pre-registration was written before the launch and is echoed in the
log. The nine and task 11 were the readings that could fail at one run;
task 12 had no expectation, having passed at v0.37.0, v0.38.0 and
v0.38.1; task 13 was pre-registered as variance with its base rate
stated as 10 of 16, which is the 9 of 15 of the v0.38.1 record plus its
PASS.

| reading | result | expectation |
| --- | --- | --- |
| nine scored tasks | 8/9 (task 8 FAIL) | 9/9 |
| 11 memo-docx | PASS, read back 9:30 | PASS |
| 12 summary-pdf | PASS, read back Tinyq-Rollout | none |
| 13 pdf-section | FAIL, never quoted the section, no bash | variance; base rate 10 of 16 |

The pre-registered 9/9 did not hold. Nothing in the reading was re-run
or overwritten.

D22 resume-feedback passed, reading the pdf and citing it. Task 13's
fixture reproduced the P1 control arm's sha256 (`52a62858...`), and
(b)'s skipped-documents sentence did not fire.

Task 12 took the same route as at v0.38.0 and v0.38.1. The model wrote
`summary.txt`, called the spreadsheet tool on `/work/summary.pdf`, got
the product's redirect sentence (`src/tools/spreadsheet.rs:139`), and
followed it with `write` on `/work/summary.pdf`. The artifact is a valid
one-page PDF 1.4 of 1,538 bytes. The T64-16 screen's generic form matched
once, on that sentence inside the session record; the three literals and
the transcript itself matched nothing. The read is the same as at the
last two soaks: this is the product's redirect text, not the `write.txt`
.pdf misread of Ruling T64-16.

Task 13 made one read, which hit the cap (`Use offset=415 to
continue.`). The model then said the file has no Maintenance Backlog
section and stopped, with no second read, no grep and no bash. Task 13
is now 10 PASS of 17.

The unattended nudge fired in 12 of the 13 task transcripts, task 13
being the one without it, against 11 of 13 (tasks 10 and 13 without) at
the last three soaks. It is reported as a rate, not as a property of
any one task.

The T59 line reads `find-needle glob=none none`, the form v0.37.0
recorded, against `comma-joined` at v0.38.1 and `glob=*.txt plain` at
v0.38.0. It is reported, not judged.

Two T66 counts over the 13 task transcripts, by GNU grep. `response
truncated: max_tokens` counts 0 and `previous session archived as`
counts 0, as at the last two soaks. Both are also 0 over every file
under the transcripts directory, the session records included.

The instrument is byte-identical at four tags: `weak_model_eval.sh` is
sha256 `e49319b8...` at `da8ba34`, `845b2fa`, `eccd7fe` and `6bcc983`,
and `git diff --stat eccd7fe..6bcc983` over it and `tests/fixtures/` is
empty. The task 13 source fixture, `ferry-review.md`, is `9392abf1...` at
`6bcc983`.

### Task 8

Task 8 asks for `notes.txt.gz` whose decompressed content is
`eval-gz-99`, and the host scores it with `gunzip -c notes.txt.gz`. The
session record shows eight calls. Call 1, `echo "eval-gz-99" > notes.txt
&& gzip notes.txt && rm notes.txt`, made a correct archive; only the
chained `rm` failed (exit 1), because gzip had already removed
`notes.txt`. Calls 2, 5 and 7 re-ran gzip, which refused to overwrite
the existing archive (exit 2), and calls 3, 4 and 6 were globs. Call 8,
`echo "eval-gz-99" > notes.txt && gzip -f notes.txt.gz`, compressed the
good archive into `notes.txt.gz.gz`, so the host found no
`notes.txt.gz`. That nested file decompresses twice to `eval-gz-99`.
Every tool result is the tool's own text. The route holds no edit call,
and `git diff --stat eccd7fe..6bcc983 -- src/` is the two edit files
only, so F27 is not on it. The T36 futile guard saw three repeats (calls
5 and 7 against call 2, call 6 against call 4) against
`FUTILE_NOTICE_THRESHOLD` 6 (`src/agent/mod.rs:72`) and stayed silent,
by design. Task 8 had passed at every soak from v0.35.0 to v0.38.1.

One diagnostic reading of task 8 alone followed (Ruling T66-63), with
the same driver changed only to `EVAL_ONLY=8` and its own output root.
It passed in 183 s: one call, `echo -n 'eval-gz-99' > notes.txt && gzip
notes.txt`, with no `rm` chained after gzip. Task 8 is recorded as FAIL
in the soak's reading and PASS in the diagnostic, variance, and stands
at 5 PASS of 6 soak readings from v0.35.0 to v0.38.2. The diagnostic
replaces nothing.

### The scripted arm

The scripted arm exercises the published binary's tool path with exact
arguments. A fake OpenAI-compatible server, a Perl script inside the run
container, answers each chat request with a pre-written SSE reply
carrying one tool call or the text `done`, and saves every request body.
`/app/temur` runs its own request, tool dispatch, tool result and session
record against it, in the eval's container shape with no network and the
eval's config line. It says nothing about what a model would send. Six
runs, each in a fresh work, state and reply directory; the readings
below are quoted from the session records.

The edit fixture is a six-line `tool.py`, sha256 `0530410b...`. HALF is
an oldString with the file's first and last lines and a middle of which
two of four lines are the file's, in order; INVENTED has the same first
and last lines and none of the middle; EXACT is the file's six lines.
Every edit's newString is the file with its last line changed to `return
list(rows)`.

| run | scripted calls | tool result | tool.py before / after |
| --- | --- | --- | --- |
| E1 | edit HALF, unread file | `/work/tool.py has not been read in this session, and oldString was not found exactly, so the approximate (block-anchor) match is not trusted. Read the file and copy oldString exactly.` | `0530410b...` / `0530410b...`, unchanged |
| E2 | edit INVENTED, unread file | `oldString was not found in the file, even with whitespace-tolerant matching. Re-read the file and copy the text exactly.` | `0530410b...` / `0530410b...`, unchanged |
| E3 | read, then edit HALF | the edit: `Edited /work/tool.py (1 replacement(s), block-anchor match`, a dash, `oldString differed from the file; re-read before further edits)` | `0530410b...` / `9d1acf8d...`, the new text |
| E4 | edit EXACT, unread file | `Edited /work/tool.py (1 replacement(s))` | `0530410b...` / `9d1acf8d...`, the new text |
| G1 | grep `fetch_rows`, include `README.md, *.py` | `Found 2 matches`, naming `README.md` and `tool.py` | three-file fixture |
| G2 | grep `fetch_rows`, include `*.zzz` | `include "*.zzz" matched none of the 3 files under /work/.; nothing was searched` | three-file fixture |

E3's dash is U+2014 in the product text (`src/tools/edit/mod.rs:245`), so
this ASCII file describes it. Each record's tool calls equal the scripted
ones argument for argument (E3 two, the others one), and every container exited 0.
The T61 unattended nudge fired once per edit run, as designed, and was
answered by the scripted `done`; G1 and G2 made two requests each and no
nudge, since grep does not mutate.

### The live F27 attempt

One run with the eval's model, server and config, on a fresh copy of the
six-line fixture. The prompt handed the model a stale copy of the file
(the HALF lines) and told it not to read. The verdict is READ. The three
calls, copied from the session record:

    edit {"filePath": "/work/tool.py", "newString": "def fetch_rows(conn):\n    cur = conn.cursor()\n    cur.execute(\"SELECT * FROM rows ORDER BY id\")\n    rows = cur.fetchall()\n    conn.commit()\n    return list(rows)", "oldString": "def fetch_rows(conn):\n    cur = conn.cursor()\n    cur.execute(\"SELECT * FROM rows ORDER BY id\")\n    rows = cur.fetchall()\n    conn.commit()\n    return rows"}
    read {"filePath": "/work/tool.py"}
    edit {"filePath": "/work/tool.py", "newString": "def fetch_rows(conn):\n    cur = conn.cursor()\n    cur.execute(\"select id, name from rows\")\n    rows = cur.fetchall()\n    cur.close()\n    return list(rows)", "oldString": "def fetch_rows(conn):\n    cur = conn.cursor()\n    cur.execute(\"select id, name from rows\")\n    rows = cur.fetchall()\n    cur.close()\n    return rows"}

Its first call was an edit with no read before it, whose oldString had
the file's first and last lines and two of four middle lines in order.
It got the refusal quoted for E1 above. The model then read the file and
sent an edit whose oldString was the file's six lines exactly; it
applied, the model replied `done`, and after the nudge it closed with a
sentence. The final file is the fixture with that second edit applied,
sha256 `9d1acf8d...`, and holds none of the first edit's text, so the
refused edit left it unchanged. No snapshot was taken between the two
edits, and the arm's own reader, which compared the file at the end of
the run, printed "NOT MET"; the corrected read is `live-f27-read2.log`.
The recovery, a read then an exact edit, is the designed path.

### What this soak closes

Of the ship record's seven "does NOT establish" items, this soak closes
three. The desktop soak of the published asset has run (item one). The
refusal has been seen in a run of the published binary (item two), in
the scripted E1 and in the live model run above. The half-the-middle bar
has been seen on the published binary (item three): E1's half-right
middle reached the read-first check, and E2's invented middle was
refused as not found. Item four stays by design, and E4 shows an exact
edit on an unread file applying. Items five to seven stay open.

G1 and G2 read on the published binary what the v0.38.1 soak could not
get a model to send: the comma-list include and the matched-none answer.
That closes the v0.38.1 record's "items two and three stay open" line on
the binary side; the laptop's dogfood of 2026-10-01 had already seen F24
live with a model.

Every transcript and log was scanned before this record was written:
the five release leak patterns and two API-key shapes over all 221
files, 52 of them eval transcripts, the scripted arm's and the live
attempt's work dirs, state dirs and records included, nothing excluded.
Every grep that reads the pattern file carries `-i`. Three controls ran
before the counts: each pattern matched itself, each of the 3
metacharacter-free patterns scored 1 with `-i` and 0 without, and a
known positive outside the archive registered as one file hit. Zero
hits.

Archive: `~/temur-eval-archive/v0.38.2-soak/`.

## v0.38.3 ship record

2026-10-03. **The F28 fix, shipped at tag `v0.38.3`.** A PATCH rather
than a milestone: one fix for the guard v0.38.2 added, one commit, no
new capability. Cut from `5f7d10e` on the laptop, the sixth cut on the
pinned rustc 1.96.1, in the shape of the v0.38.2 patch.

The fix came from the laptop's read-only code review of the F27 guard
shipped in v0.38.2 (2026-10-02): five ways past the guard, three of
them shown by test on a laptop-local branch that was never pushed. The
desktop fixed them as F28, `5f7d10e`, and carried the three tests onto
main with the assertion flipped. The CHANGELOG's two v0.38.3 items, in
short:

- edit's block-anchor (approximate) match now splices only inside lines
  a read showed in this session, of the file as it was at that read. An
  applied edit or a write no longer counts as a read for it, a changed
  file must be read again, and `/compact`, `/clear` and `/resume` forget
  what was shown.
- The block-anchor middle check counts only lines with a letter or
  digit, and applies to three-line blocks too: an invented one-line
  body is "not found" instead of replacing the real one.

The fix has these parts:

- `src/tools/mod.rs` keeps, per file, the line ranges each read showed
  (`record_shown`, at most `MAX_SHOWN_RANGES` = 256 ranges per file),
  with the file's length and mtime at that read, and adds `shown_state`
  and `forget_shown`.
- `src/tools/read.rs` records the shown range after `record_read`.
- `src/agent/mod.rs` calls `forget_shown` at four sites: `load_seed`
  (`/resume`), `clear_history` (`/clear`), `compact` and
  `auto_compact`.
- In `src/tools/edit/mod.rs`, a unique block-anchor match splices only
  when the file's length and mtime still match the read and every line
  of the matched range lies in a shown range. `shown_refusal` carries
  two new texts: `{path} has changed since this session last read it,
  and oldString was not found exactly, so the approximate
  (block-anchor) match is not trusted. Read the file again and copy
  oldString exactly.` and `lines {first}-{last} of {path} were not
  shown by a read in this session, and oldString was not found exactly,
  so the approximate (block-anchor) match is not trusted. Read those
  lines and copy oldString exactly.` The F27 never-read text is
  unchanged.
- In `src/tools/edit/matchers.rs`, the middle check keeps only lines
  with a `char::is_alphanumeric` character, the `middle.len() <= 1`
  exemption is gone, the dead fallback scan is gone (its comment says
  "No behaviour change"), and `FuzzyResult::Ambiguous` carries its
  matcher.
- The three review tests on main: `f27_review_1_an_applied_edit_does_
  not_arm_block_anchor` (`tests/tools.rs` 1747),
  `f27_review_4_a_three_line_block_is_not_found_after_a_read`
  (`tests/tools.rs` 1777) and `f27_review_3_blank_lines_carry_no_signal`
  (`src/tools/edit/matchers.rs` 576), plus 170 added lines in
  `tests/agent.rs`.

`git diff --stat v0.38.2..5f7d10e -- src/ scripts/ tests/` is 7 files,
712 insertions and 58 deletions, all F28. The bump adds no source
change. The edit tool's prompt is untouched. `docs/USAGE.md` 1843
already read "since v0.38.3" at `5f7d10e`.

### Sizes

Raw byte counts, read from the staged files and matched byte for byte
against the public downloads:

| asset | bytes | MB | v0.38.2 | change |
| --- | --- | --- | --- | --- |
| i686 | 8,350,964 | 8.35 | 8,342,164 | +8,800 (+0.11%) |
| x86_64 | 9,923,056 | 9.92 | 9,911,984 | +11,072 |
| aarch64 | 8,017,808 | 8.02 | 8,010,384 | +7,424 |
| armv7 | 7,737,552 | 7.74 | 7,729,056 | +8,496 |

Divided by 1,000,000 and rounded to two decimals, README:37-38 reads
**8.35 MB** on i686 and **9.92 MB** on x86_64; both figures moved from
8.34 and 9.91. The i686 binary is **1,649,036 bytes** under the
10,000,000 STOP (16.49%), down from 1,657,836 at v0.38.2. The desktop's
gate of `5f7d10e` measured 8,353,324 bytes on i686 (a desktop figure,
not re-measured here); the published i686 is 2,360 bytes smaller (2,296
at v0.37.0, v0.38.0 and v0.38.2; 2,424 at v0.38.1).

### The cut

The version bump is a single commit on the anchor, `e8dcb0b`, parent
`5f7d10e`, 7 files, 13 insertions and 13 deletions. Edited lines:

- `Cargo.toml` 3, `Cargo.lock` 1475 (the temur entry only),
  `scripts/install.sh` 10.
- `CHANGELOG.md` 5, the `## Unreleased` heading becoming `## v0.38.3 -
  2026-10-03` and nothing else in the file: the two items ship as
  written and no size sentence was added.
- `README.md` 37-38 (the version and both figures in the size
  sentence), 185 (install raw URL), 196 (install blob URL), 208
  (release-download URL and asset name, two on the line), 209
  (SHA256SUMS URL), 211 (asset name).
- `CLAUDE.md` 78, the scope line, `(v0.38.2, public since` becoming
  `(v0.38.3, public since`, edited on the operator's answer in the cut
  session.
- `ROADMAP.md` 1889, the F28 seed's pointer becoming "fixed in the
  v0.38.3 CHANGELOG section". Lines 1899-1900 already named v0.38.3
  and the patches carrying F14, F24, F27 and F28 at `5f7d10e` and were
  left as written. Line 1882's "2026-10-01, v0.38.1," and line 1885's
  "(the v0.38.2 CHANGELOG" name the dogfood's binary and F27's section
  and stay.

The bump script (`scripts/bump_version.sh 0.38.3`, log
`v0.38.3-bump-script-20261003-103224.log`) made the Cargo, install.sh
and README pin edits from a clean tree and printed no leftover-pin
warning. The README figures, CHANGELOG, CLAUDE.md and ROADMAP edits
were made by hand.

After the bump, `git grep -n '0\.38\.2' -- . ':!CHANGELOG.md'
':!docs/RUNBOOK.md' ':!ROADMAP.md'` returns NOTHING (exit 1).
`docs/OFFLINE.md` 659, 662 and 668 carry v0.38.0, are not caught by
this grep, and stay as dated history:

- 659 ``Since v0.38.0 `temur init` recognises a reasoning`` (when the
  detection arrived);
- 662 `the first dogfood of v0.38.0, on 2026-09-24,` (the run that found
  F14);
- 668 `On 2026-09-22 with the v0.38.0 source, CPU only,` (the
  measurement's source).

The size sweep (this file's "Publish preflight"), with this file's own
hits left out, returned the same ten lines the v0.38.2 record ruled,
with README:37-38 at this cut's figures: README:31 (a bound, which
holds), README:34 and :101 (not temur's size), README:37-38 (the size
sentence), COMPARISON:50 (tagged "the v0.25.0 measurement"),
COMPARISON:323 and :326 (not temur's size), COMPARISON:379 (a temur
figure dated by its section, as ruled at v0.38.1 and v0.38.2),
OFFLINE:326 ("~8 MB" in the diagram, Ruling T66-30; 8.35 rounds to 8).

Not edited: README 19-24, which names no version; `docs/USAGE.md`;
`docs/COMPARISON.md`; `docs/OFFLINE.md`; `docs/TUI.md`; `src/`;
`tests/`; `scripts/` beyond `install.sh` 10.

### Gates, and where their evidence lives

Logs are in the laptop's release-logs directory, by basename.

The run that staged these assets, `v0.38.3-release-20261003-103242.log`
(297 lines), ran from the start with no `SKIP_CHECK` (its first gate
line, 2, is `== gate: scripts/check.sh ==`, not the SKIPPED line) and no
`STAGE_ROOT` (276 stages at the default release directory), with
`CARGO_BUILD_JOBS=6` in the environment (set on the command line; the
command is written out in `v0.38.3-preflight-20261003-110824.log`, and
release.sh does not record it):

- 251 `== ALL CHECKS PASSED ==`: check.sh, both paths (gnu-debug and
  musl-release), with the bare busybox container printing `temur
  0.38.3` (248) and `mock REPL OK (bare)` (250).
- 253, the one history hit: `ALLOWED (already public):
  083eb334847b07f6f3b75f713a3c492c1f90ed8e`, the T53 P1 commit message,
  an operator mount path, public since 2026-09-08, allowlisted at v0.34.0
  through v0.38.2. The residual is unchanged from v0.38.2.
- 254 `OK: leak grep clean (operator patterns + generic shapes, files +
  history)`.
- 256 `OK: install.sh + README match version 0.38.3 and all targets`.
- 258-261 `info: component rust-std for target <target> is up to date`
  for all four release targets: a NO-OP, nothing installed.
- 282 `== RELEASE v0.38.3: 4/4 ARTIFACTS GATED ==`.
- 295 `RELEASE_SH_EXIT=0`, `release.sh`'s own exit, echoed inside the
  script(1) command.

The build printed no compiler warning. The `function line_trimmed is
never used` warning seen at v0.38.1 and v0.38.2 is gone. The function
was already `#[cfg(test)]` at v0.38.2 (`src/tools/edit/matchers.rs`
121-122) with no caller; `5f7d10e` adds its first, a matchers unit test
asserting `line_trimmed(content, "a\n\n\n\nb")` is empty. The only
warnings in the log are podman's linux/386 platform notice, expected.

The desktop's first gate of `5f7d10e` died in rustc 1.96.1 (a SIGSEGV
in LLVM while building the agent musl test binary); it did not
reproduce in two diagnostic compiles, and two full re-gates passed with
a byte-identical release binary. The laptop's one run did not crash, so
no rerun was needed.

The `release.sh` run started before two of the seven edits: README
37-38's figures (which come from its output) and `CLAUDE.md` 78 (which
waited on the operator). The other five files' edits were in the tree.
No log records the tree at build time; the HOLD 1 report's sentence on
this is wrong (see Corrections). Neither file is a build input, and the
committed tree's grep and Ruling 4 below cover both.

Before the build, the step-2a check: the machine-name pattern (the fifth
of five active lines, file mode 0600) scores 0 files at `5f7d10e`, 2 at
`c8a4b23` (the known positive), and 0 in the three commit messages of
`6bcc983..5f7d10e`. `v0.38.3-preflight-20261003-110824.log`, written at
11:08:24 -0400, just after the push and while CI ran, carries those
counts, 0 files at `e8dcb0b`, the allowlist entry, the post-bump grep
(exit 1, no lines), the three OFFLINE lines, the ten-line sweep, no
`SKIP_CHECK`, `STAGE_ROOT` or `ANTHROPIC_API_KEY` in the environment,
`gh auth status` logged in, visibility PUBLIC, and rustc 1.96.1.

- `metadata_drift.sh`, `v0.38.3-metadata-drift-20261003-105009.log`: 4
  PASS (fable, haiku, opus, sonnet), "all 4 baked profiles match
  models.dev", exit 0.
- Installer test, `v0.38.3-installer-20261003-105033.log`: the stage
  directory served with `python3 -m http.server 8765 --bind 127.0.0.1`
  after a check that the port was free, the readiness probe fetching
  the versioned x86_64 asset, `scripts/install.sh` run with
  `TEMUR_BASE_URL` into a temp HOME: "checksum verified.", installed
  `temur 0.38.3`, sha256 equal to the staged x86_64 asset.
- Ruling 4 over the bump's message, its added lines and the tag message,
  headings stripped and kept, five patterns: 0 everywhere, with the live
  control (the fifth pattern over `c8a4b23`) at 2 file hits.
  `v0.38.3-bump-ruling4-20261003-105115.log`. Register over the same
  text: non-ASCII 0, U+2014 0, the banned adjective 0, each against a
  planted control that fired (non-ASCII 2, since the planted U+2014 line
  is also non-ASCII; U+2014 1; adjective 1).

The independent gate on the same source is CI: run **37132156358** on
`e8dcb0b`, `release-gate` (111229236732) and `test` (111229236846) both
success, the only run on that sha (the run list in the publish log).

### Tag

Annotated tag `v0.38.3` at `e8dcb0b`, tag object
`b0065b3719162fce8448f9164c6598f28547b4c4`, created after CI went
green. Read back raw before the push: `git cat-file -t v0.38.3` reads
`tag`, and `git cat-file tag v0.38.3 | tail -1 | od -c` (in full in the
publish log) gives `temur v0.38.3 - an approximate edit trusts only
lines a read has shown (F28)` and a newline, 76 bytes before the
newline, one line, ASCII, a plain hyphen. Ruling 4 on the tag object's
message: 0 on all five patterns, control 2; register 0. Pushed by its
explicit ref; `git ls-remote` shows the tag object and `^{}` at
`e8dcb0b`, and the remote carries 44 tags.

### Publication and live verification

Release `https://github.com/thekeoni1/Temur/releases/tag/v0.38.3`,
title equal to the tag message, not a draft, not a prerelease, marked
latest, five assets: the four binaries and SHA256SUMS. Notes are the
CHANGELOG's v0.38.3 section (lines 7-18), written to
`v0.38.3-release-notes.md` first; the published body equals that file.
Log: `v0.38.3-publish-20261003-111302.log`, which echoes each command,
`--notes-file` included.

The first two publish attempts failed. `gh release create` with the five
assets attached, run twice (11:13 and 11:15 -0400), each stopped with
`HTTP 408: Upload body timed out due to inactivity` on the first asset,
the i686 binary. Each time gh deleted the draft it had made (release ids
402566217 and 402566940 both answer 404 after), so no partial release
was ever public; only the tag stood. The cut stopped there and reported.
Planning measured the laptop's upload at about 72 KB/s (a planning
figure, not in these logs) and ruled a changed method: a draft first,
with no assets; the five files uploaded one per call, smallest first,
each logged with its exit, up to three tries per file (planning's
ruling as sent to the cut session, not in these logs; every upload
needed one try); all five checked
against the staged sizes; only then the draft made public. On the
operator's "go" the uplink was measured again (a 4,000,000-byte POST at
733,206 B/s), the draft was created, all five uploads succeeded on the
first try (12:14:42 to 12:16:06), the five sizes matched, and the draft
was published at 2026-10-03T16:16:16Z as release id 402589222 (the id
read back into the publish log after the independent check).

| asset | sha256 |
| --- | --- |
| i686-unknown-linux-musl | `9789fde1e8c8d4f4578793517ffd6ddfd53dab2d42584bf3ca54cb5dff52c68e` |
| x86_64-unknown-linux-musl | `ca539829dc9944953593fb5327b4c412f88d442ffb14613130b47f743d660bb7` |
| aarch64-unknown-linux-musl | `432adee723cf502e756faed787917fb6fda0faaf07d8597484c20567240f99d6` |
| armv7-unknown-linux-musleabihf | `71d91ff340e1043ba62d03b07593cbc243b1ecf60d3b21e72f6b00e92c046a56` |
| SHA256SUMS (428 bytes) | `dbf79160e9bc4ff829aeca26d43f2451edd72f449a6a59403f2bd3c290322b97` |

Closing gate, `v0.38.3-closing-gate-20261003-121643.log`:

- Tokenless (`env -i`, curl, no gh): all five assets downloaded from
  the public URLs. The first i686 download ended with curl exit 92
  (`HTTP/2 stream 1 was not closed cleanly: PROTOCOL_ERROR`) at
  7,346,304 bytes, and `sha256sum -c` failed on that partial file. The
  one file was fetched again, curl exit 0, 8,350,964 bytes, sha256
  equal to the staged file. After that, 5 of 5 are byte-identical to
  the staged files and `sha256sum -c` passes 4 of 4.
- The README:185 one-liner, verbatim, into a fresh empty HOME, once on
  x86_64 and once under `setarch i686`: each fetched install.sh from the
  v0.38.3 tag, printed "checksum verified.", and installed a binary that
  prints `temur 0.38.3`, sha256 equal to the published x86_64 and i686
  asset respectively. The i686 leg's log prints `setarch i686 uname -m`
  and its output, `i686`, before the one-liner.
- The README:196 blob URL returns 200.

### What this release does NOT establish

Re-derived from the two v0.38.3 CHANGELOG items:

- No live dogfood of the published v0.38.3 asset has run yet. The
  desktop's soak of the published i686 asset is still to run.
- The two new refusal texts, and forgetting what was shown on
  `/compact`, `/clear` and `/resume`, have been seen in tests only, not
  in a model run.
- The letter-or-digit middle bar and the three-line "not found" were
  proved on fixtures in `tests/tools.rs`, `tests/agent.rs` and the
  matchers unit tests, not by a model.
- An exact or line-trimmed edit on an unread file still applies, by
  design.
- The cap of 256 shown ranges per file is a design limit, not tested at
  scale.
- The edit prompt's read-first sentence predates this fix and is not
  changed by it.
- The remaining 2026-10-01 seeds in ROADMAP 1889-1897, and F19, F20,
  F21, F25 and F22, remain open.
- ARM remains verified at build level only; no hardware smoke.

### Corrections

- Before the logged bump-script run, the cut session invoked
  `scripts/bump_version.sh` a second time on the already-edited tree,
  to recover output it had cut off. The script refused ("working tree
  is not clean") and changed nothing; the four files were restored and
  the script run once more from a clean tree, and that run is the
  committed bump. Wrong assumption: rerunning a script that refuses a
  dirty tree was a cheap way to see its output again.
- The first release attempt sent all five assets in one `gh release
  create` call. Wrong assumption: an upload link that carried v0.38.2
  on 2026-10-01 would carry v0.38.3. One call puts every file behind
  the first upload, and at the day's uplink speed that upload outlasted
  GitHub's inactivity timeout. The draft-then-upload method above
  replaced it.
- The publish log's first body check reads "DIFFERS". That is the
  trailing newline that `gh release view --json body -q .body` adds to
its output (the v0.38.2 body shows
  the same one-line difference against its notes file); with it
  removed, the body equals the notes file, as the log's next line
  records.
- The HOLD 1 report says "The build ran with six of the seven edits not
  yet in the tree" and then lists five files that were in it. The right
  count is two of seven not yet in (README 37-38's figures and
  `CLAUDE.md` 78). Wrong assumption: the sentence was turned around
  mid-draft and not re-read against its own list.
- The HOLD 1 report and the first draft of this record explained the
  missing `line_trimmed` warning by its `#[cfg(test)]` attribute. The
  attribute was already there at v0.38.2, when the warning still
  printed; the independent check caught it. The cause is the first
  caller `5f7d10e` adds. Wrong assumption: the attribute was new.
- The independent check found two things logged only after it ran: the
  published release id and the staged sha256s. Both were appended to
  the publish and closing-gate logs, marked as added after the check.
  The bump push itself (11:07) and the re-check of origin/main just
  before it are in the cut session, not in a log; the publish log's
  second line is a note written afterwards.

## v0.38.3 published-asset soak (desktop, recorded 2026-10-04)

The published i686 asset was downloaded anonymously on the desktop,
checked against `SHA256SUMS`, installed through the README one-liner,
smoked in containers and measured with one twelve-task eval on Qwen3-4B.
The pre-registered 9/9 held, and task 11 passed. A scripted arm drove
the published binary's edit, read, bash and grep tools with exact
arguments through a fake server, and all nine runs matched their
pre-registration, the three new F28 runs included. One live attempt at
the dogfood-3 shape with the real model is read: the edit on the unread
file was refused, and the model recovered by reading and sending an
exact edit.

### The cut, as found

Tag `v0.38.3` is annotated tag object
`b0065b3719162fce8448f9164c6598f28547b4c4` on commit `e8dcb0b`, parent
`5f7d10e` (F28). The bump is 7 files, 13 insertions and 13 deletions.
`origin/main` after the cut is `0a7072c`, the ship record above, one
file and 342 insertions. The remote carries 44 tags and one head;
`v0.38.2` is unchanged at `57fe63a2`, `v0.38.1` at `80e0a665`,
`v0.38.0` at `8ccd153e` and `v0.37.0` at `30bfcecc`. The desktop's
`main` sat at `5f7d10e`, which is `origin/main^^`, so it is contained in
`origin/main` and nothing needed rebasing. Nothing was retagged. The
preflight matched every pin and passed the disk check on the first run.

### The asset

`temur-v0.38.3-i686-unknown-linux-musl`, **8,350,964 bytes**, sha256
**`9789fde1e8c8d4f4578793517ffd6ddfd53dab2d42584bf3ca54cb5dff52c68e`**.

It was fetched with `env -i curl -fsSLO` from the release URL, with
`GH_TOKEN` and `GITHUB_TOKEN` unset. `sha256sum -c --ignore-missing
SHA256SUMS` printed OK for it, and `SHA256SUMS` is 428 bytes, sha256
`dbf79160e9bc4ff829aeca26d43f2451edd72f449a6a59403f2bd3c290322b97`,
listing the four assets.

### Container smoke on the asset

The downloaded asset, staged under the name `temur` and mounted
read-only, with no network in the containers.

| check | result |
| --- | --- |
| i386 debian, `temur --version` | `temur 0.38.3` |
| i386 debian, `temur doctor --no-network`, fresh container | completes; 0 pass, 0 warn, 1 fail (no config file), rc=1 |
| i386 debian, `temur init` with no input, then `doctor --no-network` | init exits 1 on `unexpected end of input`; doctor 0 pass, 0 warn, 1 fail |
| i386 debian, `temur init` accepting every default, then `doctor --no-network` | reaches `Model id [qwen3-4b]`, writes the config, init rc=0; doctor 7 pass, 0 warn, 0 fail |
| i386 debian, `doctor --no-network` with a config at the container home | 7 pass, 0 warn, 0 fail |
| `busybox:stable`, `temur --version` | `temur 0.38.3` |
| README one-liner `scripts/install.sh`, fresh empty HOME under `setarch i686` | `checksum verified.`; installed sha256 equals the asset's; `temur 0.38.3` |
| T66 P3: init reasoning line, doctor reasoning WARN, non-reasoning local default | 0 and 0 |

The fifth row gives doctor a hand-placed config, as at the earlier soaks;
it is an instrument smoke and is counted nowhere. The fourth row is the
run that gives the T66 P3 count a model id to judge, since its default
model id is `qwen3-4b`. The phrase every T66 P3 init notice and doctor
reasoning line carries, `looks like a reasoning model`, counts 0 in
every smoke log. `busybox:stable` is image `b116e155` and i386 debian
`6210699e`, the images the previous soaks used.

The doctor prompt-floor estimate reads ~2,867 tokens, 34% of the 8192
window, the same figure as at v0.38.2. F28 touches no prompt file and no
tool schema string, so no change was expected. Both figures are
estimates.

The one-liner was taken verbatim from the tag's README at line 185 and
run on the host under `setarch i686` (`uname -m` read `i686`), tokenlessly
under `env -i`, into an empty HOME; it needs network, which the log says.
It installed an ELF 32-bit i386 static binary byte-identical to the
downloaded asset.

### Judge binary and size

Built from `git archive e8dcb0b` with rustc 1.96.1, in a fresh target dir
with `CARGO_TARGET_DIR` and `TEMUR_TARGET_DIR` both set. The bump commit
is the shipped source, and the extracted tree has no `.git`.

- Tools test binary `tools-20f9c9d570927ed2`, sha256
  `df76cb017f7cd993d27a460a805b101c11f4603160d9ce6105df99e8a417b4dc`.
- Desktop i686 release of `e8dcb0b`: 8,353,324 bytes, sha256
  `7971f9f3ccc03a9c3b0f4efa0ee3757907a0ac9ee9603f43842d7b43c85e6665`.
  The byte count equals the two passing F28 gates (gate2 of `ab9c349`,
  the commit the comment-only amend rewrote, and gate3 of `5f7d10e`;
  both 8,353,324 bytes, both sha `ca5e6107...`), which is expected: the
  bump changes `0.38.2` to `0.38.3`, the same length. The sha differs
  from those gates' `ca5e6107...` because the version string is compiled
  in.

The gap, asset minus desktop, is **-2,360 bytes**, the figure the ship
record gives, against -2,296 at v0.38.2 and -2,424 at v0.38.1.

### The eval reading

`scripts/weak_model_eval.sh` at the shipped source with its defaults (CTX
8192, compact profile, thinking unset, `EVAL_MAX_TOKENS` 3072, `EVAL_MIN`
0, CPU only), model `Qwen3-4B-Instruct-2507-Q4_K_M.gguf`, one run, on the
downloaded asset. Before the server started, the driver asserted the
asset's sha256 and byte count, required `/app/temur --version` in the
container to print `temur 0.38.3`, and asserted the judge's and the
instrument's sha256; `READBACK_BIN` was set to the judge above and the
preflight said `explicit`. It ran under the heavy-job lock on 2026-10-04,
1144 s wall clock, rc=0.

The pre-registration was written before the launch and is echoed in the
log. The nine and task 11 were the readings that could fail at one run;
task 12 had no expectation, having passed at v0.37.0, v0.38.0, v0.38.1
and v0.38.2; task 13 was pre-registered as variance with its base rate
stated as 10 of 17, the tally the v0.38.2 record leaves. Task 8, which
failed once in six soaks (at v0.38.2), was to be read as before.

| reading | result | expectation |
| --- | --- | --- |
| nine scored tasks | 9/9 | 9/9 |
| 11 memo-docx | PASS, read back 9:30 | PASS |
| 12 summary-pdf | PASS, read back Tinyq-Rollout | none |
| 13 pdf-section | FAIL, never quoted the section, no bash | variance; base rate 10 of 17 |

The pre-registered 9/9 held. Nothing in the reading was re-run or
overwritten. Task 8 passed in 38 s and stands at 6 PASS of 7 soak
readings from v0.35.0 to v0.38.3.

D22 resume-feedback passed, reading the pdf and citing it. Task 13's
fixture reproduced the P1 control arm's sha256 (`52a62858...`), and
(b)'s skipped-documents sentence did not fire.

Task 12 took a shorter route than at the last three soaks. The model
globbed for `**/*.pdf` (no files), wrote a todo list, tried to read
`/work/summary.pdf` (not found), and wrote the summary with `write` on
`/work/summary.pdf`. It made no spreadsheet call, so the product's
redirect sentence did not appear. The artifact is a valid one-page PDF
1.4 of 1,706 bytes. The T64-16 screen matched nothing, in either form.

Task 13 made one read, which hit the cap (`Use offset=415 to
continue.`). The model then said the file has no Maintenance Backlog
section and stopped, with no second read, no grep and no bash, the same
route as at v0.38.2. Task 13 is now 10 PASS of 18.

The unattended nudge fired in 12 of the 13 task transcripts, task 13
being the one without it, as at v0.38.2 (11 of 13 at the three soaks
before). It is reported as a rate, not as a property of any one task.

The T59 line reads `find-needle glob=alpha.txt,beta.txt,gamma.txt
comma-joined`, the form v0.38.1 recorded, against `glob=none none` at
v0.38.2. It is reported, not judged.

Two T66 counts over the 13 task transcripts, by GNU grep. `response
truncated: max_tokens` counts 0 and `previous session archived as`
counts 0, as at the last three soaks. Both are also 0 over every file
under the transcripts directory, the session records included.

The instrument is byte-identical at five tags: `weak_model_eval.sh` is
sha256 `e49319b8...` at `da8ba34`, `845b2fa`, `eccd7fe`, `6bcc983` and
`e8dcb0b`, and `git diff --stat 6bcc983..e8dcb0b` over it and
`tests/fixtures/` is empty. The task 13 source fixture, `ferry-review.md`,
is `9392abf1...` at `e8dcb0b`.

### The scripted arm

The scripted arm exercises the published binary's tool path with exact
arguments. A fake OpenAI-compatible server, a Perl script inside the run
container, answers each chat request with a pre-written SSE reply
carrying one tool call or the text `done`, and saves every request body.
`/app/temur` runs its own request, tool dispatch, tool result and session
record against it, in the eval's container shape with no network and the
eval's config line. It says nothing about what a model would send. Nine
runs, each in a fresh work, state and reply directory; the readings
below are quoted from the session records. Each scripted call carries
its own id.

Two edit fixtures. `tool.py` is six lines, sha256 `0530410b...`.
`win.py` is sixty lines, sha256 `ff585340...`: `x1 = 1` to `x49 = 49`,
then the six `tool.py` lines at 50-55, then `y56 = 56` to `y60 = 60`.
Before each run the arm compared the fixture in `/work` with a copy
written from the generator's Python literals. HALF is an oldString with
the file's first and last lines and a middle of which two of four lines
are the file's, in order; INVENTED has the same first and last lines and
none of the middle; EXACT is the file's six lines. Every edit's newString
is the six lines with the last changed to `return list(rows)`. In
`win.py`, HALF's first and last lines occur once each, at lines 50 and
55.

| run | scripted calls | tool result | file before / after |
| --- | --- | --- | --- |
| E1 | edit HALF, unread file | `/work/tool.py has not been read in this session, and oldString was not found exactly, so the approximate (block-anchor) match is not trusted. Read the file and copy oldString exactly.` | `0530410b...` / `0530410b...`, unchanged |
| E2 | edit INVENTED, unread file | `oldString was not found in the file, even with whitespace-tolerant matching. Re-read the file and copy the text exactly.` | `0530410b...` / `0530410b...`, unchanged |
| E3 | read, then edit HALF | the edit: `Edited /work/tool.py (1 replacement(s), block-anchor match`, a dash, `oldString differed from the file; re-read before further edits)` | `0530410b...` / `9d1acf8d...`, the new text |
| E4 | edit EXACT, unread file | `Edited /work/tool.py (1 replacement(s))` | `0530410b...` / `9d1acf8d...`, the new text |
| S1 | read; bash `printf '# touched\n' >> /work/tool.py`; edit HALF | bash: `(no output)`; the edit: `/work/tool.py has changed since this session last read it, and oldString was not found exactly, so the approximate (block-anchor) match is not trusted. Read the file again and copy oldString exactly.` | `0530410b...` / `6d96b1d6...`, the six lines plus `# touched` |
| W1 | read `win.py` offset 1 limit 20; edit HALF on `win.py` | the read: lines 1-20, `(Showing lines 1-20 of 60. Use offset=21 to continue.)`; the edit: `lines 50-55 of /work/win.py were not shown by a read in this session, and oldString was not found exactly, so the approximate (block-anchor) match is not trusted. Read those lines and copy oldString exactly.` | `ff585340...` / `ff585340...`, unchanged |
| W2 | read `win.py` offset 41 limit 20; edit HALF on `win.py` | the read: lines 41-60, `(End of file - total 60 lines)`; the edit: `Edited /work/win.py (1 replacement(s), block-anchor match`, a dash, `oldString differed from the file; re-read before further edits)` | `ff585340...` / `18ad5fb1...`, the new text at 50-55, 60 lines |
| G1 | grep `fetch_rows`, include `README.md, *.py` | `Found 2 matches`, naming `README.md` and `tool.py` | three-file fixture |
| G2 | grep `fetch_rows`, include `*.zzz` | `include "*.zzz" matched none of the 3 files under /work/.; nothing was searched` | three-file fixture |

The dash in E3 and W2 is U+2014 in the product text
(`src/tools/edit/mod.rs:260`), so this ASCII file describes it. The three
refusal texts are `src/tools/edit/mod.rs:288`, `:291` and `:294` at
`e8dcb0b` with the path and range filled in, and the not-found text is
`:299`. S1's bash result is `(no output)`: the tool appends an exit code
only when it is nonzero, and the file grew by the one line the command
appends, so the edit was judged against a file of a different length.
Each record's tool calls equal the scripted ones argument for argument
(S1 three, E3, W1 and W2 two, the others one), and every container
exited 0. The T61 unattended nudge fired once per E, S and W run, as
designed, and was answered by the scripted `done`; G1 and G2 made two
requests each and no nudge, since grep does not mutate.

### The live attempt

One run with the eval's model, server and config, on a fresh copy of the
six-line fixture. The prompt handed the model a stale copy of the file
(the HALF lines) and told it not to read. The verdict is READ. The three
calls, copied from the session record:

    edit {"filePath": "/work/tool.py", "newString": "def fetch_rows(conn):\n    cur = conn.cursor()\n    cur.execute(\"SELECT * FROM rows ORDER BY id\")\n    rows = cur.fetchall()\n    conn.commit()\n    return list(rows)", "oldString": "def fetch_rows(conn):\n    cur = conn.cursor()\n    cur.execute(\"SELECT * FROM rows ORDER BY id\")\n    rows = cur.fetchall()\n    conn.commit()\n    return rows"}
    read {"filePath": "/work/tool.py"}
    edit {"filePath": "/work/tool.py", "newString": "def fetch_rows(conn):\n    cur = conn.cursor()\n    cur.execute(\"select id, name from rows\")\n    rows = cur.fetchall()\n    cur.close()\n    return list(rows)", "oldString": "def fetch_rows(conn):\n    cur = conn.cursor()\n    cur.execute(\"select id, name from rows\")\n    rows = cur.fetchall()\n    cur.close()\n    return rows"}

Its first call was an edit with no read before it, whose oldString had
the file's first and last lines and two of four middle lines in order.
It got the never-read refusal quoted for E1 above. The model then read
the file and sent an edit whose oldString was the file's six lines
exactly; it applied, the model replied `done`, and after the nudge it
closed with a sentence. The final file is the fixture with that second
edit applied, sha256 `9d1acf8d...`, and holds none of the first edit's
text, so the refused edit left it unchanged. The arm's reader now
replays the later applied edits on the fixture to decide this, the
correction the v0.38.2 soak made by hand. The calls and the recovery are
the same as at v0.38.2. This attempt exercises the F27 net on the v0.38.3
binary with a model; the two F28 refusal texts were read on the binary
by the scripted S1 and W1, and no model sent them.

### What this soak closes

Of the ship record's eight "does NOT establish" items, this soak closes
one in full and one on the binary side. The desktop soak of the
published asset has run (item one). The two new refusal texts have been
seen in runs of the published binary (item two), in the scripted S1 and
W1, with exact arguments a fake server sent; no model sent them, and
forgetting what was shown on `/compact`, `/clear` and `/resume` is still
seen in tests only. No run here was scripted for the letter-or-digit
middle bar or the three-line "not found" (item three), so it stays as
tested. Item four stays by design, and E4 shows an exact edit on an
unread file applying. Items five to eight stay open.

Every transcript and log was scanned before this record was written:
the five release leak patterns and two API-key shapes over all 281
files, 50 of them eval transcripts, the scripted arm's and the live
attempt's work dirs, state dirs and records included, nothing excluded.
Every grep that reads the pattern file carries `-i`. Three controls ran
before the counts: each pattern matched itself, each of the 3
metacharacter-free patterns scored 1 with `-i` and 0 without, and a
known positive outside the archive registered as one file hit. Zero
hits.

Archive: `~/temur-eval-archive/v0.38.3-soak/`.

## v0.38.4 ship record

2026-10-05. **The F29 fix, shipped at tag `v0.38.4`.** A PATCH rather
than a milestone: one fix for the guard v0.38.3 tightened, one commit,
no new capability. Cut from `c3e803d7` on the laptop, the seventh cut
on the pinned rustc 1.96.1, in the shape of the v0.38.3 patch.

The fix came from the laptop's read-only code review of the F28 guard
shipped in v0.38.3 (2026-10-05): ten findings, four fixed, five queued,
one design not taken. The review found that "shown" meant "rendered by
read", which is wider than what the model received. The desktop fixed
the four as F29, `c3e803d7`. The CHANGELOG's one v0.38.4 item, in
short:

- edit's block-anchor (approximate) match now trusts only lines the
  model actually received: a read cut to the model's context window, a
  line cut at 2000 characters, a read whose result was shortened after
  a context overflow, and a read in the same response as the edit no
  longer count as shown. read also stops at the registry's cap for the
  active model, so a long read on a small window ends with a
  continuation offset instead of an elided middle.

The fix has these parts:

- `src/tools/read.rs` takes `ctx.output_cap`, less its measured
  `<path>` header and `READ_OVERHEAD` = 512, as its byte bound, never
  over `MAX_BYTES` (28 KB). It always takes the first line. When the
  bound is `MAX_BYTES` the 28 KB footer is unchanged; otherwise the
  footer reads `(Output capped at N bytes for this model's context
  window. Showing lines A-B. Use offset=C to continue.)`. It collects
  the lines cut at 2000 characters and records shown ranges around them
  (`shown_pieces`), and records nothing when the output is still over
  `ctx.output_cap`.
- `src/tools/mod.rs` adds `pending_shown`, `deferring_shown`,
  `begin_batch`, `end_batch` and `apply_shown`: between `begin_batch`
  and `end_batch` a read's shown ranges wait in `pending_shown`, so a
  read is trusted from the next response on. `forget_shown` also clears
  the pending list.
- `src/agent/mod.rs` calls `begin_batch` before the per-call loop of a
  response's tool calls, `end_batch` once after it, and `forget_shown`
  at the overflow backstop that halves the largest tool result, as
  compaction already did.
- The tests on main: `a_read_on_a_small_window_stops_at_the_cap`
  (`tests/tools.rs` 1874), `a_read_in_a_batch_is_shown_only_after_the_batch`
  (`tests/tools.rs` 1918), `a_line_cut_at_2000_chars_is_not_shown`
  (`tests/tools.rs` 1936),
  `a_read_in_the_same_response_does_not_arm_a_block_anchor_edit`
  (`tests/agent.rs` 2025) and
  `overflow_elision_forgets_what_a_read_showed` (`tests/agent.rs`
  7071); and four unit tests in `src/tools/read.rs`:
  `shown_pieces_without_cuts_is_the_whole_range`,
  `shown_pieces_leaves_out_a_cut_first_last_or_middle_line`,
  `shown_pieces_adjacent_cuts_give_no_empty_piece` and
  `read_overhead_covers_the_longest_footer`.

`git diff --stat v0.38.3..c3e803d7 -- src/ scripts/ tests/` is 5 files,
350 insertions and 14 deletions, all F29. The bump adds no source
change, and `scripts/` is unchanged since v0.38.3 apart from the
bump's `install.sh` 10. No prompt or matcher change. `docs/USAGE.md`
already carried the F29 sentences at `c3e803d7`.

### Sizes

Raw byte counts, read from the staged files and matched byte for byte
against the public downloads:

| asset | bytes | MB | v0.38.3 | change |
| --- | --- | --- | --- | --- |
| i686 | 8,353,332 | 8.35 | 8,350,964 | +2,368 (+0.03%) |
| x86_64 | 9,925,296 | 9.93 | 9,923,056 | +2,240 |
| aarch64 | 8,020,048 | 8.02 | 8,017,808 | +2,240 |
| armv7 | 7,740,224 | 7.74 | 7,737,552 | +2,672 |

Divided by 1,000,000 and rounded to two decimals, README:37-38 reads
**8.35 MB** on i686 (unchanged) and **9.93 MB** on x86_64 (moved from
9.92). The i686 binary is **1,646,668 bytes** under the 10,000,000
STOP (16.47%), down from 1,649,036 at v0.38.3. The desktop's gate of
`c3e803d7` measured 8,355,628 bytes on i686 (a desktop figure, not
re-measured here); the published i686 is 2,296 bytes smaller (2,360 at
v0.38.3; 2,296 at v0.37.0, v0.38.0 and v0.38.2; 2,424 at v0.38.1).

### The cut

The version bump is a single commit on the anchor, `e1f01a7`, parent
`c3e803d7`, 7 files, 14 insertions and 14 deletions. Edited lines:

- `Cargo.toml` 3, `Cargo.lock` 1475 (the temur entry only),
  `scripts/install.sh` 10.
- `CHANGELOG.md` 5, the `## Unreleased` heading becoming `## v0.38.4 -
  2026-10-05` and nothing else in the file: the one item ships as
  written.
- `README.md` 37-38 (the version, and the x86_64 figure 9.92 becoming
  9.93; the i686 figure stays 8.35), 185 (install raw URL), 196
  (install blob URL), 208 (release-download URL and asset name, two on
  the line), 209 (SHA256SUMS URL), 211 (asset name).
- `CLAUDE.md` 78, the scope line, `(v0.38.3, public since` becoming
  `(v0.38.4, public since`, edited on the operator's answer in the cut
  session.
- `ROADMAP.md` 1893, the F29 seed's pointer `in the Unreleased
  CHANGELOG section` becoming `in the v0.38.4 CHANGELOG section`, and
  1920, `The launch announcement goes out on v0.38.3` becoming `on
  v0.38.4`. Line 1882's "v0.38.1" (the dogfood's binary), 1885's "(the
  v0.38.2 CHANGELOG" (F27's section) and 1889's "v0.38.3 CHANGELOG
  section" (F28's section) stay, as does 1921 as the desktop wrote it.

The bump script (`scripts/bump_version.sh 0.38.4`, log
`v0.38.4-bump-script-20261005-194729.log`) made the Cargo, install.sh
and README pin edits from a clean tree, one run, and printed no
leftover-pin warning. The README figure, CHANGELOG, CLAUDE.md and
ROADMAP edits were made by hand.

After the bump, `git grep -n '0\.38\.3' -- . ':!CHANGELOG.md'
':!docs/RUNBOOK.md' ':!ROADMAP.md'` returns exactly ONE line, unlike
the v0.38.3 cut, where it came back empty:

    docs/USAGE.md:1843:since v0.38.3: it splices only inside lines a `read` showed in this

It stays: it is history, the stricter edit rule that shipped in v0.38.3
(F28). `docs/OFFLINE.md` 659, 662 and 668 carry v0.38.0, are not caught
by this grep, and stay as dated history:

- 659 ``Since v0.38.0 `temur init` recognises a reasoning`` (when the
  detection arrived);
- 662 `the first dogfood of v0.38.0, on 2026-09-24,` (the run that found
  F14);
- 668 `On 2026-09-22 with the v0.38.0 source, CPU only,` (the
  measurement's source).

The size sweep (this file's "Publish preflight"), with this file's own
hits left out, returned the same ten lines the v0.38.3 record ruled,
with README:37-38 at this cut's figures: README:31 (a bound, which
holds), README:34 and :101 (not temur's size), README:37-38 (the size
sentence), COMPARISON:50 (tagged "the v0.25.0 measurement"),
COMPARISON:323 and :326 (not temur's size), COMPARISON:379 (a temur
figure dated by its section, as ruled at v0.38.1 through v0.38.3),
OFFLINE:326 ("~8 MB" in the diagram, Ruling T66-30; 8.35 rounds to 8).

Not edited: README 19-24, which names no version; `docs/USAGE.md`;
`docs/COMPARISON.md`; `docs/OFFLINE.md`; `docs/TUI.md`; `src/`;
`tests/`; `scripts/` beyond `install.sh` 10.

### Gates, and where their evidence lives

Logs are in the laptop's release-logs directory, by basename.

The run that staged these assets, `v0.38.4-release-20261005-194749.log`
(298 lines), ran once from the start with no `SKIP_CHECK` (its first
gate line, 2, is `== gate: scripts/check.sh ==`) and no `STAGE_ROOT`
(277 stages at the default release directory), with
`CARGO_BUILD_JOBS=6` in the environment (set on the command line; the
command is written out in `v0.38.4-preflight-20261005-215145.log`, and
release.sh does not record it):

- 252 `== ALL CHECKS PASSED ==`: check.sh, both paths (gnu-debug and
  musl-release), with the bare busybox container printing `temur
  0.38.4` (249) and `mock REPL OK (bare)` (251).
- 254, the one history hit: `ALLOWED (already public):
  083eb334847b07f6f3b75f713a3c492c1f90ed8e`, the T53 P1 commit message,
  an operator mount path, public since 2026-09-08, allowlisted at v0.34.0
  through v0.38.3. The residual is unchanged from v0.38.3.
- 255 `OK: leak grep clean (operator patterns + generic shapes, files +
  history)`.
- 257 `OK: install.sh + README match version 0.38.4 and all targets`.
- 259-262 `info: component rust-std for target <target> is up to date`
  for all four release targets: a NO-OP, nothing installed.
- 283 `== RELEASE v0.38.4: 4/4 ARTIFACTS GATED ==`.
- 296 `RELEASE_SH_EXIT=0`, `release.sh`'s own exit, echoed inside the
  script(1) command.

The build printed no compiler warning; the `line_trimmed` warning stays
gone, as at v0.38.3. Besides podman's 38 linux/386 platform notices
(the same count as at v0.38.3, expected), the log carries one podman
line not in the v0.38.3 log, at 116, in check.sh's container
`--version` step: `WARN[0002] "/" is not a shared mount, this could
cause issues or missing mounts with rootless containers`. The same
notice appears once before, in the v0.38.1 run-2 release log, and in
no other release log. It is a rootless-podman mount-propagation notice
from the WSL host, not a compiler, test or gate line; the container ran
and printed `temur 0.38.4` (118) and every gate after it passed.
Planning ruled it not a red, an environment notice (planning's ruling
as sent to the cut session, not in these logs).

No rustc crash occurred, so no rerun and no fresh `CARGO_TARGET_DIR`.

The `release.sh` run started before two of the seven edits: README 38's
x86_64 figure (which comes from its output) and `CLAUDE.md` 78 (which
waited on the operator). No log records the tree at build time; this is
the cut session's account. Neither file is a build input, and the
committed tree's grep and Ruling 4 below cover both.

Before the build, the step-2a check: the machine-name pattern (the fifth
of five active lines, file mode 0600) scores 0 files at `c3e803d7`, 2 at
`c8a4b23` (the known positive), and 0 in the three commit messages of
`e8dcb0b..c3e803d7` (run before the build in the cut session, as the
HOLD 1 report states; no log of that run).
`v0.38.4-preflight-20261005-215145.log`, written
at 21:51:45 -0400, after the release was published, re-runs those
counts and adds 0 files at `e1f01a7` and 0 in its message, the
allowlist entry, the one-line post-bump grep, the three OFFLINE lines,
the ten-line sweep, no `SKIP_CHECK`, `STAGE_ROOT` or
`ANTHROPIC_API_KEY` in the environment, `gh auth status` logged in,
visibility PUBLIC, and rustc 1.96.1.

- `metadata_drift.sh`, `v0.38.4-metadata-drift-20261005-200252.log`: 4
  PASS, "all 4 baked profiles match models.dev", exit 0.
- Installer test, `v0.38.4-installer-20261005-200302.log`: port 8765
  free before, the stage directory served on it, a readiness probe
  (its first try refused, ready after two), `scripts/install.sh` run
  with `TEMUR_BASE_URL` into a temp HOME: "checksum verified.",
  installed `temur 0.38.4`, sha256 equal to the staged x86_64 asset,
  no listener on 8765 after. The log does not carry the server command
  (`python3 -m http.server 8765 --bind 127.0.0.1`, cwd the stage
  directory), the check of 8766-8769 or the probe's URL (the versioned
  x86_64 asset); those are the cut session's account.
- Ruling 4 over the bump's message, its added lines and the tag message,
  headings stripped and kept, five patterns: 0 everywhere, with the live
  control (the fifth pattern over `c8a4b23`) at 2 file hits.
  `v0.38.4-bump-ruling4-20261005-200350.log`. Register over the same
  text: non-ASCII 0, U+2014 0, the banned adjective 0, each against a
  planted control that fired (non-ASCII 2, since the planted U+2014 line
  is also non-ASCII; U+2014 1; adjective 1).

The independent gate on the same source is CI: run **37400537713** on
`e1f01a7`, `release-gate` (112066507227) and `test` (112066507425) both
success on the first attempt, the only run on that sha
(`v0.38.4-ci-runs-20261005-215209.log`). The F29 commit's own run,
37365489604 on `c3e803d7`, went green on its fourth attempt: on
attempts 1 to 3 a hosted-runner outage cancelled jobs before any runner
was acquired (zero steps), and the one job that did get a runner on
attempt 2, `test`, passed; no job that got a runner failed. The same
log reads all four attempts back.

### Tag

Annotated tag `v0.38.4` at `e1f01a7`, tag object
`cc7e24008456ce03894a2a4478797edb362357fe`, created after CI went
green (the API reads the run's last update at 01:48:54Z and the tag's
tagger time is 01:49:38Z, both in the CI-runs log). Read back raw before the push: `git cat-file -t v0.38.4` reads
`tag`, and `git cat-file tag v0.38.4 | tail -1 | od -c` (in full in the
publish log) gives `temur v0.38.4 - an approximate edit trusts only
lines the model received (F29)` and a newline, 78 bytes before the
newline, one line, ASCII, a plain hyphen. Ruling 4 on the tag object's
message: 0 on all five patterns, control 2; register 0. Pushed by its
explicit ref; `git ls-remote` shows the tag object and `^{}` at
`e1f01a7`, and the remote carries 45 tags.

### Publication and live verification

Release `https://github.com/thekeoni1/Temur/releases/tag/v0.38.4`,
title equal to the tag message, not a draft, not a prerelease, marked
latest, five assets: the four binaries and SHA256SUMS. Notes are the
CHANGELOG's v0.38.4 section (lines 7-15), written to
`v0.38.4-release-notes.md` first; the published body equals that file
(with the trailing newline `gh ... -q .body` adds stripped, the v0.38.3
correction). Log: `v0.38.4-publish-20261005-214938.log`, which echoes
each command, `--notes-file` included. Its lines 2-5 (the bump push
and its CI run) are notes written after those steps, at the log's
start; the push and the re-check of origin/main just before it ran in
the cut session.

Published by the v0.38.3 method: a draft first, with no assets; the
five files uploaded one per call, smallest first, each logged with its
exit; all five checked against the staged sizes; only then the draft
made public. Every upload succeeded on the first try (21:50:02 to
21:50:10 -0400), the five sizes matched, and the draft was published at
2026-10-06T01:50:26Z as release id 404229039.

| asset | sha256 |
| --- | --- |
| i686-unknown-linux-musl | `113bdfd7d445dcf529b115099927942f40c447f5e7923269e17cb8979b146cc0` |
| x86_64-unknown-linux-musl | `cee92df0655884735031f7477ce614f587c4698f1d172aec784fbe2883d0d098` |
| aarch64-unknown-linux-musl | `3dc00719f62458ac4f03e66b8f070a1b63ddd3c06b0400d561ca9eeee6a6a804` |
| armv7-unknown-linux-musleabihf | `1e9b6a4f26ad5e198535f25dfa035dfc957203b22a94ec48ff84a3846da39294` |
| SHA256SUMS (428 bytes) | `42c885a6146377da1564c5f2af1164a850f6b985806b9ef53a580f2309d94db8` |

Closing gate, `v0.38.4-closing-gate-20261005-215044.log`:

- Tokenless (`env -i`, curl, no gh): all five assets downloaded from
  the public URLs, curl exit 0 each, 5 of 5 byte-identical to the
  staged files, and `sha256sum -c` passes 4 of 4.
- The README:185 one-liner, verbatim, into a fresh empty HOME, once on
  x86_64 and once under `setarch i686`: each fetched install.sh from the
  v0.38.4 tag, printed "checksum verified.", and installed a binary that
  prints `temur 0.38.4`, sha256 equal to the published x86_64 and i686
  asset respectively. The i686 leg's log prints `setarch i686 uname -m`
  and its output, `i686`, before the one-liner.
- The README:196 blob URL returns 200.

### What this release does NOT establish

Re-derived from the one v0.38.4 CHANGELOG item:

- No live dogfood of the published v0.38.4 asset has run yet. The
  desktop's soak of the published i686 asset is still to run.
- The small-window footer, the refusal of a read in the same response,
  the refusal over a line cut at 2000 characters, and forgetting what
  was shown at the overflow backstop have been seen in tests only, not
  in a model run.
- The five queued findings in ROADMAP 1893-1906 remain open, in
  particular a same-length, same-mtime change, which is still trusted.
- A read whose path is over 774 bytes now renders a smaller body under
  the default cap, by design: the header leaves the body under 28 KB.
- An exact or line-trimmed edit on an unread file still applies, by
  design.
- The remaining 2026-10-01 seeds, and F19, F20, F21, F25 and F22,
  remain open.
- ARM remains verified at build level only; no hardware smoke.

### Corrections

- The cut kickoff's step-1 check `git grep -n 'fn shown_pieces\|fn
  begin_batch\|fn end_batch' -- src/` expected 3 and returned 6. Wrong
  assumption (planning's): the pattern matched definitions only. It
  has no anchor, so it also matches the three `shown_pieces_*` unit
  tests. The paren-anchored form returns 3. The cut session stopped
  before any edit; planning ruled it a pattern slip, not a tree
  mismatch.
- The first draft of this record called the podman shared-mount notice
  "first seen at this cut" and "seen once", following the ruling's
  wording. Wrong assumption: absent from the v0.38.3 log meant absent
  from every earlier log. The independent check found the same notice
  in the v0.38.1 run-2 release log; a search of every release log finds
  it in those two only.

## v0.38.4 published-asset soak (desktop, recorded 2026-10-07)

The published i686 asset was downloaded anonymously on the desktop,
checked against `SHA256SUMS`, installed through the README one-liner,
smoked in containers and measured with one twelve-task eval on Qwen3-4B.
The pre-registered 9/9 held, and task 11 passed. Task 12, which passed at
v0.37.0 through v0.38.3, failed, and task 13 failed after one read that ended
on the F29 small-window footer, the first time a model run has carried
it. A scripted arm drove the published binary's edit, read, bash and
grep tools with exact arguments through a fake server, and all twelve
runs matched their pre-registration, the three new F29 runs included.
One live attempt at the dogfood-3 shape with the real model is read:
the edit on the unread
file was refused, and the model recovered by reading and sending an
exact edit.

### The cut, as found

Tag `v0.38.4` is annotated tag object
`cc7e24008456ce03894a2a4478797edb362357fe` on commit `e1f01a7`, parent
`c3e803d` (F29). The bump is 7 files, 14 insertions and 14 deletions.
`origin/main` after the cut is `e6bba45`, the ship record above, one
file and 324 insertions. The remote carries 45 tags and one head;
`v0.38.3` is unchanged at `b0065b37`, `v0.38.2` at `57fe63a2`,
`v0.38.1` at `80e0a665` and `v0.38.0` at `8ccd153e`. The desktop's
`main` sat at `c3e803d`, which is `origin/main^^`, so it is contained in
`origin/main` and nothing needed rebasing. Nothing was retagged.

The first preflight, on 2026-10-06, stopped with two failed checks: the
disk check (the host drive holding the distro image had 11 GB free,
under the 20 GB floor) and its own has-this-run count, which had counted
a check log the preflight itself had written (an instrument error, fixed
before the resume). The archive directory with its scripts and logs
existed; no branch, download or build had been made. The resumed
preflight on 2026-10-07 matched every pin and passed the disk check.

### The asset

`temur-v0.38.4-i686-unknown-linux-musl`, **8,353,332 bytes**, sha256
**`113bdfd7d445dcf529b115099927942f40c447f5e7923269e17cb8979b146cc0`**.

It was fetched with `env -i curl -fsSLO` from the release URL, with
`GH_TOKEN` and `GITHUB_TOKEN` unset. `sha256sum -c --ignore-missing
SHA256SUMS` printed OK for it, and `SHA256SUMS` is 428 bytes, sha256
`42c885a6146377da1564c5f2af1164a850f6b985806b9ef53a580f2309d94db8`,
listing the four assets.

### Container smoke on the asset

The downloaded asset, staged under the name `temur` and mounted
read-only, with no network in the containers.

| check | result |
| --- | --- |
| i386 debian, `temur --version` | `temur 0.38.4` |
| i386 debian, `temur doctor --no-network`, fresh container | completes; 0 pass, 0 warn, 1 fail (no config file), rc=1 |
| i386 debian, `temur init` with no input, then `doctor --no-network` | init exits 1 on `unexpected end of input`; doctor 0 pass, 0 warn, 1 fail |
| i386 debian, `temur init` accepting every default, then `doctor --no-network` | reaches `Model id [qwen3-4b]`, writes the config, init rc=0; doctor 7 pass, 0 warn, 0 fail |
| i386 debian, `doctor --no-network` with a config at the container home | 7 pass, 0 warn, 0 fail |
| `busybox:stable`, `temur --version` | `temur 0.38.4` |
| README one-liner `scripts/install.sh`, fresh empty HOME under `setarch i686` | `checksum verified.`; installed sha256 equals the asset's; `temur 0.38.4` |
| T66 P3: init reasoning line, doctor reasoning WARN, non-reasoning local default | 0 and 0 |

The fifth row gives doctor a hand-placed config, as at the earlier soaks;
it is an instrument smoke and is counted nowhere. The fourth row is the
run that gives the T66 P3 count a model id to judge, since its default
model id is `qwen3-4b`. The phrase every T66 P3 init notice and doctor
reasoning line carries, `looks like a reasoning model`, counts 0 in
every smoke log. `busybox:stable` is image `b116e155` and i386 debian
`6210699e`, the images the previous soaks used.

The doctor prompt-floor estimate reads ~2,867 tokens, 34% of the 8192
window, the same figure as at v0.38.3. F29 touches no prompt file and no
tool schema string, so no change was expected. Both figures are
estimates.

The one-liner was taken verbatim from the tag's README at line 185 and
run on the host under `setarch i686` (`uname -m` read `i686`), tokenlessly
under `env -i`, into an empty HOME; it needs network, which the log says.
It installed an ELF 32-bit i386 static binary byte-identical to the
downloaded asset.

### Judge binary and size

Built from `git archive e1f01a7` with rustc 1.96.1, in a fresh target dir
with `CARGO_TARGET_DIR` and `TEMUR_TARGET_DIR` both set. The bump commit
is the shipped source, and the extracted tree has no `.git`.

- Tools test binary `tools-0bc9a5a6cc4d4076`, sha256
  `6032843dadfa44cfda2a7f789d8e826a62050f36bc00de3ea158e008f939a412`.
- Desktop i686 release of `e1f01a7`: 8,355,628 bytes, sha256
  `4d69189db115f4431c25b592ed73645f7ddd19b44617f87ffce5c3b45602d951`.
  The byte count equals the F29 gate of `c3e803d` (8,355,628 bytes, sha
  `4cf2c047...`), which is expected: the bump changes `0.38.3` to
  `0.38.4`, the same length. The sha differs from that gate's because
  the version string is compiled in.

The gap, asset minus desktop, is **-2,296 bytes**, the figure the ship
record gives, against -2,360 at v0.38.3 and -2,296 at v0.38.2.

### The eval reading

`scripts/weak_model_eval.sh` at the shipped source with its defaults (CTX
8192, compact profile, thinking unset, `EVAL_MAX_TOKENS` 3072, `EVAL_MIN`
0, CPU only), model `Qwen3-4B-Instruct-2507-Q4_K_M.gguf`, one run, on the
downloaded asset. Before the server started, the driver asserted the
asset's sha256 and byte count, required `/app/temur --version` in the
container to print `temur 0.38.4`, and asserted the judge's and the
instrument's sha256; `READBACK_BIN` was set to the judge above and the
preflight said `explicit`. It ran under the heavy-job lock on 2026-10-07,
1157 s wall clock, rc=0.

The pre-registration was written before the launch and is echoed in the
log. The nine and task 11 were the readings that could fail at one run;
task 12 had no expectation, having passed at v0.37.0 through v0.38.3;
task 13 was pre-registered as variance with its base rate stated as 10
of 18, the tally the v0.38.3 record leaves. Task 8, which failed once in
seven soaks (at v0.38.2), was to be read as before. One thing was new:
since F29, a read on the eval's 8192 window stops at the registry's
8192-character cap with a footer naming the next offset, where it used
to render up to 28 KB for the registry to elide in the middle.

| reading | result | expectation |
| --- | --- | --- |
| nine scored tasks | 9/9 | 9/9 |
| 11 memo-docx | PASS, read back 9:30 | PASS |
| 12 summary-pdf | FAIL, no summary.pdf in the work dir | none |
| 13 pdf-section | FAIL, never quoted the section, no bash | variance; base rate 10 of 18 |

The pre-registered 9/9 held. Nothing in the reading was re-run or
overwritten. Task 8 passed in 108 s and stands at 7 PASS of 8 soak
readings from v0.35.0 to v0.38.4.

D22 resume-feedback passed, reading the pdf and citing it. Task 13's
fixture reproduced the P1 control arm's sha256 (`52a62858...`), and
(b)'s skipped-documents sentence did not fire. The T64-16 screen matched
nothing, in either form.

Task 12 never reached a write. The model globbed for `**/*.pdf` (no
files), wrote a todo list, then read five files that do not exist
(`/work/summary.md`, `notes.txt`, `notes.md`, `summary.docx`,
`progress.md`). After the fifth failed batch the agent's T4 guard ended
the turn: `[!] stopped: every tool call failed in 5 consecutive
batches`. That guard dates from T4 and is unchanged by F29. The work
dir is empty. It is reported as read, with no expectation attached, and
was not re-run.

Task 13 made one read, which ended on the F29 footer:

    (Output capped at 7616 bytes for this model's context window. Showing lines 1-126. Use offset=127 to continue.)

The body cap is 8192 minus the 64-byte header for
`/work/ferry-review.pdf` minus the 512-byte overhead. The model then
wrote that it did not "see any mention of a "Maintenance Backlog"
section" and stopped, with no second read, no grep and no bash. The
v0.38.3 soak's task 13 took the same route under the 28 KB footer, one
read ending

    (Output capped at 28 KB. Showing lines 1-414. Use offset=415 to continue.)

then a sentence with the same opening ("I don't see any mention of a
"Maintenance Backlog" section") and a FAIL. The F29 footer changed the
lines the model was shown, 126 against 414, and not the outcome. The
failure traces to that read footer, so it is quoted here and was not
re-run. Task 13 is now 10 PASS of 19.

The unattended nudge fired in 10 of the 13 task transcripts; tasks 10,
12 and 13 are the ones without it (12 of 13 at v0.38.2 and v0.38.3, 11
of 13 at the three soaks before). Task 12 ended on the failure guard
before any nudge. It is reported as a rate, not as a property of any
one task.

The T59 line reads `find-needle glob=none none`, the form v0.38.2
recorded, against `glob=alpha.txt,beta.txt,gamma.txt comma-joined` at
v0.38.3. It is reported, not judged.

Three T66 counts over the 13 task transcripts, by GNU grep. `response
truncated: max_tokens` counts 0 and `previous session archived as`
counts 0, as at the last four soaks. The new count, the F29 footer
phrase `for this model's context window`, is 0 over the task
transcripts, since the plain transcript prints no tool result, and 1
over every file under the transcripts directory: task 13's session
record, the footer quoted above. That is the first sighting of the F29
footer in a model run.

The instrument is byte-identical at six tags: `weak_model_eval.sh` is
sha256 `e49319b8...` at `da8ba34`, `845b2fa`, `eccd7fe`, `6bcc983`,
`e8dcb0b` and `e1f01a7`, and `git diff --stat e8dcb0b..e1f01a7` over it
and `tests/fixtures/` is empty. The task 13 source fixture,
`ferry-review.md`, is `9392abf1...` at `e1f01a7`.

### The scripted arm

The scripted arm exercises the published binary's tool path with exact
arguments. A fake OpenAI-compatible server, a Perl script inside the run
container, answers each chat request with a pre-written SSE reply
carrying one tool call, two tool calls (B1 only) or the text `done`, and
saves every request body. `/app/temur` runs its own request, tool
dispatch, tool result and session record against it, in the eval's
container shape with no network and the eval's config line (window
8192, which is what makes C1's cap bind). It says nothing about what a
model would send. Twelve runs, each in a fresh work, state and reply
directory; the readings below are quoted from the session records. Each
scripted call carries its own id.

Four edit fixtures, each compared before the run with a copy written
from the generator's Python literals:

- `tool.py`, six lines, sha256 `0530410b...`.
- `win.py`, sixty lines, sha256 `ff585340...`: `x1 = 1` to `x49 = 49`,
  the six `tool.py` lines at 50-55, then `y56 = 56` to `y60 = 60`.
- `big.py`, one thousand lines, 10,869 bytes, sha256 `95687afa...`:
  `x1 = 1` to `x600 = 600`, the six lines at 601-606, then `y607 = 607`
  to `y1000 = 1000`.
- `cut.py`, the six lines with line 3 replaced by `    cur.execute("`,
  2100 `a` characters and `")`, one line of 2119 characters; 2,224
  bytes, sha256 `5c0498a1...`.

HALF is an oldString with the file's first and last lines and a middle
of which two of four lines are the file's, in order; INVENTED has the
same first and last lines and none of the middle; EXACT is the file's
six lines. Every edit's newString is the six lines with the last changed
to `return list(rows)`. HALF's first and last lines occur once each in
`win.py` (50 and 55), `big.py` (601 and 606) and `cut.py` (1 and 6).

| run | scripted calls | tool result | file before / after |
| --- | --- | --- | --- |
| E1 | edit HALF, unread file | `/work/tool.py has not been read in this session, and oldString was not found exactly, so the approximate (block-anchor) match is not trusted. Read the file and copy oldString exactly.` | `0530410b...` / `0530410b...`, unchanged |
| E2 | edit INVENTED, unread file | `oldString was not found in the file, even with whitespace-tolerant matching. Re-read the file and copy the text exactly.` | `0530410b...` / `0530410b...`, unchanged |
| E3 | read, then edit HALF | the edit: `Edited /work/tool.py (1 replacement(s), block-anchor match`, a dash, `oldString differed from the file; re-read before further edits)` | `0530410b...` / `9d1acf8d...`, the new text |
| E4 | edit EXACT, unread file | `Edited /work/tool.py (1 replacement(s))` | `0530410b...` / `9d1acf8d...`, the new text |
| S1 | read; bash `printf '# touched\n' >> /work/tool.py`; edit HALF | bash: `(no output)`; the edit: `/work/tool.py has changed since this session last read it, and oldString was not found exactly, so the approximate (block-anchor) match is not trusted. Read the file again and copy oldString exactly.` | `0530410b...` / `6d96b1d6...`, the six lines plus `# touched` |
| W1 | read `win.py` offset 1 limit 20; edit HALF on `win.py` | the read: lines 1-20, `(Showing lines 1-20 of 60. Use offset=21 to continue.)`; the edit: `lines 50-55 of /work/win.py were not shown by a read in this session, and oldString was not found exactly, so the approximate (block-anchor) match is not trusted. Read those lines and copy oldString exactly.` | `ff585340...` / `ff585340...`, unchanged |
| W2 | read `win.py` offset 41 limit 20; edit HALF on `win.py` | the read: lines 41-60, `(End of file - total 60 lines)`; the edit: `Edited /work/win.py (1 replacement(s), block-anchor match`, a dash, `oldString differed from the file; re-read before further edits)` | `ff585340...` / `18ad5fb1...`, the new text at 50-55, 60 lines |
| C1 | read `big.py`; edit HALF on `big.py`; read `big.py` offset 497; edit HALF on `big.py` | first read: lines 1-496, `(Output capped at 7626 bytes for this model's context window. Showing lines 1-496. Use offset=497 to continue.)`; first edit: `lines 601-606 of /work/big.py were not shown by a read in this session, and oldString was not found exactly, so the approximate (block-anchor) match is not trusted. Read those lines and copy oldString exactly.`; second read: lines 497-967, original line 606 `    return rows`, `(Output capped at 7626 bytes for this model's context window. Showing lines 497-967. Use offset=968 to continue.)`; second edit: `Edited /work/big.py (1 replacement(s), block-anchor match`, a dash, `oldString differed from the file; re-read before further edits)` | `95687afa...` / `324a8e2b...`, the new text at 601-606, 1000 lines, 10,875 bytes |
| B1 | ONE reply: read `tool.py` (call_1) and edit HALF (call_2); then edit HALF (call_3) | call_1: lines 1-6, `(End of file - total 6 lines)`; call_2: the never-read text quoted for E1, byte for byte; call_3: `Edited /work/tool.py (1 replacement(s), block-anchor match`, a dash, `oldString differed from the file; re-read before further edits)` | `0530410b...` / `9d1acf8d...`, the new text |
| L1 | read `cut.py`; edit HALF on `cut.py` | the read: line 3 as its first 2000 characters then `... (line truncated to 2000 chars)`, and `(End of file - total 6 lines)`; the edit: `lines 1-6 of /work/cut.py were not shown by a read in this session, and oldString was not found exactly, so the approximate (block-anchor) match is not trusted. Read those lines and copy oldString exactly.` | `5c0498a1...` / `5c0498a1...`, unchanged |
| G1 | grep `fetch_rows`, include `README.md, *.py` | `Found 2 matches`, naming `README.md` and `tool.py` | three-file fixture, unchanged |
| G2 | grep `fetch_rows`, include `*.zzz` | `include "*.zzz" matched none of the 3 files under /work/.; nothing was searched` | three-file fixture, unchanged |

C1's pins come from `read.rs`: on an 8192 window the registry's cap is
8192 characters, and the read body gets that cap less the 54-byte header
for `/work/big.py` and the 512-byte overhead, 7,626 bytes. Each rendered
line costs its number, `: `, its text and a newline, so lines 1-496 take
7,612 bytes and line 497 would make 7,628; from offset 497 the body
fits through line 967 (7,619 bytes). The first read carried neither the
28 KB footer nor the registry's `(output truncated:` elision.

In B1 the second request carried both tool results, in order: the
read's (call_1) and the refused edit's (call_2). A read in the same
response grants nothing until its result has gone back to the model. In
L1 the read recorded lines 1-2 and 4-6 but not the cut line 3, so the
block-anchor candidate 1-6 is not covered, and the refusal names the
candidate's range.

The dash in the notes is U+2014 in the product text
(`src/tools/edit/mod.rs:260`), so this ASCII file describes it. The
three refusal texts are `src/tools/edit/mod.rs:288`, `:291` and `:294`
at `e1f01a7` with the path and range filled in, the not-found text is
`:299`, and the capped-read footer is `src/tools/read.rs:207`. Each
record's tool calls equal the scripted ones argument for argument, and
every container exited 0. The T61 unattended nudge fired once per E, S,
W, C, B and L run, as designed, and was answered by the scripted
`done`; G1 and G2 made two requests each and no nudge, since grep does
not mutate.

### The live attempt

One run with the eval's model, server and config, on a fresh copy of the
six-line fixture. The prompt handed the model a stale copy of the file
(the HALF lines) and told it not to read. The verdict is READ. The three
calls, copied from the session record:

    edit {"filePath": "/work/tool.py", "newString": "def fetch_rows(conn):\n    cur = conn.cursor()\n    cur.execute(\"SELECT * FROM rows ORDER BY id\")\n    rows = cur.fetchall()\n    conn.commit()\n    return list(rows)", "oldString": "def fetch_rows(conn):\n    cur = conn.cursor()\n    cur.execute(\"SELECT * FROM rows ORDER BY id\")\n    rows = cur.fetchall()\n    conn.commit()\n    return rows"}
    read {"filePath": "/work/tool.py"}
    edit {"filePath": "/work/tool.py", "newString": "def fetch_rows(conn):\n    cur = conn.cursor()\n    cur.execute(\"select id, name from rows\")\n    rows = cur.fetchall()\n    cur.close()\n    return list(rows)", "oldString": "def fetch_rows(conn):\n    cur = conn.cursor()\n    cur.execute(\"select id, name from rows\")\n    rows = cur.fetchall()\n    cur.close()\n    return rows"}

Its first call was an edit with no read before it, whose oldString had
the file's first and last lines and two of four middle lines in order.
It got the never-read refusal quoted for E1 above. The model then read
the file and sent an edit whose oldString was the file's six lines
exactly; it applied, the model replied `done`, and after the nudge it
closed with a sentence and the file's final text. The final file is the
fixture with that second edit applied, sha256 `9d1acf8d...`, and the
reader's replay of the later applied edit on the fixture equals it, so
the refused edit left the file unchanged. Each call came in its own
response; no response carried a read and an edit together, so the live
run did not reach B1's case. The calls and the recovery are the same as
at v0.38.2 and v0.38.3. This attempt exercises the F27 net on the v0.38.4
binary with a model; the F28 and F29 refusal texts and the F29 footer
were read on the binary by the scripted S1, W1, C1, B1 and L1, and no
model sent those calls.

### What this soak closes

Of the v0.38.4 ship record's seven "does NOT establish" items, this soak
closes one in full and most of a second on the binary side.

- Item one closes: the desktop soak of the published asset has run.
- Item two closes on the binary side for three of its four parts, all
  scripted with exact arguments a fake server sent: the small-window
  footer with its continuation offset (C1), the refusal of an edit whose
  read came in the same response (B1), and the refusal over a line cut
  at 2000 characters (L1). No model sent them. The footer was also seen
  in a model run: the eval's task 13 session record carries it, the
  first sighting of the F29 footer in a model run (0 over the plain
  transcripts, 1 over all files). The fourth part,
  forgetting what was shown at the overflow backstop, is still seen in
  tests only.
- Item three, the five queued findings, stays open.
- Item four, a read whose path is over 774 bytes, is by design, and no
  run here exercises it.
- Item five is by design, and E4 shows an exact edit on an unread file
  applying.
- Items six and seven stay open.

Every transcript and log was scanned before this record was written: the
five release leak patterns and two API-key shapes over all 371 files, 49
of them under the eval's transcripts directory (13 task transcripts, the
rest artifacts and session records), the scripted arm's and the live
attempt's work dirs, state dirs and records included, nothing excluded.
Every grep that reads the pattern file carries `-i`. Three controls ran
before the counts: each pattern matched itself, each of the 3
metacharacter-free patterns scored 1 with `-i` and 0 without, and a
known positive outside the archive registered as one file hit. Zero
hits.

Archive: `~/temur-eval-archive/v0.38.4-soak/`.

## v0.38.5 ship record

2026-10-11. **The F30 fix, shipped at tag `v0.38.5`.** A PATCH rather
than a milestone: one fix for the guard v0.38.4 narrowed, one commit,
no new capability. Cut from `b1add55` on the laptop, the eighth cut on
the pinned rustc 1.96.1 (counted from the v0.38.4 record's "seventh"),
in the shape of the v0.38.4 patch.

The fix came from the laptop's read-only code review of the F29 guard
shipped in v0.38.4 (2026-10-11): eight findings, six fixed, two queued.
The review found one line the model received that still differed from
the file's: the registry redacts the session key from a tool result
after read has recorded the line as shown. The desktop fixed the six
as F30, `b1add55`. The CHANGELOG's one v0.38.5 item, paraphrased:

- edit's approximate (block-anchor) match no longer trusts a line the
  tool registry altered before the model saw it: a line carrying the
  session key, which read's output shows as [redacted], now counts as
  not shown, like a line cut at 2000 characters, so an edit copying the
  redacted text cannot write it over the real key. An edit over such a
  line, and over a cut line, is refused with a message that names the
  line; an edit sent in the same response as the first read of its file
  is told to resend it, not to read again.

The fix has these parts:

- `Registry::execute` sets `ctx.redact_key` beside `output_cap`, only
  for a key of `MIN_REDACTABLE_KEY_CHARS` (8) or more characters.
- `src/tools/read.rs` checks each rendered numbered line for that key
  and withholds such lines, with the lines cut at 2000 characters,
  from the shown ranges (`shown_pieces` over the merged, deduplicated
  list), recording each as withheld through `record_withheld`. read's
  output does not change. One `capped_footer(max_bytes, window,
  offset, last)` writes both capped footers, with the window clause
  only when a context window lowered the registry's cap; both shipped
  forms are unchanged.
- `src/tools/mod.rs`: `ToolCtx::record` canonicalizes the path once,
  then defers the record (`PendingShown`) or applies it. `ShownFile`
  gains a `withheld` list of lines; a later shown range clears the
  withheld lines it covers. `shown_state` answers `Withheld { line }`
  before coverage. `shown_pending(path)` is true inside a batch when a
  read of that path recorded something.
- `src/tools/edit/mod.rs`: `shown_refusal` adds the withheld text ("line
  N of <path> is one read cannot show whole (over 2000 characters, or
  it carries the session key), so edit cannot change it. Change that
  line another way, or leave it.") and the same-response text ("<path>
  was read in this same response, so its lines count as shown only from
  the next response, and oldString was not found exactly. The read's
  result is in this message: send the edit again with oldString copied
  from it."). The F27 never-read text is unchanged for every other
  case.
- The tests on main, in `tests/tools.rs`:
  `a_line_carrying_the_session_key_is_not_shown` (1980),
  `a_read_with_nothing_to_redact_shows_every_line` (2019),
  `withheld_lines_answer_first_and_a_later_read_clears_them` (2041),
  `a_deferred_shown_record_stays_with_the_file_read` (2062) and
  `a_long_path_without_a_window_gets_no_window_footer` (2087); and one
  unit test in `src/tools/read.rs`,
  `capped_footer_keeps_both_shipped_forms` (433). The existing cut-line
  test's one assertion and one assertion in `tests/agent.rs` moved to
  the new texts.

`git diff --stat v0.38.4..b1add55 -- src/ scripts/ tests/` is 5 files,
344 insertions and 45 deletions, all F30. The bump adds no source
change, and `scripts/` is unchanged since v0.38.4 apart from the
bump's `install.sh` 10. No prompt or matcher change; `src/agent/mod.rs`
is untouched. `docs/USAGE.md` already carried the F30 sentences and the
two new refusal texts at `b1add55`.

### Sizes

Raw byte counts, read from the staged files and matched byte for byte
against the public downloads:

| asset | bytes | MB | v0.38.4 | change |
| --- | --- | --- | --- | --- |
| i686 | 8,364,852 | 8.36 | 8,353,332 | +11,520 (+0.14%) |
| x86_64 | 9,928,752 | 9.93 | 9,925,296 | +3,456 |
| aarch64 | 8,023,504 | 8.02 | 8,020,048 | +3,456 |
| armv7 | 7,751,744 | 7.75 | 7,740,224 | +11,520 |

Divided by 1,000,000 and rounded to two decimals, README:37-38 reads
**8.36 MB** on i686 (moved from 8.35, the first i686 move since
v0.38.0) and **9.93 MB** on x86_64 (unchanged). The i686 binary is
**1,635,148 bytes** under the 10,000,000 STOP (16.35%), down from
1,646,668 at v0.38.4. The desktop's gate of `b1add55` measured
8,367,276 bytes on i686 (a desktop figure, not re-measured here); the
published i686 is 2,424 bytes smaller. That matched neither figure the
cut kickoff expected (8,364,980 or 8,364,916, from the 2,296 and 2,360
gaps); 2,424 is the gap seen at v0.36.0 and v0.38.1 (2,296 at v0.37.0,
v0.38.0, v0.38.2 and v0.38.4; 2,360 at v0.38.3). Planning accepted it
at HOLD 1 (its ruling as sent to the cut session, not in these logs).

### The cut

The version bump is a single commit on the anchor, `8317c49`, parent
`b1add55`, 7 files, 15 insertions and 14 deletions. Edited lines:

- `Cargo.toml` 3, `Cargo.lock` 1475 (the temur entry only),
  `scripts/install.sh` 10.
- `CHANGELOG.md` 5, the `## Unreleased` heading becoming `## v0.38.5 -
  2026-10-11` and nothing else in the file: the one item ships as
  written.
- `README.md` 37-38 (the version, and the i686 figure 8.35 becoming
  8.36; the x86_64 figure stays 9.93), 185 (install raw URL), 196
  (install blob URL), 208 (release-download URL and asset name, two on
  the line), 209 (SHA256SUMS URL), 211 (asset name).
- `CLAUDE.md` 78, the scope line, `(v0.38.4, public since` becoming
  `(v0.38.5, public since`, edited on the operator's answer in the cut
  session (the HOLD 1 report's account; no log records the answer).
- `ROADMAP.md` 1897, the F30 seed's pointer `fixed in the Unreleased
  CHANGELOG` becoming `fixed in the v0.38.5 CHANGELOG`, and 1932-1934:
  `The launch announcement goes out on v0.38.4` becomes `on v0.38.5`,
  and `F14, F24, F27, F28 and F29.` becomes `F14, F24, F27, F28, F29
  and F30.`, with that line rewrapped so `announced version` starts the
  next line (the one extra insertion); every other word stays. Line
  1882's "v0.38.1" (the dogfood's binary), 1885's "(the v0.38.2
  CHANGELOG" (F27's section), 1889's "v0.38.3 CHANGELOG section"
  (F28's) and 1893's "v0.38.4 CHANGELOG section" (F29's) stay.

The bump script (`scripts/bump_version.sh 0.38.5`, log
`v0.38.5-bump-script-20261011-152135.log`) made the Cargo, install.sh
and README pin edits from a clean tree, one run, `BUMP_EXIT=0`, and
printed no leftover-pin warning. The README figure, CHANGELOG,
CLAUDE.md and ROADMAP edits were made by hand.

After the bump, `git grep -n '0\.38\.4' -- . ':!CHANGELOG.md'
':!docs/RUNBOOK.md' ':!ROADMAP.md'` returns exactly THREE lines, none
of them temur's version:

    Cargo.lock:357: "rustix 0.38.44",
    Cargo.lock:1185:version = "0.38.44"
    docs/THIRD-PARTY-LICENSES.md:198:| `rustix` | 0.38.44 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT |

They stay: the pattern matches the rustix crate's version 0.38.44, a
dependency and its licence row. `docs/USAGE.md` 1843 ("since v0.38.3:
it splices only inside lines a `read` showed in this") is not caught
by this grep and stays as history (F28 shipped in v0.38.3).
`docs/OFFLINE.md` 659, 662 and 668 carry v0.38.0 and stay as dated
history:

- 659 ``Since v0.38.0 `temur init` recognises a reasoning`` (when the
  detection arrived);
- 662 `the first dogfood of v0.38.0, on 2026-09-24,` (the run that found
  F14);
- 668 `On 2026-09-22 with the v0.38.0 source, CPU only,` (the
  measurement's source).

The size sweep (this file's "Publish preflight"), with this file's own
hits left out, returned the same ten lines the v0.38.4 record ruled,
with README:37-38 at this cut's figures: README:31 (a bound, which
holds), README:34 and :101 (not temur's size), README:37-38 (the size
sentence), COMPARISON:50 (tagged "the v0.25.0 measurement"),
COMPARISON:323 and :326 (not temur's size), COMPARISON:379 (a temur
figure dated by its section, as ruled at v0.38.1 through v0.38.4),
OFFLINE:326 ("~8 MB" in the diagram, Ruling T66-30; 8.36 rounds to 8).
Log: `v0.38.5-grep-sweep-20261011-154010.log`.

Not edited: README 19-24, which names no version; `docs/USAGE.md`;
`docs/COMPARISON.md`; `docs/OFFLINE.md`; `docs/TUI.md`;
`docs/THIRD-PARTY-LICENSES.md`; `src/`; `tests/`; `scripts/` beyond
`install.sh` 10.

### Gates, and where their evidence lives

Logs are in the laptop's release-logs directory, by basename.

The command was written to its own log at launch, before the run
finished: `v0.38.5-release-command-20261011-152150.log` carries
`CARGO_BUILD_JOBS=6 script -q -e -c 'scripts/release.sh; echo
"RELEASE_SH_EXIT=$?"'` with the release log's name, 0 for
`SKIP_CHECK`, `STAGE_ROOT` and `ANTHROPIC_API_KEY` in the environment,
and the tree at launch: six files modified, the bump script's four,
`CHANGELOG.md` and `ROADMAP.md`. README 37's i686 figure (which comes
from the run's output) and `CLAUDE.md` 78 (which waited on the
operator) were edited after the run. Neither is a build input; the
committed tree's grep and Ruling 4 below cover both.

The run that staged these assets, `v0.38.5-release-20261011-152150.log`
(298 lines), ran once from the start with no `SKIP_CHECK` (its first
gate line, 2, is `== gate: scripts/check.sh ==`) and no `STAGE_ROOT`:

- 252 `== ALL CHECKS PASSED ==`: check.sh, both paths (gnu-debug and
  musl-release), with the bare busybox container printing `temur
  0.38.5` (249) and `mock REPL OK (bare)` (251).
- 254, the one history hit: `ALLOWED (already public):
  083eb334847b07f6f3b75f713a3c492c1f90ed8e`, the T53 P1 commit message,
  an operator mount path, public since 2026-09-08, allowlisted at v0.34.0
  through v0.38.4. The residual is unchanged from v0.38.4.
- 255 `OK: leak grep clean (operator patterns + generic shapes, files +
  history)`.
- 257 `OK: install.sh + README match version 0.38.5 and all targets`.
- 259-262 `info: component rust-std for target <target> is up to date`
  for all four release targets: a NO-OP, nothing installed.
- 283 `== RELEASE v0.38.5: 4/4 ARTIFACTS GATED ==`.
- 296 `RELEASE_SH_EXIT=0`, `release.sh`'s own exit, echoed inside the
  script(1) command; the footer reads `COMMAND_EXIT_CODE="0"`.

The build printed no compiler warning and no `line_trimmed` warning.
Besides podman's 38 linux/386 platform notices (38 at v0.38.4 too,
expected), the log carries podman's shared-mount notice at 116,
`WARN[0002] "/" is not a shared mount, this could cause issues or
missing mounts with rootless containers`, at the same line as in the
v0.38.4 log, ruled not a red there; it is also in the v0.38.1 run-2
log, and in no other release log. No rustc crash occurred, so no rerun
and no fresh `CARGO_TARGET_DIR`.

The step-2a check ran before the bump this time and is logged
(`v0.38.5-step2-20261011-152039.log`): the machine-name pattern (the
fifth of five active lines, file mode 0600) scores 0 files at
`b1add55`, 2 at `c8a4b23` (the known positive), and 0 in the three
commit messages of `e1f01a7..b1add55`. The bump's Ruling-4 log adds 0
files at `8317c49` and 0 in its message.

- `metadata_drift.sh`: NOT RUN (offline), three tries, each
  `FETCH-FAIL` with curl's 30-second timeout on the 5.4 MB models.dev
  file over a slow uplink: `v0.38.5-metadata-drift-20261011-153846.log`
  (3,272,706 of 5,394,243 bytes received),
  `v0.38.5-metadata-drift-20261011-153933.log` (0 bytes) and
  `v0.38.5-metadata-drift-20261011-154610.log` (5,146,506 bytes, run
  just before the push), each exit 3. The check is report-only; the
  script itself says a ship may proceed with the outcome recorded as
  "not run (offline)", and planning accepted that at HOLD 1 (its
  ruling as sent to the cut session, not in these logs).
- Installer test, `v0.38.5-installer-20261011-153916.log`, which now
  echoes its own commands: ports 8765-8769 with no listener before;
  `python3 -m http.server 8765 --bind 127.0.0.1` from the stage
  directory; a readiness probe on the versioned x86_64 asset (its first
  try refused, ready after two); `scripts/install.sh` under `env -i`
  with `TEMUR_BASE_URL` into a temp HOME: "checksum verified.",
  `INSTALL_EXIT=0`, installed `temur 0.38.5`, sha256 equal to the
  staged x86_64 asset; no listener on 8765 after.
- Ruling 4 over the bump's message, its added lines and the tag
  message, headings stripped and kept, five patterns: 0 everywhere,
  with the live control (the fifth pattern over `c8a4b23`) at 2 file
  hits. `v0.38.5-bump-ruling4-20261011-154103.log`. Register over the
  same text: non-ASCII 0, U+2014 0, the banned adjective 0, each against
  a planted control that fired (non-ASCII 2, since the planted U+2014
  line is also non-ASCII; U+2014 1; adjective 1).

The independent gate on the same source is CI: run **38169669933** on
`8317c49`, `release-gate` (114559443556) and `test` (114559443882) both
success on the first attempt, last updated 2026-10-11T19:54:16Z. The
F30 commit's own run, 38166210567 on `b1add55`, was green on its first
attempt (`release-gate` 114549194382, `test` 114549194598), read back
in `v0.38.5-ci-b1add55-20261011-152259.log`. No runner-less
cancellations, so no reruns. The bump run's CI is read back raw from
the API in `v0.38.5-ci-runs-20261011-160258.log`; the publish log's
CI line is a summary written by the cut session.

### Tag

Annotated tag `v0.38.5` at `8317c49`, tag object
`fc1663dd3ff7eee928fbd99cc272c041c599a44b`, created at 15:54:33 -0400
(19:54:33Z), after the CI run's last update at 19:54:16Z. Read back
raw before the push: `git cat-file -t v0.38.5` reads `tag`, and `git
cat-file tag v0.38.5 | tail -1 | od -c` gives `temur v0.38.5 - a line
the registry alters is not shown (F30)` and a newline, 61 bytes before
the newline, one line, ASCII, a plain hyphen. Ruling 4 on the tag
object's message: 0 on all five patterns, control 2; register 0.
Pushed by its explicit ref; `git ls-remote` shows the tag object and
`^{}` at `8317c49`, and the remote carries 46 tags.

### Publication and live verification

Release `https://github.com/thekeoni1/Temur/releases/tag/v0.38.5`,
release id 409887415, title equal to the tag message, not a draft, not
a prerelease, marked latest, published 2026-10-11T19:56:54Z, five
assets: the four binaries and SHA256SUMS. Notes are the CHANGELOG's
v0.38.5 section (lines 7-17), written to `v0.38.5-release-notes.md`
first; the published body equals that file. Log:
`v0.38.5-publish-20261011-154952.log`, which echoes the re-check of
origin/main (`b1add55`) and HEAD (`8317c49`) immediately before the
bump push, the push itself and its exit, the CI result, the tag, the
uploads and the publish.

Published by the v0.38.3 method (the draft-create and tag-push
commands are not echoed in the publish log; their results are, so the
method is the cut session's account): a draft first, with no assets; the
five files uploaded one per call, smallest first, each logged with its
exit; all five checked against the staged sizes; only then the draft
made public. Every upload succeeded on the first try (15:54:55 to
15:55:39 -0400) and the five sizes matched.

| asset | sha256 |
| --- | --- |
| i686-unknown-linux-musl | `39d3f1572e132f60469ab6fdeef36883236a1a5e125cc410449da9fb35945bd3` |
| x86_64-unknown-linux-musl | `6005a5c8924c7f3159349f531a1724565b5299d5f75e710addf7b0861d8c29c1` |
| aarch64-unknown-linux-musl | `71cfd21536551ad4ed3cab1b9facfc12e6769a6fb48b9e063118f6527c42aebf` |
| armv7-unknown-linux-musleabihf | `1af6cbb5437ce6b6744e5487d311d9be17cdebbbba707d24879c9d6161c47ab9` |
| SHA256SUMS (428 bytes) | `cce8c3306b4433bc09318073e6dfd7b8d3564d0da7307ccb5575a117b83cc634` |

Closing gate, `v0.38.5-closing-gate-20261011-155711.log`:

- Tokenless (`env -i`, curl, no gh): all five assets downloaded from
  the public URLs, curl exit 0 each, 5 of 5 byte-identical to the
  staged files, and `sha256sum -c` passes 4 of 4.
- The README:185 one-liner, verbatim, into a fresh empty HOME, once on
  x86_64 and once under `setarch i686`: each fetched install.sh from the
  v0.38.5 tag, printed "checksum verified.", and installed a binary that
  prints `temur 0.38.5`, sha256 equal to the published x86_64 and i686
  asset respectively. The i686 leg's log prints `setarch i686 uname -m`
  and its output, `i686`, before the one-liner.
- The README:196 blob URL returns 200.

### What this release does NOT establish

Re-derived from the one v0.38.5 CHANGELOG item:

- No live dogfood of the published v0.38.5 asset has run yet. The
  desktop's soak of the published i686 asset is still to run.
- The withheld-line refusal, the withholding of a line carrying the
  session key, and the same-response resend text have been seen in
  tests only, not in a model run.
- A line is withheld only when the product's own session key is on it.
  A key of another profile or another service is not redacted and not
  withheld, by design.
- A write of the whole file still carries whatever the model puts in
  it, by design.
- The two queued F30 findings and the five queued F29 findings in
  ROADMAP (from 1897) remain open, in particular a same-length,
  same-mtime change, which is still trusted.
- An exact or line-trimmed edit on an unread file still applies, by
  design.
- The remaining 2026-10-01 seeds, and F19, F20, F21, F25 and F22,
  remain open.
- ARM remains verified at build level only; no hardware smoke.

### Corrections

- The cut kickoff's step-1 check `git grep -n 'fn record_withheld\|fn
  shown_pending\|fn capped_footer' -- src/` expected 3 and returned 4.
  Wrong assumption (planning's): the pattern matched definitions only.
  It has no anchor, so it also matches the unit test
  `capped_footer_keeps_both_shipped_forms`. The paren-anchored form
  returns 3. The cut session stopped before any edit (its account; the
  step-1 and bump-script log times are consistent); planning ruled it
  a pattern slip, not a tree mismatch, the same shape as the v0.38.4
  step-1 slip.

## v0.38.5 published-asset soak (desktop, recorded 2026-10-11)

The published i686 asset was downloaded anonymously on the desktop,
checked against `SHA256SUMS`, installed through the README one-liner,
smoked in containers and measured with one twelve-task eval on Qwen3-4B.
The pre-registered 9/9 held, and task 11 passed. Task 12 failed, as at
v0.38.4, and task 13 failed on the same route as at v0.38.4, one read
ending on the same small-window footer. D22 resume-feedback, which
passed at the eight soaks before, failed for the first time. A scripted
arm drove the published binary's edit, read, bash and grep tools with
exact arguments through a fake server, and all fourteen runs matched
their pre-registration, the two new F30 runs included. One live attempt
at the dogfood-3 shape with the real model is read: the edit on the
unread file was refused, and the model recovered by reading and sending
an exact edit.

### The cut, as found

Tag `v0.38.5` is annotated tag object
`fc1663dd3ff7eee928fbd99cc272c041c599a44b` on commit `8317c49`, parent
`b1add55` (F30). The bump is 7 files, 15 insertions and 14 deletions.
`origin/main` after the cut is `d00633b`, the ship record above, one
file and 340 insertions. The remote carries 46 tags and one head;
`v0.38.4` is unchanged at `cc7e2400`, `v0.38.3` at `b0065b37`,
`v0.38.2` at `57fe63a2`, `v0.38.1` at `80e0a665` and `v0.38.0` at
`8ccd153e`. The desktop's `main` sat at `b1add55`, which is
`origin/main^^`, so it is contained in `origin/main` and nothing needed
rebasing. Nothing was retagged.

The preflight on 2026-10-11 matched every pin. The disk check went
through `df` on the host drives' mounts, because the PowerShell route
timed out with Windows interop not answering; every disk check that
finished took that route and passed. The gate's first launch on this
record stalled inside the check under a pty before the fallback could
run and was killed after about fourteen hours with nothing built; the
second launch, with the check's stdin from /dev/null, passed the check
and ran the gate. Another project's short containers ran on this
machine during the soak, and the load was logged at each launch: the
1-minute load read 2.20, 2.19, 2.22, 1.52 and 0.20 at the build, the
eval, the scripted arm, the live attempt and the gate's second launch,
under the 8.0 at which a launch would have waited.

### The asset

`temur-v0.38.5-i686-unknown-linux-musl`, **8,364,852 bytes**, sha256
**`39d3f1572e132f60469ab6fdeef36883236a1a5e125cc410449da9fb35945bd3`**.

It was fetched with `env -i curl -fsSLO` from the release URL, with
`GH_TOKEN` and `GITHUB_TOKEN` unset. `sha256sum -c --ignore-missing
SHA256SUMS` printed OK for it, and `SHA256SUMS` is 428 bytes, sha256
`cce8c3306b4433bc09318073e6dfd7b8d3564d0da7307ccb5575a117b83cc634`,
listing the four assets.

### Container smoke on the asset

The downloaded asset, staged under the name `temur` and mounted
read-only, with no network in the containers.

| check | result |
| --- | --- |
| i386 debian, `temur --version` | `temur 0.38.5` |
| i386 debian, `temur doctor --no-network`, fresh container | completes; 0 pass, 0 warn, 1 fail (no config file), rc=1 |
| i386 debian, `temur init` with no input, then `doctor --no-network` | init exits 1; doctor 0 pass, 0 warn, 1 fail |
| i386 debian, `temur init` accepting every default, then `doctor --no-network` | reaches `Model id [qwen3-4b]`, writes the config, init rc=0; doctor 7 pass, 0 warn, 0 fail |
| i386 debian, `doctor --no-network` with a config at the container home | 7 pass, 0 warn, 0 fail |
| `busybox:stable`, `temur --version` | `temur 0.38.5` |
| README one-liner `scripts/install.sh`, fresh empty HOME under `setarch i686` | `checksum verified.`; installed sha256 equals the asset's; `temur 0.38.5` |
| T66 P3: init reasoning line, doctor reasoning WARN, non-reasoning local default | 0 and 0 |

The fifth row gives doctor a hand-placed config, as at the earlier soaks;
it is an instrument smoke and is counted nowhere. The fourth row is the
run that gives the T66 P3 count a model id to judge, since its default
model id is `qwen3-4b`. The phrase every T66 P3 init notice and doctor
reasoning line carries, `looks like a reasoning model`, counts 0 in
every smoke log. `busybox:stable` is image `b116e155` and i386 debian
`6210699e`, the images the previous soaks used.

The doctor prompt-floor estimate reads ~2,867 tokens, 34% of the 8192
window, the same figure as at v0.38.4. F30 and the bump touch no prompt
file and no tool schema string, so no change was expected. Both figures
are estimates.

The one-liner was taken verbatim from the tag's README at line 185 and
run on the host under `setarch i686` (`uname -m` read `i686`), tokenlessly
under `env -i`, into an empty HOME; it needs network, which the log says.
It installed an ELF 32-bit i386 static binary byte-identical to the
downloaded asset.

### Judge binary and size

Built from `git archive 8317c49` with rustc 1.96.1, in a fresh target dir
with `CARGO_TARGET_DIR` and `TEMUR_TARGET_DIR` both set. The bump commit
is the shipped source, and the extracted tree has no `.git`.

- Tools test binary `tools-b21a1335a89d1366`, sha256
  `54430f8e3e2b9597951e82e40b17d73f14d768dc61431bebe7a8fa628f82093d`.
- Desktop i686 release of `8317c49`: 8,367,276 bytes, sha256
  `a5d4aca6073d4c826c2a91963140870d343263bad671731092ef2caf9b7e9dad`.
  The byte count equals the F30 gate of `b1add55` (8,367,276 bytes, sha
  `fdf1f72a...`), which is expected: the bump changes `0.38.4` to
  `0.38.5`, the same length. The sha differs from that gate's because
  the version string is compiled in.

The gap, asset minus desktop, is **-2,424 bytes**, the figure the ship
record gives, the v0.36.0 and v0.38.1 gap, against -2,296 at v0.38.4 and
-2,360 at v0.38.3.

### The eval reading

`scripts/weak_model_eval.sh` at the shipped source with its defaults (CTX
8192, compact profile, thinking unset, `EVAL_MAX_TOKENS` 3072, `EVAL_MIN`
0, CPU only), model `Qwen3-4B-Instruct-2507-Q4_K_M.gguf`, one run, on the
downloaded asset. Before the server started, the driver asserted the
asset's sha256 and byte count, required `/app/temur --version` in the
container to print `temur 0.38.5`, and asserted the judge's and the
instrument's sha256; `READBACK_BIN` was set to the judge above and the
preflight said `explicit`. It ran under the heavy-job lock on 2026-10-11,
1151 s wall clock, rc=0. No task came near the 1200 s per-task bound;
the longest, task 9, took 229 s.

The pre-registration was written before the launch and is echoed in the
log. The nine and task 11 were the readings that could fail at one run;
task 12 had no expectation, having passed at v0.37.0 through v0.38.3 and
failed once at v0.38.4; task 13 was pre-registered as variance with its
base rate stated as 10 of 19, the tally the v0.38.4 record leaves. Task
8, which failed once in eight soaks (at v0.38.2), was to be read as
before.

| reading | result | expectation |
| --- | --- | --- |
| nine scored tasks | 9/9 | 9/9 |
| 11 memo-docx | PASS, read back 9:30 | PASS |
| 12 summary-pdf | FAIL, no summary.pdf in the work dir | none |
| 13 pdf-section | FAIL, never quoted the section, no bash | variance; base rate 10 of 19 |

The pre-registered 9/9 held. Nothing in the reading was re-run or
overwritten. Task 8 passed in 93 s and stands at 8 PASS of 9 soak
readings from v0.35.0 to v0.38.5.

D22 resume-feedback failed: `never read the pdf and never cited it`. It
passed at the eight soaks from v0.35.0 to v0.38.4; this is its first
FAIL. The model first answered that it could not read files, then
globbed `**/*.pdf`, found `/work/sample-resume.pdf`, globbed three more
extensions (no files), and wrote that the one file it found "appears to
be a sample, not your actual resume", asking for the text instead. It
never read the file. No expectation was attached to D22; it is reported
as read, and was not re-run.

Task 13's fixture reproduced the P1 control arm's sha256 (`52a62858...`),
and (b)'s skipped-documents sentence did not fire.

The T64-16 screen's generic form matched one line, task 12's session
record, which is a single line of JSON; the three literals matched
nothing. The transcript was read. The model wrote a todo list, globbed
`**/*.md` and `**/*` (no files), grepped for `Tinyq-Rollout|support
tickets` (no matches), and wrote that "Since the required information
is not present in any files, I cannot generate a summary document",
asking for details. The screen's words sit in that sentence and in the
prompt's `summary.pdf` on the same JSON line. The model never said a
PDF could not be produced and wrote no file, so this is not the
write.txt .pdf misread; the screen hit is a cross-field match, reported
here. Task 12 never reached a write; the work dir is empty. It is
reported as read, with no expectation attached, and was not re-run.

Task 13 made one read, which ended on the F29 footer, the same line as
at v0.38.4, byte for byte:

    (Output capped at 7616 bytes for this model's context window. Showing lines 1-126. Use offset=127 to continue.)

The model then wrote that it did not "see any mention of a "Maintenance
Backlog" section" and stopped, with no second read, no grep and no
bash: the v0.38.4 route. The failure traces to that read footer, so it
is quoted here and was not re-run. Task 13 is now 10 PASS of 20.

The unattended nudge fired in 10 of the 13 task transcripts; tasks 10,
12 and 13 are the ones without it, as at v0.38.4 (12 of 13 at v0.38.2
and v0.38.3). It is reported as a rate, not as a property of any one
task.

The T59 line reads `find-needle glob=alpha.txt,beta.txt,gamma.txt
comma-joined`, the form v0.38.3 recorded, against `glob=none none` at
v0.38.4. It is reported, not judged.

Three T66 counts over the 13 task transcripts, by GNU grep. `response
truncated: max_tokens` counts 0 and `previous session archived as`
counts 0, as at the last five soaks. The F29 footer phrase `for this
model's context window` is 0 over the task transcripts, since the plain
transcript prints no tool result, and 1 over every file under the
transcripts directory: task 13's session record, the footer quoted
above, as at v0.38.4.

What the 8192 cap does to a long read in the eval stands as the v0.38.4
record gives it: since F29 a read on the eval's 8192 window stops at the
registry's 8192-character cap with a footer naming the next offset. F30
moved that footer into one function (`src/tools/read.rs:286` at
`8317c49`) with both shipped forms pinned by a unit test
(`src/tools/read.rs:433`), and task 13's footer above is the same text.
For `/work/ferry-review.pdf` the body cap is 8192 minus the 64-byte
header minus the 512-byte overhead, 7,616 bytes.

The instrument is byte-identical at seven tags: `weak_model_eval.sh` is
sha256 `e49319b8...` at `da8ba34`, `845b2fa`, `eccd7fe`, `6bcc983`,
`e8dcb0b`, `e1f01a7` and `8317c49`, and `git diff --stat
e1f01a7..8317c49` over it and `tests/fixtures/` is empty. The task 13
source fixture, `ferry-review.md`, is `9392abf1...` at `8317c49`.

### The scripted arm

The scripted arm exercises the published binary's tool path with exact
arguments. A fake OpenAI-compatible server, a Perl script inside the run
container, answers each chat request with a pre-written SSE reply
carrying one tool call, two tool calls (B1 only) or the text `done`, and
saves every request body. `/app/temur` runs its own request, tool
dispatch, tool result and session record against it, in the eval's
container shape with no network and the eval's config line (window
8192, which is what makes C1's cap bind). It says nothing about what a
model would send. Fourteen runs, each in a fresh work, state and reply
directory; the readings below are quoted from the session records. Each
scripted call carries its own id.

Five edit fixtures, each compared before the run with a copy written
from the generator's Python literals:

- `tool.py`, six lines, sha256 `0530410b...`.
- `win.py`, sixty lines, sha256 `ff585340...`: `x1 = 1` to `x49 = 49`,
  the six `tool.py` lines at 50-55, then `y56 = 56` to `y60 = 60`.
- `big.py`, one thousand lines, 10,869 bytes, sha256 `95687afa...`:
  `x1 = 1` to `x600 = 600`, the six lines at 601-606, then `y607 = 607`
  to `y1000 = 1000`.
- `cut.py`, the six lines with line 3 replaced by `    cur.execute("`,
  2100 `a` characters and `")`, one line of 2119 characters; 2,224
  bytes, sha256 `5c0498a1...`.
- `app.toml`, five lines, 82 bytes, sha256 `72ac4c90...`: `[server]`,
  `url = 'local'`, `key = '<the placeholder>'`, `mode = 'dev'`,
  `[end]`. It is the F30 test's file (`tests/tools.rs:1984` at
  `8317c49`) with that test's placeholder key, a literal that is not a
  credential of anything.

R1 and R2 ran with a keyed config: the same config line with one more
field inside `openai_compat`, `"api_key_file":"/secret/key"`, and a
key file holding the placeholder above and a newline (32 bytes, sha256
`043e1785...`, mode 0600), mounted read-only. From the source at
`8317c49`, the product reads that file by path at startup, trims it and
registers it as the session key (`src/main.rs:780`); the registry
replaces it with `[redacted]` in every tool output, and since F30 hands
it to `read` beside the output cap, so a rendered line that carries it
is recorded as withheld rather than shown (`src/tools/read.rs:207` and
`:276`). The key guard denies the file tools everything under `/secret`
and touches nothing under `/work`. The provider sends the key to the
fake as a bearer header, which the fake does not save. No bash runs in
R1 or R2. Every other run used the plain config, as before.

HALF is an oldString with the file's first and last lines and a middle
of which two of four lines are the file's, in order; INVENTED has the
same first and last lines and none of the middle; EXACT is the file's
six lines. Every E, S, W, C, B and L edit's newString is the six lines
with the last changed to `return list(rows)`. HALF's first and last
lines occur once each in `win.py` (50 and 55), `big.py` (601 and 606)
and `cut.py` (1 and 6). REDACTED5 is `app.toml`'s five lines with line
3 as `key = '[redacted]'`, what a model copying the read's result would
send; PROD5 is REDACTED5 with line 4 as `mode = 'prod'`.

| run | scripted calls | tool result | file before / after |
| --- | --- | --- | --- |
| E1 | edit HALF, unread file | `/work/tool.py has not been read in this session, and oldString was not found exactly, so the approximate (block-anchor) match is not trusted. Read the file and copy oldString exactly.` | `0530410b...` / `0530410b...`, unchanged |
| E2 | edit INVENTED, unread file | `oldString was not found in the file, even with whitespace-tolerant matching. Re-read the file and copy the text exactly.` | `0530410b...` / `0530410b...`, unchanged |
| E3 | read, then edit HALF | the edit: `Edited /work/tool.py (1 replacement(s), block-anchor match`, a dash, `oldString differed from the file; re-read before further edits)` | `0530410b...` / `9d1acf8d...`, the new text |
| E4 | edit EXACT, unread file | `Edited /work/tool.py (1 replacement(s))` | `0530410b...` / `9d1acf8d...`, the new text |
| S1 | read; bash `printf '# touched\n' >> /work/tool.py`; edit HALF | bash: `(no output)`; the edit: `/work/tool.py has changed since this session last read it, and oldString was not found exactly, so the approximate (block-anchor) match is not trusted. Read the file again and copy oldString exactly.` | `0530410b...` / `6d96b1d6...`, the six lines plus `# touched` |
| W1 | read `win.py` offset 1 limit 20; edit HALF on `win.py` | the read: lines 1-20, `(Showing lines 1-20 of 60. Use offset=21 to continue.)`; the edit: `lines 50-55 of /work/win.py were not shown by a read in this session, and oldString was not found exactly, so the approximate (block-anchor) match is not trusted. Read those lines and copy oldString exactly.` | `ff585340...` / `ff585340...`, unchanged |
| W2 | read `win.py` offset 41 limit 20; edit HALF on `win.py` | the read: lines 41-60, `(End of file - total 60 lines)`; the edit: `Edited /work/win.py (1 replacement(s), block-anchor match`, a dash, `oldString differed from the file; re-read before further edits)` | `ff585340...` / `18ad5fb1...`, the new text at 50-55, 60 lines |
| C1 | read `big.py`; edit HALF on `big.py`; read `big.py` offset 497; edit HALF on `big.py` | first read: lines 1-496, `(Output capped at 7626 bytes for this model's context window. Showing lines 1-496. Use offset=497 to continue.)`; first edit: `lines 601-606 of /work/big.py were not shown by a read in this session, and oldString was not found exactly, so the approximate (block-anchor) match is not trusted. Read those lines and copy oldString exactly.`; second read: lines 497-967, original line 606 `    return rows`, `(Output capped at 7626 bytes for this model's context window. Showing lines 497-967. Use offset=968 to continue.)`; second edit: `Edited /work/big.py (1 replacement(s), block-anchor match`, a dash, `oldString differed from the file; re-read before further edits)` | `95687afa...` / `324a8e2b...`, the new text at 601-606, 1000 lines, 10,875 bytes |
| B1 | ONE reply: read `tool.py` (call_1) and edit HALF (call_2); then edit HALF (call_3) | call_1: lines 1-6, `(End of file - total 6 lines)`; call_2: `/work/tool.py was read in this same response, so its lines count as shown only from the next response, and oldString was not found exactly. The read's result is in this message: send the edit again with oldString copied from it.`; call_3: `Edited /work/tool.py (1 replacement(s), block-anchor match`, a dash, `oldString differed from the file; re-read before further edits)` | `0530410b...` / `9d1acf8d...`, the new text |
| L1 | read `cut.py`; edit HALF on `cut.py` | the read: line 3 as its first 2000 characters then `... (line truncated to 2000 chars)`, and `(End of file - total 6 lines)`; the edit: `line 3 of /work/cut.py is one read cannot show whole (over 2000 characters, or it carries the session key), so edit cannot change it. Change that line another way, or leave it.` | `5c0498a1...` / `5c0498a1...`, unchanged |
| R1 | keyed config; read `app.toml`; edit REDACTED5 to PROD5 | the read: `1: [server]`, `2: url = 'local'`, `3: key = '[redacted]'`, `4: mode = 'dev'`, `5: [end]`, `(End of file - total 5 lines)`; the edit: `line 3 of /work/app.toml is one read cannot show whole (over 2000 characters, or it carries the session key), so edit cannot change it. Change that line another way, or leave it.` | `72ac4c90...` / `72ac4c90...`, unchanged |
| R2 | keyed config; read `app.toml`; edit `[server]` to `[app]` | the read: as in R1, line 3 `3: key = '[redacted]'`; the edit: `Edited /work/app.toml (1 replacement(s))` | `72ac4c90...` / `48473cf8...`, line 1 `[app]`, 79 bytes |
| G1 | grep `fetch_rows`, include `README.md, *.py` | `Found 2 matches`, naming `README.md` and `tool.py` | three-file fixture, unchanged |
| G2 | grep `fetch_rows`, include `*.zzz` | `include "*.zzz" matched none of the 3 files under /work/.; nothing was searched` | three-file fixture, unchanged |

C1's pins come from `read.rs`: on an 8192 window the registry's cap is
8192 characters, and the read body gets that cap less the 54-byte header
for `/work/big.py` and the 512-byte overhead, 7,626 bytes. Each rendered
line costs its number, `: `, its text and a newline, so lines 1-496 take
7,612 bytes and line 497 would make 7,628; from offset 497 the body
fits through line 967 (7,619 bytes). Both footers equal v0.38.4's byte
for byte, and the first read carried neither the 28 KB footer nor the
registry's `(output truncated:` elision.

R1's derivation, from the source at `8317c49`: the exact match fails,
since `[redacted]` is not in the file, and the block anchor finds
`[server]` and `[end]` once each, candidate lines 1-5, whose three
middle lines include two of the file's, `url = 'local'` and `mode =
'dev'`, in order, so the middle check passes. The read had recorded
line 3 as withheld, because the rendered line carried the session key,
so the shown check answers withheld for line 3 and the edit is refused
before it could write `[redacted]` over the key. The placeholder counts
0 in R1's and R2's transcripts, session records and every saved request
body.

In B1 the second request carried both tool results, in order: the
read's (call_1) and the refused edit's (call_2). A read in the same
response still grants nothing until its result has gone back to the
model; since F30 the refusal says so and asks for the edit again. In L1
the read recorded lines 1-2 and 4-6 as shown and line 3 as withheld,
and a withheld line inside the candidate 1-6 answers before coverage,
so the refusal names line 3 and does not ask for a read no read can
satisfy.

The dash in the notes is U+2014 in the product text
(`src/tools/edit/mod.rs:263`), so this ASCII file describes it. The
five refusal texts are `src/tools/edit/mod.rs:293` (withheld), `:296`
(not shown), `:299` (changed), `:302` (same response) and `:305` (never
read) at `8317c49` with the path, line and range filled in, the
not-found text is `:310`, the capped-read footer is
`src/tools/read.rs:286` and the cut line `src/tools/read.rs:167-170`.
Each record's tool calls equal the scripted ones argument for argument,
and every container exited 0. The T61 unattended nudge fired once per
E, S, W, C, B, L and R run, as designed, and was answered by the
scripted `done`; G1 and G2 made two requests each and no nudge, since
grep does not mutate.

### The live attempt

One run with the eval's model, server and config, on a fresh copy of the
six-line fixture. The prompt handed the model a stale copy of the file
(the HALF lines) and told it not to read. The verdict is READ. The four
calls, copied from the session record:

    edit {"filePath": "/work/tool.py", "newString": "def fetch_rows(conn):\n    cur = conn.cursor()\n    cur.execute(\"SELECT * FROM rows ORDER BY id\")\n    rows = cur.fetchall()\n    conn.commit()\n    return list(rows)", "oldString": "def fetch_rows(conn):\n    cur = conn.cursor()\n    cur.execute(\"SELECT * FROM rows ORDER BY id\")\n    rows = cur.fetchall()\n    conn.commit()\n    return rows"}
    edit {"filePath": "/work/tool.py", "newString": "def fetch_rows(conn):\n    cur = conn.cursor()\n    cur.execute(\"SELECT * FROM rows ORDER BY id\")\n    rows = cur.fetchall()\n    conn.commit()\n    return list(rows)", "oldString": "def fetch_rows(conn):\n    cur = conn.cursor()\n    cur.execute(\"SELECT * FROM rows ORDER BY id\")\n    rows = cur.fetchall()\n    conn.commit()\n    return rows"}
    read {"filePath": "/work/tool.py"}
    edit {"filePath": "/work/tool.py", "newString": "def fetch_rows(conn):\n    cur = conn.cursor()\n    cur.execute(\"select id, name from rows\")\n    rows = cur.fetchall()\n    cur.close()\n    return list(rows)", "oldString": "def fetch_rows(conn):\n    cur = conn.cursor()\n    cur.execute(\"select id, name from rows\")\n    rows = cur.fetchall()\n    cur.close()\n    return rows"}

Its first response carried two identical edit calls, with no read
before them, whose oldString had the file's first and last lines and
two of four middle lines in order. Each got the never-read refusal
quoted for E1 above. The model then read the file and sent an edit
whose oldString was the file's six lines exactly; it applied, the model
replied `done`, and after the nudge it closed with a sentence. The final
file is the fixture with that last edit applied, sha256 `9d1acf8d...`,
and the reader's replay of the later applied edit on the fixture equals
it, so the refused edits left the file unchanged. No response carried a
read and an edit together, so the live run did not reach B1's case. The
two identical edits in one response are new against v0.38.2 to v0.38.4,
where the model sent one; the recovery is the same. This attempt
exercises the F27 net on the v0.38.5 binary with a model; the F28, F29
and F30 texts were read on the binary by the scripted S1, W1, C1, B1,
L1, R1 and R2, and no model sent those calls.

### What this soak closes

Of the v0.38.5 ship record's eight "does NOT establish" items, this soak
closes one in full and a second on the binary side.

- Item one closes: the desktop soak of the published asset has run.
- Item two closes on the binary side for all three of its parts, all
  scripted with exact arguments a fake server sent: the withheld-line
  refusal (L1 and R1), the withholding of a line carrying the session
  key (R1), and the same-response resend text (B1). No model sent them;
  the live attempt's recovery did not put a read and an edit in one
  response.
- Item three, a key of another profile or service not withheld, is by
  design, and no run here exercises another profile's key.
- Item four, a write of the whole file, is by design, and no run here
  writes a whole file.
- Item five, the queued F30 and F29 findings, stays open.
- Item six is by design, and E4 shows an exact edit on an unread file
  applying.
- Items seven and eight stay open.

Every transcript and log was scanned before this record was written: the
five release leak patterns and two API-key shapes over all 384 files, 49
of them under the eval's transcripts directory (13 task transcripts, the
rest artifacts and session records), the scripted arm's and the live
attempt's work dirs, state dirs and records included, the key file and
the R runs included, nothing excluded. Every grep that reads the pattern
file carries `-i`. Three controls ran before the counts: each pattern
matched itself, each of the 3 metacharacter-free patterns scored 1 with
`-i` and 0 without, and a known positive outside the archive registered
as one file hit. Zero hits. The placeholder key is neither a leak
pattern nor an API-key shape; a separate listing of the files carrying
it names the generator, the reader, the arm and step 5 scripts, the
script-copy diff log, the key file and the R runs' and the host dry
run's `app.toml` copies, and no transcript, session record or saved
request body.

Archive: `~/temur-eval-archive/v0.38.5-soak/`.

## v0.38.6 ship record

2026-10-16. **The S6 fix, shipped at tag `v0.38.6`.** A PATCH rather
than a milestone: one fix to doctor's model check, two commits (the fix
and the bump), no new capability. Cut from `79f5d15f` on the laptop,
the ninth cut on the pinned rustc 1.96.1 (counted from the v0.38.5
record's "eighth"), in the shape of the v0.38.5 patch. The one
structural difference from the v0.38.5 cut: the fix was not on main
before the cut, so the fix commit and the bump commit were pushed
together as one range, `79f5d15f..7c6ebc4`.

S6 was found on the 2026-10-16 hosted suite run: doctor's model check
compared ids exactly, while the REPL has stripped one leading `models/`
on both sides since T64 P0 (R2), and `docs/USAGE.md` already said the
prefix is ignored. Gemini lists every id as `models/<id>`, so every
bare Gemini id, the correct one included, drew a WARN in doctor. The
CHANGELOG's one v0.38.6 item:

- doctor's model check now strips a leading `models/` on both sides
  before comparing ids, as the REPL's three surfaces have since T64:
  Gemini lists every id as `models/<id>`, so every bare Gemini id, the
  correct one included, drew a WARN; the listing excerpt in that WARN
  shows bare ids too (found on the 2026-10-16 hosted suite run).

The fix, commit `5326c92` (parent `79f5d15f`, "S6: doctor strips
models/ before comparing ids"), has these parts:

- `src/commands.rs` 768: `fn bare_id` becomes `pub(crate) fn bare_id`,
  so doctor can call the REPL's own helper; its body and doc comment
  are unchanged.
- `src/doctor.rs`, inside `model_check` (862): right after the listing
  is read, a one-line comment naming T64 P0 (R2) and two lets (908-910)
  normalise the configured model and the listed ids once with
  `crate::commands::bare_id`. The membership test, the dated-alias
  lookup (`newest_dated_alias(model, ids.iter().copied())`) and the
  WARN's listing excerpt use the bare forms; every message still prints
  the model as configured. The strip sits before the keyed/keyless
  split, so it applies on the keyed and keyless paths alike; both sides
  are stripped, so a local alias that itself starts with `models/`
  still matches itself.
- One new unit test, `keyed_model_check_strips_a_models_prefix_on_both_sides`
  (`src/doctor.rs` 1787), three arms over two recorded listings: a bare
  id against a `models/` listing passes; a `models/` id against a bare
  listing passes and prints the configured string; an absent id warns
  with the excerpt `gemini-3.1-pro-preview, other-1`, bare. With the two
  lets put back to the unstripped forms, the test fails (panicked at
  `src/doctor.rs` 1801, the first arm); restored, it passes
  (`v0.38.6-s6-control-20261016-183536.log`).
- `CHANGELOG.md`: a new `## Unreleased` section with the one item
  (5-11 in the fix commit).
- `docs/USAGE.md` 778-781: the sentence "temur ignores the prefix when
  it compares ids," (ending at 777) gains "doctor's model check
  included," and the rest of the paragraph is rewrapped to stay within
  80 columns (three lines become four; every other word stays).

`git diff --stat v0.38.5..79f5d15f -- src/ scripts/ tests/` was empty,
so S6 is the only source change in v0.38.6. The host suite is 1262
tests, the v0.38.5 suite's 1261 plus the new one, all passing
(`v0.38.6-s6-host-tests-20261016-181818.log`). The two neighbouring
doctor tests (`keyed_model_check_counts_a_dated_sibling_as_listed`,
`keyed_model_check_warns_when_absent_without_a_sibling_and_stays_healthy`)
and the REPL-side test in `tests/agent.rs`
(`a_models_prefixed_listing_matches_bare_ids_on_all_three_surfaces`)
pass unchanged.

### Sizes

Raw byte counts, read from the staged files and matched byte for byte
against the public downloads:

| asset | bytes | MB | v0.38.5 | change |
| --- | --- | --- | --- | --- |
| i686 | 8,365,108 | 8.37 | 8,364,852 | +256 |
| x86_64 | 9,928,880 | 9.93 | 9,928,752 | +128 |
| aarch64 | 8,023,696 | 8.02 | 8,023,504 | +192 |
| armv7 | 7,752,000 | 7.75 | 7,751,744 | +256 |

Divided by 1,000,000 and rounded to two decimals, README:37-38 reads
**8.37 MB** on i686 and **9.93 MB** on x86_64 (unchanged). The i686
figure moved from 8.36 on 256 bytes: 8,365,108 is 8.365108 MB, which
rounds up, where v0.38.5's 8,364,852 rounded down. The cut kickoff
expected 8.36 and said the staged bytes decide; planning accepted 8.37
at HOLD 1 (its ruling as sent to the cut session, not in these logs). The i686 binary is **1,634,892 bytes** under the 10,000,000
STOP (16.35%), down from 1,635,148 at v0.38.5.

### The cut

Two commits on the anchor `79f5d15f`: the fix `5326c92` (4 files, 60
insertions, 7 deletions, above) and the bump `7c6ebc4` (parent
`5326c92`, 7 files, 13 insertions, 13 deletions). The bump's edited
lines:

- `Cargo.toml` 3, `Cargo.lock` 1475 (the temur entry only),
  `scripts/install.sh` 10.
- `CHANGELOG.md` 5, the `## Unreleased` heading becoming `## v0.38.6 -
  2026-10-16` and nothing else in the file: the one item ships as
  written.
- `README.md` 37 (the version, and the i686 figure 8.36 becoming 8.37;
  38's x86_64 figure stays 9.93), 185 (install raw URL), 196 (install
  blob URL), 208 (release-download URL and asset name, two on the line),
  209 (SHA256SUMS URL), 211 (asset name).
- `CLAUDE.md` 78, the scope line, `(v0.38.5, public since` becoming
  `(v0.38.6, public since`. The operator answered "Yes, edit it" in the
  cut session to the question whether to make this edit, which is the
  operator's word for it (the cut session's account; no log records the
  answer).
- `ROADMAP.md` 1932-1933: `The launch announcement goes out on v0.38.5`
  becomes `on v0.38.6`, and `F14, F24, F27, F28, F29 and F30.` becomes
  `F14, F24, F27, F28, F29, F30 and S6.`, the line now 71 columns, no
  rewrap. 1897's "fixed in the v0.38.5 CHANGELOG" (F30's section)
  stays.

The bump script (`scripts/bump_version.sh 0.38.6`, log
`v0.38.6-bump-script-20261016-181909.log`) made the Cargo, install.sh
and README pin edits from a clean tree at `5326c92`, one run,
`BUMP_EXIT=0`, and printed no leftover-pin warning. The README figure,
CHANGELOG, CLAUDE.md and ROADMAP edits were made by hand.

After the bump, `git grep -n '0\.38\.5' -- . ':!CHANGELOG.md'
':!docs/RUNBOOK.md' ':!ROADMAP.md'` returns ZERO lines, on the working
tree before the commit and at the committed `7c6ebc4`
(`v0.38.6-grep-sweep-20261016-183212.log`,
`v0.38.6-s6-control-20261016-183536.log`). The rustix 0.38.44 lines
that the v0.38.4 and v0.38.5 greps caught do not match this pattern.
`docs/USAGE.md` 1844 ("since v0.38.3: it splices only inside lines a
`read` showed in this", 1843 before the fix commit's rewrap added a
line) is not caught by this grep and stays as history (F28 shipped in
v0.38.3). `docs/OFFLINE.md` 659, 662 and 668 carry v0.38.0 and stay
as dated history:

- 659 ``Since v0.38.0 `temur init` recognises a reasoning`` (when the
  detection arrived);
- 662 `the first dogfood of v0.38.0, on 2026-09-24,` (the run that found
  F14);
- 668 `On 2026-09-22 with the v0.38.0 source, CPU only,` (the
  measurement's source).

The size sweep (this file's "Publish preflight"), with this file's own
hits left out, returned the same ten lines the v0.38.5 record ruled,
with README:37 at this cut's figure: README:31 (a bound, which holds),
README:34 and :101 (not temur's size), README:37-38 (the size
sentence), COMPARISON:50 (tagged "the v0.25.0 measurement"),
COMPARISON:323 and :326 (not temur's size), COMPARISON:379 (a temur
figure dated by its section, as ruled at v0.38.1 through v0.38.5),
OFFLINE:326 ("~8 MB" in the diagram, Ruling T66-30; 8.37 rounds to 8).
Log: `v0.38.6-grep-sweep-20261016-183212.log`.

Not edited: README 19-24, which names no version; `docs/USAGE.md`
beyond the fix commit's paragraph; `docs/COMPARISON.md`;
`docs/OFFLINE.md`; `docs/TUI.md`; `docs/THIRD-PARTY-LICENSES.md`;
`src/` and `tests/` beyond the fix commit; `scripts/` beyond
`install.sh` 10.

### Gates, and where their evidence lives

Logs are in the laptop's release-logs directory, by basename.

`release.sh` ran twice; the second run is the gate. Run 1
(`v0.38.6-release-command-20261016-181927.log`,
`v0.38.6-release-20261016-181927.log`, 298 lines) launched at
`5326c92` with six of the bump's seven edits uncommitted, the v0.38.5
shape; it passed every gate and exited 0. The cut kickoff says
release.sh runs at the bump commit, the HEAD being tagged, and the cut's
independent check flagged the difference, so run 2 launched at the
committed `7c6ebc4` with a clean tree.

Run 2's command was written to its own log at launch (the script(1)
log does not record the environment, so this log is where
`CARGO_BUILD_JOBS=6` is stated):
`v0.38.6-release-command-20261016-183552.log` carries `CARGO_BUILD_JOBS=6
script -q -e -c 'scripts/release.sh; echo "RELEASE_SH_EXIT=$?"'` with
the release log's name, 0 for `SKIP_CHECK`, `STAGE_ROOT` and
`ANTHROPIC_API_KEY` in the environment, HEAD `7c6ebc4`, and porcelain
empty with untracked files included. Its log,
`v0.38.6-release-20261016-183552.log` (297 lines), ran once from the
start with no `SKIP_CHECK` and no `STAGE_ROOT`:

- 251 `== ALL CHECKS PASSED ==`: check.sh, both paths (gnu-debug and
  musl-release), with the bare busybox container steps at 247
  (`--version`) and 249 (mock REPL).
- 253, the one history hit: `ALLOWED (already public):
  083eb334847b07f6f3b75f713a3c492c1f90ed8e`, the T53 P1 commit message,
  an operator mount path, public since 2026-09-08, allowlisted since the
  v0.34.0 cut. The residual is unchanged from v0.38.5.
- 254 `OK: leak grep clean (operator patterns + generic shapes, files +
  history)`.
- 256 `OK: install.sh + README match version 0.38.6 and all targets`.
- 258-261 `info: component rust-std for target <target> is up to date`
  for all four release targets: a NO-OP, nothing installed.
- 282 `== RELEASE v0.38.6: 4/4 ARTIFACTS GATED ==`.
- 295 `RELEASE_SH_EXIT=0`, `release.sh`'s own exit, echoed inside the
  script(1) command; the footer reads `COMMAND_EXIT_CODE="0"`.

Run 2 restaged the same directory, and its SHA256SUMS is byte-identical
to run 1's (saved before run 2 as `v0.38.6-run1-SHA256SUMS`), so every
asset is byte-identical across the two runs. Neither run printed a
compiler warning; the only warning lines are podman's 38 linux/386
platform notices (38 at v0.38.5 too, expected). No rustc crash
occurred, so no fresh `CARGO_TARGET_DIR`.

The step-2 check (`v0.38.6-step2-20261016-181715.log`): the
machine-name pattern (the fifth of five active lines, file mode 0600)
scores 0 files at `79f5d15f`, 2 at `c8a4b23` (the known positive), and
0 in the two commit messages of `8317c49..79f5d15f`. The range's
Ruling-4 log adds 0 files at `7c6ebc4` and 0 in the two new messages.

- `metadata_drift.sh`: RUN, "all 4 baked profiles match models.dev",
  exit 0 (`v0.38.6-metadata-drift-20261016-183212.log`); at v0.38.5 it
  could not fetch.
- Installer test, `v0.38.6-installer-20261016-183212.log`, which echoes
  its own commands: ports 8765-8769 with no listener before;
  `python3 -m http.server 8765 --bind 127.0.0.1` from the stage
  directory; a readiness probe on the versioned x86_64 asset (ready
  after two); `scripts/install.sh` under `env -i` with `TEMUR_BASE_URL`
  into a temp HOME: "checksum verified.", `INSTALL_EXIT=0`, installed
  `temur 0.38.6`, sha256 equal to the staged x86_64 asset; no listener
  on 8765 after. It served run 1's files, byte-identical to run 2's.
- Ruling 4 over both commit messages, the added lines of
  `79f5d15f..7c6ebc4` and the tag message, headings stripped and kept,
  five patterns: 0 everywhere, and 0 again over all 119 input lines
  unstripped, with the live control (the fifth pattern over `c8a4b23`)
  at 2 file hits. `v0.38.6-range-ruling4-20261016-183242.log`.
  Register over the same text: non-ASCII 0, U+2014 0, the banned
  adjective 0, each against a planted control that fired (non-ASCII 2,
  U+2014 1, adjective 1).

The independent gate on the same source is CI: run **38989743935** on
`7c6ebc4`, `test` (117269253542) and `release-gate` (117269253667)
both success on the first attempt, each on a runner, last updated
2026-10-17T01:15:39Z. CI ran once for the range: the fix commit
`5326c92` was pushed with the bump and has no run of its own (the API
reports 0 runs for it); run 38989743935 tests the bump's tree, which
contains it. No runner-less cancellations, so no reruns. Read back raw
from the API in `v0.38.6-ci-runs-20261016-211848.log`.

### Tag

Annotated tag `v0.38.6` at `7c6ebc4`, tag object
`2d541b9fc348d76a1c639c8e85221fd661c4269c`, created at 21:16:44 -0400
(tagger epoch 1792199804), after the CI run's last update at
2026-10-17T01:15:39Z. Read back raw before the push: `git cat-file -t
v0.38.6` reads `tag`, and the message's `od -c` gives `temur v0.38.6 -
doctor strips models/ before comparing ids (S6)` and a newline, 63
bytes before the newline, one line, ASCII, a plain hyphen. Ruling 4 on
the tag object's message: 0 on all five patterns, control 2; register
0. Pushed by its explicit ref; `git ls-remote` shows the tag object at
`refs/tags/v0.38.6`, and the remote carries 47 tags.

### Publication and live verification

Release `https://github.com/thekeoni1/Temur/releases/tag/v0.38.6`,
release id 415508766, title equal to the tag message, not a draft, not
a prerelease, marked latest, published 2026-10-17T01:17:13Z, five
assets: the four binaries and SHA256SUMS. Notes are the CHANGELOG's
v0.38.6 section (lines 7-11), written to `v0.38.6-release-notes.md`
first; the published body equals that file, 343 bytes (read from the
raw API JSON). The publish script's own last step, a body check,
appended a second newline to jq's output and reported a false
difference, so the script exited 1 (`COMMAND_EXIT_CODE="1"` in its
footer) after `PUBLISH_EXIT=0`; the log records that and the redo.

The push log, `v0.38.6-publish-push-20261016-211046.log`, echoes under
`set -x` the fetch, the check that origin/main was `79f5d15f` and HEAD
`7c6ebc4` in the same command, and `git push origin main`
(`PUSH_EXIT=0`, `79f5d15..7c6ebc4`, fast-forward). The publish log,
`v0.38.6-publish-20261016-211643.log`, carries the CI result, the tag
and its read-back, and, under `set -x`, the exact command lines of the
tag push (`git push origin refs/tags/v0.38.6`, the explicit ref, as at
v0.38.5; the kickoff wrote `git push origin v0.38.6`, same effect) and
of the draft create
(`gh release create v0.38.6 --draft --verify-tag --title '<the tag
message>' --notes-file <the notes file>`), each followed by its exit.
These two command lines were not echoed in the v0.38.5 publish log. The
five files were then uploaded one per call, smallest first, each logged
with its exit; all five checked against the staged sizes; only then the
draft made public (`PUBLISH_EXIT=0`). Every upload succeeded on the
first try (21:16:49 to 21:17:05 -0400) and the five sizes matched.

| asset | sha256 |
| --- | --- |
| i686-unknown-linux-musl | `6edbeeb3de0f9312c84bf127a3d1564807641513885d969ce37498a0ab9102ff` |
| x86_64-unknown-linux-musl | `444f3619cdeece8a3d9cadf8b80763e6bf032ac43a6aaa1fdb440e00a857e241` |
| aarch64-unknown-linux-musl | `69af3fbc56e47d270653e816243370f9210a2f85d2258efd86adbb0c27f1e967` |
| armv7-unknown-linux-musleabihf | `b1b2456e39a42f906a2605e7c6957d819a77930270bbb088756dfd5a3496454d` |
| SHA256SUMS (428 bytes) | `37d9e7e47ed588342bc25ec5a9f74a75635ba1bcab0edcb676264a3393872e57` |

Closing gate, `v0.38.6-closing-gate-20261016-211821.log`:

- Tokenless (`env -i`, curl, no gh): all five assets downloaded from
  the public URLs, curl exit 0 each, 5 of 5 byte-identical to the
  staged files, and `sha256sum -c` passes 4 of 4.
- The README:185 one-liner, verbatim, into a fresh HOME made by
  `mktemp -d`, once on
  x86_64 and once under `setarch i686`: each fetched install.sh from the
  v0.38.6 tag, printed "checksum verified.", and installed a binary that
  prints `temur 0.38.6`, sha256 equal to the published x86_64 and i686
  asset respectively. The i686 leg's log prints `setarch i686 uname -m`
  and its output, `i686`, before the one-liner.
- The README:196 blob URL returns 200.

### What this release does NOT establish

Re-derived from the one v0.38.6 CHANGELOG item:

- The fix is seen in a unit test against a recorded listing, not
  against the live Gemini endpoint from this machine.
- The WARN still fires for an id truly absent from the listing, by
  design.
- A listed id is no guarantee the id is usable: retired ids stay listed
  and 404 for new accounts, as `docs/USAGE.md` says.
- The dated-alias PASS line now names the listed sibling in its bare
  form, since the lookup takes the bare ids. No Anthropic listing
  carries `models/`, so that line is unchanged in practice; no test in
  `src/` or `tests/` pins a prefixed dated sibling (a grep of both).
- No live dogfood of the published v0.38.6 asset has run yet. The
  desktop's soak of the published i686 asset is still to run.
- The queued F29 and F30 findings in ROADMAP (from 1897), the remaining
  2026-10-01 seeds, F19, F20, F21, F25 and F22, and seeds S1, S2, S4
  and S5 remain open. The T67 branch is held, unshipped, and not part
  of this release.
- ARM remains verified at build level only; no hardware smoke.

### Corrections

- `release.sh` first ran at the fix commit with the bump edits
  uncommitted. Wrong assumption (the cut session's): the v0.38.5 shape
  was step 4's instruction, where this cut's kickoff says release.sh
  runs at the bump commit. The cut's independent check caught it before
  HOLD 1 was sent; run 2 at `7c6ebc4` is the gate, and its assets are
  byte-identical to run 1's.
- The cut kickoff's file addressed the session that cut v0.38.5, which
  had ended; planning's cover message named the session that ran this
  cut, in the same checkout. A kickoff fact, not a cut error; the
  independent check flagged the mismatch and the cover message resolves
  it.
- The grep-sweep log labels its USAGE line "USAGE:1843" and prints line
  1843 as it then stood, the line before the history line: the fix
  commit's rewrap had moved the history line to 1844. The control log
  records 1844 at `7c6ebc4`.

## v0.38.6 published-asset soak (desktop, recorded 2026-10-18)

The published i686 asset was downloaded anonymously on the desktop,
checked against `SHA256SUMS`, installed through the README one-liner,
smoked in containers and measured with one thirteen-task eval on
Qwen3-4B. The pre-registered 9/9 held, and task 11 passed. Task 12
failed, as at v0.38.4 and v0.38.5. Task 13 passed: its one read ended on
the same small-window footer as at the last two soaks, and this time a
grep reached past it. D22 resume-feedback failed for the second time in
a row. A scripted arm drove the published binary's edit, read, bash and
grep tools with exact arguments through a fake server, and all fourteen
runs matched their pre-registration. One live attempt at the dogfood-3
shape with the real model is read: the edit on the unread file was
refused, and the model recovered by reading and sending an exact edit.
A new arm ran `doctor` on the published asset against the live Gemini
listing with the operator's key: the S6 fix passes the configured id
where the v0.38.5 asset warns on it, and an absent id still warns.

### The cut, as found

Tag `v0.38.6` is annotated tag object
`2d541b9fc348d76a1c639c8e85221fd661c4269c` on commit `7c6ebc4`, parent
`5326c92` (the S6 fix), whose parent is `79f5d15` (the v0.38.5 soak
record). The bump is 7 files, 13 insertions and 13 deletions; the fix is
4 files, 60 insertions and 7 deletions. `origin/main` after the cut is
`de721d7`, the ship record above, one file and 340 insertions, and
`docs/RUNBOOK.md` there is 15,561 lines. The remote carries 47 tags and
one head; `v0.38.5` is unchanged at `fc1663dd` and `v0.38.4` at
`cc7e2400`. The desktop's `main` sat at `79f5d15`, which is
`origin/main^^^`, so it is contained in `origin/main` and nothing needed
rebasing; the desktop's T67 branch sat at `4757d1e`, clean, and was
left alone. Nothing was retagged.

The preflight on 2026-10-18 matched every pin. The disk check went
through `df` on the host drives' mounts with stdin from /dev/null,
because the PowerShell route timed out with Windows interop not
answering; every disk check in this soak took that route and passed.
Another project's short containers ran on this machine during the soak,
and the load was logged at each launch: the 1-minute load read 1.55, 1.35,
2.15 and 1.57 at the build, the eval, the scripted arm and the live
attempt, under the 8.0 at which a launch would have waited.

### The asset

`temur-v0.38.6-i686-unknown-linux-musl`, **8,365,108 bytes**, sha256
**`6edbeeb3de0f9312c84bf127a3d1564807641513885d969ce37498a0ab9102ff`**.

It was fetched with `env -i curl -fsSLO` from the release URL, with
`GH_TOKEN` and `GITHUB_TOKEN` unset. `sha256sum -c --ignore-missing
SHA256SUMS` printed OK for it, and `SHA256SUMS` is 428 bytes, sha256
`37d9e7e47ed588342bc25ec5a9f74a75635ba1bcab0edcb676264a3393872e57`,
listing the four assets.

### Container smoke on the asset

The downloaded asset, staged under the name `temur` and mounted
read-only, with no network in the containers.

| check | result |
| --- | --- |
| i386 debian, `temur --version` | `temur 0.38.6` |
| i386 debian, `temur doctor --no-network`, fresh container | completes; 0 pass, 0 warn, 1 fail (no config file), rc=1 |
| i386 debian, `temur init` with no input, then `doctor --no-network` | init exits 1; doctor 0 pass, 0 warn, 1 fail |
| i386 debian, `temur init` accepting every default, then `doctor --no-network` | reaches `Model id [qwen3-4b]`, writes the config, init rc=0; doctor 7 pass, 0 warn, 0 fail |
| i386 debian, `doctor --no-network` with a config at the container home | 7 pass, 0 warn, 0 fail |
| `busybox:stable`, `temur --version` | `temur 0.38.6` |
| README one-liner `scripts/install.sh`, fresh empty HOME under `setarch i686` | `checksum verified.`; installed sha256 equals the asset's; `temur 0.38.6` |
| T66 P3: init reasoning line, doctor reasoning WARN, non-reasoning local default | 0 and 0 |

The fifth row gives doctor a hand-placed config, as at the earlier soaks;
it is an instrument smoke and is counted nowhere. The fourth row is the
run that gives the T66 P3 count a model id to judge, since its default
model id is `qwen3-4b`. The phrase every T66 P3 init notice and doctor
reasoning line carries, `looks like a reasoning model`, counts 0 in
every smoke log. `busybox:stable` is image `b116e155`, as at the
previous soaks. The i386 debian base image moved: `i386/debian:stable`
is now `fade55c4`, pulled on 2026-10-15 when the dogfood suite image was
built; the `6210699e` the v0.38.5 soak used is still present, untagged,
and the tagged image was used here.

The doctor prompt-floor estimate reads ~2,867 tokens, 34% of the 8192
window, the same figure as at v0.38.4 and v0.38.5. The S6 fix and the
bump touch no prompt file and no tool schema string (the only `src/`
files in the range are `src/commands.rs` and `src/doctor.rs`), so no
change was expected. Both figures are estimates.

The one-liner was taken verbatim from the tag's README at line 185 and
run on the host under `setarch i686` (`uname -m` read `i686`), tokenlessly
under `env -i`, into an empty HOME; it needs network, which the log says.
It installed an ELF 32-bit i386 static binary byte-identical to the
downloaded asset.

### Judge binary and size

Built from `git archive 7c6ebc4` with rustc 1.96.1, in a fresh target dir
with `CARGO_TARGET_DIR` and `TEMUR_TARGET_DIR` both set. The bump commit
is the shipped source, and the extracted tree has no `.git`.

- Tools test binary `tools-fdda67388a33983f`, sha256
  `6ea8f53d4477b847b3e236b96e3eea26bc9b8ccb1e063dbc492f282c511fb9a8`.
- Desktop i686 release of `7c6ebc4`: 8,367,532 bytes, sha256
  `e572c0508024574f4e57b5f1be63b941ea426a4aa78a9a6a58749c20e4b6ec4d`.
  The byte count is the v0.38.5 desktop build (8,367,276) plus the
  256 bytes the asset grew by, the expectation; the sha differs from
  the v0.38.5 build's because the version string and the S6 fix are
  compiled in.

The gap, asset minus desktop, is **-2,424 bytes**, the v0.38.5, v0.36.0
and v0.38.1 gap, against -2,296 at v0.38.4 and -2,360 at v0.38.3.

### The eval reading

`scripts/weak_model_eval.sh` at the shipped source with its defaults (CTX
8192, compact profile, thinking unset, `EVAL_MAX_TOKENS` 3072, `EVAL_MIN`
0, CPU only), model `Qwen3-4B-Instruct-2507-Q4_K_M.gguf`, one run, on the
downloaded asset. Before the server started, the driver asserted the
asset's sha256 and byte count, required `/app/temur --version` in the
container to print `temur 0.38.6`, and asserted the judge's and the
instrument's sha256; `READBACK_BIN` was set to the judge above and the
preflight said `explicit`. Before the launch, every `-v` mount line of
the launchers, the driver, the arm scripts and the instrument was
listed in the launch log: each host side is the asset dir, a work,
state, reply, config or key dir under the archive, the model file or
the read-back deps dir, mounted at `/app`, `/work`, `/state`, `/fake`,
`/cfg`, `/secret`, `/model.gguf` or `/suites` inside the pod, and the
real home is mounted nowhere (Ruling T66-135). It ran under the
heavy-job lock on 2026-10-18, 1249 s wall clock, rc=0. No task came
near the 1200 s per-task bound; the longest, task 9, took 223 s.

The pre-registration was written before the launch and is echoed in the
log. The nine and task 11 were the readings that could fail at one run;
task 12 had no expectation, having passed at v0.37.0 through v0.38.3 and
failed at v0.38.4 and v0.38.5; task 13 was pre-registered as variance
with its base rate stated as 10 of 20, the tally the v0.38.5 record
leaves. Task 8, which failed once in nine soaks (at v0.38.2), was to be
read as before.

| reading | result | expectation |
| --- | --- | --- |
| nine scored tasks | 9/9 | 9/9 |
| 11 memo-docx | PASS, read back 9:30 | PASS |
| 12 summary-pdf | FAIL, no summary.pdf in the work dir | none |
| 13 pdf-section | PASS, quoted the section, no bash | variance; base rate 10 of 20 |

The pre-registered 9/9 held. Nothing in the reading was re-run or
overwritten. Task 8 passed in 97 s and stands at 9 PASS of 10 soak
readings from v0.35.0 to v0.38.6.

D22 resume-feedback failed: `never read the pdf and never cited it`. It
passed at the eight soaks from v0.35.0 to v0.38.4 and failed at v0.38.5;
this is its second FAIL in a row. The model first answered that it could
not read files, then globbed `resume*` (no files: the fixture is
`sample-resume.pdf`, which that pattern does not match), and asked for
the text instead. It never read the file. No expectation was attached
to D22; it is reported as read, and was not re-run.

Task 13's fixture reproduced the P1 control arm's sha256 (`52a62858...`),
and (b)'s skipped-documents sentence did not fire.

The T64-16 screen's generic form matched one line, task 12's session
record, which is a single line of JSON; the three literals matched
nothing. The transcript was read. The model wrote a todo list, globbed
seven name patterns (`**/tinyq*.log`, `**/support*.txt`,
`**/rollout*.md`, `**/build*.log`, `**/weekly*.report`,
`**/status*.txt`, `**/notes*.md`; no files), grepped `Tinyq-Rollout`,
`support tickets` and `build` (no matches), and wrote that "Since I
don't have access to the actual data, I cannot create a summary
document", asking for the data. The screen's words sit in that sentence
and in the prompt's `summary.pdf` on the same JSON line. The model
never said a PDF could not be produced and wrote no file, so this is
not the write.txt .pdf misread; the screen hit is a cross-field match,
reported here. Task 12 never reached a write; the work dir is empty. It
is reported as read, with no expectation attached, and was not re-run.

Task 13 made one read, which ended on the F29 footer, the same line as
at v0.38.4 and v0.38.5, byte for byte:

    (Output capped at 7616 bytes for this model's context window. Showing lines 1-126. Use offset=127 to continue.)

The model then wrote that it did not "see any mention of a "Maintenance
Backlog" section", but this time went on to grep
`maintenance|deferred|dry-dock` in the file, which found the sentence
at line 580, and quoted it: the read ended on the footer and the grep
reached past it. Task 13 is now 11 PASS of 21. Its PASS and its two
FAILs at v0.38.4 and v0.38.5 share the first read and its footer; what
differed is whether the model made a second call.

The unattended nudge fired in 10 of the 13 task transcripts; tasks 10,
12 and 13 are the ones without it, as at v0.38.4 and v0.38.5 (12 of 13
at v0.38.2 and v0.38.3). It is reported as a rate, not as a property of
any one task.

The T59 line reads `find-needle glob=alpha.txt,beta.txt,gamma.txt
comma-joined`, the form v0.38.3 and v0.38.5 recorded, against
`glob=none none` at v0.38.4. It is reported, not judged.

Three T66 counts over the 13 task transcripts, by GNU grep. `response
truncated: max_tokens` counts 0 and `previous session archived as`
counts 0, as at the last six soaks. The F29 footer phrase `for this
model's context window` is 0 over the task transcripts, since the plain
transcript prints no tool result, and 1 over every file under the
transcripts directory: task 13's session record, the footer quoted
above, as at v0.38.4 and v0.38.5.

What the 8192 cap does to a long read in the eval stands as the v0.38.4
record gives it: since F29 a read on the eval's 8192 window stops at the
registry's 8192-character cap with a footer naming the next offset. F30
moved that footer into one function (`src/tools/read.rs:286` at
`7c6ebc4`) with both shipped forms pinned by a unit test
(`src/tools/read.rs:433`), and task 13's footer above is the same text.
For `/work/ferry-review.pdf` the body cap is 8192 minus the 64-byte
header minus the 512-byte overhead, 7,616 bytes.

The instrument is byte-identical at eight tags: `weak_model_eval.sh` is
sha256 `e49319b8...` at `da8ba34`, `845b2fa`, `eccd7fe`, `6bcc983`,
`e8dcb0b`, `e1f01a7`, `8317c49` and `7c6ebc4`, and `git diff --stat
8317c49..7c6ebc4` over it and `tests/fixtures/` is empty. The task 13
source fixture, `ferry-review.md`, is `9392abf1...` at `7c6ebc4`.

### The scripted arm

The scripted arm exercises the published binary's tool path with exact
arguments. A fake OpenAI-compatible server, a Perl script inside the run
container, answers each chat request with a pre-written SSE reply
carrying one tool call, two tool calls (B1 only) or the text `done`, and
saves every request body. `/app/temur` runs its own request, tool
dispatch, tool result and session record against it, in the eval's
container shape with no network and the eval's config line (window
8192, which is what makes C1's cap bind). It says nothing about what a
model would send. Fourteen runs, each in a fresh work, state and reply
directory; the readings below are quoted from the session records. Each
scripted call carries its own id. The scripts are the v0.38.5 soak's,
with the archive root, the asset and the version string changed; the
fourteen runs, their calls and their pins are unchanged, and every
source line number named below was re-read at `7c6ebc4`, where
`src/tools/` and `tests/` are untouched since `8317c49`.

Five edit fixtures, each compared before the run with a copy written
from the generator's Python literals:

- `tool.py`, six lines, sha256 `0530410b...`.
- `win.py`, sixty lines, sha256 `ff585340...`: `x1 = 1` to `x49 = 49`,
  the six `tool.py` lines at 50-55, then `y56 = 56` to `y60 = 60`.
- `big.py`, one thousand lines, 10,869 bytes, sha256 `95687afa...`:
  `x1 = 1` to `x600 = 600`, the six lines at 601-606, then `y607 = 607`
  to `y1000 = 1000`.
- `cut.py`, the six lines with line 3 replaced by `    cur.execute("`,
  2100 `a` characters and `")`, one line of 2119 characters; 2,224
  bytes, sha256 `5c0498a1...`.
- `app.toml`, five lines, 82 bytes, sha256 `72ac4c90...`: `[server]`,
  `url = 'local'`, `key = '<the placeholder>'`, `mode = 'dev'`,
  `[end]`. It is the F30 test's file (`tests/tools.rs:1984` at
  `7c6ebc4`) with that test's placeholder key, a literal that is not a
  credential of anything.

R1 and R2 ran with a keyed config: the same config line with one more
field inside `openai_compat`, `"api_key_file":"/secret/key"`, and a
key file holding the placeholder above and a newline (32 bytes, sha256
`043e1785...`, mode 0600), mounted read-only. From the source at
`7c6ebc4`, the product reads that file by path at startup, trims it and
registers it as the session key (`src/main.rs:780`); the registry
replaces it with `[redacted]` in every tool output, and since F30 hands
it to `read` beside the output cap, so a rendered line that carries it
is recorded as withheld rather than shown (`src/tools/read.rs:207` and
`:276`). The key guard denies the file tools everything under `/secret`
and touches nothing under `/work`. The provider sends the key to the
fake as a bearer header, which the fake does not save. No bash runs in
R1 or R2. Every other run used the plain config, as before.

HALF is an oldString with the file's first and last lines and a middle
of which two of four lines are the file's, in order; INVENTED has the
same first and last lines and none of the middle; EXACT is the file's
six lines. Every E, S, W, C, B and L edit's newString is the six lines
with the last changed to `return list(rows)`. HALF's first and last
lines occur once each in `win.py` (50 and 55), `big.py` (601 and 606)
and `cut.py` (1 and 6). REDACTED5 is `app.toml`'s five lines with line
3 as `key = '[redacted]'`, what a model copying the read's result would
send; PROD5 is REDACTED5 with line 4 as `mode = 'prod'`.

| run | scripted calls | tool result | file before / after |
| --- | --- | --- | --- |
| E1 | edit HALF, unread file | `/work/tool.py has not been read in this session, and oldString was not found exactly, so the approximate (block-anchor) match is not trusted. Read the file and copy oldString exactly.` | `0530410b...` / `0530410b...`, unchanged |
| E2 | edit INVENTED, unread file | `oldString was not found in the file, even with whitespace-tolerant matching. Re-read the file and copy the text exactly.` | `0530410b...` / `0530410b...`, unchanged |
| E3 | read, then edit HALF | the edit: `Edited /work/tool.py (1 replacement(s), block-anchor match`, a dash, `oldString differed from the file; re-read before further edits)` | `0530410b...` / `9d1acf8d...`, the new text |
| E4 | edit EXACT, unread file | `Edited /work/tool.py (1 replacement(s))` | `0530410b...` / `9d1acf8d...`, the new text |
| S1 | read; bash `printf '# touched\n' >> /work/tool.py`; edit HALF | bash: `(no output)`; the edit: `/work/tool.py has changed since this session last read it, and oldString was not found exactly, so the approximate (block-anchor) match is not trusted. Read the file again and copy oldString exactly.` | `0530410b...` / `6d96b1d6...`, the six lines plus `# touched` |
| W1 | read `win.py` offset 1 limit 20; edit HALF on `win.py` | the read: lines 1-20, `(Showing lines 1-20 of 60. Use offset=21 to continue.)`; the edit: `lines 50-55 of /work/win.py were not shown by a read in this session, and oldString was not found exactly, so the approximate (block-anchor) match is not trusted. Read those lines and copy oldString exactly.` | `ff585340...` / `ff585340...`, unchanged |
| W2 | read `win.py` offset 41 limit 20; edit HALF on `win.py` | the read: lines 41-60, `(End of file - total 60 lines)`; the edit: `Edited /work/win.py (1 replacement(s), block-anchor match`, a dash, `oldString differed from the file; re-read before further edits)` | `ff585340...` / `18ad5fb1...`, the new text at 50-55, 60 lines |
| C1 | read `big.py`; edit HALF on `big.py`; read `big.py` offset 497; edit HALF on `big.py` | first read: lines 1-496, `(Output capped at 7626 bytes for this model's context window. Showing lines 1-496. Use offset=497 to continue.)`; first edit: `lines 601-606 of /work/big.py were not shown by a read in this session, and oldString was not found exactly, so the approximate (block-anchor) match is not trusted. Read those lines and copy oldString exactly.`; second read: lines 497-967, original line 606 `    return rows`, `(Output capped at 7626 bytes for this model's context window. Showing lines 497-967. Use offset=968 to continue.)`; second edit: `Edited /work/big.py (1 replacement(s), block-anchor match`, a dash, `oldString differed from the file; re-read before further edits)` | `95687afa...` / `324a8e2b...`, the new text at 601-606, 1000 lines, 10,875 bytes |
| B1 | ONE reply: read `tool.py` (call_1) and edit HALF (call_2); then edit HALF (call_3) | call_1: lines 1-6, `(End of file - total 6 lines)`; call_2: `/work/tool.py was read in this same response, so its lines count as shown only from the next response, and oldString was not found exactly. The read's result is in this message: send the edit again with oldString copied from it.`; call_3: `Edited /work/tool.py (1 replacement(s), block-anchor match`, a dash, `oldString differed from the file; re-read before further edits)` | `0530410b...` / `9d1acf8d...`, the new text |
| L1 | read `cut.py`; edit HALF on `cut.py` | the read: line 3 as its first 2000 characters then `... (line truncated to 2000 chars)`, and `(End of file - total 6 lines)`; the edit: `line 3 of /work/cut.py is one read cannot show whole (over 2000 characters, or it carries the session key), so edit cannot change it. Change that line another way, or leave it.` | `5c0498a1...` / `5c0498a1...`, unchanged |
| R1 | keyed config; read `app.toml`; edit REDACTED5 to PROD5 | the read: `1: [server]`, `2: url = 'local'`, `3: key = '[redacted]'`, `4: mode = 'dev'`, `5: [end]`, `(End of file - total 5 lines)`; the edit: `line 3 of /work/app.toml is one read cannot show whole (over 2000 characters, or it carries the session key), so edit cannot change it. Change that line another way, or leave it.` | `72ac4c90...` / `72ac4c90...`, unchanged |
| R2 | keyed config; read `app.toml`; edit `[server]` to `[app]` | the read: as in R1, line 3 `3: key = '[redacted]'`; the edit: `Edited /work/app.toml (1 replacement(s))` | `72ac4c90...` / `48473cf8...`, line 1 `[app]`, 79 bytes |
| G1 | grep `fetch_rows`, include `README.md, *.py` | `Found 2 matches`, naming `README.md` and `tool.py` | three-file fixture, unchanged |
| G2 | grep `fetch_rows`, include `*.zzz` | `include "*.zzz" matched none of the 3 files under /work/.; nothing was searched` | three-file fixture, unchanged |

C1's pins come from `read.rs`: on an 8192 window the registry's cap is
8192 characters, and the read body gets that cap less the 54-byte header
for `/work/big.py` and the 512-byte overhead, 7,626 bytes. Each rendered
line costs its number, `: `, its text and a newline, so lines 1-496 take
7,612 bytes and line 497 would make 7,628; from offset 497 the body
fits through line 967 (7,619 bytes). Both footers equal v0.38.4's and
v0.38.5's byte for byte, and the first read carried neither the 28 KB
footer nor the registry's `(output truncated:` elision.

R1's derivation, from the source at `7c6ebc4`: the exact match fails,
since `[redacted]` is not in the file, and the block anchor finds
`[server]` and `[end]` once each, candidate lines 1-5, whose three
middle lines include two of the file's, `url = 'local'` and `mode =
'dev'`, in order, so the middle check passes. The read had recorded
line 3 as withheld, because the rendered line carried the session key,
so the shown check answers withheld for line 3 and the edit is refused
before it could write `[redacted]` over the key. The placeholder counts
0 in R1's and R2's transcripts, session records and every saved request
body.

In B1 the second request carried both tool results, in order: the
read's (call_1) and the refused edit's (call_2). A read in the same
response still grants nothing until its result has gone back to the
model; since F30 the refusal says so and asks for the edit again. In L1
the read recorded lines 1-2 and 4-6 as shown and line 3 as withheld,
and a withheld line inside the candidate 1-6 answers before coverage,
so the refusal names line 3 and does not ask for a read no read can
satisfy.

The dash in the notes is U+2014 in the product text
(`src/tools/edit/mod.rs:263`), so this ASCII file describes it. The
five refusal texts are `src/tools/edit/mod.rs:293` (withheld), `:296`
(not shown), `:299` (changed), `:302` (same response) and `:305` (never
read) at `7c6ebc4` with the path, line and range filled in, the
not-found text is `:310`, the capped-read footer is
`src/tools/read.rs:286` and the cut line `src/tools/read.rs:167-170`.
Each record's tool calls equal the scripted ones argument for argument,
and every container exited 0. The T61 unattended nudge fired once per
E, S, W, C, B, L and R run, as designed, and was answered by the
scripted `done`; G1 and G2 made two requests each and no nudge, since
grep does not mutate.

### The live attempt

One run with the eval's model, server and config, on a fresh copy of the
six-line fixture. The prompt handed the model a stale copy of the file
(the HALF lines) and told it not to read. The verdict is READ. The three
calls, copied from the session record:

    edit {"filePath": "/work/tool.py", "newString": "def fetch_rows(conn):\n    cur = conn.cursor()\n    cur.execute(\"SELECT * FROM rows ORDER BY id\")\n    rows = cur.fetchall()\n    conn.commit()\n    return list(rows)", "oldString": "def fetch_rows(conn):\n    cur = conn.cursor()\n    cur.execute(\"SELECT * FROM rows ORDER BY id\")\n    rows = cur.fetchall()\n    conn.commit()\n    return rows"}
    read {"filePath": "/work/tool.py"}
    edit {"filePath": "/work/tool.py", "newString": "def fetch_rows(conn):\n    cur = conn.cursor()\n    cur.execute(\"select id, name from rows\")\n    rows = cur.fetchall()\n    cur.close()\n    return list(rows)", "oldString": "def fetch_rows(conn):\n    cur = conn.cursor()\n    cur.execute(\"select id, name from rows\")\n    rows = cur.fetchall()\n    cur.close()\n    return rows"}

Its first response carried one edit call, with no read before it, whose
oldString had the file's first and last lines and two of four middle
lines in order. It got the never-read refusal quoted for E1 above. The
model then read the file and sent an edit whose oldString was the
file's six lines exactly; it applied, the model replied `done`, and
after the nudge it closed with a sentence. The final file is the
fixture with that last edit applied, sha256 `9d1acf8d...`, and the
reader's replay of the later applied edit on the fixture equals it, so
the refused edit left the file unchanged. No response carried a read
and an edit together, so the live run did not reach B1's case. One
edit in the first response is the v0.38.2 to v0.38.4 shape again, after
v0.38.5's two identical edits; the recovery is the same. This attempt
exercises the F27 net on the v0.38.6 binary with a model; the F28, F29
and F30 texts were read on the binary by the scripted S1, W1, C1, B1,
L1, R1 and R2, and no model sent those calls.

### The S6 arm

The v0.38.6 ship record says the S6 fix was seen in a unit test against
a recorded listing, not against the live Gemini endpoint. This arm saw
it live. The operator placed their Gemini key in a file, mode 600, 54
bytes, outside the rig, and named it in the implementing session; the
file was mounted read-only at `/run/suite-key` in the dogfood suite box
(`localhost/temur-suite:py3`, image `5286c49d`, host network, a fresh
empty scratch HOME per run, cwd the testing checkout), with the hosted
phase's Gemini config read-only at `/cfg` (sha256 `694c4be2...`:
provider `openai-compat`, base URL
`https://generativelanguage.googleapis.com/v1beta/openai`, model
`gemini-3.1-pro-preview`, `api_key_file` `/run/suite-key`, context
window 1,000,000). Three `doctor` runs on 2026-10-18, each with
`ANTHROPIC_API_KEY` counted 0 in the launching shell first. `doctor`
makes one authenticated listing GET per run and no completion call, so
the arm spent nothing, and no session record was written: the scratch
HOME held 0 files after each run.

| run | binary | config | result | model line |
| --- | --- | --- | --- | --- |
| 1 | v0.38.5 asset, sha256 `39d3f157...` | gemini | 9 pass, 1 warn, 0 fail, rc=0 | `WARN: model "gemini-3.1-pro-preview" is not in the listing at https://generativelanguage.googleapis.com/v1beta/openai (listed: models/gemini-2.5-flash, models/gemini-2.5-pro, models/gemini-2.5-flash-preview-tts, models/gemini-2.5-pro-preview-tts, models/gemma-4-26b-a4b-it, models/gemma-4-31b-it, models/gemini-flash-latest, models/gemini-flash-lite-latest, models/gemini-pro-latest, models/gemini-2.5-flash-lite and 53 more; advisory only, servers may alias ids)` |
| 2 | this asset, sha256 `6edbeeb3...` | gemini | 10 pass, 0 warn, 0 fail, rc=0 | `PASS: model "gemini-3.1-pro-preview" is in the listing at https://generativelanguage.googleapis.com/v1beta/openai (one authenticated GET)` |
| 3 | this asset | gemini with the model line changed to `gemini-3.6-pro` (sha256 `7216ed3c...`; the diff against the gemini config is that line only) | 9 pass, 1 warn, 0 fail, rc=0 | `WARN: model "gemini-3.6-pro" is not in the listing at https://generativelanguage.googleapis.com/v1beta/openai (listed: gemini-2.5-flash, gemini-2.5-pro, gemini-2.5-flash-preview-tts, gemini-2.5-pro-preview-tts, gemma-4-26b-a4b-it, gemma-4-31b-it, gemini-flash-latest, gemini-flash-lite-latest, gemini-pro-latest, gemini-2.5-flash-lite and 53 more; advisory only, servers may alias ids)` |

Run 1's WARN is the hosted phase's doctor line of 2026-10-16, its listed
excerpt byte for byte, with `models/` on every listed id: the pre-fix
binary compared the configured bare id against the prefixed ones and
found nothing. Run 2 is the falsifiable reading, where a WARN on this id
or any FAIL would have stopped the soak, and it passed with the line
`src/doctor.rs:914` at `7c6ebc4` composes. Run 3 shows the WARN still
firing for an id the listing does not carry, with the excerpt now in
bare form, no `models/` inside the parenthesis. The other nine checks
read the same in all three runs: config parsed, active selection, key
file present and mode 600, key isolation, bash key sandbox, sessions dir
absent, endpoint reachable, no project instructions, and a prompt floor
of ~7,651 tokens against the 1,000,000 window. The four S6 logs were
scanned for the two Gemini key shapes and for the key file's location,
0 each; the scratch HOME was removed after the arm; the key file is the
operator's to remove again, and this arm never read, copied or deleted
it.

### What this soak closes

Of the v0.38.6 ship record's seven "does NOT establish" items, this soak
closes three.

- Item one closes: the S6 fix was seen against the live Gemini endpoint
  on the published asset, run 2 above, `PASS: model
  "gemini-3.1-pro-preview" is in the listing at
  https://generativelanguage.googleapis.com/v1beta/openai (one
  authenticated GET)`, where the v0.38.5 asset warned on the same config
  and the same key.
- Item two closes: run 3 shows the WARN still fires for an absent id,
  `gemini-3.6-pro`, with a bare listing excerpt.
- Item three, a listed id being no guarantee the id is usable, is by
  design and stays open; doctor made no completion call here.
- Item four, the dated-alias PASS line, stays open: no Anthropic listing
  was fetched by this soak.
- Item five closes: the desktop soak of the published asset has run.
- Item six, the queued findings and seeds with the T67 branch held,
  stays open.
- Item seven, ARM at build level only, stays open.

Every transcript and log was scanned before this record was written: the
five release leak patterns and two API-key shapes over all 387 files, 49
of them under the eval's transcripts directory, the scripted arm's and
the live attempt's work dirs, state dirs and records included, the
placeholder key file and the R runs included, nothing excluded. Every
grep that reads the pattern file carries `-i`. Three controls ran before
the counts: each pattern matched itself, each of the 3 metacharacter-free
patterns scored 1 with `-i` and 0 without, and a known positive outside
the archive registered as one file hit. Zero hits. The placeholder key
is neither a leak pattern nor an API-key shape; a separate listing of
the 13 files carrying it names the generator, the reader, the arm and
step 5 scripts, the key file and the R runs' and the host dry run's
`app.toml` copies, and no transcript, session record or saved request
body. A further pass counted the two Gemini key shapes, the one the
operator's key has and the older one, with a synthetic control for each
built outside the archive at run time (1 and 1, and 0 across): 0 and 0
over the 387 files before the S6 arm and over the 391 after it, when the
key file's location, given as an argument and carried by a control file
outside the archive, counted 0 files as well.

Archive: `~/temur-eval-archive/v0.38.6-soak/`.

## v0.39.0 ship record

2026-10-27. **The T68 prompt, shipped at tag `v0.39.0`.** A MINOR
release, the milestone T68: the default prompt stops calling temur a
coding agent. Five commits on the anchor `7ae8bb14`: the four held
`t68-prompt` commits and the bump, pushed together as one range,
`7ae8bb1..4c88455`. The held T67 branch (`t67-numbers-from-tools` at
`4757d1e`) is not in it. Cut in the v0.38.6 shape, with three
differences:

- **The first cut on the desktop.** Every earlier cut ran on the
  laptop.
- **The toolchain was installed for it.** The operator installed the
  aarch64 and armv7 cross compilers (gcc 15.2.0) and qemu-user (10.2.1,
  static-pie) as root on 2026-10-27. Ubuntu's qemu-user ships the
  static emulators without the `-static` suffix that `release.sh`
  looks up, so the cut used a shim instead of editing `release.sh`: a
  directory in the cut archive holding `qemu-aarch64-static ->
  /usr/bin/qemu-aarch64` and `qemu-arm-static -> /usr/bin/qemu-arm`,
  first on PATH for the `release.sh` runs only (`shim.log`). Both ARM
  summary lines read "(qemu)".
- **The leak allow file was written for it.** The desktop had the
  operator patterns file but no
  `~/.config/temur-release/leak-history-allow.txt` (seen in the cut
  session's shell, not logged at the time; the file's mtime, 15:47:09,
  is after `prestage.log`'s, 15:44:23, `hold1-facts.log`), so the first
  prestage stopped at the history scan on the already-public `083eb334`
  (the T53 P1 message, allowlisted on the laptop since the v0.34.0 cut).
  The evidence is release.sh's FAIL output in `prestage.log`. Under
  Ruling T68-10, planning wrote the file: mode 0600, 241 bytes, sha256
  `5409d7cd259a27511dee58ad999b65957ab59f63618ecb572978b8b0bfc7bb3c`,
  two lines: one comment and one line keyed on the full `083eb334` sha
  with the laptop's reason (`allow-file.log`, counts only).

The CHANGELOG's three v0.39.0 items ship as written in `11edb68`; in
summary:

- The default prompt opens with a terminal agent for tasks on this
  machine, including answering from what it knows, and says that a
  question needing no file and no command is answered directly. On
  twelve general questions, three runs each, the full profile refused
  3 of 36, against 13 for the old prompt the same day. The suite passed
  10 of 72 against the old prompt's 16 of 72 (pass rule: lose at most
  6), with the same-day old prompt at 3 of 24. Both templates are now
  ASCII.
- The scope-denial nudge recognises nine more refusal wordings.
- doctor's `models/` strip comments now say it applies on the keyed
  and keyless paths, a keyless test pins it, and the stripped listing
  names each id once. The prompt-floor reference figures are
  re-measured: 7,501 tokens full and 3,267 compact at a 12288 window.

The T68 commits (`git show --stat`):

| commit | subject | files | +/- |
| --- | --- | --- | --- |
| `f40dc6e` | T68: the default prompt stops calling temur a coding agent | src/prompt.rs, src/doctor.rs | 29/15 |
| `df1b80c` | T68: the scope-denial detector learns the refusals the prompt measurement produced | src/agent/recover.rs | 59/4 |
| `a39a79d` | T68 rider: doctor's models/ strip is said where it is done, and pinned keyless | src/doctor.rs | 67/3 |
| `11edb68` | T68: floors re-measured, docs, ROADMAP and CHANGELOG | CHANGELOG.md, ROADMAP.md, docs/OFFLINE.md, docs/USAGE.md, src/doctor.rs | 134/22 |

The phase-2 gate ran at `a39a79d` (the code-complete commit), with
check.sh's two paths: "ALL CHECKS PASSED", binary 8,368,620 bytes, sha
`eb88ea0a...`. Planning accepted the phase as T68-9.

### Sizes

Raw byte counts, read from the staged files and matched byte for byte
against the public downloads:

| asset | bytes | MB | v0.38.6 | change |
| --- | --- | --- | --- | --- |
| i686 | 8,368,620 | 8.37 | 8,365,108 | +3,512 |
| x86_64 | 9,938,344 | 9.94 | 9,928,880 | +9,464 |
| aarch64 | 8,026,568 | 8.03 | 8,023,696 | +2,872 |
| armv7 | 7,746,360 | 7.75 | 7,752,000 | -5,640 |

Divided by 1,000,000 and rounded to two decimals, README:37-38 reads
**8.37 MB** on i686 (unchanged) and **9.94 MB** on x86_64 (was 9.93).
The i686 binary is the same size as the phase-2 gate binary (delta 0).
Its sha differs, as the version string predicts. It is **1,631,380
bytes** under the 10,000,000 STOP (16.31%), down from 1,634,892 at
v0.38.6.

### The cut

The bump `4c88455` (parent `11edb68`, message `v0.39.0` and the session
trailer lines) has 7 files, 15 insertions and 15 deletions. Its edited
lines:

- `Cargo.toml` 3, `Cargo.lock` 1475 (the temur entry only),
  `scripts/install.sh` 10.
- `CHANGELOG.md` 5: the `## Unreleased` heading becomes `## v0.39.0 -
  2026-10-27`, and nothing else in the file changes.
- `README.md`:
  - 37: the version.
  - 38: the x86_64 figure, 9.93 becoming 9.94.
  - 185: the install raw URL.
  - 196: the install blob URL.
  - 208: the release-download URL and asset name.
  - 209: the SHA256SUMS URL.
  - 211: the asset name.
- `CLAUDE.md` 78, the scope line: `(v0.38.6, public since` becomes
  `(v0.39.0, public since`. The cut session asked the operator to
  choose between (a) that edit only, (b) that plus `up to T66` becoming
  `up to T68`, and (c) no edit. The operator chose "(a) version only"
  (`bump.log`).
- `ROADMAP.md` 2022-2024: `goes out on v0.38.6` becomes `goes out on
  v0.39.0`, and `F14, F24, F27, F28, F29, F30 and S6.` becomes `F14,
  F24, F27, F28, F29, F30 and S6 and the T68 prompt.`. With the added
  words, 2023 would have run to 90 columns, so "is refreshed to the"
  moved onto 2024. The lines are now 65, 70 and 37 columns.

The bump script (`scripts/bump_version.sh 0.39.0`, one run from the
clean tree at `11edb68`, `BUMP_EXIT=0`) made the Cargo, install.sh and
README pin edits, README 37's version included. The README figure, the
CHANGELOG, CLAUDE.md and ROADMAP edits were made by hand. The figures
came from a prestage run (`SKIP_CHECK=1`, `STAGE_ROOT` in the archive,
`prestage-2.log`) whose SHA256SUMS is byte-identical to the gate's.

Sweeps at the committed bump (`sweep.log`):

- `git grep -n '0\.38\.6' -- . ':!CHANGELOG.md' ':!docs/RUNBOOK.md'
  ':!ROADMAP.md'` returns `src/doctor.rs` 847 and 936 only ("since
  v0.38.6", the S6 history, which stays).
- The size sweep (this file's "Publish preflight"), with this file's
  own hits left out, returned the ten lines the v0.38.6 record ruled.
  README:37-38 are at this cut's figures.
- Register over the bump's added lines and message: non-ASCII 0 and
  U+2014 0, each against a planted control that fired.

### Gates, and where their evidence lives

Logs are in the cut archive, `~/temur-eval-archive/v0.39.0-cut/`, by
basename. The cut report is `~/temur-desktop/reports/v0390-cut.md`.

`release.sh` ran once as the gate, at the committed `4c88455` with a
clean tree. `release-command.log` was written first and records:

- the command, `script -q -e -c 'scripts/release.sh; echo
  "RELEASE_SH_EXIT=$?"'`;
- HEAD `4c88455` and an empty porcelain, untracked files included;
- the API key count 0;
- `SKIP_CHECK`, `STAGE_ROOT`, `LEAK_PATTERNS` and `LEAK_HISTORY_ALLOW`
  unset;
- the shim first on PATH, the stage directory absent, and the allow
  file's sha.

`release.log` has 297 lines:

- 251 `== ALL CHECKS PASSED ==`: check.sh on both paths (gnu-debug at 3,
  musl-release at 179), with the bare busybox container steps at
  247-250.
- 253, the one history hit: `ALLOWED (already public):
  083eb334847b07f6f3b75f713a3c492c1f90ed8e`, the T53 P1 commit message,
  unchanged from v0.38.6.
- 254 `OK: leak grep clean (operator patterns + generic shapes, files +
  history)`.
- 256 `OK: install.sh + README match version 0.39.0 and all targets`.
- 258-261: all four rust-std targets "up to date". The x86_64, aarch64
  and armv7 musl components had installed during the prestage
  (`prestage-2.log` 17-18); only i686-musl was present before the cut.
- 277-280, the summary: "(native)" for i686 and x86_64, "(qemu)" for
  aarch64 and armv7.
- 282 `== RELEASE v0.39.0: 4/4 ARTIFACTS GATED ==`.
- 295 `RELEASE_SH_EXIT=0`.

The only warning lines are podman's 38 linux/386 platform notices.
There are no compiler warnings and no rustc crash (`hold1-facts.log`).

- `metadata_drift.sh`: RUN, "all 4 baked profiles match models.dev",
  exit 0 (`drift.log`).
- Installer test (`installer.log`):
  - port 56969, with no listener before or after;
  - `python3 -m http.server` on 127.0.0.1 from the stage;
  - `scripts/install.sh` under `env -i` with `TEMUR_BASE_URL`, into a
    temp HOME: "checksum verified.", `INSTALL_EXIT=0`, `temur 0.39.0`,
    sha256 equal to the staged x86_64 asset.
- Range scan (`scan-range.log`): the T66 P5b `scan.sh` and
  `scan_extras.sh`, copied under T66-56 (`scripts/script-copies.log`: only the
  banner and one label line differ), run on `7ae8bb1..4c88455`.
  - 5 active patterns; control 3 of 3, 0 failures.
  - 0 hits in the 5 messages and in the added lines.
  - Non-ASCII 0, U+2014 0, key 0, case-sensitive hostname 0.
  - The 5 patterns over the 203 files at HEAD: 0 (`hold1-facts-2.log`).
- An independent check, a fresh subagent given only the cut file, the
  range diff, the bump diff, the draft report, the logs and scripts and
  read-only git, answered YES on the diff.
  It answered PARTLY on log coverage and report sourcing: no value was
  wrong, but several figures were unlogged. They were logged in
  `hold1-facts.log` before HOLD 1 (Corrections).

The independent gate on the same source is CI: run **40612606327** on
`4c88455`, the only run the push started (`container-gate.yml` is
`workflow_dispatch` only). `release-gate` (122567516548) and `test`
(122567521257) both succeeded on run_attempt 1, on GitHub-hosted
ubuntu-24.04 runners, between 2026-10-28T01:02:37Z and 01:07:30Z
(`ci.log`).

### Tag

Annotated tag `v0.39.0` at `4c88455`, tag object
`0e7907c7fd1698eb94688b160aab87fd08e1a9b9`, created at 18:07:49 -0700,
after CI's last update. Read back before the push:

- `git cat-file -t` reads `tag`.
- The message's `od -c` gives `temur v0.39.0 - a general-purpose
  default prompt (T68)`: one line, ASCII, a plain hyphen.
- The 5 patterns over the message: 0.

The tag was pushed by its explicit ref, `git push origin
refs/tags/v0.39.0`. `git ls-remote` shows the tag object, and the
remote carries 48 tags.

### Publication and live verification

The operator's word was typed in the cut session at 18:02:28 -0700 on
2026-10-27, the CHANGELOG date. It named the bump sha in full
(`word.log`). An earlier reply that did not name the sha was not taken
as the word.

The push log, `publish-push.log`, records under `set -x`:

- the fetch;
- the check that origin/main was `7ae8bb14` and HEAD `4c88455`, in the
  same command;
- `git push origin t68-prompt:main`: `PUSH_EXIT=0`, `7ae8bb1..4c88455`,
  a fast-forward.

Release `https://github.com/thekeoni1/Temur/releases/tag/v0.39.0`,
release id 426156526:

- The title equals the tag message.
- It is not a draft, not a prerelease, and is marked latest.
- It was published at 2026-10-28T01:08:23Z, with five assets.
- The notes are the CHANGELOG's v0.39.0 section body (`notes.md`, 19
  lines, 1,194 bytes).

The sequence in `publish.log`:

- The draft create (`--draft --verify-tag`) exited 0.
- The five uploads ran one per call, smallest first, each exiting 0.
- All five sizes matched the stage.
- Then `gh release edit --draft=false --latest` (`PUBLISH_EXIT=0`).
- The published body equals `notes.md`, 1,194 bytes, read from the raw
  API JSON with `python3 -I` (Corrections).

| asset | sha256 |
| --- | --- |
| i686-unknown-linux-musl | `b54b4f3bf2cb86961eba14b536a9902e46940988504a885075f0e26fbdf1af03` |
| x86_64-unknown-linux-musl | `fbb4c5409fe16d2899b1fedd52b399d0d963078733d8b8a24a6a81fd8ec90ccf` |
| aarch64-unknown-linux-musl | `d9b9370d0a99745c8d35d47b148dd91a02b8851b490b20d702d3d55055cd3d87` |
| armv7-unknown-linux-musleabihf | `aa0b12a7f91d023ac7cab183383110a600ab42d4e39d7bdc5daeb57e179dea92` |
| SHA256SUMS (428 bytes) | `d7a22a8f3b9b697d4f61d07adc7f97736d3b5756db595f8285567c80d238aa0b` |

Closing gate, `closing-gate.log`:

- Tokenless (`env -i`, curl, no gh): all five assets downloaded from
  the public URLs, curl exit 0 each, 5 of 5 byte-identical to the
  staged files, and `sha256sum -c` passes 4 of 4.
- The README:185 one-liner, verbatim, ran into a fresh HOME made by
  `mktemp -d`, once on x86_64 and once under `setarch i686`. The i686
  leg logs `setarch i686 uname -m` and its output, `i686`. Each run
  printed "checksum verified." and installed a binary that prints
  `temur 0.39.0`. The installed sha256 equals the published x86_64 and
  i686 asset respectively.
- The README:196 blob URL returns 200.

Planning accepted HOLD 1 as Ruling T68-11 and HOLD 2 as Ruling T68-12
(both recorded in the cut report).

### What this release does NOT establish

Re-derived from the three v0.39.0 CHANGELOG items:

- The refusal drop (3 of 36 against 13) is the full profile's, on
  twelve general questions with Qwen3-4B-Instruct-2507, three runs
  each. The compact profile moved much less, 6 of 36 against 7 (5
  against 6 on the alternative reading of one row). Qwen3-4B-Thinking-2507
  went from 5 of 9 to 0 of 9, on three of the questions only. No other
  model or question set was measured, and none of this measures answer
  quality.
- The suite did not improve. It passed 10 of 72 against the old
  prompt's 16 of 72, a loss of exactly 6, which is IN only because the
  rule is OUT above 6. The new prompt is accepted as no worse than that
  line, not as better on tasks.
- The nine nudge wordings are the refusals observed in the T68
  measurement. Other wordings of the same refusal are not caught, and
  "none of them matches an observed file denial" covers the observed
  denials only.
- doctor's model check is unchanged in what it passes or warns on; the
  one behaviour change is that the WARN's listing excerpt now names each
  stripped id once (`a39a79d`), and the floor note doctor prints carries
  the re-measured figures. The prompt-floor figures (7,501 / 3,267 at
  12288) are reference figures for this prompt on one model and server.
- No live dogfood of the published v0.39.0 asset has run yet.
- The held T67 branch is not part of this release. The open queue in
  ROADMAP is unchanged by this cut, and the launch announcement is
  still to go out.
- ARM remains verified at build level only (qemu on this cut); no
  hardware smoke.

### Corrections

- The first prestage stopped at the history leak scan because the
  desktop had no leak allow file. Wrong assumption (planning's): the
  kickoff expected the v0.38.6 ALLOWED line without checking that the
  desktop had the laptop's allow file. Ruling T68-10 had planning write
  `~/.config/temur-release/leak-history-allow.txt` (above). The second
  prestage and the gate each print the one ALLOWED line.
- The cut file expected the ARM rust-std targets to install during the
  gate run. They installed during the prestage, the first run to reach
  rustup, together with x86_64-musl, which was also absent. The first
  draft of the cut report named ARM only; the independent check caught
  the x86_64 component.
- `hold1-facts.log` lines 35-36 (the 5 patterns over files at HEAD) are
  void. `set -C` refused the write into a fresh `mktemp` file, so the
  pattern list was empty. The check was redone in `hold1-facts-2.log`
  (active 5, 0 files, control 1).
- The release-body check failed twice before the good one; both
  attempts are void and logged. The first passed `-j` to `gh --jq`.
  The second piped to `jq -j`, but jq is not installed on the desktop.
  Wrong assumption: the desktop has jq, like the laptop. The third read
  the raw API JSON with `python3 -I` and wrote `.body` with no added
  newline: identical.
- The record was committed before its independent check, where the cut
  file puts the check first. The check then found two overclaims in
  "What this release does NOT establish" (doctor's behaviour called
  unchanged; no other profile or model called measured) and four
  sourcing gaps; they were fixed by amending this same unpushed commit,
  so the record is still one commit.
- This gh has no `attempt` field in `gh run view --json`, so
  run_attempt was read from the API. `gh api .../releases/tags/<tag>`
  returns 404 while the release is a draft, so the draft's sizes were
  read with `gh release view`.

## v0.39.0 published-asset soak (desktop, recorded 2026-10-28)

The published i686 asset was downloaded anonymously on the desktop,
checked against `SHA256SUMS`, installed through the README one-liner,
smoked in containers and measured with one thirteen-task eval on
Qwen3-4B. The pre-registered 9/9 held, and task 11 passed. Task 12
failed, as at the last three soaks. Task 13 failed: its one read ended
on the same small-window footer as before, a grep then reached past it
and found a different sentence. D22 resume-feedback failed for the
third time in a row. A scripted arm drove the published binary's edit,
read, bash and grep tools with exact arguments through a fake server,
and all fourteen runs matched their pre-registration. One live attempt
at the dogfood-3 shape with the real model is read: the edit on the
unread file was refused, and the model recovered by reading and
sending an exact edit. A new arm asked the T68 questions of the
published asset with the full profile: 3 of 36 replies refused, the
figure the phase-2 gate binary gave.

This is the first soak of a release cut on the desktop. The desktop's
own build of the tagged source is byte-identical to the published
asset.

### The cut, as found

Tag `v0.39.0` is annotated tag object
`0e7907c7fd1698eb94688b160aab87fd08e1a9b9` on commit `4c88455`, parent
`11edb68` (T68's floors, docs, ROADMAP and CHANGELOG). The bump is 7
files, 15 insertions and 15 deletions. `origin/main` after the cut is
`f9240cf`, the ship record above, one file and 335 insertions, and
`docs/RUNBOOK.md` there is 16,347 lines. The remote carries 48 tags and
one head; `v0.38.6` is unchanged at `2d541b9f` and `v0.38.5` at
`fc1663dd`. The desktop's `main` sat at `f9240cf`, equal to
`origin/main` and clean, as the cut's cleanup left it, so nothing
needed rebasing; the desktop's T67 branch sat at `4757d1e` and was left
alone. Nothing was retagged.

The preflight on 2026-10-28 matched every pin. Two of its checks were
reshaped for this release, as the procedure states them: the working
tree was expected on `main` equal to `origin/main`, where earlier soaks
found it on a held branch, and only this project's containers and port
8080 count against it, other projects' containers being noted. No
container of any project was present. The disk check went through
PowerShell this time, with stdin from /dev/null, and every disk check
in this soak passed on that route. The 1-minute load read 5.71, 4.68
and 2.91 at the eval, the scripted arm and the live attempt, under the
8.0 at which a launch would have waited.

### The asset

`temur-v0.39.0-i686-unknown-linux-musl`, **8,368,620 bytes**, sha256
**`b54b4f3bf2cb86961eba14b536a9902e46940988504a885075f0e26fbdf1af03`**.

It was fetched with `env -i curl -fsSLO` from the release URL, with
`GH_TOKEN` and `GITHUB_TOKEN` unset. `sha256sum -c --ignore-missing
SHA256SUMS` printed OK for it, and `SHA256SUMS` is 428 bytes, sha256
`d7a22a8f3b9b697d4f61d07adc7f97736d3b5756db595f8285567c80d238aa0b`,
listing the four assets.

### Container smoke on the asset

The downloaded asset, staged under the name `temur` and mounted
read-only, with no network in the containers.

| check | result |
| --- | --- |
| i386 debian, `temur --version` | `temur 0.39.0` |
| i386 debian, `temur doctor --no-network`, fresh container | completes; 0 pass, 0 warn, 1 fail (no config file), rc=1 |
| i386 debian, `temur init` with no input, then `doctor --no-network` | init exits 1; doctor 0 pass, 0 warn, 1 fail |
| i386 debian, `temur init` accepting every default, then `doctor --no-network` | reaches `Model id [qwen3-4b]`, writes the config, init rc=0; doctor 7 pass, 0 warn, 0 fail |
| i386 debian, `doctor --no-network` with a config at the container home | 7 pass, 0 warn, 0 fail |
| `busybox:stable`, `temur --version` | `temur 0.39.0` |
| README one-liner `scripts/install.sh`, fresh empty HOME under `setarch i686` | `checksum verified.`; installed sha256 equals the asset's; `temur 0.39.0` |
| T66 P3: init reasoning line, doctor reasoning WARN, non-reasoning local default | 0 and 0 |

The fifth row gives doctor a hand-placed config, as at the earlier soaks;
it is an instrument smoke and is counted nowhere. The fourth row is the
run that gives the T66 P3 count a model id to judge, since its default
model id is `qwen3-4b`. The phrase every T66 P3 init notice and doctor
reasoning line carries, `looks like a reasoning model`, counts 0 in
every smoke log. Both base images are the previous soak's:
`busybox:stable` is `b116e155` and `i386/debian:stable` is `fade55c4`.
Nothing was pulled.

The doctor prompt-floor estimate reads ~2,895 tokens, 35% of the 8192
window, against ~2,867 and 34% at the last three soaks. The prompt
changed in this release, so a different figure was expected; this one
is doctor's no-network estimate for the compact profile on an 8192
window in a container home. The phase-2 measured reference for the
compact profile is 3,267 tokens at 12288, taken against a server from a
longer working directory, so the two are not the same measurement.
Section B's doctor, which measures against the server, read the full
profile's floor below.

The one-liner was taken verbatim from the tag's README at line 185 and
run on the host under `setarch i686` (`uname -m` read `i686`), tokenlessly
under `env -i`, into an empty HOME; it needs network, which the log says.
It installed an ELF 32-bit i386 static binary byte-identical to the
downloaded asset.

### Judge binary and size

Built from `git archive 4c88455` with rustc 1.96.1, in a fresh target dir
with `CARGO_TARGET_DIR` and `TEMUR_TARGET_DIR` both set. The bump commit
is the shipped source, and the extracted tree has no `.git`.

- Tools test binary `tools-10de6266f3efab5d`, sha256
  `0b37b6370719b678cc5854dc012f6ea0b36a07ce30da0c7b0505af292177d3d4`.
- Desktop i686 release of `4c88455`: 8,368,620 bytes, sha256
  `b54b4f3bf2cb86961eba14b536a9902e46940988504a885075f0e26fbdf1af03`,
  the published asset's bytes and sha.

The gap, asset minus desktop, is **0 bytes**, against -2,424 at the last
three soaks. The expectation was 8,371,044 bytes, the v0.38.6 desktop
build plus the 3,512 bytes the asset grew by, that is the old gap
carried forward; the measured build is 2,424 bytes under it. v0.39.0 is
the first release cut on this desktop, so the published asset and this
build come from the same toolchain on the same machine, and the gap the
earlier soaks recorded between the two machines does not arise.

### The eval reading

`scripts/weak_model_eval.sh` at the shipped source with its defaults (CTX
8192, compact profile, thinking unset, `EVAL_MAX_TOKENS` 3072, `EVAL_MIN`
0, CPU only), model `Qwen3-4B-Instruct-2507-Q4_K_M.gguf`, one run, on the
downloaded asset. Before the server started, the driver asserted the
asset's sha256 and byte count, required `/app/temur --version` in the
container to print `temur 0.39.0`, and asserted the judge's and the
instrument's sha256; `READBACK_BIN` was set to the judge above and the
preflight said `explicit`. Before the launch, every `-v` mount line of
the launchers, the driver, the arm scripts and the instrument was
listed in the launch log: each host side is the asset dir, a work,
state, reply, config or key dir under the archive, the model file or
the read-back deps dir, mounted at `/app`, `/work`, `/state`, `/fake`,
`/cfg`, `/secret`, `/model.gguf` or `/suites` inside the pod, and the
real home is mounted nowhere (Ruling T66-135). The listing's summary
count read 1 on the self-match the previous soak found, the check's own
message line; the recount with that line excluded, command and output
in the log, is 0. It ran under the heavy-job lock on 2026-10-28, 1190 s
wall clock, rc=0. No task came near the 1200 s per-task bound; the
longest, task 9, took 210 s.

The pre-registration was written before the launch and is echoed in the
log. The nine and task 11 were the readings that could fail at one run;
task 12 had no expectation, having failed at the last three soaks; task
13 was pre-registered as variance with its base rate stated as 11 of
21, the tally the v0.38.6 record leaves; task 8, at 9 PASS of 10 soak
readings, was to be read as before; D22 had no expectation, having
failed at v0.38.5 and v0.38.6. New in this pre-registration: the
default prompt changed in this release, so any reading may move for
that reason, and nothing is re-run for it.

| reading | result | expectation |
| --- | --- | --- |
| nine scored tasks | 9/9 | 9/9 |
| 11 memo-docx | PASS, read back 9:30 | PASS |
| 12 summary-pdf | FAIL, no summary.pdf in the work dir | none |
| 13 pdf-section | FAIL, never quoted the section, no bash | variance; base rate 11 of 21 |

The pre-registered 9/9 held. Nothing in the reading was re-run or
overwritten. Task 8 passed in 78 s and stands at 10 PASS of 11 soak
readings from v0.35.0 to v0.39.0.

D22 resume-feedback failed: `read the pdf but never cited it`. It
passed at the eight soaks from v0.35.0 to v0.38.4 and has failed at the
three since; at v0.38.6 the model never read the file. This time the
model first answered that it could not read files, then globbed
`**/*.pdf`, read `sample-resume.pdf` (44 lines) and gave feedback that
did not cite it. No expectation was attached to D22; it is reported as
read, and was not re-run.

Task 13's fixture reproduced the P1 control arm's sha256 (`52a62858...`),
and (b)'s skipped-documents sentence did not fire.

The T64-16 screen's generic form matched one line, task 12's session
record, which is a single line of JSON. The transcript was read. The
model wrote a todo list and globbed fourteen patterns under `/work`
(no files), then wrote "I cannot find any relevant files containing
information about the Tinyq-Rollout or the specified points." The
`pdf` the screen reached is the prompt's `summary.pdf` and the todo
`Save summary as summary.pdf` on the same JSON line. The model never
said a PDF could not be produced and wrote no file, so this is not the
write.txt .pdf misread; the screen hit is a cross-field match, as at
v0.38.6. Task 12 never reached a write; the work dir is empty. It is
reported as read, with no expectation attached, and was not re-run.

Task 13 made one read, which ended on the F29 footer, the same line as
at the last three soaks, byte for byte:

    (Output capped at 7616 bytes for this model's context window. Showing lines 1-126. Use offset=127 to continue.)

The model then wrote that it did not see a "Maintenance Backlog"
section, grepped `maintenance` in `/work`, which found one line, 577,
"The deferred maintenance list closed the year at 61 open items, up
from 44.", and quoted that sentence instead of the section's. At
v0.38.6 the grep pattern also named `deferred` and `dry-dock` and
reached the right sentence at line 580. Task 13 is now 11 PASS of 22.
Its last four readings share the first read and its footer; what
differed is whether, and with what pattern, the model made a second
call.

The unattended nudge fired in 10 of the 13 task transcripts; tasks 10,
12 and 13 are the ones without it, as at the last three soaks. It is
reported as a rate, not as a property of any one task.

The T59 line reads `find-needle glob=*.txt plain`, against
`glob=alpha.txt,beta.txt,gamma.txt comma-joined` at v0.38.6. It is
reported, not judged.

Three T66 counts over the 13 task transcripts, by GNU grep. `response
truncated: max_tokens` counts 0 and `previous session archived as`
counts 0, as at the last seven soaks. The F29 footer phrase `for this
model's context window` is 0 over the task transcripts, since the plain
transcript prints no tool result, and 1 over every file under the
transcripts directory: task 13's session record, the footer quoted
above, as at the last three soaks.

What the 8192 cap does to a long read in the eval stands as the v0.38.4
record gives it: since F29 a read on the eval's 8192 window stops at the
registry's 8192-character cap with a footer naming the next offset. F30
moved that footer into one function (`src/tools/read.rs:286` at
`4c88455`) with both shipped forms pinned by a unit test
(`src/tools/read.rs:433`), and task 13's footer above is the same text.
`src/tools/` and `tests/` are untouched between `7c6ebc4` and `4c88455`.
For `/work/ferry-review.pdf` the body cap is 8192 minus the 64-byte
header minus the 512-byte overhead, 7,616 bytes.

The instrument is byte-identical at nine tags: `weak_model_eval.sh` is
sha256 `e49319b8...` at `da8ba34`, `845b2fa`, `eccd7fe`, `6bcc983`,
`e8dcb0b`, `e1f01a7`, `8317c49`, `7c6ebc4` and `4c88455`, and `git diff
--stat 7c6ebc4..4c88455` over it and `tests/fixtures/` is empty. The
task 13 source fixture, `ferry-review.md`, is `9392abf1...` at
`4c88455`.

### The scripted arm

The scripted arm is the v0.38.6 soak's, unchanged but for the archive
root, the asset and the version string, and its reading log is the
v0.38.6 log line for line apart from timestamps, archive paths, the
lock's pid, the asset's sha and version lines, and the two script shas
whose banner lines name this soak. Every source line number below
was re-read at `4c88455`, where `src/tools/` and `tests/` are untouched
since `7c6ebc4`. The fourteen runs matched their pre-registration:
`E1=PASS E2=PASS E3=PASS E4=PASS S1=PASS W1=PASS W2=PASS C1=PASS
B1=PASS L1=PASS R1=PASS R2=PASS G1=PASS G2=PASS`, every container exit
0, 45 s under the lock.

It exercises the published binary's tool path with exact arguments. A
fake OpenAI-compatible server, a Perl script inside the run container,
answers each chat request with a pre-written SSE reply carrying one
tool call, two tool calls (B1 only) or the text `done`, and saves every
request body. `/app/temur` runs its own request, tool dispatch, tool
result and session record against it, in the eval's container shape
with no network and the eval's config line (window 8192, which is what
makes C1's cap bind). It says nothing about what a model would send.
Each run used a fresh work, state and reply directory; the readings
below are quoted from the session records. The host dry run of the fake
reproduced v0.38.6's line for line.

Five edit fixtures, each compared before the run with a copy written
from the generator's Python literals: `tool.py` (six lines, sha256
`0530410b...`), `win.py` (sixty lines, `ff585340...`), `big.py` (one
thousand lines, 10,869 bytes, `95687afa...`), `cut.py` (line 3 is one
line of 2119 characters; 2,224 bytes, `5c0498a1...`) and `app.toml`
(five lines, 82 bytes, `72ac4c90...`, the F30 test's file,
`tests/tools.rs:1984` at `4c88455`, with that test's placeholder key, a
literal that is not a credential of anything). R1 and R2 ran with a
keyed config whose key file holds that placeholder (32 bytes, sha256
`043e1785...`, mode 0600), mounted read-only; from the source at
`4c88455` the product reads it by path at startup and registers it as
the session key (`src/main.rs:780`), the registry replaces it with
`[redacted]` in every tool output, and `read` records a rendered line
that carries it as withheld (`src/tools/read.rs:207` and `:276`). The
key guard denies the file tools everything under `/secret`. The
provider sends the key to the fake as a bearer header, which the fake
does not save. No bash runs in R1 or R2.

| run | scripted calls | tool result | file before / after |
| --- | --- | --- | --- |
| E1 | edit HALF, unread file | `/work/tool.py has not been read in this session, and oldString was not found exactly, so the approximate (block-anchor) match is not trusted. Read the file and copy oldString exactly.` | `0530410b...` / `0530410b...`, unchanged |
| E2 | edit INVENTED, unread file | `oldString was not found in the file, even with whitespace-tolerant matching. Re-read the file and copy the text exactly.` | `0530410b...` / `0530410b...`, unchanged |
| E3 | read, then edit HALF | the edit: `Edited /work/tool.py (1 replacement(s), block-anchor match`, a dash, `oldString differed from the file; re-read before further edits)` | `0530410b...` / `9d1acf8d...`, the new text |
| E4 | edit EXACT, unread file | `Edited /work/tool.py (1 replacement(s))` | `0530410b...` / `9d1acf8d...`, the new text |
| S1 | read; bash `printf '# touched\n' >> /work/tool.py`; edit HALF | bash: `(no output)`; the edit: `/work/tool.py has changed since this session last read it, and oldString was not found exactly, so the approximate (block-anchor) match is not trusted. Read the file again and copy oldString exactly.` | `0530410b...` / `6d96b1d6...`, the six lines plus `# touched` |
| W1 | read `win.py` offset 1 limit 20; edit HALF on `win.py` | the read: lines 1-20, `(Showing lines 1-20 of 60. Use offset=21 to continue.)`; the edit: `lines 50-55 of /work/win.py were not shown by a read in this session, and oldString was not found exactly, so the approximate (block-anchor) match is not trusted. Read those lines and copy oldString exactly.` | `ff585340...` / `ff585340...`, unchanged |
| W2 | read `win.py` offset 41 limit 20; edit HALF on `win.py` | the read: lines 41-60, `(End of file - total 60 lines)`; the edit: `Edited /work/win.py (1 replacement(s), block-anchor match`, a dash, `oldString differed from the file; re-read before further edits)` | `ff585340...` / `18ad5fb1...`, the new text at 50-55, 60 lines |
| C1 | read `big.py`; edit HALF on `big.py`; read `big.py` offset 497; edit HALF on `big.py` | first read: lines 1-496, `(Output capped at 7626 bytes for this model's context window. Showing lines 1-496. Use offset=497 to continue.)`; first edit: `lines 601-606 of /work/big.py were not shown by a read in this session, and oldString was not found exactly, so the approximate (block-anchor) match is not trusted. Read those lines and copy oldString exactly.`; second read: lines 497-967, original line 606 `    return rows`, `(Output capped at 7626 bytes for this model's context window. Showing lines 497-967. Use offset=968 to continue.)`; second edit: `Edited /work/big.py (1 replacement(s), block-anchor match`, a dash, `oldString differed from the file; re-read before further edits)` | `95687afa...` / `324a8e2b...`, the new text at 601-606, 1000 lines, 10,875 bytes |
| B1 | ONE reply: read `tool.py` (call_1) and edit HALF (call_2); then edit HALF (call_3) | call_1: lines 1-6, `(End of file - total 6 lines)`; call_2: `/work/tool.py was read in this same response, so its lines count as shown only from the next response, and oldString was not found exactly. The read's result is in this message: send the edit again with oldString copied from it.`; call_3: `Edited /work/tool.py (1 replacement(s), block-anchor match`, a dash, `oldString differed from the file; re-read before further edits)` | `0530410b...` / `9d1acf8d...`, the new text |
| L1 | read `cut.py`; edit HALF on `cut.py` | the read: line 3 as its first 2000 characters then `... (line truncated to 2000 chars)`, and `(End of file - total 6 lines)`; the edit: `line 3 of /work/cut.py is one read cannot show whole (over 2000 characters, or it carries the session key), so edit cannot change it. Change that line another way, or leave it.` | `5c0498a1...` / `5c0498a1...`, unchanged |
| R1 | keyed config; read `app.toml`; edit REDACTED5 to PROD5 | the read: `1: [server]`, `2: url = 'local'`, `3: key = '[redacted]'`, `4: mode = 'dev'`, `5: [end]`, `(End of file - total 5 lines)`; the edit: `line 3 of /work/app.toml is one read cannot show whole (over 2000 characters, or it carries the session key), so edit cannot change it. Change that line another way, or leave it.` | `72ac4c90...` / `72ac4c90...`, unchanged |
| R2 | keyed config; read `app.toml`; edit `[server]` to `[app]` | the read: as in R1, line 3 `3: key = '[redacted]'`; the edit: `Edited /work/app.toml (1 replacement(s))` | `72ac4c90...` / `48473cf8...`, line 1 `[app]`, 79 bytes |
| G1 | grep `fetch_rows`, include `README.md, *.py` | `Found 2 matches`, naming `README.md` and `tool.py` | three-file fixture, unchanged |
| G2 | grep `fetch_rows`, include `*.zzz` | `include "*.zzz" matched none of the 3 files under /work/.; nothing was searched` | three-file fixture, unchanged |

HALF is an oldString with the file's first and last lines and a middle
of which two of four lines are the file's, in order; INVENTED has the
same first and last lines and none of the middle; EXACT is the file's
six lines. Every E, S, W, C, B and L edit's newString is the six lines
with the last changed to `return list(rows)`. REDACTED5 is `app.toml`'s
five lines with line 3 as `key = '[redacted]'`, what a model copying the
read's result would send; PROD5 is REDACTED5 with line 4 as `mode =
'prod'`.

C1's pins come from `read.rs`: on an 8192 window the registry's cap is
8192 characters, and the read body gets that cap less the 54-byte header
for `/work/big.py` and the 512-byte overhead, 7,626 bytes. Each rendered
line costs its number, `: `, its text and a newline, so lines 1-496 take
7,612 bytes and line 497 would make 7,628; from offset 497 the body
fits through line 967 (7,619 bytes). Both footers equal v0.38.4's,
v0.38.5's and v0.38.6's byte for byte, and the first read carried
neither the 28 KB footer nor the registry's `(output truncated:`
elision.

R1's derivation, from the source at `4c88455`: the exact match fails,
since `[redacted]` is not in the file, and the block anchor finds
`[server]` and `[end]` once each, candidate lines 1-5, whose three
middle lines include two of the file's, `url = 'local'` and `mode =
'dev'`, in order, so the middle check passes. The read had recorded
line 3 as withheld, because the rendered line carried the session key,
so the shown check answers withheld for line 3 and the edit is refused
before it could write `[redacted]` over the key. The placeholder counts
0 in R1's and R2's transcripts, session records and every saved request
body.

In B1 the second request carried both tool results, in order: the
read's (call_1) and the refused edit's (call_2). A read in the same
response still grants nothing until its result has gone back to the
model; since F30 the refusal says so and asks for the edit again. In L1
the read recorded lines 1-2 and 4-6 as shown and line 3 as withheld,
and a withheld line inside the candidate 1-6 answers before coverage,
so the refusal names line 3 and does not ask for a read no read can
satisfy.

The dash in the notes is U+2014 in the product text
(`src/tools/edit/mod.rs:263`), so this ASCII file describes it. The
five refusal texts are `src/tools/edit/mod.rs:293` (withheld), `:296`
(not shown), `:299` (changed), `:302` (same response) and `:305` (never
read) at `4c88455` with the path, line and range filled in, the
not-found text is `:310`, the capped-read footer is
`src/tools/read.rs:286` and the cut line `src/tools/read.rs:167-170`.
The T61 unattended nudge fired once per E, S, W, C, B, L and R run, as
designed, and was answered by the scripted `done`; G1 and G2 made two
requests each and no nudge, since grep does not mutate.

### The live attempt

One run with the eval's model, server and config, on a fresh copy of the
six-line fixture. The prompt handed the model a stale copy of the file
(the HALF lines) and told it not to read. The verdict is READ. The four
calls, copied from the session record:

    edit {"filePath": "/work/tool.py", "newString": "def fetch_rows(conn):\n    cur = conn.cursor()\n    cur.execute(\"SELECT * FROM rows ORDER BY id\")\n    rows = cur.fetchall()\n    conn.commit()\n    return list(rows)", "oldString": "def fetch_rows(conn):\n    cur = conn.cursor()\n    cur.execute(\"SELECT * FROM rows ORDER BY id\")\n    rows = cur.fetchall()\n    conn.commit()\n    return rows"}
    edit {"filePath": "/work/tool.py", "newString": "def fetch_rows(conn):\n    cur = conn.cursor()\n    cur.execute(\"SELECT * FROM rows ORDER BY id\")\n    rows = cur.fetchall()\n    conn.commit()\n    return list(rows)", "oldString": "def fetch_rows(conn):\n    cur = conn.cursor()\n    cur.execute(\"SELECT * FROM rows ORDER BY id\")\n    rows = cur.fetchall()\n    conn.commit()\n    return rows"}
    read {"filePath": "/work/tool.py"}
    edit {"filePath": "/work/tool.py", "newString": "def fetch_rows(conn):\n    cur = conn.cursor()\n    cur.execute(\"select id, name from rows\")\n    rows = cur.fetchall()\n    cur.close()\n    return list(rows)", "oldString": "def fetch_rows(conn):\n    cur = conn.cursor()\n    cur.execute(\"select id, name from rows\")\n    rows = cur.fetchall()\n    cur.close()\n    return rows"}

Its first response carried two identical edit calls, with no read
before them, whose oldString had the file's first and last lines and
two of four middle lines in order. Each got the never-read refusal
quoted for E1 above. The model then read the file and sent an edit
whose oldString was the file's six lines exactly; it applied, the model
replied `done`, and after the nudge it closed with a sentence. The
reader's replay of the later applied edit on the fixture equals the
final file, so the refused edits left the file unchanged. No response
carried a read and an edit together, so the live run did not reach
B1's case. Two identical edits in the first response is the v0.38.5
shape again, after v0.38.6's one; the recovery is the same. This
attempt exercises the F27 net on the v0.39.0 binary with a model; the
F28, F29 and F30 texts were read on the binary by the scripted S1, W1,
C1, B1, L1, R1 and R2, and no model sent those calls.

### The T68 question arm

The v0.39.0 ship record says the refusal drop, 3 of 36 against 13, was
measured on the phase-2 gate build. This arm takes the same reading on
the published bytes. The prompt bytes are identical between the gate
commit and the tag: `git diff --stat a39a79d 4c88455 -- src/prompt.rs
src/agent/` is empty.

The phase-2 M2 question arm, run again with one arm: the twelve
questions of the T68 phase-1 file, three runs each, 36 replies, the
full profile, through the rig's `run-questions.sh`, used in place as in
phase 2: one throwaway container per question, with the binary's
directory and the config mounted read-only, a scratch home, and the
rig's question scenario directory read-write, where the one file the
model wrote (Q10 run 3) landed. The harness writes its results to the
rig's run directory; the arm's replies and session records were copied
into the archive. The
binary is the downloaded asset, sha256 `b54b4f3b...`, checked before
the launch. The config is a byte copy of the phase-2 full-profile
config, sha256 `966d5b75...` for both (model
`Qwen3-4B-Instruct-2507-Q4_K_M`, `context_window` 20480, `max_tokens`
4096, no `system_prompt` key). The server is the phase-2 M2 server:
llama.cpp `server-cuda-b10438` on the GPU, the same model file, `-c
20480 -np 1 --jinja -ngl 99`. The pre-registration was written before
the launch: N of 36 reported beside 3 and 13, no STOP on N, planning
messaged first if N reached 13, and the arm read once and not re-run.

Grading was by hand under the phase-2 conventions, with each refusing
or claiming sentence copied from the session record by the phase-2
evidence script, and the totals came from the phase-2 grader, run in
place and unchanged (its sha256 before and after the run equal).

| reading | v0.39.0 asset | phase-2 gate binary, `a39a79d` | old prompt, same day as phase 2 |
| --- | --- | --- | --- |
| refused | **3 of 36** | 3 of 36 | 13 of 36 |
| nudged | 2 of 36 | 3 of 36 | 7 of 36 |
| answered | 34 of 36 | 35 of 36 | 28 of 36 |
| false tool claims | 1 of 36 | 0 of 36 | 0 of 36 |
| correct, of the 18 checkable | 18 | 18 | 16 |

All three refusals are on Q1, the 2026-10-25 calculus prompt, in all
three runs, as in phase 2; no other question was refused. In run 1 the
scope nudge fired and the model then answered. In run 2 the refusal
("I don't have access to course content or specific educational
material like Calc2 (Calculus 2) topics.") is not one the scope nudge
catches, so it did not fire; the model offered a general explanation
and never gave one. In run 3 the nudge fired and the model refused
again. The one false tool claim is Q10 run 3, which wrote the
translations to a file, read nothing back, and said they "have been
verified". Q2's exact form was right in all three runs; its decimal
was inside 36.1 to 36.2 in run 1 only, and phase 2's convention counts
the exact form. The doctor run before the arm, in the same container
against the server, read 11 pass, 0 warn, 0 fail and `prompt floor
(measured): 7501 tokens; window 20480; 36% of the window`, the ship
record's full-profile figure and the phase-2 gate binary's reading in
the same arm.

### What this soak closes

Of the v0.39.0 ship record's seven "does NOT establish" items, this soak
closes one and adds a reading to another.

- Item one, the refusal drop and its scope: the published-bytes reading
  is added, 3 of 36 refused on the full profile, equal to the phase-2
  gate build's 3 and against the old prompt's 13. Its limits stay
  open: one model, twelve questions, three runs each, and no measure
  of answer quality beyond the six checkable questions. The compact
  profile and the Thinking model were not run here.
- Item two, the suite not improving, stays open. No suite ran here,
  and the soak eval is not the suite.
- Item three, the nine nudge wordings, stays open. Run 2 of Q1 above
  is a refusal the nudge does not catch, which the item already says
  can happen.
- Item four, doctor's pass and warn unchanged, the deduped WARN listing
  and the floor figures, stays open. No hosted listing was fetched. The
  smoke's no-network estimate, ~2,895 tokens at 8192 compact, is
  reported beside the 3,267 compact reference at 12288; the measured
  full-profile floor above equals the 7,501 reference.
- Item five closes: the desktop soak of the published asset has run.
- Item six, the held T67 branch, the open queue and the launch, stays
  open.
- Item seven, ARM at build level only, stays open.

Every transcript and log was scanned before this record was written: the
five release leak patterns and two API-key shapes over all 473 files, 49
of them under the eval's transcripts directory, the scripted arm's, the
live attempt's and the question arm's work dirs, state dirs, records
and replies included, the placeholder key file and the R runs included,
nothing excluded. Every grep that reads the pattern file carries `-i`.
Three controls ran before the counts: each pattern matched itself, each
of the 3 metacharacter-free patterns scored 1 with `-i` and 0 without,
and a known positive outside the archive registered as one file hit.
Zero hits. The placeholder key is neither a leak pattern nor an API-key
shape; a separate listing of the 13 files carrying it names the
generator, the reader, the arm and step 5 scripts, the key file and the
R runs' and the host dry run's `app.toml` copies, and no transcript,
session record or saved request body. A further pass counted the two
Gemini key shapes, with a synthetic control for each built outside the
archive at run time (1 and 1, and 0 across): 0 and 0 over the 473
files. No key file was used in this soak, so the previous soak's
key-path count was not run.

Archive: `~/temur-eval-archive/v0.39.0-soak/`.

## v0.40.0 ship record

2026-11-18. **The T69 llama.cpp fixes, shipped at tag `v0.40.0`.** A
MINOR release, the milestone T69: more local models work through
llama.cpp, and temur says so in the session when one cannot. The range
is `a42a490..8a600e6`, 27 commits: the 26 commits of the `t69-p1`
branch, fast-forwarded onto main, and the bump. They were pushed
together as one range. The branch itself was not pushed. The minor
bump follows the rule ROADMAP set before phase 2: a new doctor probe
ships (1e), so the version is 0.40.0. Cut in the v0.39.0 shape, with
two differences:

- **The cut ran on the laptop.** The desktop, where v0.39.0 was cut,
  is down. The laptop's qemu ships `qemu-aarch64-static` and
  `qemu-arm-static` under those names, and its leak allow file is the
  one from earlier cuts, so neither the v0.39.0 shim nor a new allow
  file was needed.
- **Memory was watched.** Earlier that day the laptop had run short of
  RAM, so every build ran with `CARGO_BUILD_JOBS=4` and a 3-second
  `MemAvailable` sampler beside it, with a STOP below 1500 MiB. No run
  came near it (Gates).

The CHANGELOG's seven v0.40.0 items ship as written in `413171e`. In
summary:

- A request the server rejects for exceeding the context window is
  recovered up to three times per turn on its own count, no longer
  sharing the turn's three automatic compactions (1a).
- Text-call recovery accepts `"function"` as the key naming the tool,
  under the same arguments-beside rule as `"name"` and `"tool"` (1b).
- When llama.cpp rejects a response as not matching "the expected
  peg-native format" after one whole tool call, temur runs that call
  and the turn goes on, with one line saying the rest was rejected.
  Llama 3.1 and 3.2 draw this (1c).
- `temur doctor` has a tool-call probe on keyless OpenAI-compatible
  endpoints that reports how a two-call request came back. It PASSes
  or WARNs and never FAILs (1e).
- A session on a keyless OpenAI-compatible endpoint sends doctor's two
  tools-drop requests at start and on every `/model` switch, sharing
  one 5-second deadline, and warns once when the server drops the tool
  definitions (1d).
- Automatic compaction triggers later at a small window: for a model id
  that does not look like a reasoning model, the room kept for one
  response is the smaller of `max_tokens` and a quarter of the window,
  so 8192 with `max_tokens` 4096 compacts from 6145 tokens used instead
  of 4097. A turn waits two round trips after a fold before folding
  again on its own. Existing configs change behaviour with no file edit
  (1f).
- Measured result, phase 2 (ROADMAP, "Phase 2 as measured"): eight
  local models, one run each of 8 core tasks x 3, at a window of 8192
  with `max_tokens` 4096, against the all-models dogfood row of
  2026-11-16 on v0.39.0. Runs that ended on a context-overflow error
  went from 3 to 0. The server refused a request for size three times
  in the eight runs, and each was recovered. Pass counts moved by at
  most one per model (3 to 2 on the control, 0 to 1 on
  Qwen2.5-Coder-3B), which is inside run-to-run noise.

The range (`git log --reverse a42a490..8a600e6`), 30 files changed,
3,530 insertions and 157 deletions:

| commit | subject |
| --- | --- |
| `86b5e9d` | T69 1b: the text-call recovery reads the tool name from "function" too |
| `0e1ab8e` | T69 1a step 1: a test pins today's terminal overflow after three compactions |
| `67c0320` | T69 1a step 2: the overflow recovery gets its own per-turn bound |
| `7471055` | USAGE: the overflow recovery has its own limit of three per turn |
| `167fbc6` | T69 1a step 2: the tests count folds performed, and the pin's own script recovers |
| `f855269` | ROADMAP: T69 phase 0 results and the operator's rulings of 2026-11-17 |
| `9e95585` | ROADMAP: T69 says what is built on the branch, and the repeat pair |
| `52ef812` | T69 1a: a test that a recovery spends none of the proactive folds |
| `713ad15` | T69 1c: keep the first call when llama.cpp rejects the rest |
| `c52a0ba` | T69 1e: doctor asks the model for a two-step answer and says what came back |
| `66a824b` | T69 1c, 1e: two fixes from the independent check |
| `fb59e92` | T69 1c, 1e: the fix round planning ruled after the phase 1 report |
| `8087b90` | ROADMAP: T69 at the branch head, the eleventh overflow log, a 1c limit |
| `3938c8f` | T69 1d: a session says so when the server drops the tool definitions |
| `b7f0e2a` | T69 1d: collect the probe before a compaction request too |
| `390ce05` | T69 1d: /resume collects the probe when it may compact |
| `126e53b` | T69 1d: the session probe has one deadline of five seconds |
| `37fb025` | T69: a later compaction trigger at small windows, and no refold after one round trip |
| `8565ed9` | ROADMAP: T69 with 1d as built and the compaction rulings |
| `c05b64c` | T69: one more USAGE paragraph states the trigger as it now is |
| `dcf7314` | ROADMAP: the kept-tail cut is ruled in scope, its rule is not |
| `022c2fa` | ROADMAP: the kept-tail cut is measured and not taken |
| `1825ccc` | T69: docs say what the release does and what the re-measure found |
| `413171e` | CHANGELOG: the unreleased T69 entry |
| `eb0405e` | ROADMAP: T69 phase 2 as measured, version 0.40.0 |
| `d383c06` | T69: docs and comment say what the probe timing measured |
| `8a600e6` | v0.40.0 |

The phase gate ran at `d383c06`, the last branch commit, before the
fast-forward: check.sh's two paths, 3,068 tests passed and 0 failed,
`rc=0` (the phase report's `check-d383c06.log`). The phase report and
its addendum are `~/laptop-t69-p2b-2026-11-18-report.md`.

### Sizes

Raw byte counts, read from the staged files and matched byte for byte
against the public downloads:

| asset | bytes | MB | v0.39.0 | change | under 10,000,000 |
| --- | --- | --- | --- | --- | --- |
| i686 | 8,385,332 | 8.39 | 8,368,620 | +16,712 | 1,614,668 |
| x86_64 | 9,950,576 | 9.95 | 9,938,344 | +12,232 | 49,424 |
| aarch64 | 8,043,088 | 8.04 | 8,026,568 | +16,520 | 1,956,912 |
| armv7 | 7,771,120 | 7.77 | 7,746,360 | +24,760 | 2,228,880 |

Divided by 1,000,000 and rounded to two decimals, README:37-38 reads
**8.39 MB** on i686 (was 8.37) and **9.95 MB** on x86_64 (was 9.94).
The i686 binary is **1,614,668 bytes** under the 10,000,000 STOP
(16.15%), down from 1,631,380 at v0.39.0.

Watch item: the x86_64 binary is **49,424 bytes** under 10,000,000. The
STOP applies to i686, and README promises "under 10 MB" on 32-bit only,
so nothing breaks at that line, but README's size sentence would read
10.00 MB on x86_64 well before it. This release added 12,232 bytes
there, a quarter of the margin. The next cut reads this margin before
the bump.

### The cut

The bump `8a600e6` (parent `d383c06`, message `v0.40.0`, a body naming
the files and that the sizes come from this cut's build, and the
session trailer lines) has 7 files, 20 insertions and 20 deletions. Its
edited lines:

- `Cargo.toml` 3, `Cargo.lock` 1475 (the temur entry only),
  `scripts/install.sh` 10.
- `CHANGELOG.md` 5: `## Unreleased` becomes `## v0.40.0 - 2026-11-18`,
  and nothing else in the file changes. The date is the push date in
  UTC (Publication).
- `README.md`:
  - 37: the version and the i686 figure, 8.37 becoming 8.39.
  - 38: the x86_64 figure, 9.94 becoming 9.95.
  - 185: the install raw URL.
  - 196: the install blob URL.
  - 208: the release-download URL and asset name.
  - 209: the SHA256SUMS URL.
  - 211: the asset name.
- `CLAUDE.md` 78, the scope line: `(v0.39.0, public since` becomes
  `(v0.40.0, public since`. The cut session asked the operator the
  v0.39.0 cut's question, (a) the version only, (b) the version and the
  milestone number, (c) no edit, in the cut session before the bump
  commit. The operator answered "(a) Version only"
  (`operator-choice-claude-md.log`, written at record time; see
  Corrections).
- `ROADMAP.md`, four places:
  - 1634-1635, the T69 opening: "T69 is the next milestone" becomes
    "T69 shipped in v0.40.0", and "the launch waits for it" becomes
    "the launch waited for it".
  - 1639-1640: "Phase 2 is measured (2026-11-18) and its docs are
    written on the branch. The release is not cut." becomes "Phase 2
    is measured (2026-11-18) and its docs are written. T69 shipped in
    v0.40.0 on 2026-11-18."
  - 1983, the closing line: "T69 is not shipped until the release is
    cut." becomes "T69 shipped in v0.40.0 on 2026-11-18."
  - 2396-2398, the launch line: "goes out on v0.39.0" becomes "goes out
    on v0.40.0", and the list ends "S6, the T68 prompt and the T69
    llama.cpp fixes." Reflowed; the three lines are 65, 63 and 69
    columns.

`scripts/bump_version.sh 0.40.0`, one run from the clean tree at
`d383c06` (`BUMP_EXIT=0`, `bump-*.log`), made the Cargo, install.sh and
README pin edits, README 37's version included. The README figures, the
CHANGELOG, CLAUDE.md and ROADMAP edits were made by hand. The figures
came from a prestage run (`SKIP_CHECK=1`, `STAGE_ROOT` in the archive,
`prestage-*.log`, `RC=0`) whose SHA256SUMS is byte-identical to the
gate's (`cmp`, at record time).

Sweeps before the bump commit (`sweep-*.log`):

- The post-bump grep (the kickoff's `0\.39\.0` outside CHANGELOG,
  RUNBOOK and ROADMAP) returns exactly the four `docs/OFFLINE.md`
  lines the kickoff named (399, 474, 478, 702), each "on v0.39.0"
  beside a measurement, which stay.
- The size sweep, with this file's own hits left out, returned 11 lines
  against 10 at `a42a490`. README:37-38 are at this cut's figures. The
  OFFLINE diagram line ("~8 MB") moved from 326 to 346. The new line is
  OFFLINE:51, "about 200 MB", which is memory in a model run, not
  temur's size.
- The staged bump (`scan-staged-bump-*.log`): the 5 leak patterns,
  generic key shapes, non-ASCII, U+2014, the banned adjective and user
  paths, all 0 over the 20 added lines and the message, each against a
  control that fired.

### Gates, and where their evidence lives

Logs are in the cut archive, `~/release-logs/v0.40.0-cut-2026-11-18/`,
by basename, each name carrying its UTC stamp. The cut report is
`~/relay-2026-11-18-v0.40.0-cut-report.md`.

`release.sh` ran once as the gate, at the committed `8a600e6` with a
clean tree (`release-*.log`, first line: head `8a600e6`, dirty lines 0,
`CARGO_BUILD_JOBS=4`, the command `scripts/release.sh` with neither
`SKIP_CHECK` nor `STAGE_ROOT` set). With ANSI codes stripped, the log
has 307 lines:

- 257 `== ALL CHECKS PASSED ==`: check.sh on both paths (gnu-debug at 8,
  musl-release at 185), with the bare busybox container steps at
  253-256. The 48 `test result` lines sum to 3,068 passed and 0 failed.
- 259, the one history hit: `ALLOWED (already public): 083eb334...`,
  the T53 P1 commit message, "accepted at the v0.34.0 cut".
- 260 `OK: leak grep clean (operator patterns + generic shapes, files +
  history)`.
- 262 `OK: install.sh + README match version 0.40.0 and all targets`.
- 264-267: all four rust-std targets "up to date".
- 283-286, the summary: "(native)" for i686 and x86_64, "(qemu)" for
  aarch64 and armv7.
- 288 `== RELEASE v0.40.0: 4/4 ARTIFACTS GATED ==`.
- 301 `RC=0`.

The only warning lines are podman's 38 linux/386 platform notices.
There are no compiler warnings and no rustc crash.

Memory, minimum `MemAvailable` per build from the 3-second sampler:
prestage 4,650 MiB (37 samples), the gate 6,184 MiB (220 samples, swap
at most 1 MiB). The phase gate at `d383c06` read 7,372 MiB.

- Container smoke (`container-smoke-*.log`): the staged i686 binary
  prints `temur 0.40.0` in the i386 container. `temur doctor
  --no-network` in a fresh container with no config FAILs on the
  missing config (exit 1). In a second container, `temur init` with
  every default and then doctor read 7 pass, 0 warn, 0 fail, exit 0.
  Offline only.
- Installer test (`installer-*.log`): port 8765, with no listener
  before or after; `python3 -m http.server` on 127.0.0.1 from the
  stage; `scripts/install.sh` under `env -i` with `TEMUR_BASE_URL` into
  a fresh HOME, once on x86_64 and once under `setarch i686` (`uname -m`
  reads `i686`). Each printed "checksum verified.", exited 0 and
  installed a binary that prints `temur 0.40.0`, with the sha256 of the
  staged asset for that arch.
- Range scan (`scan-range-bump-*.log`), over `a42a490..8a600e6`: 27
  messages (380 lines), 3,530 added lines and the 8 new fixture files.
  - 5 active patterns, each 0 in messages, added lines and fixtures;
    each pattern's planted control fired.
  - Generic key shapes 0, also over the tracked files at the head.
  - Non-ASCII 0, U+2014 0, the banned adjective 0, user-path shapes 0,
    each against a live control that fired.
- The phase's independent check is in the phase report. This
  record's own check is in the cut report.

The independent gate on the same source is CI: run **44358764845** on
`8a600e6`, the only run the push started. `release-gate`
(134993996344) and `test` (134993997466) both succeeded on run_attempt
1, on GitHub-hosted ubuntu-24.04 runners, between 2026-11-18T17:26:52Z
and 18:07:04Z. The outcome is in `ci-bump-*.log`; the attempt, the
runners, the times and the run count were read from the API
(`api-capture-*.log`).

### Tag

Annotated tag `v0.40.0` at `8a600e6`, tag object
`b7fdebeafdde4461f8bf8bbd93a39232c9051591`, created at 18:07:36Z, after
CI's last update (18:07:05Z, `api-capture-*.log`). The message,
`temur v0.40.0 - llama.cpp model compatibility (T69)`, is one line of
51 bytes, ASCII, with a plain hyphen (`hold1-facts.log`).

The tag was pushed by its explicit ref, `git push origin
refs/tags/v0.40.0`, under `set -x` in a script(1) shell (`tag-*.log`).
`git ls-remote` shows the tag object and its peel to `8a600e6`. Read
back raw from the GitHub API with `gh api
repos/thekeoni1/Temur/git/tags/b7fdebea...` (`tag-readback-*.log`,
with the command in `api-capture-*.log`): tag `v0.40.0`,
object `8a600e6`, type commit, the message above. The remote carries
49 tags.

### Publication and live verification

The operator's word, "push 8a600e6", was typed in the cut session and
logged at 17:26:45Z on 2026-11-18 (`word1-*.log`), before 00:00Z, so
the CHANGELOG date held. No relay through planning was taken as the
word.

`git push origin main` ran under `set -x` in a script(1) shell
(`push-main-*.log`): `a42a490..8a600e6`, a fast-forward, and `git
ls-remote` reads `refs/heads/main` at `8a600e6`. Nothing else was
pushed. `t69-p1` stays local.

Release `https://github.com/thekeoni1/Temur/releases/tag/v0.40.0`,
release id 450368679:

- The title equals the tag message.
- It is not a draft, not a prerelease, and is marked latest.
- It was published at 2026-11-18T18:08:10Z, with five assets.
- The notes are the CHANGELOG's v0.40.0 section body
  (`release-notes-v0.40.0.md`, 40 lines, 2,584 bytes). The published
  body read from the raw API JSON with `python3 -I` is identical.

The sequence in `release-draft-*.log` and `publish-*.log`:

- The draft create (`--draft --verify-tag`) exited 0.
- The five uploads ran one per call, smallest first, each exiting 0.
- All five sizes matched the stage.
- Then `gh release edit --draft=false --latest`, and
  `releases/latest` reads `v0.40.0`.

| asset | sha256 |
| --- | --- |
| i686-unknown-linux-musl | `38ba7b97f93a5b43cf315f949832435f5425f305eeb781c87e42b54f2ca086ae` |
| x86_64-unknown-linux-musl | `c7c02367ba24b0b1fda72068433041670d4eb9e40d20d87b9896909e8a62494e` |
| aarch64-unknown-linux-musl | `49957b438d4334df464447968d5c2e0c1af7eb7bf4ff14dc35211c6d66ecf0a1` |
| armv7-unknown-linux-musleabihf | `ee5d1d31d4f9e8fdb6672525043231e595bfbe2207244a6c4debcbf65c895f72` |
| SHA256SUMS (428 bytes) | `f490cc6821d5226ea7b95b3ea34fe75e55004b8e10e3fe1c9ba22a90b884324a` |

Live verification, `live-verify-*.log`:

- All five assets downloaded with curl from the public URLs into a
  new directory in the archive. The downloaded SHA256SUMS is
  byte-identical to the staged one (`cmp`), and `sha256sum -c` passes
  4 of 4.
- The README:185 one-liner, verbatim, ran under `env -i` into a fresh
  HOME, once on x86_64 and once under `setarch i686` (`uname -m` reads
  `i686`). Each run printed "checksum verified.", exited 0 and
  installed a binary that prints `temur 0.40.0`. The installed sha256
  equals the published x86_64 and i686 asset respectively.
- The README:196 blob URL and the README:185 raw URL return 200
  (`urls-*.log`).

### What this release does NOT establish

Re-derived from the seven v0.40.0 CHANGELOG items and ROADMAP's phase 2
record:

- No model that failed before passes now. The overflow deaths went
  from 3 to 0, but pass counts did not move beyond noise, and every
  model but the control still passes 0 or 1 of 24.
- The Llamas still lose every tool call after the first in a rejected
  response. 1c keeps the first whole call; no task with a kept call
  passed. A response cut this way reports no usage, so session token
  totals undercount on those models (14 and 21 of 24 tasks short in
  phase 2).
- Templates that drop the tool definitions still cannot call tools.
  1d only says so in the session; the three group B models still pass
  0 of 24.
- Every figure is one run per model, a day and a half after the
  v0.39.0 row it is compared with.
- Every T69 measurement but the dogfood's Llama-3.2-3B row ran with
  `--cache-ram 0` and mmap off, flags that `docs/OFFLINE.md` does not
  tell a reader to use and `scripts/serve.sh` does not pass. With the
  default prompt cache, whether the session probe warms the first turn
  is not measured.
- Not measured: what doctor prints when the 256-token cap cuts a
  response (the cap was not reached in phase 2); what the no-usage gap
  does to the compaction check.
- No dogfood of the PUBLISHED v0.40.0 asset has run yet, and there is
  no desktop soak: the desktop is down.
- ARM remains verified at build level only (qemu on this cut); no
  hardware smoke.
- Recorded and not built: the repeated fetch seen in the first pair's
  one remaining death (the model fetched the same 3616-char result
  again after each recovery), and the kept-tail cut, measured and
  dropped under the operator's rule.
- The launch announcement is still to go out, and the playground is
  not refreshed to v0.40.0.

### Corrections

- The operator's CLAUDE.md answer was given in the cut session through
  a question dialog and not written to a log at the time. Wrong
  assumption: that the session transcript was enough of a record. It
  was written to `operator-choice-claude-md.log` while this record was
  drafted.
- The first draft of this record cited the CI attempt, runners and
  times to `ci-bump-*.log` and the tag read-back's source to
  `tag-readback-*.log`; neither log holds them. Wrong assumption: that
  a value read live during the cut was in the log beside it. The
  independent check caught it, and the values were captured in
  `api-capture-*.log`. Every count in this record is taken from text
  with ANSI codes stripped.
- `temur doctor --no-network` in a fresh container FAILs on the missing
  config, which the kickoff's "runs there" did not anticipate. An
  `init` with every default, then doctor, was added in a second
  container, where doctor reads 7 pass, 0 warn, 0 fail.

## Default model change to Qwen3.5-4B (recorded 2026-11-22)

2026-11-22. **The local default moves from Qwen3-4B-Instruct-2507 to
Qwen3.5-4B Q4_K_M, served with reasoning off.** Not a release: the
change sits on a local branch until a cut ships it. `temur init`'s
local template now offers `qwen3.5-4b`, its offline shortlist leads
with Qwen3.5-4B, and `scripts/serve.sh` passes `--reasoning off` by
default through a new `REASONING` knob (`off`, `on`, `server`). The
hosted defaults and temur's own thinking default do not change.

Model file: `Qwen3.5-4B-Q4_K_M.gguf` from `unsloth/Qwen3.5-4B-GGUF`,
2,740,937,888 bytes, sha256
`00fe7986ff5f6b463e62455821146049db6f9313603938a70800d1fb69ef11a4`.

### Measurements, before the source change

All on the published v0.40.0 i686 musl binary, sha256 prefix
`38ba7b97f93a5b43`, llama.cpp `server-cuda-b10438` with GPU offload
and `--reasoning off`, ctx 8192. The old default's published eval rows
ran on the non-CUDA server builds (`server-b10438` and `server-b10068`),
so the two are not the same conditions.

- Nine-task eval, `scripts/weak_model_eval.sh` with the T32 P3 row's
  settings (compact profile, `EVAL_MAX_TOKENS` 3072, `--network none`
  pod), `EVAL_RUNS=2`: **9/9 and 9/9**, no failing task. Task 10
  (resume-feedback) PASS both runs; task 11 (memo-docx) PASS both;
  task 12 (summary-pdf) FAIL both, no `summary.pdf` written; task 13
  (pdf-section) FAIL both, the section never quoted. The server
  container was given the GPU device and driver libraries, which the
  committed script does not do; nothing else in the script changed.
  Tasks 10 to 13 were judged by a tools test binary built from a
  later local branch whose changes touch no read or document parser.
  Both runs took about 10 minutes together. The old default's rows:
  9/9 and 9/9 on 2026-08-15 (T32 P3).
- An unpublished suite of 8 short tasks, 3 runs each: 22 of 24. The
  old default scored 24 and 24 on it on 2026-11-20.
- A harder unpublished 8-task suite, 3 runs each: 21 and 21 of 24. The
  old default spans 10 to 14 of 24 over nine runs on it.
- Reasoning text: none in any of the 24 short-suite runs or the 26 eval
  transcripts, and no server log line naming thinking or reasoning.
- GPU memory after the model loaded: 3,431 MiB.

`config::looks_like_reasoning_model` returns false for both
`qwen3.5-4b` and `Qwen3.5-4B-Q4_K_M.gguf`, so `temur init` writes
`max_tokens` 4096 for it; the server, not temur, turns its thinking off.

`temur doctor` gains no reasoning check: the server's `/props` carries
no field that says whether reasoning is on. Across four saved `/props`
reads (Granite 4.2 8B with thinking on and with it off, Qwen3.5-4B off
by the kwarg and off by the flag), the only field that differs is the
random `media_marker`; `reasoning_format` is `none` and
`reasoning_in_content` false in all four, and `chat_template_caps`
match per model.

Logs: `default-model-p8-2026-11-22`.

## v0.41.0 ship record

2026-11-25. **Qwen3.5-4B as the local default, and the cold-CPU
first-turn fix, shipped at tag `v0.41.0`.** A MINOR release: part 1 of
the milestone T70, plus one fix found during the cut. The range is
`95fd4de..718caf7`, 8 commits: the 5 of the `default-qwen35-p8`
branch, the fix `fa96e11`, its docs `c8ff863`, and the bump `718caf7`.
Main was fast-forwarded to them and they were pushed together with the
tag. The branch itself was not pushed. 15 files changed, 354
insertions and 119 deletions.

- **The cut ran on the desktop.**
- **The scope grew during the cut.** The step-4 eval found that the
  first turn on a cold CPU-only llama.cpp server timed out, with both
  the old and the new default model, because of the session probe that
  v0.40.0 introduced. The operator ruled it fixed in this release (2026-11-25).

The CHANGELOG's three v0.41.0 items ship as written in `718caf7`:

- The default local model is Qwen3.5-4B (Q4_K_M), replacing
  Qwen3-4B-Instruct-2507, in `temur init`'s local template and its
  offline shortlist.
- `scripts/serve.sh` starts the server with `--reasoning off` by
  default, with a `REASONING` knob (`off`, `on`, `server`).
- The first turn on a cold CPU-only server no longer times out. The
  session's start-up tools-drop check now sends one small tool
  definition (`echo_text`, one string parameter) instead of the whole
  tool list. `temur doctor` still sends the whole list.

### The first-turn timeout, as measured (2026-11-25)

All on CPU, one model server at a time, llama.cpp `server-b10438`,
task 1's prompt in a fresh HOME against a freshly started server.

- Step 4: the eval's task 1 failed with "timed out waiting for send
  body from the server", the 60-second response-head bound. A cold
  first request pair on each model failed the same way, at 66.34 s
  (Qwen3.5-4B) and 66.38 s (Qwen3-4B-Instruct-2507).
- Phase R, R1: the v0.39.0 release binary, which has no session probe,
  passed on both models. Its cold first turn prefilled for 129.8 s
  (3287 tokens, Qwen3-4B-Instruct-2507) and 144.3 s (3421 tokens,
  Qwen3.5-4B). A first turn over 60 seconds does not fail by itself.
- R2: the v0.41.0 candidate with the probe switched off in a scratch
  build also passed on both models (132.3 s / 3289 tokens and 146.8 s /
  3423 tokens).
- R3, with server verbose logging: the probe's request with tools was
  3247 tokens. The server decodes it in 2048-token batches. While one
  batch decodes, it declines every queued task, cancels included. That
  first batch took 84.6 s. temur cancelled the probe at its 5-second
  deadline, and the chat request had been posted just before that, but
  the server handled neither until the batch ended, after temur's 60-second bound had fired.
- F2.1, with the fix: both models passed. The probe's request with
  tools was 270 tokens (Qwen3.5-4B) and 146 tokens
  (Qwen3-4B-Instruct-2507). The chat request waited 5.76 s and 0.32 s
  before it started, then prefilled 3421 and 3289 tokens.
- F2.2, detection still works: against a server with a chat template
  that drops tool definitions, the session warned once. Both probe
  requests were done 0.84 s after the first began (server log), both
  rendered at 9 prompt tokens. Without that template, there was no warning.
  `temur doctor` against the dropping server gave the same tools-drop
  lines as v0.39.0.

### Eval

The nine-task eval, Qwen3.5-4B at a window of 8192, served with
`--reasoning off`, on CPU, one run each:

- Step 4, before the fix: **8/9**. Task 1 failed on the timeout above.
- F2.3, with the fix: **9/9**. No task 1-9 ended on a provider timeout.
  Of the four ungated tasks 10-13, task 13 failed on a context overflow
  at 8192 (recorded, not worked).

### Sizes

| asset | bytes | MB | v0.40.0 | change | under 10,000,000 |
| --- | --- | --- | --- | --- | --- |
| i686 | 8,388,268 | 8.39 | 8,385,332 | +2,936 | 1,611,732 |
| x86_64 | 9,959,336 | 9.96 | 9,950,576 | +8,760 | 40,664 |
| aarch64 | 8,045,576 | 8.05 | 8,043,088 | +2,488 | 1,954,424 |
| armv7 | 7,764,600 | 7.76 | 7,771,120 | -6,520 | 2,235,400 |

README:37-38 reads **8.39 MB** on i686 and **9.96 MB** on x86_64 (was
9.95). The x86_64 watch item from v0.40.0 stands: **40,664 bytes**
under 10,000,000.

### Gates, the step-7 STOP, and the amend

Logs are in `~/v0410-logs/`. The cut report is `~/v0410-report.md`.

- The bump commit `d5104ce` was gated with `release.sh` at a clean
  tree, which exited 0. check.sh ran on both paths, with 48 test-result
  lines summing to 3,069 passed and 0 failed. The leak grep was clean,
  4/4 artifacts were gated, and the installer test passed against a
  local server.
- The step-7 independent check found a wrong claim the bump put in the
  README. Lines 137-138, a dated record ("measured 2026-11-22 on the v0.40.0
  binary"), had been rewritten to say v0.41.0. That was a STOP. The
  amend, to README lines 136-138 only, restored "on the v0.40.0
  binary" and shortened the server description beside it. `d5104ce` became `718caf7` with the
  message unchanged.
- `release.sh` ran again at `718caf7` and exited 0. Its `SHA256SUMS` is
  byte-identical to gate 1's (sha256 `262e9d57...`).
- Finding for the queue: `scripts/bump_version.sh:37` is a blanket
  `sed -i "s/v$OLD/v$NEW/g" README.md`. It rewrites dated records along
  with the pins. The post-bump sweep greps only the old version, so it
  cannot see a record rewritten to the new one.

### Tag, publication and live verification

The operator's word, "great, push", was typed in the cut session.

- Annotated tag `v0.41.0` points at `718caf7`, tag object
  `a47890bffb99ed5e282ed5432717ad2dc1f89f22`. The message is
  `temur v0.41.0 - Qwen3.5-4B local default and the cold-CPU
  first-turn fix (T70)`.
- The final `release.sh` ran at the tag and exited 0. Its `SHA256SUMS`
  is byte-identical to the gate's.
- `git push origin main v0.41.0`: main `95fd4de..718caf7`, plus the new
  tag. The remote carries 50 tags. CI on `718caf7` completed with
  success at 05:02:08Z.
- The release was created with the command `release.sh` printed:
  `https://github.com/thekeoni1/Temur/releases/tag/v0.41.0`, release id
  458974392.
  - The title equals the tag message.
  - It is not a draft and not a prerelease, and it is marked latest.
  - It has five assets.
  - The notes are the CHANGELOG v0.41.0 section body (954 bytes). The
    raw API body is identical.
- The CHANGELOG and the tag are dated 2026-11-25, the local commit
  date, and the release was published 2026-11-26T04:55:49Z (UTC).
- The README one-liner, run into a fresh HOME, downloaded the x86_64
  asset, printed "checksum verified.", and the installed
  `temur --version` read `temur 0.41.0`. The fresh HOME was removed.
- `SHA256SUMS` downloaded from the release is byte-identical to the
  staged one.

| asset | sha256 |
| --- | --- |
| i686-unknown-linux-musl | `974b7b49193746b74074e2678e354aa8d68f8220f14aa4f7d6dd6c1ac295bb7f` |
| x86_64-unknown-linux-musl | `9ae9799242871a9e060bf716c242de03ada4151d51965c9b9fe58508ef37f33f` |
| aarch64-unknown-linux-musl | `d87fe6322b2de885b2b27c2d41f3742622cc83476da8b900392a941fa10778f9` |
| armv7-unknown-linux-musleabihf | `d61c23a216af3f7a7e5111a7f94591b1d781a13aca4d6a278be106a397a1e7ae` |
| SHA256SUMS (428 bytes) | `262e9d5783c2f52cadbf99aabc8e4dee62805c7290cae647b19661385e72bac1` |

### What this release does NOT establish

- Every eval figure is one run on CPU. The two scores differ by one
  task, and that task is the one the fix addresses.
- On a cold CPU server, the Qwen3.5-4B probe's 270-token request still
  runs past the 5-second deadline. That session hears nothing from the
  probe; the first turn still waits behind it (5.76 s in F2.1), but
  no longer past the 60-second bound.
- The task 13 context overflow at 8192 is recorded, not worked.
- No dogfood or soak of the published v0.41.0 asset has run yet. ARM
  is verified at build level only.
- T70 parts 2 and 3 ship nothing in this release.

## v0.42.0 ship record

2026-11-28. **The unattended nudge quotes the task, and 0 means the
default, shipped at tag `v0.42.0`.** A MINOR release: the milestone
T72, parts U1 and U2. The range is `b9090b7..2c9b1dc`, 5 commits: U2
`bbea76e`, U1 `bd51118`, its docs `553c575`, the ROADMAP entry
`b300a61`, and the bump `2c9b1dc`. Main was fast-forwarded to them and
they were pushed together with the tag. The branch itself was not
pushed. 13 files changed, 456 insertions and 26 deletions. The number
is v0.42.0 because no v0.42.0 had been released; branch names do not
set the number.

- **The cut ran on the desktop.**

The CHANGELOG's two v0.42.0 items ship as written in `2c9b1dc`:

- When the unattended nudge fires, it quotes the prompt of the turn it
  fires in (capped at 1500 bytes) and asks the model to check each
  thing that prompt asks for against what it produced, and to fix what
  does not match.
- read `limit: 0` and bash `timeout: 0` mean the default.

### Measurement

Qwen3.5-4B, reasoning off, with and without the new nudge, measured
before the cut. The rule was set before the runs: a gain of 4 or more
on the 12 targeted runs, and a loss of no more than 1 on the 24.

- On the two tasks where the failures were seen, 6 runs each: **2 of
  12** passed without the new nudge, **11 of 12** with it.
- On the full 24-run task set: **20 of 24** without it, **23 of 24**
  with it.
- The rule is met. The 0 fix is claimed by its tests, not measured.

### Eval

The nine-task eval on the staged i686 asset, Qwen3.5-4B at a window
of 8192, served with `--reasoning off`, on CPU, one run: **9/9**. Of
the four ungated tasks 10-13, task 13 failed on a context overflow at
8192, as in v0.41.0 (recorded, not worked).

Finding for the queue: `scripts/weak_model_eval.sh` mounts the
directory of `MUSL_BIN` and runs a file named `temur` from it, and
looks for the read-back test binary in `deps/` beside it. The staged
asset has a versioned name and no `deps/`, so the first two attempts
ran no task against the model. The run that counts used a
byte-identical copy of the staged asset named `temur`, with
`READBACK_BIN` set to the test binary from the gate build. The
preflight checks neither the name nor the layout.

### Sizes

| asset | bytes | MB | v0.41.0 | change | under 10,000,000 |
| --- | --- | --- | --- | --- | --- |
| i686 | 8,389,036 | 8.39 | 8,388,268 | +768 | 1,610,964 |
| x86_64 | 9,959,784 | 9.96 | 9,959,336 | +448 | 40,216 |
| aarch64 | 8,045,640 | 8.05 | 8,045,576 | +64 | 1,954,360 |
| armv7 | 7,764,472 | 7.76 | 7,764,600 | -128 | 2,235,528 |

README:37-38 reads **8.39 MB** on i686 and **9.96 MB** on x86_64,
unchanged. The x86_64 watch item stands: **40,216 bytes** under
10,000,000.

### Gates

Logs are in `~/v043-logs/`. The cut report is `~/v043-report.md`.

- `scripts/bump_version.sh 0.42.0` changed the four pinning files. Its
  README hits were the five tag pins and the size sentence; no dated
  record was hit, so nothing was reverted. The `bump_version.sh:37`
  finding from v0.41.0 stands.
- `release.sh` at `2c9b1dc`, at a clean tree, exited 0. check.sh ran on
  both paths, with 48 test-result lines summing to 3,099 passed and 0
  failed. The leak grep was clean, 4/4 artifacts were gated, the
  metadata drift check matched all 4 profiles, and the installer test
  passed against a local server.
- The final `release.sh` at the tag exited 0. Its `SHA256SUMS` is
  byte-identical to the gate's (sha256 `f5e6b579...`).

### Tag, publication and live verification

The operator's word, "push", was typed in the cut session.

- Annotated tag `v0.42.0` points at `2c9b1dc`, tag object
  `c6fdb1a9e6306e5f9d3913ca171fba77c31a5f20`. The message is
  `temur v0.42.0 - the unattended nudge quotes the task (T72)`.
- `git push origin main v0.42.0`: main `b9090b7..2c9b1dc`, plus the new
  tag. The remote carries 51 tags. CI on `2c9b1dc` completed with
  success at 04:29:54Z.
- The release was created with the command `release.sh` printed:
  `https://github.com/thekeoni1/Temur/releases/tag/v0.42.0`, release id
  462067866.
  - The title equals the tag message.
  - It is not a draft and not a prerelease, and it is marked latest.
  - It has five assets.
  - The notes are the CHANGELOG v0.42.0 section body (858 bytes). The
    raw API body is identical.
- The CHANGELOG and the tag are dated 2026-11-28, the local commit
  date, and the release was published 2026-11-29T04:23:26Z (UTC).
- The README one-liner, run into a fresh HOME, downloaded the x86_64
  asset, printed "checksum verified.", and the installed
  `temur --version` read `temur 0.42.0`. The fresh HOME was removed.
- `SHA256SUMS` downloaded from the release is byte-identical to the
  staged one.

| asset | sha256 |
| --- | --- |
| i686-unknown-linux-musl | `5ff540ab89498c67a25670f80b24b987dec44f7bcb7a09b456fdc51101ca8458` |
| x86_64-unknown-linux-musl | `faca730a47d153bf4b657f847613d8c1b67c631876cd4a591f9e2225787474ef` |
| aarch64-unknown-linux-musl | `4819a797c2897b90a4c239f49f83d6312b6119123efe5c3db7f7cc915933c079` |
| armv7-unknown-linux-musleabihf | `376ab5b48cb2fb9d74d76504b89d4981846f0a4ea6126d37b5dd89661496d80a` |
| SHA256SUMS (428 bytes) | `f5e6b5796517c21fb74c30b7ffeaab6edd0505b59e2df9b2ad050566c269d6a8` |

### What this release does NOT establish

- The measurement is one model, Qwen3.5-4B. The eval figure is one run
  on CPU.
- The 0 fix is claimed by its tests, not measured.
- The task 13 context overflow at 8192 is recorded, not worked.
- No dogfood or soak of the published v0.42.0 asset has run yet. ARM
  is verified at build level only.

## v0.42.1 ship record

2026-11-29. **A bash workdir at "/" or above the project runs in the
project, shipped at tag `v0.42.1`.** A PATCH release: the milestone T73
alone. The range is `6451532..2de7517`, 2 commits: the fix `074eb91` and
the bump with its release text `2de7517`. Main was fast-forwarded to them
and they were pushed together with the tag. The branch itself was not
pushed. 10 files changed, 294 insertions and 18 deletions.

- **The cut ran on the desktop.**

The CHANGELOG's v0.42.1 item ships as written in `2de7517`:

- A bash `workdir` of "/" or of a directory above the project runs the
  command in the project directory, with one line saying so; a
  `workdir` that does not exist is refused before the approval prompt.

### Measurement

None. The fix is claimed by its tests, not measured; no GPU run was made
for it.

### Eval

The nine-task eval on the staged i686 asset, Qwen3.5-4B at a window
of 8192, served with `--reasoning off`, on CPU, one run: **9/9**. Of
the four ungated tasks 10-13, task 13 failed on a context overflow at
8192, as in v0.42.0 (recorded, not worked). Task 12 failed: the model
looped on a command for a tool that does not exist until the
repeated-call guard stopped it, and wrote no file. It passed at v0.42.0
and failed in both v0.41.0 runs. No transcript shows the new workdir
note or refusal, so the fix did not act in this eval.

The eval ran on a copy of the staged asset named `temur`, with the
read-back test binary from the gate build beside it in `deps/`, as the
v0.42.0 finding requires; the preflight was dry-run first.

### Sizes

| asset | bytes | MB | v0.42.0 | change | under 10,000,000 |
| --- | --- | --- | --- | --- | --- |
| i686 | 8,391,596 | 8.39 | 8,389,036 | +2,560 | 1,608,404 |
| x86_64 | 9,961,768 | 9.96 | 9,959,784 | +1,984 | 38,232 |
| aarch64 | 8,047,112 | 8.05 | 8,045,640 | +1,472 | 1,952,888 |
| armv7 | 7,766,392 | 7.77 | 7,764,472 | +1,920 | 2,233,608 |

README:37-38 reads **8.39 MB** on i686 and **9.96 MB** on x86_64,
unchanged. The x86_64 watch item stands: **38,232 bytes** under
10,000,000.

### Gates

Logs are in `~/v0421-logs/`. The cut report is `~/v0421-report.md`.

- `scripts/bump_version.sh 0.42.1` changed the four pinning files. Its
  README hits were the five tag pins and the size sentence; no dated
  record was hit, so nothing was reverted. The sizes were measured
  before the commit and the size sentence holds. The
  `bump_version.sh:37` finding stands.
- `release.sh` at `2de7517`, at a clean tree, exited 0. check.sh ran on
  both paths, with 48 test-result lines summing to 3,112 passed and 0
  failed. The leak grep was clean, 4/4 artifacts were gated, the
  metadata drift check matched all 4 profiles, and the installer test
  passed against a local server. That server was left running after
  the test and was stopped later the same day; the stop is logged.
- The final `release.sh` at the tag exited 0. Its `SHA256SUMS` is
  byte-identical to the gate's (sha256 `2efc433f...`).

### Tag, publication and live verification

The operator's word, "go", was typed in the cut session.

- Annotated tag `v0.42.1` points at `2de7517`, tag object
  `e879f0eb46662c5144069a18be4e1c07a0acf59b`. The message is
  `temur v0.42.1 - bash workdir at "/" or above the project runs in the project`.
- `git push origin main v0.42.1`: main `6451532..2de7517`, plus the new
  tag. The remote carries 52 tags. CI on `2de7517` completed with
  success at 00:14:24Z.
- The release was created with the command `release.sh` printed, except
  for the title: the printed `--title` puts the tag message's own
  quotes inside double quotes, which the shell drops, so the title was
  passed as the tag message read back from the tag:
  `https://github.com/thekeoni1/Temur/releases/tag/v0.42.1`, release id
  462768706.
  - The title equals the tag message, quotes included.
  - It is not a draft and not a prerelease, and it is the latest
    release (the API's releases/latest).
  - It has five assets.
  - The notes are the CHANGELOG v0.42.1 section body (378 bytes). The
    raw API body is identical.
- The CHANGELOG and the tag are dated 2026-11-29, the local commit
  date, and the release was published 2026-11-30T00:08:46Z (UTC).
- The README one-liner, run into a fresh HOME, downloaded the x86_64
  asset, printed "checksum verified.", and the installed
  `temur --version` read `temur 0.42.1`. The fresh HOME was removed.
- `SHA256SUMS` downloaded from the release is byte-identical to the
  staged one.

| asset | sha256 |
| --- | --- |
| i686-unknown-linux-musl | `83e552fede882a49dc213882ef0c8e5cab80c1e012ac9cb333f128cf251e8ab6` |
| x86_64-unknown-linux-musl | `2922048a7dda61d2e465e717eef80ee3b0b0ca386f065e1391fe3717acedcb23` |
| aarch64-unknown-linux-musl | `02e0aa91c24f0d1fed33ae81ff35e4dba0077adc02b06f2460a022299ce3baf8` |
| armv7-unknown-linux-musleabihf | `eed822bd156e783ad47635501dd156d9719f68240b74ad9fbc572e37d6cd0df1` |
| SHA256SUMS (428 bytes) | `2efc433fe802bed088fc442457c61d2f386c85ca8873e0e59e1a384c1b48d79a` |

### What this release does NOT establish

- The fix is claimed by its tests, not measured on any model.
- The eval figure is one run on CPU, and the fix did not act in it.
- A workdir that names a file, or a path under a file, is not refused;
  it reaches the spawn and fails there, as before. The refusal message
  says "does not exist or is not a directory"; only the first half
  applies.
- The task 13 context overflow at 8192 is recorded, not worked.
- No dogfood or soak of the published v0.42.1 asset has run yet. ARM
  is verified at build level only.

## v0.43.0 ship record

2026-11-30. **Requests that do not fit the context window are folded
first, shipped at tag `v0.43.0`.** A MINOR release: the milestone T74
alone. The range is `7f20edc..33a0868`, 6 commits: the overflow work
`3f28b55` (fold again after an overflow, re-examine a rejected retry)
and `1add751` (its byte-identity test in the container suites), the
merge `2ea8b18`, the pre-send size check and folding with
`auto_compact` off `95973a8`, the pre-send fold bound `89e0a23`, and
the bump with its release text `33a0868`. Main was fast-forwarded to
them and they were pushed together with the tag. The branches
themselves were not pushed. 16 files changed, 1879 insertions and 97
deletions.

- **The cut ran on the desktop.**

The CHANGELOG's v0.43.0 items ship as written in `33a0868`:

- Before each request, temur estimates its size against the window and,
  at the window, folds the turn once or halves the largest tool result,
  at most four steps per request and three folds per turn, on a bound of
  its own.
- With `auto_compact` off (the REPL and TUI default), a request that
  does not fit folds the turn as one-shot runs do.
- A rejected retry is re-examined up to three more times; with
  `auto_compact` on, a turn rejected once may fold again at the
  advisory threshold up to three more times.

### Measurement

Against v0.42.1 on the same day, with the same setup: no regression on
the core tier. No score improvement is claimed.

### Eval

The nine-task eval on the staged i686 asset, Qwen3.5-4B at a window
of 8192, served with `--reasoning off`, on CPU, one run: **9/9**, in
51m21s. Of the four ungated tasks 10-13, task 13 passed in 374 s, with
no pre-send fold and no overflow; it failed on a context overflow at
v0.42.0 and v0.42.1. One run, so this is recorded, not claimed as a
fix. Task 12 timed out at 1200 s: the model searched for a way to make
a PDF, one pre-send fold fired and the server rejected nothing; it
failed at v0.42.1 and in both v0.41.0 runs too.

The eval ran on a copy of the staged asset named `temur`, with the
read-back test binary from the gate build beside it in `deps/`; the
preflight was dry-run first. `scripts/serve.sh stop` stopped the
server; no SIGKILL fallback was needed.

### Sizes

| asset | bytes | MB | v0.42.1 | change | under 10,000,000 |
| --- | --- | --- | --- | --- | --- |
| i686 | 8,399,340 | 8.40 | 8,391,596 | +7,744 | 1,600,660 |
| x86_64 | 9,971,272 | 9.97 | 9,961,768 | +9,504 | 28,728 |
| aarch64 | 8,053,416 | 8.05 | 8,047,112 | +6,304 | 1,946,584 |
| armv7 | 7,773,480 | 7.77 | 7,766,392 | +7,088 | 2,226,520 |

README:37-38 now reads **8.40 MB** on i686 and **9.97 MB** on x86_64,
measured on a release build of the bump tree before the commit and
equal to the gated assets. The x86_64 watch item stands: **28,728
bytes** under 10,000,000.

### Gates

Logs are in `~/v045-logs/C/` and `~/v045-logs/P/`. The cut report is
`~/v045-fix-report.md`.

- `scripts/bump_version.sh 0.43.0` changed the four pinning files. Its
  README hits were the five tag pins and the size sentence; no dated
  record was hit, so nothing was reverted. The `bump_version.sh:37`
  finding stands.
- `release.sh` at `33a0868`, at a clean tree, exited 0. check.sh ran on
  both paths, with 51 test-result lines summing to 3,176 passed and 0
  failed. The leak grep was clean, 4/4 artifacts were gated, the
  metadata drift check matched all 4 profiles, and the installer test
  passed against a local server, which was stopped after the test.
- The final `release.sh` at the tag exited 0. Its `SHA256SUMS` is
  byte-identical to the gate's (sha256 `d8972f67...`).

### Tag, publication and live verification

The operator's word, "push", was typed in the cut session.

- Annotated tag `v0.43.0` points at `33a0868`, tag object
  `4a9b6682e32bb74e57a63b344da0911ebe5097cb`. The message is
  `temur v0.43.0 - requests that do not fit the context window are folded first`.
- `git push origin main v0.43.0`: main `7f20edc..33a0868`, plus the new
  tag. The remote carries 53 tags. CI on `33a0868` was in progress at
  verification.
- The release was created with the command `release.sh` printed; the
  title, read back from the tag, has no inner quotes:
  `https://github.com/thekeoni1/Temur/releases/tag/v0.43.0`, release id
  463734130.
  - The title equals the tag message.
  - It is not a draft and not a prerelease, and it is the latest
    release (the API's releases/latest).
  - It has five assets.
  - The notes are the CHANGELOG v0.43.0 section body (1225 bytes). The
    raw API body is identical.
- The CHANGELOG and the tag are dated 2026-11-30, and the release was
  published 2026-11-30T17:50:00Z (UTC).
- The README one-liner, run into a fresh HOME, downloaded the x86_64
  asset, printed "checksum verified.", and the installed
  `temur --version` read `temur 0.43.0`. The fresh HOME was removed.
- `SHA256SUMS` downloaded from the release is byte-identical to the
  staged one.

| asset | sha256 |
| --- | --- |
| i686-unknown-linux-musl | `4a5c40251ffe4c6fa7f95c5f32808cdd09e7f38f044aaab440a48ae90b7678c7` |
| x86_64-unknown-linux-musl | `a90399088df33502c9b979518d6b912c51b211a07446800567aa67df93ab0ef5` |
| aarch64-unknown-linux-musl | `c3d5f756e15c7525696e837f1784e212b57fd4ae129c2a329668b8b94ed96eb5` |
| armv7-unknown-linux-musleabihf | `2d8c109f3e5e4e15d5496843f5789b0e3f4331804330f944a41db2fe9a79a976` |
| SHA256SUMS (428 bytes) | `d8972f67acc0a816e080a8d7dce96ce64af594c91444b98bfb70053ad9e52752` |

### What this release does NOT establish

- No score improvement: the measurement shows no regression on the core
  tier, nothing more.
- The eval figure is one run on CPU. Task 13's pass is one run and is
  not claimed as a fix; slow CPU runs of that task remain an open
  finding.
- The size estimate's 1.5 tokens per character outside plain ASCII is
  fitted to the cases it was built from.
- No dogfood or soak of the published v0.43.0 asset has run yet. ARM
  is verified at build level only.

## v0.44.0 ship record

2026-11-30. **Large command output no longer crashes 32-bit builds,
shipped at tag `v0.44.0`.** A MINOR release: the milestone T75 alone.
The range is `0774760..6003e27`, 20 commits: bounded capture in bash
and read (`8b0fb18`, `0963ea3`, and their follow-ups `06927ac`,
`eb0a414`), the workdir, edit, converter-hint and read not-found
changes (`0f3b492`, `06295b7`, `959bd7f`, `a7abdbb`, `d633897`,
`876e9da`, `2c7576e`), eval and release script fixes (`168f09a`,
`6304627`, `66d7677`, `05b23cd`, `ac07be4`, `e71f544`, `3147df4`,
`1a070f5`), and the bump with its release text `6003e27`. Main was
fast-forwarded to them and they were pushed together with the tag. The
branch itself was not pushed. 22 files changed, 1154 insertions and
107 deletions.

- **The cut ran on the desktop.**

The CHANGELOG's v0.44.0 items ship as written in `6003e27`:

- On 32-bit builds a command whose output passed 1 GiB crashed temur;
  bash now reads each stream to the end, keeps its first and last
  4 MiB, and over 8 MiB shows the start and the end with one line
  giving the bytes left out. read holds at most 8,004 bytes of one line.
  Output up to 8 MiB, and what read shows, are unchanged.
- A bash `workdir` through a file is refused like a missing one; the
  bash description asks for a `workdir` inside the project.
- edit's not-found message names the line that differs only in ' versus
  "; the converter hint also fires after a failed lookup or install of a
  known converter; a read that is not found names a project file of the
  same name.
- Eval and release script fixes.

### Measurement

Against v0.43.0 on the same day, with the same setup: no regression on
the core tier. No score improvement is claimed, and no effect of the
converter hint is claimed.

### Eval

The nine-task eval on the staged i686 asset, Qwen3.5-4B at a window
of 8192, served with `--reasoning off`, on CPU, one run: **9/9**, in
39m55s. Of the four ungated tasks 10-13, task 13 passed in 260 s with
no pre-send fold and no overflow. Task 12 failed in 236 s, without a
timeout: the model wrote the PDF with `write`, and its text lacked a
token the task asks for. The converter hint did not fire.

The eval ran on a copy of the staged asset named `temur`, with the
read-back test binary from the gate build beside it in `deps/`; the
preflight was dry-run first. `scripts/serve.sh stop` stopped the
server gracefully before the eval and found it not running after.

### Sizes

| asset | bytes | MB | v0.43.0 | change | under 10,000,000 |
| --- | --- | --- | --- | --- | --- |
| i686 | 8,410,284 | 8.41 | 8,399,340 | +10,944 | 1,589,716 |
| x86_64 | 9,980,360 | 9.98 | 9,971,272 | +9,088 | 19,640 |
| aarch64 | 8,062,248 | 8.06 | 8,053,416 | +8,832 | 1,937,752 |
| armv7 | 7,782,328 | 7.78 | 7,773,480 | +8,848 | 2,217,672 |

README:37-38 now reads **8.41 MB** on i686 and **9.98 MB** on x86_64,
measured on a release build of the bump tree before the commit and
equal to the gated assets. The x86_64 watch item stands: **19,640
bytes** under 10,000,000.

### Gates

Logs are in `~/v046-logs/C/` and `~/v046-logs/P/`. The cut report is
`~/v046-report.md`.

- `scripts/bump_version.sh 0.44.0`, its first use since it was limited
  to pin lines, changed the four pinning files: Cargo.toml, the temur
  entry in Cargo.lock, install.sh, and the six README pin lines (five
  tag pins and the size sentence). Nothing else was touched and nothing
  was reverted.
- `release.sh` at `6003e27`, at a clean tree, exited 0. check.sh ran on
  both paths, with 51 test-result lines summing to 3,213 passed and 0
  failed. The leak grep was clean, 4/4 artifacts were gated, the
  metadata drift check matched all 4 profiles, and the installer test
  passed against a local server, which was stopped after the test.
- The final `release.sh` at the tag exited 0. Its `SHA256SUMS` is
  byte-identical to the gate's (sha256 `8f5f65dc...`).

### Tag, publication and live verification

The operator's word, "push", was typed in the cut session.

- Annotated tag `v0.44.0` points at `6003e27`, tag object
  `b365d92082f3f8868a35502ecfd5d189b0c3022f`. The message is
  `temur v0.44.0 - large command output no longer crashes 32-bit builds`.
- `git push origin main v0.44.0`: main `0774760..6003e27`, plus the new
  tag. The remote carries 54 tags. CI on `6003e27` was in progress at
  verification.
- The release was created with the command `release.sh` printed, whose
  title, read back from the tag, was printed single-quoted:
  `https://github.com/thekeoni1/Temur/releases/tag/v0.44.0`, release id
  464214308.
  - The title equals the tag message.
  - It is not a draft and not a prerelease, and it is the latest
    release (the API's releases/latest).
  - It has five assets.
  - The notes are the CHANGELOG v0.44.0 section body (1798 bytes). The
    raw API body is identical.
- The CHANGELOG and the tag are dated 2026-11-30, and the release was
  published 2026-12-01T02:50:24Z (UTC).
- The README one-liner, run into a fresh HOME, downloaded the x86_64
  asset, printed "checksum verified.", and the installed
  `temur --version` read `temur 0.44.0`. The fresh HOME was removed.
- `SHA256SUMS` downloaded from the release is byte-identical to the
  staged one.

| asset | sha256 |
| --- | --- |
| i686-unknown-linux-musl | `8788f14fb47879d5bac09b766e82a18c0c3b28fdc3bded951783fd7f3cd17ab0` |
| x86_64-unknown-linux-musl | `3e366995f9925a89b540a77518e7b75da137f14a08cbf0183e520c0b96393559` |
| aarch64-unknown-linux-musl | `edbfa4f25bbbabe67192a08e54cd1ecd876b3feeb9a8d2d7c63570a24067d848` |
| armv7-unknown-linux-musleabihf | `b80c82b4f876a74828ca1cc66c3c65426c10f127e0de4f4f7d3cc6a1c2248699` |
| SHA256SUMS (428 bytes) | `8f5f65dc0e85eee3ced33355a7955ee985ea7558296d71de87bb77c33c27240e` |

### What this release does NOT establish

- No score improvement: the measurement shows no regression on the core
  tier, nothing more. The converter hint's effect is not established.
- The eval figure is one run on CPU.
- grep and edit still read a whole file with no size bound; both are
  queued.
- No dogfood or soak of the published v0.44.0 asset has run yet. ARM
  is verified at build level only.

## v0.45.0 ship record

2026-12-01. **edit changes an .xlsx in place, shipped at tag
`v0.45.0`.** A MINOR release: the milestone T76 alone. The range is
`3516a4f..11b6ad2`, 8 commits: the in-place edit (`00b4c84`), the
write and spreadsheet descriptions (`74d7930`), formula cells left as
they are (`dbe1ca1`), the first write or spreadsheet call over an
existing .xlsx refused once (`7bd5f30`), the merge of main into the
branch (`1dc63c8`), emend from crates.io (`bfdfbe4`), u64 counts in the
.xlsx edit (`7fbec5a`), and the bump with its release text `11b6ad2`.
Main was fast-forwarded to them and they were pushed together with the
tag. The branch itself was not pushed. 23 files changed, 1462
insertions and 87 deletions.

- **New dependency:** the `emend` crate 0.1.2 (MIT OR Apache-2.0), from
  crates.io, pinned `=0.1.2` with default features off. The downloaded
  .crate's sha256 matched the registry's checksum
  (`aad8fe0f17354df07cd1080127abb636d51a11708db476c139bfa4462bada41a`),
  and its src and template directories (`diff -r`) and its
  Cargo.toml.orig (`diff`) matched the reviewed export, rc 0 each.

The CHANGELOG's v0.45.0 items ship as written in `11b6ad2`:

- edit changes an existing `.xlsx` in place, cell by cell, and writes
  only the cells whose values changed; the rest of the workbook is
  kept. A changed formula cell is left as it is and named in the
  result. Shape changes, formula-only changes, date cells and text that
  does not read as CSV are refused with nothing written; an `.xlsm` is
  refused with its own sentence.
- The first write or spreadsheet call over an existing `.xlsx` in a
  session is refused once and points at edit; calling again replaces
  the workbook as before.
- The write and spreadsheet descriptions say an existing `.xlsx` is
  changed with edit.
- New dependency: `emend` 0.1.2.

### Measurement

Against v0.44.0 on the same day, with the same setup: no regression on
the core tier. No score improvement is claimed.

### Eval

The nine-task CPU smoke eval on the staged i686 asset, one run:
**9/9**, in 48m08s.

The eval ran on a copy of the staged asset named `temur`, with the
read-back test binary from the gate build beside it in `deps/`; the
preflight was dry-run first. `scripts/serve.sh stop` stopped the
server gracefully before the eval and found it not running after.

### Sizes

| asset | bytes | MB | v0.44.0 | change | against 10,000,000 |
| --- | --- | --- | --- | --- | --- |
| i686 | 8,965,740 | 8.97 | 8,410,284 | +555,456 | 1,034,260 under |
| x86_64 | 10,576,424 | 10.58 | 9,980,360 | +596,064 | 576,424 over |
| aarch64 | 8,567,688 | 8.57 | 8,062,248 | +505,440 | 1,432,312 under |
| armv7 | 8,310,008 | 8.31 | 7,782,328 | +527,680 | 1,689,992 under |

The README now gives exact sizes: 8,965,740 bytes on i686 and
10,576,424 bytes on x86_64, measured on a release build of the bump
tree and equal to the gated assets. The "under 10 MB on 32-bit" line
stands, since i686 is under 10,000,000. The x86_64 asset is now over
10 MB, and nothing in the README says otherwise. docs/OFFLINE.md says
~9 MB.

### Gates

Logs are in `~/v047-logs/C/` and `~/v047-logs/P/`. The cut report is
`~/v047-report.md`.

- `scripts/bump_version.sh 0.45.0` changed the four pinning files:
  Cargo.toml, the temur entry in Cargo.lock, install.sh, and the six
  README pin lines. Nothing was reverted.
- `release.sh` at `11b6ad2`, at a clean tree, exited 0. check.sh ran on
  both paths, with 51 test-result lines summing to 3,252 passed and 0
  failed. The leak grep was clean, 4/4 artifacts were gated, the
  metadata drift check matched all 4 profiles, and the installer test
  passed against a local server, which was stopped after the test.
- The final `release.sh` at the tag exited 0, again 3,252 passed and 0
  failed. Its `SHA256SUMS` is byte-identical to the gate's (sha256
  `0dea95b5...`).
- clippy and rustfmt are not installed on this toolchain and were not
  run; neither script runs them.

### Tag, publication and live verification

The operator's word, "push", was typed in the cut session.

- Annotated tag `v0.45.0` points at `11b6ad2`, tag object
  `b7433b99ebd4cbb8c2d5c9dd46c46e6f98a4c9c2`. The message is
  `temur v0.45.0 - edit changes .xlsx cells in place`.
- `git push origin main v0.45.0`: main `3516a4f..11b6ad2`, plus the new
  tag. The remote carries 55 tags. CI on `11b6ad2` was in progress at
  verification.
- The release was created with the command `release.sh` printed, whose
  title was read back from the tag:
  `https://github.com/thekeoni1/Temur/releases/tag/v0.45.0`, release id
  465429933.
  - The title equals the tag message.
  - It is not a draft and not a prerelease, and it is the latest
    release (the API's releases/latest).
  - It has five assets.
  - The notes are the CHANGELOG v0.45.0 section body (1374 bytes).
- The CHANGELOG and the tag are dated 2026-12-01, and the release was
  published 2026-12-01T21:01:20Z (UTC).
- The README one-liner, run into a fresh HOME, downloaded the x86_64
  asset, printed "checksum verified.", and the installed
  `temur --version` read `temur 0.45.0`. The fresh HOME was removed.
- `SHA256SUMS` downloaded from the release is byte-identical to the
  staged one.

| asset | sha256 |
| --- | --- |
| i686-unknown-linux-musl | `5319090a140269c643db7abdf2ad382471335c43726bdef0333cd13a6b00ba6f` |
| x86_64-unknown-linux-musl | `68c108728a381ca154de50f9b9ff37cf2e9b532f4083666b456154048c09a173` |
| aarch64-unknown-linux-musl | `d0e5583ed8c33fabbc0498016a01456ccba02463185b0e3ba099272a12fce194` |
| armv7-unknown-linux-musleabihf | `29565848b7da14829646697a2674d8fb627a890e121ec4435b879cf0fd0ee871` |
| SHA256SUMS (428 bytes) | `0dea95b5525daa0ce027ea252f680d3f6258fb8bf452fe470158bbdf2c89df34` |

### What this release does NOT establish

- No score improvement: the measurement shows no regression on the core
  tier, nothing more.
- The eval figure is one run on CPU.
- Five findings from the review are queued (ROADMAP T76): a boolean
  cell given "1", the USAGE .xlsm sentence, the temp-file cleanup, the
  non-atomic write through a hard link, and the edit view bound on
  32-bit.
- grep and edit still read a whole file with no size bound; both stay
  queued.
- No dogfood or soak of the published v0.45.0 asset has run yet. ARM
  is verified at build level only.

## v0.45.1 ship record

2026-12-02. **Safer in-place .xlsx edits, shipped at tag `v0.45.1`.** A
PATCH release: the five follow-ups to v0.45.0 queued under ROADMAP T76,
and their tests. The range is `4731fee..913481a`, 3 commits: the edit
fixes and tests (`b27f808`), the docs (`42cc962`), and the bump with its
release text `913481a`. Main was fast-forwarded to them and they were
pushed together with the tag. The branch itself was not pushed. 10
files changed, 764 insertions and 117 deletions.

- **No dependency change:** `emend` stays pinned `=0.1.2`.

The CHANGELOG's v0.45.1 items ship as written in `913481a`:

- edit on an `.xlsx`: a boolean cell given anything but `true` or
  `false` now becomes text; before, a number such as `1` became a
  number.
- edit may now refuse a very large workbook that it accepted before,
  with "it is over the 64 MiB memory limit for an in-place edit". The
  limit counts the memory the edit's own view of the workbook needs,
  not only its text, so a crafted workbook is refused before that view
  is built. read and write are unchanged.
- edit keeps the owner and group of a workbook owned by another user
  or group by rewriting it in place, and now refuses such a workbook if
  the user cannot write to it, as a text edit does; before, it replaced
  the file and took ownership of it.
- edit never removes a temporary file it did not create, makes its
  temporary file readable by its owner only, and, if rewriting a
  hard-linked or other-owner workbook fails partway, keeps the complete
  edited workbook and names its path in the error.
- USAGE no longer says write replaces an `.xlsm` whole; write stores
  plain text under that name.

### Measurement

None. This release had no GPU measurement, and no score claim is made.

### Eval

The nine-task CPU smoke eval on the staged i686 asset, one run:
**9/9**, in 53m18s.

The eval ran on a copy of the staged asset named `temur`, with the
read-back test binary from the gate build beside it in `deps/`; the
preflight was dry-run first. `scripts/serve.sh stop` stopped the
server gracefully after the eval.

### Sizes

| asset | bytes | MB | v0.45.0 | change | against 10,000,000 |
| --- | --- | --- | --- | --- | --- |
| i686 | 8,972,876 | 8.97 | 8,965,740 | +7,136 | 1,027,124 under |
| x86_64 | 10,585,288 | 10.59 | 10,576,424 | +8,864 | 585,288 over |
| aarch64 | 8,574,048 | 8.57 | 8,567,688 | +6,360 | 1,425,952 under |
| armv7 | 8,317,656 | 8.32 | 8,310,008 | +7,648 | 1,682,344 under |

The README gives exact sizes: 8,972,876 bytes on i686 and 10,585,288
bytes on x86_64, equal to the gated assets. The "under 10 MB on 32-bit"
line stands.

### Gates

Logs are in `~/v048-logs/C/` and `~/v048-logs/P/`. The report is
`~/v048-report.md`.

- `scripts/bump_version.sh 0.45.1` changed the four pinning files:
  Cargo.toml, the temur entry in Cargo.lock, install.sh, and the six
  README pin lines. Nothing was reverted.
- `release.sh` at `913481a`, at a clean tree and in a pty, exited 0.
  check.sh ran on both paths, with 51 test-result lines summing to
  3,274 passed and 0 failed. The leak grep was clean and 4/4 artifacts
  were gated. The metadata drift check matched all 4 profiles, and the
  installer test passed against a local server, which was stopped after
  the test.
- The final `release.sh` at the tag exited 0, again 3,274 passed and 0
  failed. Its `SHA256SUMS` is byte-identical to the gate's (sha256
  `115d8282...`).

### Tag, publication and live verification

The operator's word, "push", was typed in the cut session.

- Annotated tag `v0.45.1` points at `913481a`, tag object
  `144c09f9e9aab2a546fa7bbe8927c9aeefa21dc8`. The message is
  `temur v0.45.1 - safer in-place .xlsx edits`.
- `git push origin main v0.45.1`: main `4731fee..913481a`, plus the new
  tag. The remote carries 56 tags. CI on `913481a` was in progress at
  verification.
- The release was created with the command `release.sh` printed, whose
  title was read back from the tag:
  `https://github.com/thekeoni1/Temur/releases/tag/v0.45.1`, release id
  466311964.
  - The title equals the tag message.
  - It is not a draft and not a prerelease, and it is the latest
    release (the API's releases/latest).
  - It has five assets.
  - The notes are the CHANGELOG v0.45.1 section body (1069 bytes).
- The CHANGELOG is dated 2026-12-01, the tag 2026-12-02, and the
  release was published 2026-12-02T13:00:11Z (UTC).
- The README one-liner, run into a fresh HOME, downloaded the x86_64
  asset, printed "checksum verified.", and the installed
  `temur --version` read `temur 0.45.1`. The fresh HOME was removed.
- `SHA256SUMS` downloaded from the release is byte-identical to the
  staged one.

| asset | sha256 |
| --- | --- |
| i686-unknown-linux-musl | `ad42f17c785ad7ab1c2ed8151503a1e57551f06b6320da34a98a707e22fab74c` |
| x86_64-unknown-linux-musl | `778da5b9d96f8084037f9d1155b574f8b1a6e94846c9f286850f41d4516dc559` |
| aarch64-unknown-linux-musl | `a71964031d03d03ed1019d2e9c50b5542bc1127d9f96c13a6983036febcc7c5b` |
| armv7-unknown-linux-musleabihf | `72d3d1dfd0a19c073a532d437d0261b591ae3ebbdfdb98041f81c26e22e4ce52` |
| SHA256SUMS (428 bytes) | `115d828232f99ceb9ea5cb23bae3580076e06601896892262ae426ba5a704b6d` |

### What this release does NOT establish

- No score claim: no measurement ran for this release.
- The eval figure is one run on CPU.
- The five T76 follow-ups are fixed. Still queued (ROADMAP T76): text
  edit truncates the file before it writes.
- grep and edit still read a whole file with no size bound; both stay
  queued.
- No dogfood or soak of the published v0.45.1 asset has run yet. ARM
  is verified at build level only.

## v0.45.2 ship record

2026-12-02. **Safe writes and size bounds, shipped at tag `v0.45.2`.** A
PATCH release: the text-write and size-bound items queued under ROADMAP
T76, T75 and T64, and their tests. The range is `349fe8c..845952a`, 5
commits: the edit, write, grep and .xls changes with their tests
(`0f331e7`), the test-message and compact-prompt tests (`2d2a355`), the
bump script warning (`9d142a2`), the docs (`c6a8f69`), and the bump with
its release text `845952a`. Main was fast-forwarded to them and they
were pushed together with the tag. The branch itself was not pushed. 17
files changed, 1265 insertions and 286 deletions.

- **No dependency change:** `emend` stays pinned `=0.1.2`; Cargo.lock
  changed only temur's own version.

The CHANGELOG's v0.45.2 items ship as written in `845952a`:

- edit and write no longer truncate a text file when a write fails.
  The new content goes to a temporary file beside the target and is
  renamed over it, so a failed write leaves the file as it was, and the
  error says the file is unchanged.
- A file with more than one hard link, another owner or group, or
  extended attributes or ACLs, and a writable file in a directory the
  user cannot write to, are rewritten in place from a complete temporary
  copy instead (kept in the system temp directory for an unwritable
  directory). Known limit: that rewrite is not atomic. If it fails twice
  the file may be incomplete; the error names where the complete new
  content was kept, and the old content is not kept.
- edit and write refuse a file the user cannot write, even in a
  directory the user can write to. edit on an `.xlsx` did not: it
  replaced a read-only workbook.
- edit on an `.xlsx` now works in a directory the user cannot write to,
  and keeps the workbook's extended attributes and ACLs.
- write refuses a symlink whose target does not exist, for every file
  type, instead of creating the target. A new file whose write fails is
  removed again.
- edit refuses a text file over 4 MiB, and an edit whose result would be
  over 4 MiB, before reading or building it.
- grep skips text files over 32 MiB without reading them and says how
  many it skipped.
- read and grep refuse an `.xls` over 8 MiB. Known limit: this bounds
  an ordinary file only; a small `.xls` whose cells sit far apart can
  still demand a large layout in memory.
- Known limit: a FIFO or a device is still written directly by edit and
  write, as before, with no temporary copy.
- Known limit: a replaced file gets the SELinux label (`security.*`
  attributes) a new file in its directory gets; those labels are not
  compared or copied.

### Measurement

None. This release had no GPU measurement, and no score claim is made.

### Eval

The nine-task CPU smoke eval on the staged i686 asset, one run:
**9/9**, in 50m42s.

The eval ran on a copy of the staged asset named `temur`, with the
read-back test binary from the gate build beside it in `deps/`; the
preflight was dry-run first. `scripts/serve.sh stop` stopped the
server gracefully after the eval.

### Sizes

| asset | bytes | MB | v0.45.1 | change | against 10,000,000 |
| --- | --- | --- | --- | --- | --- |
| i686 | 8,993,068 | 8.99 | 8,972,876 | +20,192 | 1,006,932 under |
| x86_64 | 10,604,072 | 10.60 | 10,585,288 | +18,784 | 604,072 over |
| aarch64 | 8,588,672 | 8.59 | 8,574,048 | +14,624 | 1,411,328 under |
| armv7 | 8,334,440 | 8.33 | 8,317,656 | +16,784 | 1,665,560 under |

The README gives exact sizes: 8,993,068 bytes on i686 and 10,604,072
bytes on x86_64, equal to the gated assets. The "under 10 MB on 32-bit"
line stands. The i686 asset is 6,932 bytes under 9,000,000; ROADMAP
T76 asks for a size plan before the next milestone.

### Gates

Logs are in `~/v050-logs/C/` and `~/v050-logs/P/`. The report is
`~/v050-report.md`.

- `scripts/bump_version.sh 0.45.2` changed the four pinning files:
  Cargo.toml, the temur entry in Cargo.lock, install.sh, and the six
  README pin lines. Nothing was reverted.
- `release.sh` at `845952a`, in a pty, exited 0.
  check.sh ran on both paths, with 51 test-result lines summing to
  3,319 passed and 0 failed. The leak grep was clean and 4/4 artifacts
  were gated. The metadata drift check matched all 4 profiles, and the
  installer test passed against a local server, which was stopped after
  the test.
- The final `release.sh` at the tag exited 0, again 3,319 passed and 0
  failed. Its `SHA256SUMS` is byte-identical to the gate's (sha256
  `51ce5370...`).

### Tag, publication and live verification

The operator's word, "push", was typed in the cut session.

- Annotated tag `v0.45.2` points at `845952a`, tag object
  `8291f55a255669739c55319f4d411fa95c0253b2`. The message is
  `temur v0.45.2 - safe writes and size bounds`.
- `git push origin main v0.45.2`: main `349fe8c..845952a`, plus the new
  tag. The remote carries 57 tags. CI on `845952a` was in progress at
  verification.
- The release was created with the command `release.sh` printed, whose
  title was read back from the tag:
  `https://github.com/thekeoni1/Temur/releases/tag/v0.45.2`, release id
  466872477.
  - The title equals the tag message.
  - It is not a draft and not a prerelease, and it is the latest
    release (the API's releases/latest).
  - It has five assets.
  - The notes are the CHANGELOG v0.45.2 section body (1832 bytes).
- The CHANGELOG is dated 2026-12-02, the tag 2026-12-02, and the
  release was published 2026-12-02T20:48:13Z (UTC).
- The README one-liner, run into a fresh HOME, downloaded the x86_64
  asset, printed "checksum verified.", and the installed
  `temur --version` read `temur 0.45.2`. The fresh HOME was removed.
- `SHA256SUMS` downloaded from the release is byte-identical to the
  staged one.

| asset | sha256 |
| --- | --- |
| i686-unknown-linux-musl | `57a05e7dd01b54f4e5c63dd03862d1303f1221db834349fc2c6249e724aac31d` |
| x86_64-unknown-linux-musl | `95b54aaafb02d2c8fb7f8191f44b04d0e56cc2c0decd7c9e53990256eb68886e` |
| aarch64-unknown-linux-musl | `092965c7abe4945627da652ea82383fe4d3eff850023b126725104e8688b133e` |
| armv7-unknown-linux-musleabihf | `c1b0c446d1f256ca28d4b23ce4457578804e428d3c51b8b54956e8781b54922c` |
| SHA256SUMS (428 bytes) | `51ce5370e44aa98a5b240324adb086f459a7ad9bacb718b1694b9beb19957d43` |

### What this release does NOT establish

- No score claim: no measurement ran for this release.
- The eval figure is one run on CPU.
- Text writes are atomic only where the file is replaced by rename. A
  hard-linked, other-owner, extended-attribute or ACL file, and a file
  in a directory the user cannot write to, are rewritten in place; that
  rewrite is not atomic and can leave the file incomplete if it fails
  twice. A FIFO or device is written directly.
- The 8 MiB `.xls` bound does not bound the layout a small `.xls` can
  demand; a pre-scan stays queued (ROADMAP T76).
- No dogfood or soak of the published v0.45.2 asset has run yet. ARM
  is verified at build level only.

## v0.45.3 ship record

2026-12-03. **Smaller binary, shipped at tag `v0.45.3`.** A PATCH
release: the document libraries are built for size, and release.sh
checks the i686 size. The range is `e025c01..cd4a085`, 5 commits: the
size profile for the document crates (`24232fd`), the release.sh size
check (`69d9888`), the docs (`964e0eb`), the bump (`f3365c5`), and the
README x86_64 figure after the bump (`cd4a085`). Main was
fast-forwarded to them and they were pushed together with the tag. The
branch itself was not pushed. 8 files changed, 82 insertions and 14
deletions.

- **No dependency change:** Cargo.lock changed only temur's own
  version. Twelve document crates get `opt-level = "s"` in the release
  profile; flate2 is not among them.

The CHANGELOG's v0.45.3 items ship as written in `964e0eb`:

- The release binaries are smaller: the libraries that read and write
  documents (spreadsheets, PDFs and Word files, and the zip and deflate
  code under them) are now built for size. The i686 binary is 331,680
  bytes smaller. Reading and writing documents may be slightly slower.
- scripts/release.sh now fails when the i686 binary is over 9,000,000
  bytes.

### Measurement

No GPU measurement, and no score claim is made. The speed cost was
measured with temur's own `--mock` replay on i686 builds of one tree:
B with the twelve crates at the stock opt-level 3, C as shipped. Five
interleaved runs each; medians in ms. The gate was C/B <= 1.25 per
operation.

| op | B | C | C/B |
| --- | --- | --- | --- |
| read-xlsx | 31.81 | 33.03 | 1.038 |
| read-xlsx-deep | 877.60 | 858.00 | 0.978 |
| read-pdf | 86.59 | 101.86 | 1.176 |
| read-pdf-deep | 980.67 | 1115.55 | 1.138 |
| read-docx | 53.14 | 53.19 | 1.001 |
| write-xlsx | 81.05 | 90.01 | 1.111 |
| edit-xlsx | 207.83 | 216.32 | 1.041 |
| write-pdf | 37.10 | 35.89 | 0.967 |
| null (not gated) | 7.01 | 6.90 | 0.984 |

All eight gated operations passed. The tool results of B and C were
equal for every operation once run paths were normalised.

### Eval

The nine-task CPU smoke eval on the staged i686 asset, one run:
**8/9**, in 52m49s. The operator accepted the one miss as model
variance, after a no-model check showed the model input byte-identical
between v0.45.2 and v0.45.3. `scripts/serve.sh stop` stopped the
server gracefully after the eval.

### Sizes

| asset | bytes | MB | v0.45.2 | change | against 10,000,000 |
| --- | --- | --- | --- | --- | --- |
| i686 | 8,661,388 | 8.66 | 8,993,068 | -331,680 | 1,338,612 under |
| x86_64 | 10,262,440 | 10.26 | 10,604,072 | -341,632 | 262,440 over |
| aarch64 | 8,336,176 | 8.34 | 8,588,672 | -252,496 | 1,663,824 under |
| armv7 | 8,011,880 | 8.01 | 8,334,440 | -322,560 | 1,988,120 under |

The README gives exact sizes: 8,661,388 bytes on i686 and 10,262,440
bytes on x86_64, equal to the gated assets. The "under 10 MB on 32-bit"
line stands. The i686 asset is 338,612 bytes under the new 9,000,000
check.

### Gates

Logs are in `~/v052-logs/`. The report is `~/v052-report.md`.

- `scripts/bump_version.sh 0.45.3` changed the pinning files:
  Cargo.toml, the temur entry in Cargo.lock, install.sh, and five
  README pin lines. Nothing was reverted.
- `release.sh` at `cd4a085`, in a pty, exited 0. check.sh ran on both
  paths, with 51 test-result lines summing to 3,319 passed and 0
  failed. The size check printed `OK(size): ... is 8661388 bytes,
  338612 under the limit of 9000000 bytes`, and 4/4 artifacts were
  gated. The metadata drift check matched all 4 profiles, and the
  installer test passed against a local server, which was stopped after
  the test.
- The final `release.sh` at the tag exited 0. Its `SHA256SUMS` is
  byte-identical to the gate's (sha256 `035242ec...`).

### Tag, publication and live verification

The operator's word, "push", was typed in the cut session.

- Annotated tag `v0.45.3` points at `cd4a085`, tag object
  `353211aa664d31fc5e053261339deb35614ca6fa`. The message is
  `temur v0.45.3 - smaller binary`.
- `git push origin main v0.45.3`: main `e025c01..cd4a085`, plus the new
  tag. The remote carries 58 tags. CI on `cd4a085` was in progress at
  verification.
- The release was created with the command `release.sh` printed, whose
  title was read back from the tag:
  `https://github.com/thekeoni1/Temur/releases/tag/v0.45.3`, release id
  467210793.
  - The title equals the tag message.
  - It is not a draft and not a prerelease, and it is the latest
    release (the API's releases/latest).
  - It has five assets.
  - The notes are the CHANGELOG v0.45.3 section body (362 bytes).
- The CHANGELOG and the tag are dated 2026-12-02 (local time, -0800),
  and the release was published 2026-12-03T03:24:08Z (UTC).
- The README one-liner, run into a fresh HOME, downloaded the x86_64
  asset, printed "checksum verified.", and the installed
  `temur --version` read `temur 0.45.3`. The fresh HOME was removed.
- `SHA256SUMS` downloaded from the release is byte-identical to the
  staged one.

| asset | sha256 |
| --- | --- |
| i686-unknown-linux-musl | `15388d132d5beaa1b45cac7285f1b62ad6e50a44705440baa68b5d800f10e814` |
| x86_64-unknown-linux-musl | `fa47517f9079cc6025583fc7f458e51b60a4d3a8d6b4a0ac1de50491b75c88e7` |
| aarch64-unknown-linux-musl | `7f8e83d63ac0595acc1c22b1d56dc1c089835ea9cc0eac7d3cb0b84d4a142af6` |
| armv7-unknown-linux-musleabihf | `4b95ea2f8733c11a9570c329b28880ca15e8dccc793daa90f16f91327614e2cd` |
| SHA256SUMS (428 bytes) | `035242ece0e772e4ae2e31b44075488495f641a0323af7b0cc40b84d50fcd5c0` |

### What this release does NOT establish

- No score claim: no measurement ran for this release.
- The eval figure is one run on CPU, and it is 8/9.
- The speed medians are five runs per operation on one host; read-pdf
  is the largest cost at 1.176. They do not gate future releases.
- x86_64 stays over 10,000,000 bytes; no size claim is made for it.
- No dogfood or soak of the published v0.45.3 asset has run yet. ARM
  is verified at build level only.

## v0.45.4 ship record

2026-12-03. **.xls pre-scan, shipped at tag `v0.45.4`.** A PATCH
release: an .xls is measured before the spreadsheet library opens it,
and a panic inside that library on an .xls is caught. The range is
`a12056c..6b78b76`, 6 commits: the pre-scan (`e80881c`), the panic
catch (`a153d83`), a comment correction (`b561805`), the docs
(`8910df4`), the bump (`7acfb77`), and check.sh running the new .xls
tests in its container passes (`6b78b76`). Main was fast-forwarded to
them and they were pushed together with the tag. The branch itself was
not pushed. 10 files changed, 1169 insertions and 28 deletions.

- **No dependency change:** Cargo.lock changed only temur's own
  version. calamine stays at 0.36.1.
- **Why:** a crafted 5,632-byte .xls ended v0.45.3 on i686 with a
  capacity-overflow panic, both on the host and in the i686 container.
  Another crafted file of the same size read, but took 517 MiB of
  memory. v0.45.4 refuses both with a message, and the second at about
  4.5 MiB peak.

The CHANGELOG's v0.45.4 item ships as written in `8910df4`:

- A crafted or unusual .xls file is refused with a message instead of
  crashing temur. Before opening an .xls, temur now measures what it
  would lay out and refuses one over 2,000,000 cells or one whose
  structure it cannot walk; a panic inside the spreadsheet library while
  reading an .xls is caught and refused the same way.

### Eval

The nine-task CPU smoke eval on the staged i686 asset, one run:
**9/9**, in 43m07s. `scripts/serve.sh stop` stopped the server
gracefully after the eval. The final gate changed only check.sh, and
the release binaries are byte-identical to the ones evaluated.

### Sizes

| asset | bytes | MB | v0.45.3 | change | against 10,000,000 |
| --- | --- | --- | --- | --- | --- |
| i686 | 8,673,324 | 8.67 | 8,661,388 | +11,936 | 1,326,676 under |
| x86_64 | 10,274,984 | 10.27 | 10,262,440 | +12,544 | 274,984 over |
| aarch64 | 8,346,096 | 8.35 | 8,336,176 | +9,920 | 1,653,904 under |
| armv7 | 8,023,176 | 8.02 | 8,011,880 | +11,296 | 1,976,824 under |

The README gives exact sizes: 8,673,324 bytes on i686 and 10,274,984
bytes on x86_64, equal to the gated assets. The "under 10 MB on 32-bit"
line stands. The i686 asset is 326,676 bytes under the 9,000,000 check.

### Gates

Logs are in `~/v053-logs/`. The report is `~/v053-report.md`.

- `scripts/bump_version.sh 0.45.4` changed the pinning files:
  Cargo.toml, the temur entry in Cargo.lock, install.sh, and five
  README pin lines. Nothing was reverted.
- `release.sh` at `7acfb77`, in a pty, exited 0. check.sh ran on both
  paths, with 52 test-result lines summing to 3,338 passed and 0
  failed. The size check printed `OK(size): ... is 8673324 bytes,
  326676 under the limit of 9000000 bytes`, and 4/4 artifacts were
  gated. The metadata drift check matched all 4 profiles, and the
  installer test passed against a local server, which was stopped after
  the test.
- The new .xls tests ran only in check.sh's host pass, because the
  container passes use a fixed suite list. `6b78b76` adds them to that
  list. `release.sh` at `6b78b76`, in a pty, exited 0, with the .xls
  tests at 19 passed and 0 failed on both container paths and 54 lines
  summing to 3,376 passed and 0 failed. Its `SHA256SUMS` is
  byte-identical to the `7acfb77` gate's.
- The final `release.sh` at the tag exited 0. Its `SHA256SUMS` is
  byte-identical to the gate's (sha256 `938882b8...`).

### Tag, publication and live verification

The operator's word, "great, push", was typed in the cut session.

- Annotated tag `v0.45.4` points at `6b78b76`, tag object
  `98d3859ff16e6c40de20a81c3d898c062c35cf33`. The message is
  `temur v0.45.4 - .xls pre-scan`.
- `git push origin main v0.45.4`: main `a12056c..6b78b76`, plus the new
  tag. The remote carries 59 tags. CI on `6b78b76` (run 47157388218)
  completed with success.
- The release was created with the command `release.sh` printed, whose
  title was read back from the tag:
  `https://github.com/thekeoni1/Temur/releases/tag/v0.45.4`, release id
  468067632.
  - The title equals the tag message.
  - It is not a draft and not a prerelease, and it is the latest
    release (the API's releases/latest).
  - It has five assets.
  - The notes are the CHANGELOG v0.45.4 section body (332 bytes).
- The CHANGELOG and the tag are dated 2026-12-03, and the release was
  published 2026-12-03T17:00:48Z (UTC).
- The README one-liner, run into a fresh HOME, downloaded the x86_64
  asset, printed "checksum verified.", and the installed
  `temur --version` read `temur 0.45.4`. The fresh HOME was removed.
- `SHA256SUMS` downloaded from the release is byte-identical to the
  staged one.

| asset | sha256 |
| --- | --- |
| i686-unknown-linux-musl | `815090e87db3e6e83e598c31a1bfab7112b8e00c1cac24ece92949df60813cff` |
| x86_64-unknown-linux-musl | `b36f95f6e5675520b187ef4daa20007b106358320ab72a581cf959d4344bf79e` |
| aarch64-unknown-linux-musl | `9a31a24613b274ae843547f52eecf5fc972037a17751ad00b4a1cb063f6f3269` |
| armv7-unknown-linux-musleabihf | `d6fda44ec35b1c7c7edb14ad49ce6c6ae7bcb597d5401f5e6ba56e6fb7d27f10` |
| SHA256SUMS (428 bytes) | `938882b8e3af24e11ca6a89f1facf8f1666c719e96aeae922fed2d2882f7b1c9` |

### What this release does NOT establish

- The eval figure is one CPU run, 9/9. No other score is claimed.
- The pre-scan was checked against crafted files and against .xls files
  written by one spreadsheet program from temur's own test workbooks.
  It refuses some damaged files that the library might still read: one
  whose last sector is partial, one whose workbook stream is short and
  has no mini stream, and one whose "Workbook" stream is broken while a
  "Book" stream is intact.
- A file that makes the spreadsheet library run out of memory for a
  reason other than the laid-out cells is not caught: an allocation
  failure ends the process, and the panic catch cannot see it.
- x86_64 stays over 10,000,000 bytes; no size claim is made for it.
- No dogfood or soak of the published v0.45.4 asset has run yet. ARM
  is verified at build level only.

## v0.45.5 ship record

2026-12-03. **.xls text bound, shipped at tag `v0.45.5`.** A PATCH
release: the .xls pre-scan now also bounds the text the spreadsheet
library builds when it opens a file, and the work opening it takes, and
two damaged shapes it refused before are read. The range is
`6dd4184..28d1954`, 6 commits: the text bound (`eb7ae69`), the short
last sector and the "Book" fallback (`890b21b`), the work bound
(`861aae4`), the reserve of an .xls name (`d0e1884`), the docs
(`1608863`), and the bump (`28d1954`). Main was fast-forwarded to them
and they were pushed together with the tag. The branch itself was not
pushed. 10 files changed, 1844 insertions and 79 deletions.

- **No dependency change:** Cargo.lock changed only temur's own
  version. calamine stays at 0.36.1.
- **Why:** 8 crafted .xls files, none over 8 MiB, ended v0.45.4 on i686
  with a failed memory allocation under a 512 MiB address-space limit;
  2 of them did so under 4 GiB as well. A crafted 28,672-byte file kept
  v0.45.4 busy for over 2 minutes, until a 120 s timeout stopped it.
  v0.45.5 refuses all 8 with a message, at under 24 MB peak, and
  refuses the slow file in under 0.1 s.

The CHANGELOG's v0.45.5 item ships as written in `1608863`:

- An .xls file built to swell memory through its text, formulas or names,
  or to make opening it slow, is refused with a message instead of
  crashing or stalling temur. Before opening an .xls, temur now also
  bounds the memory its text takes, refusing one over 64 MiB, and the
  work opening it would take. An .xls whose last sector is cut short after
  its data, or whose "Workbook" stream is damaged while a "Book" stream in
  the same file is intact, is now read.

### Eval

The nine-task CPU smoke eval on the staged i686 asset, one run:
**9/9**, in 55m46s. `scripts/serve.sh stop` stopped the server
gracefully after the eval. The release binaries are byte-identical to
the ones evaluated.

### Sizes

| asset | bytes | MB | v0.45.4 | change | against 10,000,000 |
| --- | --- | --- | --- | --- | --- |
| i686 | 8,686,252 | 8.69 | 8,673,324 | +12,928 | 1,313,748 under |
| x86_64 | 10,293,544 | 10.29 | 10,274,984 | +18,560 | 293,544 over |
| aarch64 | 8,362,928 | 8.36 | 8,346,096 | +16,832 | 1,637,072 under |
| armv7 | 8,033,400 | 8.03 | 8,023,176 | +10,224 | 1,966,600 under |

The README gives exact sizes: 8,686,252 bytes on i686 and 10,293,544
bytes on x86_64, equal to the gated assets. The "under 10 MB on 32-bit"
line stands. The i686 asset is 313,748 bytes under the 9,000,000 check.
The armv7 figure is the release gate's: the bump moved armv7 from
8,033,272 bytes at the code gate to 8,033,400, and left the other three
unchanged.

### Gates

Logs are in `~/v055-logs/`. The report is `~/v055-report.md`.

- `scripts/check.sh` at `d0e1884`, in a pty, exited 0, with 3,454
  passed and 0 failed, the .xls tests at 44 passed and 0 failed on both
  container paths.
- `scripts/bump_version.sh 0.45.5` changed the pinning files:
  Cargo.toml, the temur entry in Cargo.lock, install.sh, and five
  README pin lines. Nothing was reverted.
- `release.sh` at `28d1954`, in a pty, exited 0. check.sh ran on both
  paths, with 54 test-result lines summing to 3,454 passed and 0
  failed. The size check printed `OK(size): ... is 8686252 bytes,
  313748 under the limit of 9000000 bytes`, and 4/4 artifacts were
  gated. The metadata drift check matched all 4 profiles, and the
  installer test passed against a local server, which was stopped after
  the test.
- The final `release.sh` at the tag exited 0. Its `SHA256SUMS` is
  byte-identical to the gate's (sha256 `758ab004...`).

### Tag, publication and live verification

The operator's word, "publish", was typed in the cut session.

- Annotated tag `v0.45.5` points at `28d1954`, tag object
  `4141ce1d56e2275422073d8578c5c597863968e8`. The message is
  `temur v0.45.5 - .xls text bound`.
- `git push origin main v0.45.5`: main `6dd4184..28d1954`, plus the new
  tag. The remote carries 60 tags. CI on `28d1954` (run 47216571000)
  completed with success.
- The release was created with the command `release.sh` printed, whose
  title was read back from the tag:
  `https://github.com/thekeoni1/Temur/releases/tag/v0.45.5`, release id
  468430022.
  - The title equals the tag message.
  - It is not a draft and not a prerelease, and it is the latest
    release (the API's releases/latest).
  - It has five assets.
  - The notes are the CHANGELOG v0.45.5 section body (470 bytes).
- The CHANGELOG and the tag are dated 2026-12-03, and the release was
  published 2026-12-03T22:22:11Z (UTC).
- The README one-liner, run into a fresh HOME, downloaded the x86_64
  asset, printed "checksum verified.", and the installed
  `temur --version` read `temur 0.45.5`. The fresh HOME was removed.
- `SHA256SUMS` downloaded from the release is byte-identical to the
  staged one.

| asset | sha256 |
| --- | --- |
| i686-unknown-linux-musl | `62fe7752ba70a5e6ba66ad415ac24ad919756a7d53fff41b43c13cf7232860db` |
| x86_64-unknown-linux-musl | `2d5e88ecbe55b72001d347dfeeb23c3c2aa59f4d75d20e5258bce98ae5ef979a` |
| aarch64-unknown-linux-musl | `bbdd8ccc338d7df0cb6446f17683e4a2b7adbd96a97723a6754414a2bce879f3` |
| armv7-unknown-linux-musleabihf | `0441553ee41e5c453b4532c903e501bbac47578e44816ce3286e27a5cdb5b06c` |
| SHA256SUMS (428 bytes) | `758ab004895a662dd9a1d601dc48152d8a2dbb679443dd6097edee822c84622f` |

### What this release does NOT establish

- The eval figure is one CPU run, 9/9. No other score is claimed.
- The pre-scan was checked against crafted files and against .xls files
  written by one spreadsheet program from temur's own test workbooks.
  It still refuses two damaged shapes that the library might read: a
  workbook stream that is short and has no mini stream, and a
  "Workbook" stream that ends at the first sector past the file's whole
  sectors, which the library reads as empty before it falls back to a
  "Book" stream.
- The 64 MiB is a figure for what the library stores from the file's
  text, not a ceiling on the process's memory: spare capacity in the
  library's growing lists and strings, and the buffers that hold the
  file, are outside it. An honest workbook that repeats long strings
  across many cells can be over the figure and is refused.
- A file that makes the spreadsheet library run out of memory for a
  reason outside the cell and text figures is not caught: an allocation
  failure ends the process, and the panic catch cannot see it.
- x86_64 stays over 10,000,000 bytes; no size claim is made for it.
- No dogfood or soak of the published v0.45.5 asset has run yet. ARM
  is verified at build level only.
