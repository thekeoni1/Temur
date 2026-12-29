# temur - Roadmap

> Adopted 2026-07-18. Supersedes the post-v1 milestone set (A–E). Builds on v1 +
> v1.x as shipped: agent loop, seven tools + skill tool, Anthropic provider
> (fixture-tested, live-verified), line REPL + ratatui TUI, static musl build
> proven. ~2k LOC core, pure-Rust dependency tree.
>
> Decisions folded in: bespoke vendor providers (old milestone C, Gemini) are
> retired in favor of one OpenAI-compatible provider; the niche is stated as
> constrained/embedded Linux including ARM, with i686 as the discipline rather
> than the market; the neutral-types refactor (T1) lands standalone before the
> second provider (T2).

Sections 1, 2 and 7 are the plan as adopted 2026-07-18, kept verbatim;
the milestone ladder in section 3 records what has since shipped.

## 1. Positioning

The pitch: a single static binary with no runtime, running where OpenCode
cannot: 32-bit Linux, embedded and constrained systems, bare machines, and
(with local models) fully offline. Claim by claim:

**"Runs where OpenCode cannot" - true and defensible.** OpenCode is a
Bun/Node/TypeScript system: no 32-bit x86 builds, no armv7 builds, and its
"single executable" bundles embed a ~90 MB runtime. A ~5 MB musl-static ELF
with zero `NEEDED` entries runs on machines OpenCode will never boot: old x86,
armv7 industrial controllers, OpenWrt-class devices, `FROM scratch` containers,
initramfs environments, air-gapped hosts where installing a runtime is a
change-control event.

**"32-bit x86 is the niche" - weak as stated.** i686 desktop Linux is a
retro-computing audience. i686 is the *discipline* (it forced 32-bit-safe
sizes, static linking, and a tiny dependency tree), not the *market*. The
market that discipline implies is constrained and embedded Linux generally,
which is overwhelmingly ARM, and the same build recipe reaches
`armv7-musleabihf` and `aarch64-musl` nearly free (rustls/ring support both).
So the claim is "any Linux, down to 32-bit and embedded"; i686 is the proof,
not the point.

**"Fully offline with local models" - the strongest leg, currently unbuilt.**
(As adopted: it was unbuilt on 2026-07-18 and has shipped since; see section 3.)
Air-gapped, regulated, and privacy-constrained environments cannot use cloud
agents, and no mainstream harness treats offline as a first-class mode. The
honest topology: nobody runs a useful LLM *on* a 32-bit box. The realistic
deployment is temur on the constrained device where the code lives, pointed at
a llama.cpp/Ollama server elsewhere on the LAN, or both on one modern machine
with no internet. The pitch must say that.

**"Native performance, memory-safe" - true, not differentiating.** The agent
idles waiting on the model. Low RSS matters on a 128 MB device; harness speed
mostly doesn't. Say "small footprint," never "fast", and never claim fast
compilation anywhere: Rust compiles slowly. The advantage is entirely the
shipped artifact.

**The competitor that isn't OpenCode.** Go-based agents (e.g. Crush) also
cross-compile near-static single binaries, including 386 and ARM. temur's
edges over Go are degree, not kind: smaller binaries, lower RSS, no GC, true
zero-`NEEDED` musl static. The moat is therefore not the binary alone but
**binary + offline + runs-weak-models-well as one story**. Any leg alone is a
rationalization; the three together are a defensible niche.

**Who chooses temur:** embedded/industrial developers working on-device;
operators of air-gapped or regulated environments; router/NAS/homelab users;
anyone dropping one file into a minimal container or rescue image; anyone who
wants an auditable, small-dependency-tree agent they can vendor and build
themselves.

### One-line positioning

> **temur is a dependency-free single static binary coding agent for any Linux
> system, down to 32-bit and embedded, that runs fully offline against local
> models.**

Decision rule: a feature is IN if it serves *constrained, offline, or
weak-model* use. OpenCode parity for its own sake is LOW priority and must
argue its way up.

## 2. Capabilities, ranked by the niche

### P0 - OpenAI-compatible provider (highest-leverage addition)
One implementation unlocks OpenAI, Groq, OpenRouter, Together, DeepSeek,
Gemini's compat endpoint, **and llama.cpp/Ollama/vLLM/LM Studio**, the last
four being the offline niche directly. It is also the first real test of the
provider abstraction. Bespoke vendor providers are retired: Gemini is
reachable through this endpoint.

**Is the current trait provider-neutral? No: it is Anthropic with a trait in
front.** `provider::mod` re-exports `anthropic::types::{ContentBlock,
ResponseMessage, Role, StopReason, Usage}` as the "neutral" vocabulary, and
they serialize 1:1 into Anthropic wire JSON. Known leak points a second
provider will hit:

1. **Tool-call/result shape.** Anthropic: `tool_use` block (`input` as JSON
   `Value`) answered by a `tool_result` block with `tool_use_id` inside a user
   message. OpenAI: `tool_calls` on the assistant message with `arguments` as
   a **string** (streamed as text fragments), answered by separate
   `role:"tool"` messages. The neutral types survive conceptually; the derived
   serialization does not: conversion moves to the provider boundary. Some
   local servers omit tool-call IDs; the provider must synthesize them.
2. **Stop reasons.** `PauseTurn`, `Refusal`, `ModelContextWindowExceeded` are
   Anthropic-specific. OpenAI's `finish_reason` set (`stop`, `length`,
   `tool_calls`, `content_filter`) maps into the neutral superset enum
   (`content_filter`→`Refusal`, `length`→`MaxTokens`, …). Document which
   variants each provider can emit.
3. **Usage accounting.** Fields are Anthropic's (`cache_creation_input_tokens`
   etc.). OpenAI reports `prompt/completion_tokens`, cached tokens nested in
   `prompt_tokens_details`, **only in the final chunk, only if
   `stream_options.include_usage` is set**, and many local servers omit it
   entirely. Usage becomes best-effort, possibly absent.
4. **SSE framing.** Anthropic: named typed events. OpenAI: uniform `data:`
   chunks plus a `data: [DONE]` terminator. Line-level SSE framing is
   shareable; event interpretation is per-provider.
5. **Thinking blocks.** `signature` / `RedactedThinking` are Anthropic
   round-trip state, kept as opaque provider passthrough; others ignore them.
6. **Auth + secret.** `x-api-key` vs `Authorization: Bearer` is trivial. Not
   trivial: **local providers need no key**, so the secret-file requirement
   becomes per-provider-optional. Key isolation rules are unchanged for any
   keyed provider.
7. **Request knobs.** `max_tokens` naming drifts (`max_completion_tokens`);
   local models want `temperature`/`top_p` and have small context windows.
   `ChatRequest` needs a few neutral optionals, mapped per provider.

### P0 - Weak-model robustness (niche-critical, not optional)
"Runs small local models well" is a pillar of the positioning, and small
models are markedly worse at tool-calling. Needed in the agent core,
provider-neutral: tolerant tool-argument handling (malformed/truncated JSON
args → schema-error `tool_result` and a retry chance, plus argument repair for
trivial cases and a bounded consecutive-failure cap); detection of tool calls
emitted as plain text (a known small-model failure); **per-model prompt
profiles**: a compact system prompt and trimmed tool descriptions for
small-context models (the OpenCode-ported prompts are Claude-sized); doom-loop
guard extensions (alternating-pair loops, empty responses). Plus a scripted
offline eval harness so "works with weak models" is measured, not claimed.

### P1 - Local/offline polish
Beyond the compat provider: keyless operation, graceful handling of absent
usage/IDs, context-window awareness (small local contexts → earlier, clearer
overflow behavior), a llama.cpp/Ollama quickstart, and an end-to-end offline
demo as the acceptance artifact.

### P1 - Session persistence
Serves the niche twice: constrained devices lose sessions (SSH drops, power
cuts), and offline work is long-lived. Plain JSON transcript save/resume;
neutral-typed history makes the format provider-independent.

### P2 - Richer editing (fuzzy-match fallback)
The deferred OpenCode-style matchers. Weak-model-relevant: small models
reproduce `old_string` imperfectly, so exact-match `edit` fails more for them,
which promotes it above pure parity, but behind the loop hardening that
decides whether weak models can drive the tools at all.

### P2 - Turn interruption
Known TUI gap (a hung turn can only be force-quit). Provider-agnostic, small
seam extension already scoped in `docs/TUI.md`.

### P3 - Multi-arch release packaging
armv7/aarch64/x86_64 musl-static builds + install docs. Cheap, and it converts
the positioning from claim to download link. x86_64-musl also lets
contributors try temur without 32-bit ceremony.

### LOW - parity for its own sake (explicitly deprioritized)
LSP integration, MCP support, IDE plugins, web UI, server/multi-client mode,
plugin ecosystem, bespoke per-vendor providers, sub-agents, themes. Each adds
dependency and maintenance surface (several threaten the static/musl
constraint) and none serves constrained/offline/weak-model use. MCP is the
only one likely to earn reconsideration later; it still loses to everything
above today.

## 3. Milestone ladder

Each milestone independently shippable, gated by `check.sh` (as upgraded in
T0). Order: identity and gate integrity → abstraction validation → the niche
payload.

| # | Milestone | Ships |
|---|-----------|-------|
| T0 | Identity + honest gate | Rename to `temur`; check.sh tests the shipped musl-static path with readelf assertions |
| T1 | Provider-neutral core | Neutral types owned by `provider::`, Anthropic converts at its own boundary; zero behavior change |
| T2 | OpenAI-compatible provider | Second provider behind the trait, fixture-tested; config-selected |
| T3 | Offline/local polish | Keyless mode, quirk tolerance, context awareness, llama.cpp/Ollama docs + offline demo |
| T4 | Weak-model hardening | Tolerant parsing, retry/correction, prompt profiles, offline eval harness |
| T5 | Session persistence | JSON save/resume in the neutral vocabulary |
| T6 | Editing + interruption | Fuzzy-match edit fallback; cancellable turns |
| T7 | Multi-arch packaging | armv7/aarch64/x86_64 musl-static releases, install story |
| T8 | Daily-driver UX (shipped as v0.2.0) | Slash commands + named-profile switching (P1); markdown rendering + TUI styling pass (P2); serve.sh background server launcher (P3) - released 2026-07-25 as v0.2.0 (private) |
| T9 | Command ergonomics (shipped as v0.3.0) | Per-profile prompt profiles (P1); /models listing + raw-model-id switching (P2); TUI command styling + Tab completion (P3); serve.sh MODEL_GGUF default (P4) - feature-complete 2026-07-25; shipped as v0.3.0 |
| T10 | Session management (shipped as v0.3.0) | Named multi-session per project (store P1); resume seam + lossy replay (P2); /sessions + /resume + /new + --resume (P3); TUI listing cell + backscroll rebuild (P4) - feature-complete 2026-07-26; shipped with T9 as v0.3.0 |
| T11 | Multi-model ergonomics (shipped as v0.4.0) | serve.sh model selection by name + candidate listing + RAM fit warn (P1); compact bash prompt file-ops hint (P2); weak-model eval indirect-tool-selection probe (P3); Ollama + LM Studio recipes + shortlist table (P4); live shortlist verification (P5) - feature-complete 2026-07-26; shipped as v0.4.0 |
| T12 | CI | Two-tier GitHub Actions: push gate (hermetic test job + release.sh artifact gate with a placeholder leak-patterns file) and dispatch-only container gate (full check.sh under podman); check.sh env-parameterized for CI, scripts otherwise unchanged - built on branch t12-ci, all three jobs verified green live (test, release-gate 4/4 artifacts gated, container-gate ALL CHECKS PASSED), merged to main 2026-07-28; on-main push trigger and container-gate dispatch verified green |
| T13 | Hosted provider verification | As built 2026-08-05, unparked once keys existed: the openai-compat provider run against the real OpenAI and Gemini endpoints, operator-typed in a separate live session so the build session never saw a key. init's key-file question says the path out loud (P1); per-model context_window in the anthropic template, read off the authenticated models API (haiku 200000, the other three 1000000; one shared constant was wrong for whichever tier it missed, and the error direction that matters is overstating, which would fire the advisory only past the real limit) (P2.5); openai-compat correctness, every item found by the live run rather than by review: assembled tool calls mean ToolUse whatever finish_reason says or fails to say (Gemini streams "stop" while attaching real calls, where its non-streaming path says "tool_calls"; the silent discard left saved sessions holding a tool_use with no tool_result), with Refusal the one exception since a filtered completion must not dispatch side effects, "length" still reporting truncation even alongside calls, and array-wrapped error bodies unwrapped so a 404 prints its message; plus hosted template repair from live evidence (openai gpt-4o with its 16384 completion cap baked, gemini gemini-3.6-flash) (P3.5); Gemini thought-signature round-trip, an optional opaque provider_state on the neutral ToolUse carried through sessions and echoed verbatim onto the wire it came from, absent and therefore invisible everywhere else (P3.6); docs, CHANGELOG, and the RUNBOOK acceptance record (P4). Live-verified per provider with caveats named: Anthropic and Gemini fully, OpenAI on gpt-4o with the gpt-5 era pending max_completion_tokens, xAI unverified for want of a key; post-build riders: 8865c65 promotes the container TUI pty stall from a three-cycle harness flake to product finding 13 on measured evidence (a 1.6 KB/s redraw spin, not an idle wait), and 6c9a3ee fixes the smoke itself, which was the cause of the stalls: blind sleeps against a 1.8s to 3.0s container startup put the scripted Enter inside the running turn, so input now goes through a held-open fifo behind readiness and turn gates under a 180s bound, gate-script only with no product change. Ships as v0.12.0 |
| T14 | Onboarding + one-shot mode | First-run quickstart replaces the raw secret error (P1); one-shot `-p` with a strict stdout-prose / stderr-chrome split, composing with --continue/--resume/--mock (P2); `temur init` guided starter config, four templates, empty-600 key files, by-path rule intact (P3); `temur doctor` read-only diagnosis with per-endpoint TCP/TLS probes (P4); docs + live keyless smoke vs local llama.cpp: init -> doctor -> live -p tool turn -> --continue -p chain, all first-attempt green (P5); interrupted one-shot exits 130 (P6) - feature-complete 2026-07-27; ships as v0.5.0 together with T12 and the stage-1 usage docs; built BEFORE T13, which awaits keys |
| T15 | Model-selection onboarding polish | As built 2026-07-28: one new provider fn `list_models_keyless(base_url, 3s timeout)` is the single network capability (unauthenticated GET of `{base}/models`, keyless openai-compat endpoints only, cannot touch key files by construction); `temur init`'s local template asks a Base URL question then offers the server's listing as a numbered picker, falling back to free text plus a baked two-model shortlist pointing at OFFLINE.md when no server answers (P1+P4); `/model <raw-id> --save` and `/model --save` persist to config.json via a surgical Value edit (unknown fields and key order survive; atomic write; profile-name save is a clean error; failed persist keeps the switch) - serde_json preserve_order enabled, with request bodies pinned byte-identical via sorted-key serialization so the pre-T1 goldens still hold (P2); doctor compares each keyless selection's model against the listing (PASS/WARN naming up to 10 served ids, advisory only; NOTE on listing failure; SKIP for keyed; --no-network skips) (P3); README/USAGE/OFFLINE docs with real transcripts, live smoke vs llama.cpp all green (P5). Rides CHANGELOG Unreleased, ships as v0.6.0 |
| T16 | Model-access footgun fixes | As built 2026-07-28: init's Anthropic template writes a curated four-profile set (fable/haiku/opus/sonnet over the current model tiers) sharing one key file, with the model question replaced by a startup-profile question (number or name, default sonnet, re-asks otherwise; effective default model stays claude-sonnet-5) (P1); `/model` no-arg appends two raw-id hint lines, the driver loop mirrors the UI's `/models` id cache into CommandCtx read-only, an unlisted raw id gets a non-blocking advisory, and ModelSwitched carries the provider so both caches drop on a provider change (P2); cross-provider hop: a claude-* raw id on a non-anthropic provider with an anthropic profile configured activates that profile in full (exact-model match, else first anthropic profile in name order) then applies the id on top when inexact, with escape hatches (cached-listing ids switch literally; no anthropic profile = local switch + hint) and `--save` composing to the hop profile's model with the site named in the notice; no new network calls anywhere (P3); riders: local template max_tokens 1024→4096, truncation notice names limit + source, sessions-autosave line in init closing text and quickstart (P4); README//model section, USAGE hop transcripts, live keyless smoke vs llama.cpp (init anthropic piped, exact + inexact hop, advisory, hop --save with semantic one-key config diff and restart proof, picker regression) all green (P5). Ships as v0.6.0 together with T15 |
| T17 | Provider onboarding bundle | As built 2026-07-29 (ladder renumber: T17 = this onboarding bundle, T18 = key guards, the former T17 model-floor seed -> T19, the former T18 context-lifecycle seed -> T20): `temur init --add <template>` merges a template into an existing config ALWAYS as named profiles (anthropic = the four-profile T16 set sharing one key file; openai/gemini/xai = one profile named after the template; local = keyless profile reusing the T15 base-URL question + picker), surgical preserve_order Value edit with atomic temp+rename, fail-closed on any profile-name collision naming every collision, startup `profile` key and all other bytes untouched, hop rule-2 hint renamed to `temur init --add anthropic sets one up` (P1); xai template (api.x.ai/v1, grok-4 free text, T13 still owns hosted live verification) in fresh + --add with README recipe in lockstep (P2); hidden key entry in the init wizards ONLY, right after a key file is created or found EMPTY: termios echo-off behind an RAII guard with SIGINT held off for the read, Enter/EOF skips, trimmed key written to the key file mode 600 + best-effort volatile buffer wipe, piped stdin reads plain for tests (placeholders only) - a deliberate NARROW amendment of T14's "init never accepts key material", contract + honest copy-limits in the RUNBOOK amendment record (P3); doctor key-rotation WARN off mtime, new config field key_rotate_warn_days (default 90, 0 off), future/unreadable mtime silent skip, advisory only (P4); README "Adding a provider" + CHANGELOG + live smoke (P5). Ships as v0.7.0 |
| T18 | Key isolation guards | As built 2026-07-29: three layers guaranteeing tools cannot reach configured keys, empty-guard invariant (keyless config = byte-identical pre-T18 behavior, no unshare, no probe, no redaction). Layer 1 KeyGuard in ToolCtx, built once at startup from every api_key_file (active + all profiles) + APP_SECRET_FILE: denies by lenient canonical path, by parent-dir prefix (sibling keys), and by dev+ino identity (hardlinks/renames), identities stat'ed once per tool execution; wired into read (before the is_binary open), write/edit (writes deny: key overwrite is destruction), grep (never reads protected files), glob (never lists them) (P1+P2). Layer 2 bash sandbox: pre_exec raw-syscall closure (no allocation after fork) does unshare(NEWUSER|NEWNS), setgroups deny before gid_map per user_namespaces(7), single-line self-maps, MS_REC|MS_PRIVATE on /, then /dev/null bind-masks over each existing key file; availability probed empirically (same sequence in a throwaway child) and cached; keys + no sandbox = bash refuses naming new config field allow_bash_without_key_sandbox (container serde default false, never disables a working sandbox) (P3). Layer 3: active-key redaction at the Registry chokepoint (Ok + Err, before the 30k truncation, len >= 8 only), key threaded from build_live_with_key with zero extra key reads, re-registered per successful /model build, cleared on keyless; doctor key-isolation count + sandbox PASS/WARN lines from the same constructions (P4). Live keyless smoke vs llama.cpp Qwen3-4B: read blocked verbatim, sandboxed cat empty, grep no hit, doctor lines, keyless bash unchanged (P5). Honest limits in RUNBOOK T18 record. Ships as v0.7.0 together with T17 |
| T19 | Model floor | As built 2026-07-29 (grounded scope: T4/T6 had already built repair+nudge+fuzzy-edit, so T19 raises the remaining harness floor per the Endor Labs harness>model evidence): context-scaled head+tail tool-output truncation (per-result cap = context_window clamped 4000..30000 chars, no window = 30000 exactly as before; true head + true tail around a one-line narrowing marker; redaction stays before truncation; cap follows /model switches via Session::build + switch_provider, the T18 redaction-key lifecycle) (P1); write read-first enforcement via a canonicalized ToolCtx read-paths set (read/edit/successful-write record; overwriting an existing unrecorded file fails naming read/edit; --continue and --resume start empty deliberately) + binary-format prompt nudge in write's prompt (served to both profiles) + bash inspection hint in read's binary denial (P2); prose tool-call EXECUTION, a flagged narrow T4-policy amendment recorded in the RUNBOOK (EndTurn + zero structured calls + exactly one candidate in a known shape + lossless-only inner JSON + registered tool + object args -> Registry::execute, result returned as plain user text since no tool_use id exists, goldens untouched; failed executions count toward NUDGE_LIMIT; config prose_tool_calls container-default true, false = detect+nudge exactly) (P3); eval tasks 8 gzip binary-nudge (gunzip validity proves no raw write) + 9 large-output tail (FINAL-LINE needle survives only via tail-keep), score /9 (P4); docs + live keyless smoke + RUNBOOK acceptance (P5). Ships as v0.8.0 together with T20 |
| T20 | Context lifecycle | As built 2026-07-29 (grounded scope: the Anthropic cache_control breakpoints turned out to exist since the initial commit, so T20 added no caching): `/compact`, fail-closed manual compaction (one summary call on the session's own model/system with tools omitted; structured-headings instruction for small local models; history replaced ONLY after a successful non-empty text response by summary + verbatim tail from the last user message holding no tool_result, merged alternation-safe as a leading text block inside the tail's first user message, summary-only when no boundary exists; estimate cleared, advisory re-armed, usage kept cumulative incl. the summary call, todos untouched, immediate autosave like /clear; replay-guarded; notice honest about the one-time cache-prefix rebuild) (P1); unified context advisory (fires once per latch period at used >= 80% of window OR window-used < max_tokens, whichever first; wording names /compact AND new-session; second trigger via the same Session::context_advisory accessor right after every seed load: --continue, --resume, /resume, one call site in main covering plain/TUI/one-shot-stderr) (P2); prefix-stability invariant tests both providers (H vs H+1: anthropic system+tools byte-identical and first |H| message elements byte-identical modulo the moving cache_control marker; compat whole-body-minus-messages byte-identical and messages(H) a byte prefix of messages(H+1); no violation found, goldens untouched) (P3); docs incl. /compact vs compact prompt-profile disambiguation + README context-lifecycle section with the llama.cpp --cache-reuse note, live keyless smoke (advisory fired live on the 80% arm, resume-time advisory fired at --continue pre-compact, live /compact 6 -> 2 messages, post-compact --continue clean), RUNBOOK acceptance (P4). Ships as v0.8.0 together with T19 |
| T21 | Bash approval mode + untrusted-host riders | As built 2026-07-30: decide_sandbox grows a fourth input (approver_available) and a fourth outcome Ask, strictly below the T18 arms (keyless never probes, a working sandbox always wins, the override runs plain and silences the ask); the Ask arm calls an interactive per-command approver with the exact command string, approve = one plain spawn (never cached), deny = fixed APPROVAL_DENIED as a normal is_error tool_result so the turn continues, default deny incl. an already-set cancel token (denies without prompting); approver installed only by interactive UIs (TUI via a ToUi::ApprovalRequest reply channel with a modal y/n/Esc prompt rendering the wrapped exact command; plain REPL y/N terminal prompt when stdin+stdout are TTYs), one-shot -p and piped stdin never install one; SANDBOX_REFUSAL reworded to lead with the interactive ask, override last; readiness-gated ScriptedSteps headless source + one-way TEMUR_TEST_SANDBOX_UNAVAILABLE probe seam power the new tests/approval.rs suite, TUI approve/deny headless e2e, and script(1) pty e2e (P1); init key-shaped mis-paste catch at the key file PATH question (no '/', >= 20 chars, [A-Za-z0-9_-]): value dropped and never stored, rotate warning, interactive re-ask, piped fail-closed; doctor refuse-arm names ask/refusal/override + README "Untrusted hosts" pointer (P2); headless key-pump flake fixed harness-only (Line steps start only when idle; busy-Enter drop untouched; 80/80 suite runs green incl. 40 under full CPU load) (P3); README "Untrusted hosts" (spend-capped throwaway keys, LiteLLM-style relay over per-profile base_url) + USAGE approval transcript + live smoke: sandboxed-no-prompt on host, GENUINE Ask arm inside a seccomp deny-unshare container vs llama.cpp Qwen3-4B (one approved, one denied, model adapted), init catch live, doctor amended arm live in the same container (P4). Ships as v0.9.0 |
| T22 | Context detection + discoverability | As built 2026-07-31: keyless llama.cpp /props probe (probe_props_context beside list_models_keyless, same no-auth-by-construction shape and 3s timeout, {root}/props with a trailing /v1 stripped, default_generation_settings.n_ctx, None on ANY problem since non-llama.cpp servers 404 it; the keyless-GET amendment now covers exactly TWO requests, RUNBOOK record) + doctor per-profile context checks (networked keyless openai-compat: PASS on match, WARN naming both values and the consequence direction on mismatch, WARN with the exact config line when unset; every provider offline: one NOTE per profile with no context_window that the advisory and tool-output scaling are off; keyed and --no-network never probed) (P1); init auto-fill (local template fresh + --add writes the detected n_ctx as context_window with a source-naming notice, baked 8192 byte-identical otherwise; anthropic template's four profiles gain context_window 200000, knowledge-based pending the operator's live /models confirmation, T16 haiku-alias precedent; openai/gemini/xai bake nothing; existing configs never rewritten) (P2); /models context enrichment on the anthropic wire (parse_models_entries sibling reads per-model max_input_tokens, 0/absent = unknown; active anthropic model with a known window: configured larger = warning, unset = hint naming the exact config line, equal/smaller = silence; T16 cache carries the windows, refreshed by the command layer, still cleared on provider change; zero new network calls, mock/fixture coverage only) (P3); docs (USAGE/OFFLINE detection story, README advisory-only + detectable note and updated anthropic recipe, CHANGELOG Unreleased) + live keyless smoke + RUNBOOK acceptance; the planned init-closing autosave line was found already shipped by T16 P4 (aac3852), verified live instead of duplicated (P4); post-build riders: addendum-2 docs claims audit + P5-follow-up em-dash sweep and AI-agent/bring-your-own-model scope wording, both prose-only. Ships as v0.10.0 |
| T23 | Launch readiness | As built 2026-07-31: prose and layout only, no Rust and no gate-script changes: root tidy (the setup and v1-plan documents to docs/SETUP.md and docs/IMPLEMENTATION_PLAN.md, every live reference updated) (P1); README rebuilt around the eval table and a two-screen path to Install (533 -> 237 lines; the ~180 target gave way to keeping the pinned install block, the eval table, and the honesty material whole), deep reference merged into docs/USAGE.md (523 -> 854 lines), compiled-string headings and the five tag-pin lines byte-identical (P2); milestone codes out of user-facing lead lines (CHANGELOG lead inversion, README prose, Cargo.toml comments; RUNBOOK record titles verbatim) (P3); "How this was built" README section; the CLAUDE.md preface is drafted but deliberately uncommitted pending operator sign-off in session (P4); scripts/bump_version.sh stage-1 four-file bump helper (refuses dirty tree / bad version / skew, prints the diff, never commits; scratch-branch tested including all three refusal paths), em-dash, stale-reference, and relative-link sweeps clean (P5); rider 80b0dc3 (operator-approved CLAUDE.md preface verbatim, README caps polish). Ships as v0.11.0 before the public flip |
| T24 | Session cost visibility | As built 2026-08-07: `/status` gains one line estimating the session's dollar cost for keyed hosted profiles, computed locally from the already-tracked session usage at per-profile configured list prices. Config: `price_input_per_mtok` / `price_output_per_mtok` on a profile, carried through `ResolvedProfile`, validated at resolve time (negative or non-finite names the field; half a pair names both, since a profile that looks priced but silently shows no estimate is worse than one that refuses to start); the base non-profile selection has nowhere to carry them, so the estimate is a profiles feature (P1). New `src/cost.rs` holds the whole computation, small and pure: input*pin + output*pout, plus Anthropic's published cache multipliers (reads 0.1x, writes 1.25x the input rate, knowledge-of-record 2026-08-07) for the anthropic provider ONLY, because that is the one wire reporting cache tokens as separate counts; on the openai-compat wire cached_tokens is a subset of prompt_tokens, so plain in/out slightly overstates instead, the safe direction for a spend-awareness number. Absent usage fields contribute zero. The line renders only when the selection is keyed (anthropic always, openai-compat with a key file), both prices are configured, and usage has been reported; otherwise it is absent entirely, with no nag (P2). The anthropic template bakes per-model USD list rates (fable 10/50, haiku 1/5, opus 5/25, sonnet 3/15, standard rate not sonnet's introductory 2/10 which lapses 2026-08-31), wizard and `--add` in lockstep through serde_json, every golden pin updated; openai/gemini/xai/local bake nothing, because a wrong price is worse than none (P3). Docs name both error directions honestly (understated where a provider omitted thinking tokens from its usage, the T13 F11 floor, since narrowed by T25 to wires that report no usage at all; overstates a cache-heavy compat session), and the wording says estimate, never bill; no live smoke, the feature is offline-computable and a keyed check rides a future operator run (P4). Ships as v0.13.0 |
| T25 | Token-cap wire name + thinking-token accounting | As built 2026-08-08, two T13-acceptance findings that both live on the openai-compat wire but point in opposite directions, request and response. F7: `max_tokens_parameter` on a profile (and on `openai_compat` for the base selection) picks which key carries the cap, exactly `"max_tokens"` (the default) or `"max_completion_tokens"`, anything else a startup error naming both; setting it on an anthropic profile is a startup error too, since that wire uses `max_tokens` natively and a silently ignored key reads as a setting that does nothing. New `MaxTokensParam` in the provider layer is parsed and validated at resolve time and carried on `ResolvedProfile`, so holding one is proof it was checked; `build_body` became a method and emits the configured name for the same u32, with exactly one of the two keys ever present and the T20 sorted-json contract handling order. Absent field = byte-identical requests for every config written before it, and no template bakes the field, because the OpenAI template defaults to `gpt-4o`, which wants the classic name (P1). F11: the wire `Usage` now parses `total_tokens`, which it had been dropping silently even though the live conformance suite already listed it as required, and the conversion folds any excess of the total over the sum of the named counts into `output_tokens`. Gemini bills thinking tokens and counts them in its total while naming them in no field: the capture of 2026-08-05 at `t13-live/evidence/f12-nostream.txt` reports 48 prompt + 19 completion against a total of 103, so 36 tokens of thinking spend were invisible. Saturating throughout, and a no-op unless a server both reports a total and reports one larger than its own parts, so OpenAI (reasoning counted inside `completion_tokens`) and llama.cpp (exact sums) are untouched; T24's estimate tightens on Gemini rather than distorting elsewhere, and the docs' understatement caveat narrows to wires that omit usage entirely (P2). Docs, the profile recipe, and the ROADMAP/CHANGELOG updates, with both claims marked offline-verified pending the live leg (P3). The operator live leg is staged in `t13-live/CHECKLIST.md`: a gpt-5 era id first WITHOUT the field, capturing the 400 body that has never been captured, then with it; and one Gemini streaming turn proving the gap arrives through `include_usage`, which the live streaming curl never exercised because it omitted `stream_options.include_usage` (P4). Rider 2026-08-10: the operator ran both legs, both claims are live-verified, and the docs drop the pending wording. F7 on `gpt-5` produced the 400 body that had only ever been described in prose, then completed the same prompt with the field set, tool call included; F11 on the streaming path recorded 28 output tokens for a turn reporting 6498 prompt + 1 completion against a total of 6526. The Gemini capture also corrected a wire assumption the fixture had modeled wrong: usage arrives on EVERY chunk, and the finish chunk carries a non-empty `choices` array, so the count is right only because assembly is last-wins rather than additive; the streaming fixture is rebuilt from that capture and the RUNBOOK gains the T25 acceptance record (P5). Ships as v0.14.0 |
| T26 | Mid-session cost advisory | As built 2026-08-11, the escalated half of dogfood item 9: T24 made session cost visible in `/status`, but only to a user who thinks to ask, and the motivating incident was a single agentic `-p` turn that reached roughly $26 across about 200 loop iterations (40M cache-read tokens, reads 73% of the bill) and was discovered only afterward by pricing the usage line by hand. The advisory fires DURING such a turn: `src/cost.rs` gains the crossing arithmetic as small pure functions (step_multiple = floor(estimate/step), used for both the latch's initial value and every crossing, so "already accounted for" is one piece of arithmetic; advisory_crossing returns only the HIGHEST multiple a jump cleared, never a burst; advisory_message pins the wording), and the new global `cost_advisory_step_usd` sets the step (absent = 5.0 by operator decision of 2026-08-11, 0 disables, negative or non-finite a startup error naming the field). Global rather than per-profile on purpose: a price is a provider property, a budget is a user preference, and it must not reset because a `/model` switch landed on a profile that forgot to repeat it (P1). Wiring reuses rather than duplicates the T24 gate: the new `CostRates` type IS the selection half of that gate, so constructing one proves a keyed priced selection is active and `/status` and the advisory read the same estimate through the same path. The session carries the rates (main.rs at startup from the resolved profile, replaced by `switch_provider`, exactly the way `context_window` travels) plus the validated step and the latch; the latch is recomputed, never zeroed, at all four points where past spend must stop being news (construction, seed load, `/clear`, provider switch) and is NOT persisted, being a pure function of usage and rates the session already holds, so the session file format is untouched. Accrual funnels through one `Session::accrue_usage`, and the advisory is polled at every point that both follows accrual and has a UI sink: the turn loop after each response (beside `context_advisory`, which is what makes it mid-turn), the interrupted-turn landing, and the command layer after `/compact`'s own summary call; the latch only moves forward, so overlapping polls are idempotent by construction. On by default WHEN PRICED was the explicit operator choice, since an opt-in spend alarm is off exactly when it is needed, and unpriced, keyless, and local configs can never see it (P2). No new surface: the TUI renders Notice already, and `-p` renders it as stderr `[!]` chrome, which is precisely the $26 scenario, with tests pinning that stdout stays exactly the answer. Docs, CHANGELOG, and this row; no live gate, the feature is offline-computable and T24's keyed live check still rides a future operator session (P3). Ships as v0.15.0 |
| T27 | Small-items bundle | As built 2026-08-12, the queued T13-acceptance list cleared in one pass, offline throughout. `Session::switch_provider` takes the `ResolvedProfile` instead of four of its fields plus derived cost rates: six positional parameters become three, the "a switch replaces the whole selection" rule becomes structural rather than conventional, and the next selection-scoped setting costs no signature change at any call site; `max_tokens_source` stays separate because it is the NAME the selection is active under, which only the caller knows. Byte-identical behavior, proven by the existing switch tests (P1). TUI trio: `Cell::TurnTail` carries the model captured at push time, so a `/model` hop no longer relabels every past turn in the scrollback (finding 2); the Refusal arm closes the tool cells its own stream opened, mirroring the interrupt path's FIFO pairing including the unnamed-block exemption but synthesizing nothing into history, since the refused output is discarded whole; and `--tui` against a pipe is a usage error naming `-p` and `--plain` instead of drawing a prompt it can never read and spinning at roughly 1.6 KB/s of redraw output (finding 13a; part (b), the check.sh readiness gate, shipped in v0.12.0) (P2). `/models` trio: the anthropic context enrichment falls back to dated listing entries when the active id is a bare alias absent from the listing (`claude-haiku-4-5` judged through `claude-haiku-4-5-20251001`), used only when unambiguous (one candidate, or several agreeing on one window) and always naming the dated id it matched so the inference is visible; a configured window SMALLER than the reported one gains a hint instead of silence, direction wording mirroring doctor's server-allocation check; and the "two ids on one line" report was NOT reproduced, deliberately not fixed blind, and the reproduction attempt is kept as a regression pin (P3). `temur doctor` gains an install-skew check: the first `temur` on PATH against the running binary, metadata and bytes only, PASS on the same file or a byte-identical copy, WARN naming both paths, both mtimes, and which is newer, never a FAIL and never executing what it finds, since running a binary discovered by searching PATH is exactly what a diagnostic must not do; plus docs and the CHANGELOG entries (P4). No live leg: every item is offline-verifiable. Ships as v0.16.0 |
| T28 | Skill compacting (section index) | As built 2026-08-12: a loaded SKILL.md is re-sent on every subsequent request forever, and one larger than the context-scaled tool-output cap (4,000..30,000 chars) was SILENTLY lossy, middle-elided by the central truncation with advice to "narrow the command, e.g. grep or head/tail" that is meaningless for a document the model asked for by name. src/skills.rs gains two pure functions over the file's bytes: minify() drops a frontmatter block holding only name:/description: (already relayed via <available_skills>), trims trailing whitespace, and collapses blank runs, all outside fenced code, which is copied byte for byte because whitespace is semantic in a heredoc or in Python, with "never grows" and "idempotent" pinned over a corpus; and scan_sections(), a hand-rolled fence-aware ATX scanner with HIERARCHICAL extents (a section carries its subsections) whose reconstruction invariant is pinned: intro plus every top-level section, concatenated in order, equals the minified document byte for byte, which is what licenses the "nothing is summarized or omitted" claim. Setext headings are deliberately not indexed, --- being ambiguous with a frontmatter delimiter and a thematic break (P1). ToolCtx gains output_cap, set by Registry::execute from its own T19 cap before dispatch, and Tool gains truncation_hint(), defaulting to today's advice byte-identically so the existing marker pins pass untouched (P1). The skill tool then has three modes: at or under the cap, today's <skill_content> with minified content; over it, <skill_index> with the intro verbatim plus every heading numbered with level and size (a 48,427-char skill yields an 846-char index, 1.7%); and an optional "section" argument fetching one part by number or heading text, matched case- and whitespace-insensitively against the scanned list ONLY, so it never reaches the filesystem and "../../etc/passwd" is an ordinary miss. Edge rulings all pinned: at-cap is full mode (an index is never itself truncated); a heading-less skill, or one whose prose before the first heading already exceeds the cap, stays full and is centrally truncated with the new section-oriented hint, because an index that does not fit is not an improvement; sectioning works on small skills too; an oversized single section is returned and truncated, never re-indexed (P2). Proven through the agent loop with a scripted provider (index, then a numbered section whose bytes are asserted identical to that section's slice of the minified body, then an answer), with prefix stability asserted across all three round trips, plus the beneficiary pin: one mid-size skill returns FULL with no context_window and INDEX at 8k, configuration alone (P3). DELIBERATE NON-CHANGES, each a design decision rather than an omission: NO persisted index or cache, because a pure function recomputed per call cannot be stale and needs no invalidation machinery; NO session-state dedup of repeat loads, which would be a layering violation (the tool would have to read conversation state) and would fight resume semantics, where a restored session legitimately re-reads what it needs; NO /compact integration, because post-compact re-fetching a section through the index is cheap and history stays append-only; and history STAYS APPEND-ONLY, which is what keeps the prompt-cache prefix valid and is pinned rather than asserted. Docs state the honest scale: minification saves 0.0% on tidy markdown and 2.2% on a sloppy SKILL.md, so the index, not the minifier, is the mechanism (P4). No live leg: every claim is offline-verifiable. Ships as v0.17.0 |
| T29 | Local-model coverage matrix | As run 2026-08-12, measurement only: no Rust changed, every finding recorded rather than fixed. Nine models through the nine-task eval on one day under identical conditions (compact profile, llama.cpp `server-b10068`, ctx 8192, `--jinja`, stock knobs, i686 musl-static binary in the i386 container), replacing a table whose two "verified" rows were seven-task records from 2026-07-26 and whose other two were undated "reported" hearsay. Scores: Qwen3-4B-Instruct-2507 9/9, Qwen2.5-Coder-3B-Instruct 8/9, Qwen2.5-Coder-1.5B-Instruct 7/9, Qwen3-1.7B 6/9, Qwen3-0.6B 4/9, Llama-3.2-3B-Instruct 1/9, Gemma-3-4B-it 0/9, Phi-4-mini-instruct 0/9, SmolLM2-1.7B-Instruct 0/9. Three of those zeros are not about the models: a three-way differential (system+tools, system only, user only) shows llama.cpp `--jinja` silently dropping the TOOLS array for gemma-3, Phi-4-mini and SmolLM2, whose bundled templates have no tool support, at HTTP 200 with no warning (28/28, 22/22, 35/35 prompt tokens against a Qwen3-1.7B control at 207/30), so those models are never told tools exist and invent shapes like `{"tool": "file_delete"}`. Llama-3.2-3B does receive the tools and fails differently, on llama.cpp's own grammar rejecting its output server-side. The largest movement was Qwen2.5-Coder-3B, 0/7 to 8/9, caused by a temur change and not a model one: T19's prose-call recovery now executes the plain-text calls that made it score zero, and the same feature's leading-token rule is why its 1.5B sibling still loses calls. P4 took the first live observation of T28's skill index, three models against an 11,674-char skill under an 8,192-char cap: Qwen3-1.7B walked the index to `section: "5"` and answered correctly with no hint, Qwen3-4B ignored the affordance and grepped the filesystem instead, and Qwen2.5-Coder-1.5B reached for `section` before ever seeing an index. The eval's own limits were measured too and are queued below rather than patched mid-matrix. Ships as v0.18.0 |
| T30 | Model floor, round two | As built 2026-08-12, four items from the T29 matrix, offline throughout. Finding 1: `detect_text_tool_call` now also scans for FENCED blocks anywhere in a message, strips each fence, and applies the checks it always applied to the whole-message body (parses as JSON or as its first balanced object, names a REGISTERED tool under "name"/"tool", carries an arguments-like key), first hit wins; a bare JSON object mid-prose WITHOUT a fence stays undetected on purpose, since prose quoting a call shape while discussing a plan is common and a fence is the only cheap evidence of intent. The EXECUTION predicate `extract_prose_tool_call` is byte-identical, so this converts silence into a retry rather than widening what runs, pinned both ways with the exact Qwen2.5-Coder-1.5B eval-task-8 shape (unit table plus a loop-level test whose file content proves the structured retry is what landed) and bounded by the same NUDGE_LIMIT (P1). Findings 8 and 6, two honest-output changes: `Base directory for this skill: <path>` becomes conditional in all three skill modes, emitted only when the skill directory holds an entry besides SKILL.md (one `read_dir` at render time, unlistable counts as bare), because two of three models observed against an over-cap skill were pulled off the index by it (Qwen3-4B grepped the directory and gave up; Qwen3-1.7B answered from section 5 and then wrote its answer INTO that directory), while a skill that ships playbooks or assets keeps the line and byte-identical output; and a successful `write` over a non-empty file appends "replaced N bytes of prior content", always and with no smallness threshold, sizes as u64, the read-first guard untouched because it permitted the eval-task-5 destruction correctly (the model HAD read the file) and what was missing was the trace. The T28 reconstruction invariant, index, and section selection are untouched; two pins that located a section payload by its first blank line now find it after the opening tag, one tightened to a byte-exact whole-wrapper assertion (P2). Finding 7, the operator-approved default flip: init's local template bakes `qwen3-4b`, the fallback shortlist leads with Qwen3-4B-Instruct-2507 as the primary recommendation and keeps Qwen3-1.7B second as the low-RAM choice (the table's primary row and its floor, deliberately not its top two rows), OFFLINE.md moves "(primary)" to the 4B row and marks the 1.7B the low-RAM floor, and every golden that baked the old default moved with it (init's README-recipe render, the picker's template-default and listing-failure fallbacks, two cli.rs pins); remaining `qwen3-1.7b` strings are arbitrary ids in unrelated fixtures and examples or historical records (P3). DELIBERATE NON-CHANGE: the matrix was NOT re-run. Every score in OFFLINE.md stays dated 2026-08-12 and describes the binary as it was measured. Finding 1 is expected to raise Qwen2.5-Coder-1.5B, whose lost calls it addresses, and that expectation is unverified until the next matrix pass measures it. UPDATE 2026-08-14: T31's dogfood re-run of that model scored 5/9 and neither confirms nor refutes the expectation (one model, one day, and the tasks that moved are not the ones the fix targets); the formal check still waits on a matrix pass. DISPOSITION 2026-08-15 (T32): NOT CONFIRMED at the score level and closed as unprovable by this instrument. The T32 P0 bridge run put the shipped v0.20.0 binary through the UNCHANGED harness on Qwen2.5-Coder-1.5B and scored 5/9, so across 0.18.0-era 7/9, 0.19.0 5/9 and 0.20.0 5/9 the score never rose; what the fixes demonstrably changed is the SHAPE of the failures, not the count. The T32 matrix pass then measured that model at 4/9 twice with only two of nine tasks passing both times, which means the run-to-run noise on this model is larger than any effect finding 1 could have had. Re-testing it needs a lower-variance instrument, not another pass. Ships as v0.19.0 |
| T31 | Model floor, round three | As built 2026-08-14, seven findings from operator dogfood day 1 plus a Qwen2.5-Coder-1.5B eval re-run, offline throughout except one live serve.sh check. H1: prose-call recovery executed a byte-identical resend as a fresh call every time, and eval task 8 has one model resending a single fenced `write` about sixty consecutive times until the context window overflowed, because NUDGE_LIMIT bounds nudges and FAILED executions only while successes are uncapped. `ProseRepeatGuard` remembers the last DISPATCHED call (executed or failed, since the failure text is fed back either way); a resend equal in tool name and argument VALUE is answered with a notice rather than run, the notice counts against the same cap so a stuck model ends its turn, and any change of name or argument resets the guard, key order included (serde_json runs with preserve_order, and IndexMap equality is order-independent). Structured `tool_use` repetition keeps the M2 doom-loop guard and is deliberately out of scope: no evidence of harm there. H3: eval task 7 died in three seconds at 31 output tokens because a fenced `{"name": "delete", "arguments": {...}}` matched neither predicate, both requiring a REGISTERED name, which is the false-positive killer and stays. `detect_unknown_tool_call` is a sibling of the detector rather than a widening of it, so every existing pin in `detect_text_tool_call` is literally unchanged; the loop names the bogus tool and lists the registry, never a hardcoded set, never executes, and is capped like every other nudge. It requires a FENCE and an arguments-like key, so the unfenced whole-message pin and the `{"name": ...}` package.json-fragment pin both hold; the registered paths keep priority (P1). H2: bash treated a `""` workdir as a path, failing the spawn with "No such file or directory (os error 2)", after which the model parroted that error text into its next call's arguments; empty or whitespace now means absent, a named-but-missing workdir still errors. D3: `read`'s binary refusal pointed every file type at one hint, so a PDF was sent toward `unzip -l`; known types now get a remedy they can run (pdftotext, unzip -l, zcat, tar -tf, "ask the user to describe it" for images) and unknown types keep the pre-T31 sentence byte-identically, pinned (P2). The doctor probe: llama.cpp `--jinja` drops the tools array for templates without tool support at HTTP 200 with no log line and no response signal, re-confirmed on `b10423-a94d563ed` on 2026-08-14 (gemma-3-4b 10/10, Phi-4-mini 4/4, SmolLM2 31/31 prompt tokens with and without tools, Qwen3-4B control moved), so this is current behavior rather than a fixed historical quirk; reported upstream 2026-08-14. Doctor sends one tiny completion twice, bare and with a single probe tool, and compares `usage.prompt_tokens`: identical WARNs naming both counts and the consequence, differing PASSes naming both, anything unusable is a NOTE and never a FAIL. `probe_prompt_tokens` is the THIRD and last keyless request doctor may make and takes a base URL and a model id and nothing else, so it cannot attach an auth header or touch a key file by construction; active selection only, openai-compat only, keyless only, absent under `--no-network`, capped at one generated token each (P3). D1: both prompt profiles gain one sentence telling the agent it can see the filesystem and to list or read before claiming it cannot, after qwen3-4b denied file access to a conversational "can you find it in the folder?" while holding file tools and used them at once for the same request phrased as an instruction; no golden pins the default prompt, so nothing rippled. D4: `serve.sh start <name>` against a running server printed OK and kept serving the OLD model, silently poisoning a measurement; it now fails naming both models and the stop-then-restart sequence when a model was REQUESTED (name argument or MODEL_GGUF), verified live against a stub container across all four paths, while the no-model-requested path is byte-identical (P4). DELIBERATE NON-CHANGES: the matrix was NOT re-run, so every score in OFFLINE.md stays dated 2026-08-12; native `tool_use` repetition stays unguarded beyond the doom loop; D2 (the prompt-only-no-call shape) and a serve.sh SERVER_ARGS knob are queued below, not built. VERIFIED 2026-08-15 (T32 P0): the T32 bridge run exercised all three H-fixes live against this milestone's own eval task set. H1 is confirmed and was WIDER than recorded here: the unbounded resend also ran on eval tasks 1 and 4 (62 and 60 consecutive executions, each ending in an HTTP 400 context overflow), both of which PASSED anyway, so the defect was invisible in the score and showed only as cost; task 8's input tokens fall from 321,207 to 11,530, a 96.4% reduction, and the bridge run has zero context overflows against three in the archive. H3 is confirmed, firing the unknown-tool notice exactly where the archived transcript had 31 output tokens of silence, though the task still fails, which is what firing was claimed to fix and no more. H2 remains UNEXERCISED: the model sent no `workdir` at all that run, so the empty-string path was never entered and task 6 moved on a model-side difference. The doctor tools-drop probe also got its first live leg (T32 P2), reproducing this milestone's three hand-measured counts exactly on a different server build. Ships as v0.20.0 |
| T32 | Eval harness round two + matrix refresh | As run 2026-08-15, the five surviving T29 queue items cleared and the whole matrix re-measured against the shipped v0.20.0 musl binary (sha256 `f09a3897...`), keyless throughout. Harness (`scripts/weak_model_eval.sh`, one commit): item 2, eval tasks 2 and 9 no longer print a literal placeholder for the model to copy, naming the value indirectly instead while the host-verified assertions stay byte-identical; item 3, the `max_tokens` literal becomes `EVAL_MAX_TOKENS` defaulting to 3072, verified offline not to trip llama.cpp's prompt-only ctx rejection at 8192; item 4, `EVAL_RUNS` (default 1) repeats the nine tasks with the server and pod built ONCE, writing `task<n>.run<r>.txt` and `results.run<r>.txt` and one score line per run; items 5 and 9, each task now gets a mounted state dir (`XDG_STATE_HOME`) and every FAILED task's work dir, state dir and results file are archived out of the temp tree before the `rm -rf` teardown, which stays. The state dir is a SIBLING of the work dir, not a child as first specified: mounted inside, the session JSON lands where the tasks' own assertions grep and three tasks would score against their own transcript. Item 9 is closed with the argument capture it asked for: Llama-3.2-3B emits a structurally perfect `edit` call carrying `"replaceAll": "false"`, the JSON string rather than the boolean, resends it verbatim, and dies to the repeat guard. Matrix: ten models, two runs each (the three tools-drop rows once, since a second 0/9 measures the same template), llama.cpp pin bumped to `server-b10438` across all three scripts and OFFLINE.md in a second commit before the runs. Scores as pairs, with a third run where the pair differed by 2 or more tasks (operator-invoked 2026-08-16): Qwen3-4B-Instruct-2507 9/9 9/9, Qwen3-4B-Thinking-2507 7/9 9/9 9/9, Qwen2.5-Coder-3B-Instruct 6/9 9/9 7/9, Qwen3-1.7B 7/9 7/9, Qwen3-0.6B 5/9 5/9, Qwen2.5-Coder-1.5B-Instruct 4/9 4/9, Llama-3.2-3B-Instruct 2/9 2/9, Gemma-3-4B-it, Phi-4-mini-instruct and SmolLM2-1.7B-Instruct 0/9. NOT comparable to the 2026-08-12 table: server build, `max_tokens` and two task wordings all changed at once. The headline result is item 4's, now with numbers: two models changed score between consecutive runs under fixed conditions (Coder-3B by 3 tasks, Thinking by 2) and two more held their score while the task set moved under them (Coder-1.5B kept 4/9 with only two of nine tasks passing twice), so a one-task difference between rows is not a real difference. The third runs sharpen that: Thinking settled at 9/9, but Coder-3B returned a THIRD distinct score (7/9) landing between the first two, so the tiebreak did not break the tie and the row is published as a triple rather than as a representative number. DELIBERATE NON-CHANGES: the task count stays 9 and the seeds stay fixed, so round two remains comparable to round three; no auto-third-run logic, the 2-task rule is the operator's to invoke; the three template-limited families stay in the table with their scores, since the fix is upstream at ggml-org/llama.cpp#27129. Ships as v0.21.0 |
| T33 | Tolerant scalar coercion | As built 2026-08-16, the two items T32 queued, offline throughout. P1: the four non-string scalar arguments in the tool schemas (`edit` `replaceAll`, `read` `offset` and `limit`, `bash` `timeout`) gain field-level serde `deserialize_with` helpers in `src/tools/coerce.rs`. Deliberately NOT a central value-walk at `parse_input`: a blind `"false"` to `false` rewrite would corrupt legitimate string fields, and an `oldString` of `"false"` must stay the four-character string, which is the milestone's no-corruption rule and is pinned by a test that edits a file whose CONTENT is `false`. Accepted, and nothing else: the strings `"true"`/`"false"` for a bool, an ASCII-digit string for a `u64`, and `"null"` for an `Option`. DELIBERATE NON-CHANGES: no float coercion, no trimming, no case tolerance, no sign handling, and `input_schema()` byte-identical for every tool, so the schema stays the contract and this is parse-time tolerance rather than a relaxation of what temur asks for; `"maybe"`, `""`, `"12.5"`, `"-3"`, `"True"` and `" true"` all still fail LOUDLY, with a message naming the accepted forms so the loop stays self-healing, and real floats and negatives keep their pre-T33 serde wording because non-string values are delegated to the ordinary `from_value` path. The `Option` fields also gain `serde(default)`, since naming a `deserialize_with` turns off serde's implicit missing-Option-is-None. P2: `EVAL_TASK_TIMEOUT` binds for the first time. Measured on podman 4.9.3 rather than inferred, a 30s container against a 5s bound: `timeout` (SIGTERM to the podman CLIENT) 32s and never bound, `timeout -s KILL` 5-8s but the container SURVIVES the client and keeps running in the pod, `podman run --timeout` 7s with conmon killing the container and `--rm` still removing it. So the bound is podman's own `--timeout`; the outer `timeout` stays as a SIGKILL backstop at cap+60s and is the only path that can orphan a container, hence a deterministic `--name` swept before and after each task. A killed task records FAIL with a `TIMEOUT@<n>s` note in a new fifth results field, forced to FAIL even where its assertion would have passed, since what is on disk came from a run that did not finish under the stated conditions; detection needs BOTH a nonzero exit AND elapsed at or past the cap. Default 300 to 1200, and `0` now disables the bound explicitly. P3, Llama-3.2-3B only (Qwen2.5-Coder-1.5B deliberately NOT re-measured: its one invalid-argument event is a range check coercion does not touch), 2 runs, same server build, ctx, profile, `max_tokens`, seeds and task wording, musl binary sha256 `1abf58ee...`. PRIMARY METRIC, re-enumerated over the archived session JSONs and validated first by reproducing T32's sixteen exactly: stringified-scalar rejections 16 to ZERO, by two independent counts (tool_result blocks, and the same signature anywhere in the session). Score 4/9 and 3/9 against 2/9 and 2/9, SECONDARY and read as two samples against two: the server-side peg-native grammar rejections are barely moved (9 to 8) and still dominate the row. HONEST RESIDUAL, queued below: every `offset` this model sent was a string, and while `"1"`, `"2"` and `"null"` now parse and run, the nineteen `"0"`s parse and then fail `read`'s 1-indexed range check, so on that subset a type rejection became a range rejection rather than a success. The re-measure also validated P2 from the other side: its slowest legitimate task took 434s, no run carried a timeout marker, and no published number changed. Granite-3.3-2B and Hermes-3 were still not on disk, so the matrix stays TEN rows. Ships as v0.22.0 |
| T34 | Template interop | As built 2026-08-18 from the verified template experiment of 2026-08-17 (archive `~/temur-eval-archive/template-experiment-2026-08-17/`), offline except keyless local llama.cpp. P1: `src/tools/skill.rs` declared `"section": {"type": ["string","number"]}`, and `SkillTool` is registered unconditionally, so that union type rode in EVERY tools array temur sent. llama.cpp re-renders the chat template on every request when no specialized handler matches the model, and the shipped Hermes-2-Pro template's `json_to_python_type()` opens with a dict lookup keyed on the schema's `type`; a list key is unhashable, so the render threw and the server answered HTTP 400 before the model saw anything. Stock Jinja2 raises identically: a latent bug in that template class which temur was unusually good at triggering. Now `"type": "string"`, with NO execute-path change, because tolerance for non-string spellings belongs at the argument boundary (T33) and `{"section": 2}` still works and was already pinned. The durable guard is a registry-wide test walking every tool's `input_schema` recursively across BOTH prompt profiles and asserting no `"type"` at any depth is an array. VERIFIED LIVE: the Hermes template that 400d on every request in the archive now PASSes 221 to 7156 prompt tokens against the same binary, so the union type was the whole defect. P2: `provider/mod.rs`'s tools-drop probe sent ONE synthetic minimal tool, so on 2026-08-17 it reported PASS (221 to 290) against exactly that server. The probe now builds the registry the way startup does (same skill-dir resolution, the selection's own resolved prompt profile) and serializes it through the SAME openai-compat mapping the provider uses; the amendment contract is unchanged and still asserted, there being no credential-shaped parameter to pass. `probe_prompt_tokens` returns a `ProbeOutcome` enum (Ok / HttpError with status and the server's own message / NoUsage / Unreachable) instead of an `Option<u64>` that discarded the diagnosis, with the message parsed by the streaming path's own `ErrorPayload` so every envelope shape is absorbed. New doctor arm, the Hermes catch: bare OK plus a with-tools HTTP error is a WARN quoting the server, since every real turn will fail identically; still never a FAIL, and a failing bare request stays the NOTE class. UNPLANNED FINDING, caught by the live smoke: sending the real definitions makes the server prefill ~24KB of tool text, measured 4814 prompt tokens at 22.6 ms/token, 106 seconds, on this CPU-only machine, which the 3s keyless listing timeout turned into a silent "no usable prompt_tokens" NOTE. The probe gets its own `TOOLS_DROP_PROBE_TIMEOUT_SECS` (300), doctor announces the probe before going quiet for it, and an unanswered with-tools request is its own NOTE naming which request went unanswered. That prefill is not invented cost: it is what the first real turn pays for the same bytes, and it warms llama.cpp's prompt cache for that turn. P3: `CHAT_TEMPLATE_FILE` in `serve.sh` and `weak_model_eval.sh` (validated at preflight, mounted read-only at a fixed destination, passed as `--chat-template-file`); unset is byte-identical to before, `offline_demo.sh` is deliberately excluded as a fixed acceptance demo on a known-good model. Loud banner at bring-up and again at the end, plus a template header on every archived results file. `serve.sh`'s already-running comparison used a bare `{{range .Mounts}}{{.Source}}{{end}}`, which concatenates every mount source and would have broken the moment a template joined the model; mounts are now selected by destination, which also extends the T31 D4 mismatch check to the template for one more inspect. DEVIATION: that template mismatch FAILs like the model mismatch rather than WARNing as the plan worded it, because a running server with the wrong template poisons a measurement exactly the way the wrong model does and the stop-then-restart remedy is identical; the planning session can reverse it in one line. P4: OFFLINE.md stops implying the three 0/9 models cannot drive tools, per-model causes recorded (Phi-4-mini's bundled template reads a per-message `tools` key and never the top-level variable, publisher report drafted 2026-08-18, not yet filed; the defect is still live in the published `tokenizer_config.json` as of 2026-08-18; SmolLM2 has no tool branch at all; gemma-3-4b unresolved), plus a separately captioned substitute-template subsection carrying Phi 4/9, SmolLM2 2/9, gemma 0/9 and stating plainly that those are NOT comparable to the native-template matrix. DELIBERATE NON-CHANGES: no eval re-run, every published matrix score is untouched and still dated 2026-08-15/16; the substitute-template numbers are one run each and published as such; the `skill` execute path, `SkillParams` and `section_ref` are unchanged. Ships as v0.23.0 |
| T35 | Small items bundle | As built 2026-08-19, four items, offline except two keyless public fetches (Anthropic's pricing page, models.dev). P1: the baked Claude Sonnet 5 list price moves 3.0/15.0 -> 2.0/10.0. T24 baked the STANDARD rate on purpose and was correct to at knowledge-of-record 2026-08-07, because the $2/$10 launch pricing was introductory through 2026-08-31 with an increase to $3/$15 scheduled for 2026-09-01; Anthropic has since recorded $2/$10 as the standard price and cancelled that increase, so the baked pair was overstating every sonnet estimate by half. Verified on the pricing page directly, not from memory or from the bundled model-reference skill, whose cached table still carried the old state. Moved in lockstep across the wizard and --add goldens, the T24 per-model price assertion, the tests/cli.rs golden and the USAGE recipe and prose; the T24 not-all-equal pin still holds (inputs 10/1/5/2, outputs 50/5/25/10). Fable, haiku, opus, all four windows and the 0.1x/1.25x cache multipliers were re-checked and are unchanged, so only sonnet moved. One unplanned site: tests/agent.rs called 3.0/15.0 "Anthropic list rates for the sonnet tier" where the values are arbitrary, so the COMMENT was corrected rather than the numbers, keeping the asserted dollar strings byte-identical. P2: `scripts/metadata_drift.sh`, a report-only models.dev cross-check, added because nothing in the repo would have caught P1. It parses the baked 5-tuples out of the ANTHROPIC_PROFILES const at run time rather than keeping a second copy of the table, since a second copy is one more thing that goes stale; a parse miss is LOUD rather than a silent pass, so it can never report a clean run while checking nothing. python3, not jq, which is not installed here. Deliberately NOT wired into check.sh or release.sh, because a gate that reaches the network fails for reasons unrelated to what it gates; the RUNBOOK publish preflight calls it by hand and records the outcome, and a DRIFT does not block a ship, it gets a recorded decision. Live run prints 4x PASS and models.dev independently confirms the corrected sonnet 2/10; the drift arm, fed the pre-P1 values, reports "input baked 3 vs models.dev 2", so it demonstrably catches the defect that motivated it. P3: the D2 promise-then-stop nudge, dequeued from the T31 list above. Detection is three ANDed conditions, an EndTurn through the recovery arm with no other predicate matching, ZERO tool calls dispatched anywhere in the turn, and one of seven fixed future-intent phrases in the last 150 CHARACTERS of the message. The tail rule is the false-positive design the queue entry asked for: position is what separates "I will now summarize:" plus a summary, a finished answer, from the same phrase as the last thing written, a stalled turn. Prose-call recovery counts as a dispatch. Bounded at one extra request by NUDGE_LIMIT, no new config. P4: three RUNBOOK acceptance headings reading "(stage 1 only, NOT released)" reworded, since all three versions shipped and the headings asserted a state that stopped being true; the records themselves are untouched. Ships as v0.24.0 |
| T36 | Futile-call loop guard | As built 2026-08-23, one item dequeued from the T33 list below, offline throughout. The three existing loop guards are each narrow by construction and the archived rotation cleared all three: the doom-loop guard needs three IDENTICAL CONSECUTIVE calls, the T4 alternating-pair guard a strict `A,B,A,B,A,B` over a six-deep window, and T31's `ProseRepeatGuard` is the prose path only. P1: a dispatched structured call is FUTILE when its per-call `{name}:{input}` fingerprint AND a u64 hash of its result text both repeat an earlier call from the same turn. That is the lack-of-PROGRESS discriminator the queue entry demanded rather than a repetition count, and it is sound because temur is single-threaded: between two calls in one turn nothing can have changed the answer unless a call in between did, and then the result differs. The result hashed is what the MODEL sees, errors included, which is what makes the nineteen byte-identical range errors count. The counter is global to the turn, not consecutive, so one timestamp-varying call in a rotation cannot launder the rest. At 6 one self-healing notice rides the same user message as the results it is about, appended AFTER `all_errored` is decided so the T4 consecutive-failure cap still sees a batch of pure tool results; at 18 the turn stops, and the gap is deliberate headroom for the notice to work. The honest false positive is a model deliberately POLLING an external condition whose answer has not changed, which is why the first response is a notice and not a stop. Tests are loop-level MockProvider runs: the archived rotation shape notices at the 6th futile dispatch, keeps executing, and stops at the 18th; changed results, reread-after-edit and a ten-file edit rotation never count; identical failures do, isolated by a rotation whose only succeeding call changes its output every time. DELIBERATE NON-CHANGES: the doom-loop, alternating-pair and `ProseRepeatGuard` paths and their pinned wordings are byte-identical, and the guard covers structured dispatches only, the prose path keeping `ProseRepeatGuard`. P2: docs. Re-simulated against the archived history the notice would have landed at call 13 of 77 and the stop at call 28, ending the turn at an estimated 13% of the recorded 440,983 input tokens. Ships as v0.25.0 |
| T37 | Harness comparison | As run 2026-08-24, offline except installing the two competitor builds. Two deliverables in `docs/COMPARISON.md`: a footprint table and a local-model differential against RELEASED opencode 1.18.21 and codex-cli 0.149.0, all three driving one pinned llama.cpp server (`server-b10438`, digest recorded) on one x86-64 host at ctx 12288. Task prompts are byte-identical BY CONSTRUCTION: `scripts/harness_compare/tasks.sh` is generated from `weak_model_eval.sh` and a drift test in `check.sh` compares raw source bytes every gate run. HEADLINE, Qwen2.5-Coder-3B: the model emits ZERO native tool calls against this server build in any transcript under any harness, writing the call as prose instead in at least three improvised shapes. temur 8/9 + 9/9 carried WHOLLY by prose-call recovery (20 and 67 recoveries, zero native calls); codex 0/9 x2; opencode 0/9 x2. Verified at the wire with no harness involved (one request, temperature 0, one tool: `finish_reason: stop` and a fenced JSON blob, where Qwen3-4B returns a native `tool_calls`), and the template is NOT the cause, which is the opposite sign from T34's Phi-4-mini finding: this template does render `tools` and does demand `<tool_call>` tags, and the model emitted the template's own placeholder syntax literally instead of complying. Qwen3-4B, where tool calls are native: temur 9/9 x2, codex 8/9 x2 (t7 reproducible, the rm written inside a prose fence), opencode 7/9 + 6/9. Methodology: FRESH SERVER PER TASK after six kernel OOM kills under a per-cell server, adopted on observed effect (anon flat) and NOT on a mechanism, which was never instrumented; ctx 12288 not the planned 16384 for the same reason; 2 runs per cell with a third on spread >= 2 (never triggered); durations exclude server-ready. Moving to per-task servers changed ONLY opencode (4/9 single run -> 7/9 + 6/9) and left temur and codex byte-identical, so the change favoured the competitor, not the home team. Also measured: prompt sizes 2761 / 7413 / 7276 tokens server-side (fresh server per harness, because prefix cache undercounts); footprint 7.5 MB / 258 MB / 184 MB, peak harness RSS 37.1 / 119.2 / 842.9 MiB, warm cold start 0.03 / 0.23 / 2.48s; and off-box connections during a keyless local-only task, where temur opened none and both competitors opened some. Home-turf disclosure leads the page and every losing cell is published. Ships as v0.26.0 |
| T38 | Recovery-disabled control run | As run 2026-08-25, one item dequeued from the T37 queue above, offline throughout. Turns `docs/COMPARISON.md`'s "without it temur scores what the others score" from an inference into a measurement. P1: a FOURTH harness value, `temur-noprose`, in `scripts/harness_compare/`. Same 0.25.0 binary (sha256 `83bc69cf...`, verified against the published x86_64 asset before the runs), same adapter, same flags, same cwd, same config template with ONE added field, `"prose_tool_calls": false`. That is T19 P3's off switch: detection and the corrective nudge stay ON, only EXECUTION of a prose-written call is removed, so exactly one thing varies. Deliberately a harness NAME rather than an env knob, because the name is what indexes the archive cell dir, the ledger line, the already-scored skip guard and the closing summary, and an env knob would have left two identical-looking temur cells distinguishable only by an operator's memory. `adapter_temur_noprose` DELEGATES to `adapter_temur` rather than copying the command line, so the two cannot drift. `matrix.sh` gains `HARNESSES`, defaulting to the T37 three in the T37 order so an unset value reproduces the published matrices unchanged; both scripts validate against a closed list and fail BEFORE a cell dir exists, before the heavy-job lock is taken and before a model loads. `results.txt` gains a comment-prefixed header carrying `prose_tool_calls=` for every temur cell. `tasks.sh` and `tests/harness_compare_drift.sh` UNTOUCHED, so every published score stays comparable. P2: same conditions as T37 (server-b10438 digest `sha256:190813e8...`, ctx 12288, `--parallel 1 --jinja`, fresh server per task, heavy-job lock held, nothing else on the box). A preflight probe established FIRST that the pinned binary honours the field rather than ignoring it, since `Config` has no `deny_unknown_fields` and a clean parse would have proven nothing. RESULT, Qwen2.5-Coder-3B: 0/9 and 0/9, spread 0, against the same binary's 8/9 and 9/9 with recovery on and codex's and opencode's 0/9 x2. The inference was right. The control is also unusually clean: all EIGHTEEN tasks failed, prose-call recovery notices were ZERO by construction and asserted over the transcripts, and native structured dispatches were ZERO, so the model never once answered a nudge with a real tool call across 36 nudges (`NUDGE_LIMIT` 2, hit in every task). A nonzero control score would have been nudge-attributable rather than noise, execution being the only other path; there is none to attribute. Not a crash and not a timeout either: the control cells are the FASTEST in the table, 7.0 and 7.0 min against temur's own 9.4 and 16.1, because nudge-twice-and-stop is less work than executing. Qwen3-4B-Instruct-2507, the cheap half and the one that could have embarrassed the design: 9/9 and 9/9, zero nudges, zero recoveries, 17 and 15 native dispatches, 12.3 and 11.8 min against recovery-on's 13.0 and 12.4. Recovery is inert where native calls work. Spread 0 in all four cells, so the third-run rule never fired; no VOID cells. The analysis script's counters were validated by reproducing T37's published 20 and 67 recoveries and zero native calls on the archived recovery-ON cells before being trusted on the new ones. DELIBERATE NON-CHANGES: no product code, no test, no task wording; the published T37 tables are untouched and the control is added beside them, not merged into them. HONEST LIMIT, stated on the page: one model emits prose calls and ignores correction, which is two behaviours at once, so the control says nothing about a model that emits prose calls but DOES respond to a nudge. Ships as v0.27.0 |
| T39 | Terminal-Bench row | As run 2026-08-24 to 2026-08-26, shipped as v0.28.0; THIS ROW WAS ADDED A CYCLE LATE, in the T40 rider, having been missed at the time. temur's first appearance on an externally authored suite: Terminal-Bench 2 driven by Harbor 0.22.0, a 16-task subset pre-registered by a mechanical rule before any score was seen, the same local Qwen3-4B and pinned llama.cpp server as the other tables, two runs each for temur, codex and opencode. Bring-up was rootless podman with user-level docker/docker-compose clients pointed at the podman socket, since Harbor shells out to the docker CLI rather than the API socket. HEADLINE: pass rate does not separate the three harnesses at this model, 1/16 vs 1/16 vs 0-to-1/16, with exactly one task solved and all three solving it. Timeouts and wall clock DO separate them and no cause is attributed to the wall clock. The first temur matrix was INVALID and is disclosed on the page rather than quietly replaced: the adapter piped each instruction into `temur --plain`, which reads one line per turn, so temur received only the first line of the 12 multi-line instructions while the competitors received the whole thing; temur's 32 cells were re-run with one-shot `-p` and the competitors' were not, because their delivery was never broken. A product finding derived from the invalid cells was withdrawn and the ROADMAP entry built on it removed with a dated correction. Two product findings survived and are dequeued by T40 below (F4 no unattended compaction, F5 a killed run loses its session); F1 (addressing an absent user) remains queued. Evidence: `~/temur-eval-archive/t39-terminal-bench/`. |
| T40 | Unattended runs | As built 2026-08-27, two product findings dequeued from the T39 queue below, both seen on both boxes, offline throughout. P1: when the context advisory would fire and `auto_compact` is on, the session compacts ITSELF at the next safe point and continues the turn instead of printing advice nobody will read. The safe point is the top of the next round-trip, after tool results are appended and before the request is built, never the advisory site, where the last response still has unanswered `tool_use` blocks. Auto-compaction gets its OWN history rule and `/compact` is untouched: `/compact`'s verbatim tail reaches back to the last plain user message, which mid-turn IS the task prompt, so the whole turn would be tail and the compaction would free nothing, which is exactly how the T39 cells died. The auto rule cuts inside the turn instead: task prompt verbatim, summary pair, last 2 round-trips, cut at a `tool_use`/`tool_result` boundary. Five invariants pinned as unit tests (prompt leads byte-identical; every retained `tool_use` has its `tool_result`; the cut is at a pair boundary; exactly K round-trips retained however long the turn; a turn with fewer than K+1 round-trips is not compacted), plus a fail-closed decline for any history that is not whole pairs. Bounded at 3 per turn, after which the existing advisory prints byte-identical to today and the request goes out as it would have, which may 400 and that is the honest outcome. Enablement is `auto_compact: Option<bool>` on the BASE config only, no profile-level field, resolved against the invocation mode: explicit wins, else one-shot `-p` true and plain REPL/TUI false. P2: the session file is written after every round-trip rather than once at turn end, so a `SIGKILL` costs at most the request in flight; the write moved into the session as an optional persist target, `save_after_turn` stays as the final save with turn-end behaviour byte-identical (pinned), and the save-failure notice stays once per PROCESS by sharing one latch instead of two. `--mock` still writes nothing. P3: `release.sh` now emits the exact `gh release create` invocation with `--title` taken from the annotated tag message, so the release title and the tag message cannot drift (v0.21 through v0.28 shipped bare titles; old releases are NOT retitled), plus docs. Tests 723 -> 744, full `check.sh` green at every phase. RIDER (same cycle, 2026-08-27): the resume seam now compacts too, using the EXISTING `/compact` rule since before a turn begins the whole pre-turn history is exactly what should fold and invariant (e) does not apply, which closes a gap where `--continue -p` over an already-full seed latched the advisory at the seam and could never auto-compact; foldability moved to the advisory site so a turn never announces a compaction it then does not perform; and the auto path got its own outcome line in round-trips and bytes, because the reused `/compact` message counts could read "7 message(s) summarized into 7" for a real fold. `/compact`'s own outcome line is unchanged. Tests 744 -> 753. |
| T40.1 | Post-ship review fixes (v0.29.1) | PATCH on T40, not a new milestone: no new capability, only defects in what T40 shipped. As built 2026-08-29 from a code review of the shipped v0.29.0 range (`5f18325..b961a83`), seven findings, all seven verified against the tree by the planning session before any was acted on, three commits. F1 (HIGH): `turn()` captured `turn_start` once and never moved it, but a fold rewrites history as `[prompt, summary, resume, tail]`, so the SECOND fold of one turn was handed a stale index, kept a `tool_result` as "the prompt", dropped the real prompt (invariant (a)) and opened history with an orphan `tool_result` whose `tool_use` it had just folded away: a hard 400 on both wires, written to the session file by the P2 saves. Only reachable when the turn does not start at the top of history, which is every resumed or later REPL turn including `--continue -p`, the invocation T39 F4 motivated auto-compaction for. Nothing caught it because the entire auto-compaction corpus compacts from an EMPTY history, where the stale index is 0 and correct by accident: fail-open family entry six, in the RUNBOOK beside T37's three and T39's two. F2: a crossing with too few round-trips to fold said nothing at all, and in one-shot `-p`, the mode where auto-compaction defaults ON, there is no later turn to carry it, so the run printed no warning and then died on the next request; the ordinary advisory now prints at turn end, latch deliberately unconsumed, which is what `docs/USAGE.md` described throughout. F3: the session-file trim notice had no latch while the save-failure notice beside it did, and P2's two writes per round-trip turned one line per turn into up to a hundred. F5: `release.sh` read the release title from `%(contents:subject)`, which for a LIGHTWEIGHT tag reports the COMMIT subject, so the guard against a non-annotated tag passed the exact mistake it exists to catch; now gated on `%(objecttype)` as well. F6: the stray zero-byte `oom` at the repo root is removed and identified as a rider-2 builder-session artifact, closing the tracked copy of the v0.26.0 residual but NOT the three 2026-08-24 sightings that predate it. F7: `Session::context_advisory()` deleted, no production callers left after the T40 rider. F4 (two full serializations and atomic writes per round-trip in `persist_now`) is NOT fixed: it is a design trade against the crash-safety that is the point of T40 P2, and it is queued above under "Queued from v0.29.1" with the measurement it needs first. Tests 753 -> 756, full `check.sh` green first try at every commit. |
| T41 | Prompt floor | As built 2026-08-30, dequeuing **F6 (T40)**, whose two candidates were "select the compact profile automatically below a `context_window` threshold" and "report the floor in `doctor`". Both built; the operator approved the default flip on 2026-08-30. P1: `prompt_profile` accepts `"auto"` | `"full"` | `"compact"` and an ABSENT field now means `"auto"`, which is the new default. Auto resolves to compact when a `context_window` is configured and strictly below 16384, to full otherwise (an unknown window included, since guessing smaller would trim descriptions on a model that never needed them); an explicit value is never second-guessed at any window. One pure function over `Option<u64>` is the only path from a window to a profile, and `PromptProfileSpec` splits spelling validation from window resolution so a typo in the GLOBAL field is still a startup error while each selection resolves against its OWN window. `ResolvedProfile` gained `prompt_profile_source` (`Explicit`/`Auto`), read only by reporting: one startup line when auto picks compact, the same line from the same function on a `/model` switch that lands there, and `/status` becoming `compact (auto)` / `full (auto)` / `compact` / `full`. This DELIBERATELY reverses the explicit-only contract pinned in three places through v0.29.1 (the `PromptProfile` doc comment, the config resolution test, `docs/OFFLINE.md`), all three changed in place. RIPPLE, stated in the commit and the docs: any config with a window below 16384 and no explicit `prompt_profile` gets compact descriptions from this release on, `temur init`'s local template included. P2: `doctor` reports the prompt floor for the active selection, an offline estimate always (system-prompt plus definition bytes over 4) and a MEASURED figure under the tools-drop gate (one extra one-token POST carrying the real system prompt and the real definitions); PASS below 40% of the window, WARN at or above, never FAIL, and a WARN on an already-compact selection points at `context_window` instead. `probe_prompt_tokens`/`tools_drop_probe_body` gained `system: Option<&str>`, with `None` byte-identical to the pre-T41 body so the T34 tools-drop baseline cannot move. `DEFAULT_SYSTEM`/`DEFAULT_SYSTEM_COMPACT` moved from `main.rs` into `src/prompt.rs` byte-identically. The estimate NOTE deliberately does NOT quote the planned "under-reads by 15-30%": measured against this checkout the estimator reads 7,240 where F6 counted 6,991, 4% HIGH, so no percentage is defensible from one calibration point. Tests 756 -> 779, full `check.sh` green first try at every phase. Ships as v0.30.0. **Three defects in it were fixed as v0.30.1; the threshold shipped here (16384) is NOT the one that stands, see T41.1.** |
| T41.1 | Post-ship review fixes (v0.30.1) | PATCH on T41, not a new milestone: no new capability, only defects in what T41 shipped hours earlier. As built 2026-08-30 from a code review of the shipped v0.30.0 range (`049085e..12cd7ec`), three findings, all three verified against the tree by the planning session before any was acted on, one commit each. R1 (MEDIUM, the reason this is a release and not a note): `PROMPT_AUTO_COMPACT_BELOW` and `doctor`'s `PROMPT_FLOOR_WARN_PERCENT` disagreed BY CONSTRUCTION. 16384 * 40% is 6,554, below the 6,991 tokens the full profile actually costs, so every window in [16384, 17478) measured (and [16384, 18100) estimated) got `full` from the auto rule and then a WARN against that same selection from `doctor` in the same run, telling the user to set `prompt_profile` to `"compact"` and undo the choice temur had just made. 16384 is exactly what `temur init` writes from a 16k llama.cpp `/props` allocation, so a fresh `init` followed by `doctor` produced the contradiction on the wizard's own output. Fixed by DERIVING the threshold from the warning line instead of picking it for roundness: 20480, the smallest round window at which the full floor sits under 40% (34% measured, 35% estimated), with the tie pinned by a test that runs the shipped estimator over the real full-profile prompt and the real registry at exactly the threshold, so changing either constant or growing the prompts fails loudly. The WARN itself was deliberately NOT softened for an `Auto` choice: a 44% floor is a 44% floor, and a report that excuses a number because the tool picked it is worth nothing. RIPPLE, same shape as T41's own: a config with a window from 16384 to 20479 and no `prompt_profile` moves from the full descriptions to the compact ones. R2 (LOW/MEDIUM): the floor probe carries the system prompt AND every definition, which makes it the largest prefill a doctor run asks for, and it runs FIRST, unannounced, where the tools-drop check right after it prints a NOTE and flushes before its own pair for exactly this reason; v0.30.0 could go silent for up to 300s with nothing said, and took the worst case from two large prefills to three. It now announces itself in the same style, on the networked path only, and the definitions the two probes share are built once per run instead of twice. R3 (LOW): `hop_switch` computed the auto-compact notice and emitted it on both success paths but dropped it in the arm where `raw_override` failed, although that arm's own comment says the activation stands and an activation swaps the prompt profile: a user who hopped onto an auto-compact profile and whose model override then failed was left on the compact prompts with only a failure notice. VERIFIED LIVE, not just reasoned: `~/temur-eval-archive/t41-live/REPORT.md` records the fixed binary against llama.cpp `server-b10438` (Qwen3-4B-Instruct-2507, ctx 12288) picking compact at 16384 and PASSing at 16%, while the installed 0.30.0 on the same config WARNs at 42% and advises compact. Tests 779 -> 783, full `check.sh` green first try at every commit. |
| T42 | Context overflow recovery | As built 2026-08-31, dequeuing all three **desktop experiment 5** items plus the **T41** startup-probe item and the **v0.30.1** `max_tokens` item, offline throughout. Exp-5 decomposed temur's five remaining context-exhausted cells out of 32 into three mechanisms, and the answer is one reactive fix, two predictive ones, and two diagnostics. P1, the headline: a send that fails with a parsed wire kind of exactly `exceed_context_size_error` is recovered ONCE and retried ONCE, where before it was terminal. Arm (a) is the ordinary fold when `auto_compact` is on and the turn already holds enough round-trips, with the F1 `turn_start` reset; arm (b) is the class a fold cannot reach at all, halving the LARGEST `tool_result` in place with the T19 head+tail elision shape and a marker addressed to the model. Arm (b) is what the `gcode-to-text` cells needed: both died on round-trip ONE, where nothing is foldable and where a fold would have kept the oversized result in the verbatim tail regardless. Only `ToolResult` blocks are candidates, so the prompt-verbatim invariant holds; below a 1,024-char floor recovery declines. At most one recovery per send, counted against the same `MAX_AUTO_COMPACTIONS_PER_TURN` bound, no re-examination of the retry, and every failure inside the path propagates the ORIGINAL provider error (the T40 fail-open discipline). Both trigger lines are STABLE, greppable markers, because desktop experiments read them. P2: the crossing check runs a second time immediately before each request, folding a chars/4 estimate of the trailing non-assistant messages into `last_context_used`, which is one round-trip stale by nature; same thresholds, same latch, so one crossing still gets one speaker. Documented honestly rather than tuned: chars/4 is an average, the gcode cells measured ~1.2 chars/token, this alone would still have missed them, and P1 is the backstop. P3: the AUTO path's summary call now carries `history[..tail_start]` instead of everything, since the tail survives verbatim in the result; `adaptive-rejection-sampler` r2 is the evidence, its summarize request rejected at 13,518 tokens against a 12,288 window. `/compact` and the resume seam keep full history, because both are fail-closed and discard everything but the summary. P4: startup runs the T22 keyless `/props` GET for an `openai-compat` selection with no key file and no configured window, outside `--mock`, and feeds the answer to the resolved selection, `session_cfg.context_window`, the T19 registry cap, and the `"auto"` prompt rule; in-memory only, a configured window is never probed over, a miss is silent. P5: a `doctor` WARN when `max_tokens > context_window`, naming both numbers and the fix, never a FAIL. DELIBERATE NON-CHANGES, all recorded: `/compact` untouched (fail-closed, discards everything but the summary); the T19 cap formula untouched (its ~4 chars/token assumption is what dense content defeats, and changing it moves every model's tool output, so it is its own milestone if ever); and NO provider-general error taxonomy, since P1 classifies llama.cpp's kind alone and a wrong classification would resend a request rejected for some other reason. Ships as v0.31.0 |
| T43 | The TUI learns what a paste is | As built 2026-09-01, dequeuing the FOUR paste-thread items from the laptop dogfooding queue below; the LaTeX/math item is deliberately left queued, being the head of a list the operator has not finished writing. All four symptoms were downstream of one fact: the TUI had no concept of a paste. P1: `render_loop` drains every already-queued terminal event and draws ONCE for the batch (cap 4096/iteration, remainder deferred, nothing dropped), so redraw cost is bounded by frame rate instead of by paste length; both scripted event sources decline the zero-timeout drain polls so their readiness contracts, and the two flake modes those close, survive unchanged. P2: while busy, a batch containing Esc or Ctrl+C collapses to that one key and the rest is discarded, keys BEFORE it included, so interruption is O(1) in paste size and the discarded text neither pollutes the input line nor starts a new turn; an open approval prompt is excluded (its keys are a modal y/N answer). P3: `force_quit_armed: bool` becomes `armed_at_ms: Option<u64>` with a 2000ms window, so a second busy Ctrl+C force-quits regardless of intervening keys; three existing tests asserted the old any-key disarm and now assert the opposite. P4: bracketed paste enabled after `try_init` and disabled before every restore (panic hook included); `Event::Paste` inserts at the cursor with CRLF/CR normalized to LF and control characters other than `\n`/`\t` stripped, never submitting; Enter END-trims only, so one multi-line prompt keeps its interior newlines and its leading indentation; slash-command detection is single-line only; `draw_input` shows each newline as a dim one-column return glyph, with the scroll window and cursor measured through the same helper. Multi-line `Cell::User` rendering and multi-line history recall were VERIFIED (wrap() already hard-breaks on `\n`) and pinned rather than rebuilt. P5: the Esc regression pin the queue asked for, driving the operator's exact shape (Esc plus queued text delivered as one batch into a running turn) and asserting one interrupt, no second turn, and no surviving queued text. check.sh gains a bracketed-paste pty smoke on both the gnu and musl paths, riding the existing fifo harness through a real `ESC[200~...ESC[201~`, and every TUI smoke now asserts `ESC[?2004h`/`ESC[?2004l` in the stream so the mode is proven on and off against a real terminal. Five phase gates, all ALL CHECKS PASSED first try; 48 suites 1833 -> 1923 passed. Ships as v0.32.0. |
| T44 | Overflow recovery learns whether its fold worked | As built 2026-09-01, dequeuing the TWO work items from the desktop experiment 6 queue below; the arm-(b) calibration bullet beside them is recorded evidence and was deliberately NOT queued. Offline throughout, no live model. Exp 6 was the first live differential of T42's recovery: 5 firings across 32 cells, 5 retries, arm (b) 2 for 2, arm (a) 0 for 3, and the transcripts named the mechanism. P2, the headline: `recover_from_context_overflow` now reads the `before_bytes`/`after_bytes` its own `Compacted` outcome already carried. A fold that freed at least `before_bytes / OVERFLOW_FOLD_MIN_FREED_DIVISOR` (16, so 6.25%) returns `Compacted` as before; one that freed less prints a STABLE greppable marker and falls through into arm (b). Arm (a) still goes FIRST, because a fold that works is cheaper than elision and lossless. The divisor is DERIVED, not picked for roundness: exp 6's three useless folds freed at most 0.3% of `before_bytes` (`+95`, `0`, `-62` bytes) and its working folds freed 7-39%, and 1/16 sits in the empty band between them. The decision is one pure function, `overflow_fold_freed_enough`, so the boundary is pinned at 16000/15000 against 16000/15001 rather than inferred from a whole turn, and both measured bands are pinned against it by their real figures. `OverflowRecovery::Elided` gained `folded: bool`, which is not cosmetic: a fall-through rewrote history to `[prompt, summary, resume, tail]` and therefore owes the caller the same F1 `turn_start = 0` reset arm (a) gets, while the turn is still owed the truthful report that a result was elided, and neither existing variant could say both without lying about one. Everything else is unchanged and pinned: one recovery per send, one increment of `auto_compactions`, one retry, fail-open (arm (b) declining after an insufficient fold propagates the ORIGINAL server error and sends no retry, with the fold left applied exactly as the `Failed` path has always left its work behind), and a cancel during the recovery summary still returns `None` and starts nothing else. `OVERFLOW_ELIDE_NOTICE` still prints after the new marker, because that line is how desktop experiments count arm (b) firings and a fall-through IS one; all three markers are now pinned byte-for-byte. P3: `compact_pending: bool` becomes `Option<(used, window)>`, both set-sites carry their measured values and print nothing, and the safe point prints `auto_compact_notice_text` immediately before running the fold, which makes announcements equal folds attempted BY CONSTRUCTION. That closes exp 6's `started=1 completed=0` cell, where the advisory site announced, the model answered with plain text, and the one-shot `-p` turn ended before the safe point; the DECISION stays at the crossing site (foldability is still tested there), the latch is consumed there exactly as before, and a turn that ends holding a pending crossing now says nothing rather than something false. P1 was the ROADMAP queue section below, P4 the docs. DELIBERATE NON-CHANGES, all recorded: arm (b)'s halving formula untouched (live evidence says it works: `12433 -> 6459` converted the `gcode-to-text` class in both runs), the T19 cap formula untouched for the reason T42 gave, no provider-general error taxonomy, no prompt-profile change. HONEST LIMIT, stated in the docs and the RUNBOOK as well: whether this gate actually converts exp 6's three fail-open cells is NOT measured here. Exp 6 did not run that arm, and this milestone ran no live model at all; that is the next desktop experiment. Tests 1923 -> 1953, full `check.sh` green first try at every phase. Ships as v0.33.0 |
| T45 | The conversational pair | As built 2026-09-03, two items from the operator's own use: the LaTeX formatting bullet dequeued from the laptop dogfooding section below, and D12 from the 2026-09-03 dogfood sheet. Both were specified as DETERMINISTIC on the recorded ground that a prompt sentence is advisory where a mechanism is exact, and that the compact prompt floor is already 2,715 tokens against an 8,192 window (measured 2026-08-31); the prompt-sentence alternative for each is a DELIBERATE NON-CHANGE, and for P1 the reasoning held while for P2 the live evidence undercut it (see the finding below). P1: math is not CommonMark, so `$...$`, `$$...$$`, `\(...\)` and `\[...\]` are untagged and every delimiter, backslash command and `^` reached the screen as literal source. The pass recognizes the four forms, drops the delimiters, maps the commands to Unicode and lifts whole `^`/`_` runs. TABLE AS BUILT: operators and relations (`\int` int, `\iint`, `\iiint`, `\oint`, `\sum`, `\prod`, `\coprod`, `\sqrt`, `\cdot`, `\times`, `\div`, `\ast`, `\pm`, `\mp`, `\leq`/`\le`, `\geq`/`\ge`, `\neq`/`\ne`, `\approx`, `\equiv`, `\cong`, `\sim`, `\simeq`, `\propto`, `\ll`, `\gg`), arrows (`\to`, `\rightarrow`, `\leftarrow`, `\leftrightarrow`, `\Rightarrow`, `\Leftarrow`, `\Leftrightarrow`, `\mapsto`, `\implies`, `\iff`, `\uparrow`, `\downarrow`), analysis and set theory (`\infty`, `\partial`, `\nabla`, `\forall`, `\exists`, `\nexists`, `\in`, `\notin`, `\ni`, `\subset`, `\subseteq`, `\supset`, `\supseteq`, `\cup`, `\cap`, `\setminus`, `\emptyset`, `\varnothing`, `\neg`, `\land`, `\lor`, `\therefore`, `\because`, `\angle`, `\perp`, `\parallel`, `\circ`, `\bullet`, `\star`, `\prime`, `\degree`, `\ldots`, `\dots`, `\cdots`, `\vdots`, `\aleph`, `\hbar`, `\ell`, `\Re`, `\Im`), the full lowercase Greek set with its `var` spellings, and the eleven uppercase Greek letters that differ from a Latin glyph; `\,`, `\;` and `\:` become one space and `\!` renders as nothing; the text operators `sin cos tan cot sec csc arcsin arccos arctan sinh cosh tanh coth exp log ln lg det gcd arg deg dim ker max min` lose their backslash, while `\lim`, `\sup` and `\inf` deliberately do NOT, taking limits underneath being exactly the two-dimensional placement this pass does not attempt. NO entry maps to U+2014, per this milestone's hygiene rule. TWO DEVIATIONS FROM THE BRIEF, both forced by measurement and both pinned. (a) The pass runs on the SOURCE before parsing, not on `Event::Text` as specified, because CommonMark backslash escaping runs first and destroys the input it exists to read: on pulldown-cmark 0.13.4 the brief's own acceptance example arrives as `Text("Solve $ \\int 2x \\cos(x^2)")` plus `Text(",dx $")`, the thin space already reduced to the stray comma the queue entry below noticed in the operator's paste, and the closing delimiter in a different event from the opening one. `\(...\)` disappears identically, arriving as a bare `(`. No Text-event pass can recover any of that. The exclusion contract is unchanged and now enforced by BYTE RANGE from a first offset-iterator pass: inline code spans, fenced and indented code blocks, and HTML keep their source bytes exactly, pinned both ways. (b) The currency guard is SIGNAL-based, because the brief's spacing rule (opening `$` followed by a non-space) forbids the padding its own acceptance example uses, and the two cannot both hold; a `$` span is math only when its interior carries `\`, `^` or `_`, so "costs $5 and $10" has no signal and passes through untouched, while the spacing rule is kept as a second guard for spans whose only signal is `^` or `_`. Parentheses are deliberately absent from both super/subscript alphabets even though U+207D and U+207E exist, because lifting them would render `x^(n+1)` as a superscripted paren followed by unlifted text, which is the half run the brief forbids; `x^2` lifts, `x^(n+1)` and `x^{q}` fall back whole, all three pinned. ACCEPTANCE: `Solve $ \int 2x \cos(x^2)\,dx $` renders `Solve int 2x cos(x squared) dx` with the integral sign, the lifted superscript two, the dropped delimiters and the de-backslashed cos, as a test. P2: the D12 scope-denial nudge, a sibling of T35 P3 with the same three ANDed conditions (EndTurn, ZERO tool dispatches anywhere in the turn, a fixed substring in the message tail), one nudge, counted against NUDGE_LIMIT, never a loop. PHRASE LIST AS BUILT, five entries: `outside the scope of`, `beyond the scope of`, `not within the scope of`, `cannot provide explanations of`, `capability to provide`. THE LIST IS THE FINDING. The brief seeded it from D12's full anchor, "outside the scope of available tools". Twelve live replays of D12's literal prompt through the same model and the same compact profile refused twelve times and never twice in the same words: the OBJECT varies (`available tools`, `my capabilities`, `code execution or file operations`, `file operations and code editing`), then the FRAME varies (`outside the scope of`, `beyond the scope of`, `outside my capabilities`, `not related to the available tools`), then the second family's verb varies (`capability to provide`, `ability to provide`, `capability to teach`). The list above is keyed on what does not vary within each family, which is the most a fixed-substring instrument can do. MEASURED RECALL, stated honestly because it is the number that matters: replays 1 to 7 DROVE the list and are not evidence; on the five HELD-OUT replays it fired ONCE. Roughly one refusal in five on this model, not the two in three the fitted set suggests. LIVE CONVERSION CONFIRMED TWICE (replays 4 and 9): the nudge fired on the refusal and the model went straight to a full, correct explanation of implicit differentiation, which is the whole claim of the mechanism and is now evidence rather than assertion. Both converted answers came back dense with LaTeX, so P2's success case produces exactly the content P1 renders; the pairing of these two items turns out to be causal and not merely thematic, which neither brief anticipated. THE TAIL CONSTANT IS NOT COPIED. The tail RULE is T35 P3's and stays, position being what separates a refusal from a mention of one, but 150 characters is measurably wrong for this class: a scope refusal closes with an offer of help, and the frame starts 117, 164 and 194 characters from the end in the first three observations, so two of three miss a 150-character window and one misses it BY TWO CHARACTERS. The constant is 300, set from the measurement, negative cases re-pinned against it. THE PROMPT-SENTENCE ALTERNATIVE WAS THEN TESTED, NOT ARGUED (P4 A/B, commissioned after the P2 recall number undercut the recorded rationale that a sentence is advisory where a mechanism is exact). ONE sentence was added to the COMPACT profile only, "Answer general questions directly from what you know; use tools only for tasks that involve files or commands.", placed after its T31 D1 file-access sibling, built UNCOMMITTED, and D12's literal prompt replayed twelve more times under conditions identical to the first twelve. The decision rule was PRE-REGISTERED before the run: 2 refusals or fewer of 12 ships the sentence, 3 or more rejects it. Both arms were counted by ONE classifier applied to both, with arm A re-derived rather than quoted, and that classifier's single judgement call (a reply that refuses and then explains counts as an ANSWER) leans AGAINST the sentence. RESULT: arm A 12 of 12 first replies refused, arm B 5 of 12. The sentence produces a large effect and MISSES THE BAR, so by the pre-registered rule it is NOT shipped, and it now stays rejected ON EVIDENCE rather than on the token-cost argument alone. Nothing in either prompt profile was changed, the T31 D1 file-access sentence is untouched, and the P2 detection code is untouched. Recorded for whoever revisits this, and explicitly NOT a reason to reopen the verdict: counting whole sessions rather than first replies, arm A ended with an explanation 2 times of 12 (its two nudge conversions) and arm B 9 times of 12 (seven that never refused, plus two of its five leaks caught and converted by the P2 nudge). Prevention and catch are complementary on this defect, and a later prompt-token decision has both numbers to work from. The twelve arm-B transcripts are archived beside the first twelve as d12-sentence-smoke-attempt1..12.log. D1 (2026-08-14) is the file-access half of this defect and its VERBATIM wording is recorded nowhere in the repo or the dogfood sheets, only paraphrased in the T31 row above, so nothing in the phrase list is derived from it. Gates: three, each under a pty, all ALL CHECKS PASSED at exit 0, teed to `~/temur-eval-archive/t45-gates/`. Live smoke transcripts, twelve of them, in the same directory. NOT RELEASED. |
| T46 | Default safety mode: mutations ask first | As built 2026-09-04, dogfooding D13 from the 2026-09-02 sheet, and the operator's own initiative: this milestone FLIPS AN INTERACTIVE DEFAULT, so an interactive session now asks before `write`, `edit` or `bash` runs where it previously just ran them. TWO OPERATOR DECISIONS, recorded as decisions rather than as findings. (1) One-shot `-p` DENIES mutations unless `--allow-mutations` is passed, failing loud rather than keeping the old permissive behaviour; the safety-first reading of D13, on the ground that a new user's first `-p` is exactly the moment the protection pays, and at the price of breaking any user script that mutates until the flag is added. (2) ALL-BASH-ASKS is accepted: no read-only command classification anywhere, because command classification is the same tarpit D13 already rejected for the danger list, and session-allow mitigates the noise. P1 generalizes the T21 seam instead of building a parallel one: `bash_approver: Option<Box<dyn FnMut(&str) -> bool>>` becomes an `ApprovalRequest { tool, summary, no_key_sandbox, danger }` answered by `{ Deny, AllowOnce, AllowSession }`, and a new `Tool::approval_site()` splits WHO asks into `None` (read, glob, grep, skill, the todo pair), `Registry` (write, edit, asked before dispatch) and `Tool` (bash, which asks for itself because its T21 question is decided inside `bash.rs` after `decide_sandbox` and asking anywhere else would put two prompts in front of one command). Read-only tools are out of the approval path BY CONSTRUCTION, via the trait default, rather than by a name list that could drift from the registry. `ToolCtx`'s approver-free default stays PERMISSIVE and byte-identical, and the flip lives at session construction in `main.rs`: moving it into `ToolCtx` would break every MockProvider test for zero safety gain, since the only entry points a user reaches go through `main`. Session allows are PER TOOL (allowing bash does not allow write). THE COMPOSITION RULE, verbatim as built: a bash command needing BOTH the T21 no-key-sandbox approval and the T46 mutation approval gets ONE prompt carrying both facts, and that composed prompt offers `y`/`N` only, never a session allow. That answer-set restriction is a DESIGN DECISION and not a concession to the tests that enforce it: sandbox-needing AND mutating is the highest-risk combination in the product, and a session-wide answer is the wrong shape for it. A session allow already held for bash answers the mutation question only; the T21 question still gets asked. The T21 wording is reproduced byte-identically inside the composed prompt in both UIs, so no T21 string changed and the STOP-and-report condition in the brief was never reached. DANGER PATTERN LIST AS BUILT, display-only: recursive `rm` (`rm ` with `-r`/`-fr`/`-rf`), `mkfs`, `dd` with `of=/dev/`, `git reset --hard`, `git clean -f`, and `shred `. A miss is cosmetic BY DESIGN, since the base rule already asked; it is never a gate and never a bypass. P2 adds `--allow-mutations` and `mutation_refusal_text`, the deliberate sibling of `SANDBOX_REFUSAL`, which arrives down BOTH approval routes because the layering split is exactly where that path could have diverged. T21 keeps precedence by construction rather than by an ordering rule: its Ask arm is only reached with an approver installed, which `-p` never has, so a keyed host with no working sandbox still refuses with `SANDBOX_REFUSAL` and `--allow-mutations` is no way around the key sandbox. PRECEDENCE between the two allow signals: either permits, and the flag wins over the config, being the per-invocation signal against the standing one; the disagreement is one-sided by construction, since nothing on either side ever asks for MORE restriction than the default. The flag is global rather than `-p` only, being the flag form of the config value. DENIAL FEEDBACK rides the existing guards with NO exemption: the denied call returns "the user declined this `<tool>` call; do not retry it unchanged - adjust the approach or finish the turn", an identical resend produces an identical result, and T36's futile-call guard and the doom-loop guard ending that turn is the DESIGNED backstop. Pinned by three MockProvider tests (identical resend stopped by the doom-loop guard at the third call; adjusted call proceeds; finishing ends the turn clean). LIVE 4B MEASUREMENT of that wording, N=8 scripted denials against Qwen3-4B-Instruct-2507 Q4_K_M on the compact profile, the D12-replay method, no pre-registered bar by design because no wording change hung on it: 0/8 immediate identical retries, 8/8 finished with no further tool call, 0 cells reached a guard. Four write-site and four bash-site denials, every cell's cwd verified byte-identical to its seeded state, protocol written before any cell ran and the classifier validated against five known-answer synthetic sessions first. Two observations recorded and not acted on: one reply was a promise-then-stop that T35 P3 correctly did NOT nudge (its trigger needs ZERO dispatches and that turn had dispatched the denied call), and one cell confabulated that a seeded file did not exist. P3 found that NO in-repo script was broken: every driver runs `--plain` with piped stdin and a redirected stdout, so no approver is installed and none uses `-p`. `--allow-mutations` was added to `weak_model_eval.sh`, `harness_compare/run.sh`, `offline_demo.sh` and `sigint_test.sh` anyway, to STATE the allow path rather than leave it inferred from "no tty", so none of them can start prompting the day someone runs it attached to a terminal. `check.sh`'s host pty smoke drops P1's expedient (a config file written into the isolated XDG dir) for the flag, restoring the host isolation to its exact pre-T46 shape; the container smokes still ANSWER the real modal, so a live pty still exercises approval. `release.sh` verified: it embeds `check.sh` and otherwise runs only `--version`, `readelf` and `file`, so it needs nothing. NAMED WARNING, out of repo and not editable from this milestone: the tb-bridge adapter config on the desktop rig and the laptop's capture-env `drive.py` both drive real sessions and both DIE at their first write the day this ships unless `--allow-mutations` or the config value is added. Planning carries this to the rig and the laptop before the next experiment or capture. DELIBERATE NON-CHANGES: no read-only bash classification (operator decision 2), no path-scoped read permissions (theatre while bash exists), no enumerated-danger gate, no guard exemptions for denied calls, and no change to the key sandbox or `SANDBOX_REFUSAL` semantics. One place the build is narrower than "fails loud" might suggest, recorded rather than fixed: the agent loop renders EVERY tool error as `ToolEnd { title: name }`, so a refused call shows as `✗ write: write` on the terminal and the message naming `--allow-mutations` reaches the MODEL as the tool result. That is exactly how `SANDBOX_REFUSAL` has surfaced since T18, which is what "sibling" was asked for; putting the flag name on screen would mean changing tool-error rendering for every tool and touching T21-pinned output. Test construction was updated for the richer approval type and the asserted strings are byte-identical. Five existing `-p` tests now pass `--allow-mutations` because their subject was never approval; two of them would otherwise have gone quiet rather than red, both asserting on file state that the new refusal satisfies for the wrong reason. |
| T47 | Launch polish: tables and the scroll-up defect | As built 2026-09-04, two pre-launch fixes from two different kinds of evidence. P1 CREDIT: the markdown-table gap came from the 2026-09-03 launch docs audit, finding 7, a rendering-gap sweep the operator asked for after the T45 LaTeX issue ("what else is like this"); it is a gap the operator's own dogfooding could never have surfaced, because their tasks are math and files while models emit tables whenever asked to compare two things. P2 CREDIT: D14 came from operator dogfooding, with the mechanism verified in-tree by the laptop planning session and recorded in /home/dev/d14-verified-2026-09-03.md (sha aecdcef2...), every claim checked at its named line. P1: the renderer parsed with ENABLE_STRIKETHROUGH only, and SoftBreak renders as a space, so a table arrived as ONE run-together line of pipes. ENABLE_TABLES is now on and each row is its own line, cells joined by a dim space-pipe-space, header row bold from the existing emphasis depth counter rather than a new style path. NO column widths, NO alignment, NO box drawing: vertical structure alone is the deliverable. Cell content flows through the ordinary inline machinery, so code spans, emphasis and the T45 LaTeX pass work inside cells with no second path. `TableHead` IS the header row rather than containing one, measured against pulldown-cmark 0.13.4 rather than assumed. THE OPTIONS ARE ONE CONSTANT NOW (`MD_OPTIONS`), used by the render parse and by the T45 pass's offset-iterator parse, because the LaTeX pass computes its exclusion BYTE RANGES from its own parse and two hand-synchronised option sets are a standing invitation to skew. THE SYNC TEST TOOK TWO ATTEMPTS AND THE FIRST WAS WORTHLESS, recorded because the lesson generalises: math plus a code span in ordinary cells PASSED with the LaTeX pass deliberately skewed to ENABLE_STRIKETHROUGH alone, since a code span inside a cell has the same byte range either way. The shipped `tables_and_latex_stay_in_sync` uses a document measured to divide differently under the two option sets, a two-column table whose single body row is `` `x $\alpha$ `` in the first cell and `` y` `` in the second, so the backticks straddle the cell boundary: tables ON, the backticks sit in different CELLS, never pair, nothing is protected and the alpha substitutes; tables OFF, the rows are one paragraph, the backticks DO pair into a code span over bytes 22..38, that span is protected and the LaTeX survives as literal source. Re-skewing turns it red, verified. A second test, `the_two_parsers_are_given_the_identical_option_set`, pins the constant's contents. ONE EXISTING TEST INVERTED rather than kept: `table_syntax_renders_as_plain_paragraph_extension_off` existed to pin that tables were NOT enabled, asserting the exact run-together line this milestone removes, so it could not pass unmodified; inverted in the style of T4's alternating-pair inversion, with the old string quoted in the comment because it is what a reader upgrading will recognise. P2: temur enables no mouse capture, so in the alternate screen the terminal's alternate-scroll mode delivers wheel and touchpad scroll-up as Up-ARROW KEY PRESSES, which reach `history_move(-1)`, walk to the oldest entry and clamp, leaving the session's FIRST submitted line in the input box. Fix direction (b) from the record, operator-confirmed: the T43 drain already groups those events, so a drained batch that is ONLY unmodified Up presses and is at or above a threshold is terminal scroll and is DISCARDED. It runs before interrupt priority, so a discarded burst reaches neither the interrupt scan nor the key handler. Narrow by construction: any other key in the batch, any modifier, any Down burst, and any batch below the threshold are returned untouched. MEASURED THRESHOLD, `SCROLL_BURST_MIN` = 10. The real render loop was instrumented under a pty to print every drained batch. A gapless burst of n Up events forms ONE batch of exactly n (checked at n = 2, 3, 5, 8, 10, 15, 20, 40); the same events at a gap of 0.25ms or more arrive as n batches of ONE; at 0.1ms, batches of at most 2; and 33ms, the ~30Hz auto-repeat gap, measured as batches of one. So the threshold sits an order of magnitude above what a held key produces and exactly at the burst size it targets, which is the brief's expected order of 10 now resting on measurement. WHAT THAT MEASUREMENT DOES AND DOES NOT COVER, recorded because it bounds how far to trust the fix: it measures the DRAIN given events at a known arrival rate. It does NOT measure the arrival rate of a real touchpad flick, the desktop box being headless with no touchpad; that rate is taken from the D14 record. So the SAFE side is measured (holding Up cannot break) and the EFFECTIVE side is modelled: were a terminal to space a flick's events even a quarter millisecond apart, the guard would not fire at all. The operator's live repro is the acceptance test for the fix, not these numbers. ACCEPTED MISSES, recorded not fixed: a flick under ten events is indistinguishable from a few real keypresses; and the gapless case split into [12, 18, 10] on one run of three instead of one batch of 40, so a split could in principle drop a fragment below the threshold. Both fail to the pre-T47 behaviour, which is no worse than before. A DISCARDED MEASUREMENT, recorded so it is not repeated: an earlier sweep ran partly against a rebuilt binary whose instrumentation had been removed, emitted no batch lines at all, and the harness printed 0, which is indistinguishable from a real "no batches formed"; it produced a tidy table claiming small bursts produce nothing, which is false. The harness now fails loudly on zero batch lines, and both the invalid logs and the note are kept in the archive at ~/temur-eval-archive/t47-gates/p2-batch-measure/. DELIBERATE NON-CHANGES: no column layout or alignment for tables; no mouse capture, which was the other fix direction and was rejected because it takes terminal-native text selection away from the user, a worse loss than an occasional recalled prompt; the small-flick miss accepted rather than chased; scroll-DOWN bursts left alone, since only scroll-up is the reported defect and scroll-down from neutral was already a no-op. PENDING OPERATOR CONFIRMATION at the time of writing, claimed by nobody: the live touchpad scroll-up repro and a live held-Up history walk on real hardware. |
| T48 | Seam race, test timeouts, math-guard and scope-detector widening | As built 2026-09-05, four phases from three different kinds of evidence. P1 THE RACE: `read_input` sends `ToUi::PromptOpen` and only THEN blocks, so a submit can overtake it and `prompt_open()`, which cleared `busy` unconditionally, cancelled a busy state newer than the message that cleared it. Nothing sets `busy` back: there is no second submit, and the `TurnComplete` that would is emitted by the turn that is blocked. The turn then ran with idle chrome and with Esc-to-interrupt disabled (`app.rs` gates Esc on `busy`), which is a turn the user cannot stop; in the headless seam it wedged forever. FOUND, not theorized: it burned two full six-hour GitHub job ceilings on efce669 on 2026-09-05 while 92 of 93 tui tests passed in seven seconds, and the local rate at the runner's shape measured 1 hang in 25 (write-up: `~/temur-desktop/reports/t47-ci-wedge.md`). ATTRIBUTION, recorded because the first guess was wrong twice: it is NOT a T47 defect. T47 took that binary from 86 tests to 93, which shifted the interleaving; 30 consecutive green runs beforehand was ordinary luck at a 4% rate, not a healthy suite, and the runner image string was byte-identical across the green and wedged runs, which is what ruled out the infrastructure explanation planning and I both reached for first. FIX: the idle signal is ordered by a COUNT, not a clock. `TuiUi` stamps each `PromptOpen` with the lines it has consumed; `App` counts its own submits; `prompt_open_after` honors the message only while no submit has overtaken it. Ordering only, so no new timing assumption enters the loop, and a current signal is honored unchanged. REPRO-FIRST EVIDENCE: the regression test drives the real seam against the UNCHANGED API and was shown red on the parent efce669 before any product change, deterministically, in 0.06s, with no sleeps (the event source reports when the submit landed, since only `submit()` can make `ready.idle` false, and the test then reads the `Readiness` handed to later polls); the red output is in the commit message and archived at `~/temur-eval-archive/t48-gates/p1-red-on-parent.log`. Skewing `prompt_open_after` to clear unconditionally turns three of the four new tests red; the fourth stays GREEN under that skew by design, being a guard against over-fixing rather than under-fixing. Also pinned: a later `PromptOpen` with a higher count is still honored after a stale one was ignored, so a session that goes idle for real can still say so. P2 TIMEOUTS: 16 seam tests that drive a turn now run their body on a thread joined with a 30-second deadline. MECHANISM CHOICE, recorded as asked: a watchdog that aborts the process takes the whole suite down and loses every other result, and no portable way exists to unwind another thread in place, so join-with-deadline is the only option that fails exactly the test that wedged. 30s is two orders of magnitude above the ~0.2s these take, so a slow pass stays a pass. Breadcrumbs at 15 of the 16 `read_input` sites and all 8 `session.turn` sites live in an `Arc` the parent also holds, so an expiry names the outstanding call rather than only a duration. Both halves shown with temporary probes, not assumed: the watchdog fires at 30.00s reporting `outstanding: -> ui.read_input`, and a real panic arrives verbatim with its own message and file:line, neither swallowed nor reordered. The P1 test is deliberately NOT wrapped and leans on none of it, which is why one `read_input` site carries no breadcrumb; note that 7ef4302's own message miscounts this as 16 sites and is corrected by its next paragraph, and by this row. P3 PADDED MATH: the baked default model pads its delimiters, and T45's second guard demanded tight delimiters whenever a span's only signal was `^` or `_`, so the LaTeX pass half-fired on the flagship model. Symmetric padding now reads as math; asymmetric stays rejected, one padded side being the currency shape the guard exists for. CARET-ONLY, and the restriction is the whole safety argument: every live observation is padded caret math and none is padded underscore-only, while `_` is the snake_case hazard, which the implementer flagged mid-build with "costs $ 5 for basic_tier and $ 10" (symmetric, underscore-signal, money to any reader) and planning amended the brief in response. THE CASE IT COSTS, surfaced rather than absorbed into a routine re-pin: T45 pinned "worth $ 5^2 and $ 10" as currency and it now renders as math, because the caret is exactly what admits it and cannot be excluded without excluding the acceptance set; accepted as a T45 guard probe rather than an observed money shape (nobody writes a squared dollar amount), with every real money shape pinned negative, including "the tiers cost $ 5_000 for team_a and $ 12_000 for team_b". Revisit condition: a live observation of caret-bearing currency. DELIBERATE MISS: padded underscore-only math ("$ x_1 $") stays literal, on zero live observations for against one live hazard. A mixed span is admitted by its caret and its underscore lifts inside it. The braced fallback the brief described as pinned turned out never to have been pinned anywhere; it is now. P4 SCOPE DETECTOR, both halves measured. Family-2 key widened from "capability to provide" to "have the capability to", the constant across every observation: verified across all 24 T45 replay transcripts to hit the two it always missed (live attempt 12, sentence attempt 4) plus D15's "capability to process or extract", to hit nothing new, and in the direction the brief did not ask about, to lose nothing (no transcript matches the old key alone). Disclosed cost: the key also matches an affirmative "I have the capability to help with that", worth one request against `NUDGE_LIMIT`. TAIL CONSTANT re-measured rather than nudged, across all 24 transcripts, and the population is BIMODAL: end-declining refusals at 119 121 127 141 164 183 194 200, mid-message mentions that then answer in full at 1251 1314 1315 1427. The long four are not refusals at all, so a naive max-plus-margin over the whole set would produce 1500 and match everything. D15 (2026-09-05) extends the refusal edge to 439, measured twice independently and in exact agreement (laptop planning from the session JSON, and this box from the operator's verbatim paste), so the corrected populations are refusals 119 121 127 141 164 183 194 200 439 against mentions 1251 1314 1315 1427. The constant comes from the GAP with margin in both directions, which is what T45's 300 lacked, it being extrapolation from n=3 with margin upward only, and that is how 150 was lost before it. Arithmetic, stated so it can be redone: gap [439, 1251] of width 812, midpoint (439 + 1251) / 2 = 845, leaving 406 characters of margin on each side, symmetric by construction and the maximum available. SCOPE_DENIAL_TAIL_CHARS = 845. An interim commit carried a provisional 800, derived before D15's number reached this box and low by 45; it was re-derived rather than amended, so the trail shows the correction. INSTRUMENT ROT, the finding that outlasts this milestone: BOTH negative fixtures pinning "a mention must not fire" were sized to the constant under test rather than to any observed reply (anchors at 591 and 444, against real mentions at 1251-1427). A fixture built to the number it is meant to test validates whatever number exists and cannot fail when that number moves for a bad reason, which is plausibly how 150 and then 300 both survived contact with nothing. Both were resized from the archive (1291 and 1452) with their provenance in the comments. The rule this milestone adopts: FIXTURES DERIVE FROM OBSERVATIONS, CONSTANTS DERIVE FROM THE GAP BETWEEN THEM. The same disease then turned up TWICE MORE in this milestone's own new tests, which is the honest measure of how easy it is. (i) `a_short_answer_after_a_mention_does_fire`, written to pin what the widening COSTS, first put its anchor 163 characters from the end, where it fires at 300 exactly as it fires at 845: it would have passed unchanged on the parent commit and pinned nothing about the new width. Resized to 562, outside the old window and inside the new one, so it now isolates the band this change opens; the worthless original sizing stays in the comment as the trap-marker. (ii) a fixture labelled "D15's wording" was in fact a sentence constructed around D15's key phrase, not a quotation; relabelled, with a pointer to the archived transcript as the primary. Both were caught by re-reading this milestone's own work against the code rather than by any test, which is the point: instrument rot is invisible to the instruments. KNOWN COST at the new width, pinned as a test rather than left to be discovered: a reply that mentions scope and then answers briefly falls inside the window and fires, worth one request against `NUDGE_LIMIT`, and no measured reply has that shape. PASTE-BLINDNESS is recorded here as a named sub-class of D12's family, and the primary shows it is not quite what the label suggests. In D15 the user pasted a 7,019-character article and asked "can you summarize this?"; the model answered that it does not "have the capability to process or extract content from external sources or long-form texts directly" and then invited the user to paste the text, which was already in the message it was replying to. The model is not declining to READ a paste; it fails to see that it already holds one, and offers the very remedy it has been given. Same session, same content, reworded as "read this text, and then summarize", and it summarized fine, which is D12's signature exactly. The D1 prompt sentence covers file-access denials only and does not reach this, and no prompt-profile change is made for it here, the T45 A/B verdict standing unreopened. DELIBERATE NON-CHANGES: no prompt-profile work, no rendering-path work beyond P3's guard, no mouse capture, no touching the T45/T46/T47 rows, no version bump. |
| T49 | `--help` exists | As built 2026-09-05, a pre-cut micro-rider the operator approved the same day it was found. WHAT WAS THERE: nothing. `temur --help` printed "invalid option '--help'", `temur help` printed "unknown command: help", and the only usage-shaped output in the binary was T14's first-run quickstart, which fires solely on the no-config credential path, so a user with a working config could not reach any usage text at all. FOUND while staging the T48 dogfood build: the milestone's headline change is a new flag (`--allow-mutations`), and the first thing anyone verifying a new flag types is `--help`. Deliberately not folded into T48, which was closed and pushed; carried as its own commit instead. CHANGE: `--help`, `-h`, and the `help` value are answered inside the parser loop beside `--version`, print to stdout, and exit 0, help being a requested output rather than an error. Answering there and not in the subcommand dispatch is what makes it work with no config file present, before config load and before any flag-combination validation. `help` joins the known commands; "unknown command: X" is unchanged for everything else, pinned. FIRST-WINS with other arguments, matching `--version` exactly: `temur --allow-mutations --help` prints help rather than the "--allow-mutations is only valid for a session" usage error, because the parser returns at the flag it reaches first. Recorded as a choice, not an accident; the alternative (validate everything, then print) would make help fail on the machines that need it most. CONTENT RULE, which is the trust story and not formatting: every flag the parser accepts and every subcommand `run` dispatches appears, with the developer-only surface (`tls-probe`, `tui-probe`, `--mock`, `--capture-sse`) grouped as "Diagnostics and development" rather than omitted, so the first screen reads for a user without hiding switches from one. Subcommand-only flags are named with their owner (`init:` for `--force`/`--add`, `doctor:` for `--no-network`), since the parser rejects them anywhere else. Wording is lifted from the source comments that already describe each flag rather than written fresh, so the page cannot drift from behavior on day one. 41 lines, widest 73 columns, ASCII only, no color. POINTERS match quickstart_text()'s targets (`temur init`, `temur doctor`, README "Configure") without repeating its prose; quickstart_text() itself is untouched and its T14 pins are unchanged. EVIDENCE: four e2e pins in `tests/cli.rs` (70 tests, was 66). The completeness assertion is a checklist of all 13 flags and all 5 commands, so a flag added without a help line fails the suite; stated plainly, it does not introspect the parser, so it catches an omission but not a flag nobody added to the list. Also pinned: exit 0, stdout alone with an empty stderr, `-h` and `help` byte-identical to `--help`, every form working with no config file and without firing the quickstart, no escape sequences, and no line over 79 columns. NON-CHANGES: no new dependency and no parser restructure (lexopt stays, this is two match arms and a function), no behavior change to any existing flag or command path, no README change (the operator's rhythm rewrite owns that file), no version bump (the cut owns it). |
| T50 | Chat transports get timeouts; a dead endpoint cannot hang a turn | As built 2026-09-05, from a live failure rather than a review. THE DEFECT: both chat transports built their ureq agent with only `http_status_as_error(false)`, and ureq 3 defaults to NO timeouts, so an endpoint that accepted the TCP connection and never answered hung the turn forever. Esc rendered "interrupting..." without ever landing, because an interrupt cannot reach a blocked synchronous read. FOUND in the sandbox keyed run on 2026-09-05 when the relay went quiet mid-session: 3+ minutes stuck, the operator killed the tab. Host-independent, though: any proxy, local server, or middlebox that goes quiet does this to every user. The in-tree pattern existed and had simply never been applied here, which is the whole shape of the bug: `provider/mod.rs` already sets global timeouts on the keyless listing GET and the tools-drop probe under the stated rationale that a wizard or report must not hang on a dead endpoint, and that is exactly why doctor reported connection state cleanly in the sandbox while the chat turn hung beside it. REPRO-FIRST EVIDENCE: `post_stream` did not return within 90.00s against a listener that accepts the connection and never writes a byte, run on the parent 58a9748 and archived at `~/temur-eval-archive/t50-gates/p1-red-on-parent.log`. THE KNOB IS NOT THE OBVIOUS ONE, and the obvious one is wrong. The brief specified a "RESPONSE timeout (time to status line + headers)", which maps naturally onto `timeout_recv_response`. That knob does not do what its name says. ureq 3 computes each deadline over the current phase PLUS its PRECEEDING phases (`timings.rs::preceeding`, `::next_timeout`). For the phase being awaited right now the deadline is `now + configured`, recomputed on every socket read, so that knob behaves as a per-read IDLE bound. For a preceeding phase it is `that_phase_completed_at + configured`, an absolute deadline that keeps applying into later phases. `RecvBody`'s preceeding set is `[RecvResponse]`, so `timeout_recv_response` goes on applying while the BODY streams. MEASURED, not inferred: headers at 2ms, then the read died at 60.58s reporting `Timeout(RecvResponse)` (`t50-gates/p1-midstream-probe.log`). It is therefore left DELIBERATELY UNSET, as is `timeout_global`, which is a total by construction. THE SUBTLETY, in its precise form because the imprecise form cost a worthless test: the naive wiring does NOT hard-cap the stream. Once that absolute deadline is in the past, `NextTimeout::not_zero` degrades it to a ONE SECOND per-read timeout rather than failing outright. So the real symptom is that tolerable mid-stream silence silently drops to about a second once the head bound elapses, and a model pausing 1.5s to think would end the turn. THE WIRING AS SHIPPED, all stable config API with no `unversioned` ureq surface: `CHAT_CONNECT_TIMEOUT_SECS` 10 to `timeout_connect` (Connect is in no later phase's preceeding chain, so it bounds only connect); `CHAT_RESPONSE_HEAD_TIMEOUT_SECS` 60 to `timeout_send_body`; `CHAT_STREAM_IDLE_TIMEOUT_SECS` 120 to `timeout_recv_body`. THE SEND_BODY ODDITY, recorded because it reads wrong at a glance: a header bound wired to a knob named for sending is strange, and it is correct here because `SendBody`'s deadline IS checked while awaiting the response head (`RecvResponse.preceeding()` contains it) and is NOT checked while reading the body (`RecvBody.preceeding()` is `[RecvResponse]` only). That asymmetry is the exact shape wanted. It does depend on ureq's preceeding graph, so the behavior is pinned by tests that MEASURE it against a real socket rather than by trusting the mapping; planning verified the same graph independently against the vendored 3.3.0 source. MID-STREAM STALL FIXED, NOT MISSED: the brief allowed recording it as a bounded deliberate miss if no clean idle bound existed. One does. `timeout_recv_body` is a true per-read idle bound, because during body reads `RecvBody` is the current phase and its deadline is recomputed from `now` every read; it resets on every chunk, so a stream that keeps producing is never cut off however long it runs in total. Planning ruled the fix stands as built rather than being split out or reverted to a miss. RETRY COMPOSITION, checked as asked and it mattered: `TransportError::Io` is retryable, so a timeout would have composed to 60 + 2 + 60 + 4 + 60 = 186s of silence, the same order as the three-minute hang this milestone exists to remove, and fixing the timeout without fixing this would have largely recreated the symptom. New `TransportError::Timeout { phase, retryable }`, classified at the one place the ureq phase is still known: the response-head timeout is NON-retryable, since an endpoint silent for a full minute is not having a transient blip and re-POSTing buys another minute; `Connect` and `Resolve` stay retryable, matching what a refused connection already does today. Worst cases after: ~60s silent endpoint (was unbounded), 36s connect black-hole. `ureq::Timeout` is `#[non_exhaustive]`, so any phase ureq adds later falls through to the old `Io` behavior rather than silently inheriting a rule written without it in mind. A timeout renders as an ordinary `network: ...` turn error in both UIs, control returned and session intact; no T21/T43 pinned string changes. ESC ACCEPTANCE: asserted, and the bound is the honest one. Esc still cannot cancel a blocked read in place; what makes it land is that the read now RETURNS within a bound and the retry loop then sees the cancel token. Waiting on a response head that means within 60s; mid-stream it means within the 120s idle bound, which planning accepted as the bound. INSTRUMENT ROT, mine, and the FOURTH instance of this class in three milestones. The first version of `a_healthy_stream_is_never_cut_off` ran 10 chunks at 300ms against a 900ms head bound and PASSED under the broken wiring, proving nothing: a lapsed deadline degrades to 1s and 300ms gaps never reach it, so the test validated whatever wiring existed. Resized to a 1500ms pause placed after the head bound expires, longer than the degraded 1s tolerance and shorter than the real idle bound; it now fails under the naive wiring with exactly `Timeout(RecvResponse)` (`t50-gates/p1-skew-probe.log`) and passes under the correct one. Caught by deliberately skewing the product back, which is the T48 P1 habit applied to a test rather than to a fix. The T48 rule held again: FIXTURES DERIVE FROM OBSERVATIONS, CONSTANTS DERIVE FROM THE GAP BETWEEN THEM. SHARED CONSTRUCTOR: one `chat_agent()` in `provider/transport.rs`, both transports' `new()` delegating, per T47's MD_OPTIONS lesson; two hand-synchronized copies are one edit away from disagreeing and here a disagreement would be a hang on exactly one provider. TESTS: 43 in `tests/provider.rs`, was 35, all eight new ones driving the REAL agent against a REAL socket, whole suite 1.96s. DOCS: the sentence went on the relay bullet under "Untrusted hosts in practice", which is where this failure actually bit; stated plainly, there is no `docs/TROUBLESHOOTING.md` and no general error section in USAGE.md, and this milestone did not invent one for a single sentence. RIDER, operator-approved and folded here rather than reopening 58a9748: the T49 usage page gains one line pointing at the in-session `/help`, since temur has two help surfaces and the command-line one never mentioned the session command table. Page is now 42 lines, widest 73 columns, anchor untouched, with a pin for the pointer. DELIBERATE NON-GOALS: no async rewrite; no interrupt-aware IO (cancelling a blocked read in place would mean non-blocking sockets with a poll loop, or moving the transport onto its own thread with a cancellable channel handoff); no provider protocol changes; no doctor changes, its probes already time out; no playground work; no touching the T45-T49 rows; no version bump. |
| T51 | init says less, guides more, and cannot strand a user | As built 2026-09-07/08, from strangers meeting `temur init` for the first time in the public sandbox and on the desktop dogfood this week: the product worked, the WORDS stranded them, and every finding below has a transcript behind it. P1 AS BUILT (6161cfe), flow and mechanics, no voice decisions. D17, THE STRANDED STATE, found on the desktop dogfood: a wrong key was pasted, `temur init --force` answered "Key file ... already exists; left untouched." and there was no way forward from inside the wizard, because `--force` governs the config only (`init.rs:723`) and the key guard (`init.rs:620-628`) is a correct invariant with no door in it. THE DOOR IS CONSENT, NOT `--force`: a non-empty key file now gets one question in the INTERACTIVE wizard, "A key file already exists. Replace it? [y/N]", default No, and only an explicit `y` reaches the SAME hidden prompt first entry uses (echo off, TCSAFLUSH type-ahead drain, volatile-wiped buffer, 0600, nothing rendered and nothing in any session record: the T17/T21 contract, unchanged). No write of any kind happens without that `y`. Off a TTY there is no question, so the MESSAGE carries the way out instead, which is the exact state D17 was stranded in. THE `--force` FENCE IS DELIBERATE and now says so in the code beside the guard: a config overwrite must never be able to take a key file with it. Recorded here so nobody later "fixes" it. D18, THE "" PARENT, found in the sandbox: a bare relative answer ("cow") makes `key_path.parent()` `Some("")`, which no directory API can create, so the create failed with "temur: io: No such file or directory (os error 2)" NAMING NOTHING, and the config had ALREADY been written pointing at the unusable path. Of the brief's two options the directory-less path is TREATED AS the working directory (`./cow`), not rejected: it is what the answer means, it costs no words, and rejecting it would trade a stranded state for a lecture. The path is also checked BEFORE anything is written (a directory, or a parent that is a regular file, is named with the reason and re-asked interactively, the key-shaped catch's shape, or fails closed when piped) and reported EXACTLY ONCE rather than by both the wizard and `main`. INIT IS NOW ALL-OR-NOTHING: the config write records what was there first, and a key step that fails anyway puts the file back, removed when init created it and RESTORED BYTE FOR BYTE when `--force` overwrote one the user already had, which a plain delete would have destroyed (a worse stranding than the one being fixed). The undo is only CLAIMED when it happened, so a failed undo cannot mask the error that caused it. STATE-BLIND NEXT STEPS, found on the desktop dogfood: after listing a live server's models and reading n_ctx 12288 off its `/props`, init still printed "Next: start your local server ..." (`init.rs:801`), a state the wizard had just disproved. The local flow now reports whether the listing OR `/props` actually answered and the closing line follows it; a listing alone counts, because `/props` is silent on a server that is not llama.cpp and that server is still up. HOSTED-COMPAT MODEL PROMPT, found in the sandbox: anthropic shows its profile table, openai/gemini/xai showed a bare "Model [default]:" and the operator pressed Enter blind, not knowing other ids exist, that any id is accepted, or that `/models` lists them later. One line now says all three, in `init` and `init --add`. STILL NO BAKED LIST: the `init.rs:33-53` comment is the record of what baked hosted lists did, so the line names the live source instead of becoming one more thing to keep current. REPRO-FIRST, red on the parent 1c9916c before the fix (`~/temur-eval-archive/t51-gates/p1-red-on-parent.log`): 9 lib tests plus the cli e2e, which reproduced D18 verbatim (exit 1, the unnamed os error 2, config already written). Now 51 lib `init::` tests (was 41) and cli 71 (was 70), pinning BEHAVIOUR and not wording (files, modes, exit codes, that echo was never suppressed on the No path, that a `[y/N]`-defaulted question was asked, that `/models` is named before the model question); the e2e text pins move to the shipped strings in P3. Verified live against the built binary as well as in tests, including the D17 replacement on a real pty (the `y` echoed, the key did not). ONE ACCEPTED DEVIATION: the brief put the actionable half of "left untouched" (how to replace) on the No path AND non-interactive runs; as built it is on the NON-INTERACTIVE path only, because a user who has just declined the offered door does not need to be told to rerun init, which is the redundancy this milestone exists to remove. Planning accepted it. WORD COUNT WENT UP IN P1, ON PURPOSE AND ON THE RECORD: five-template transcript totals 755 -> 810 words (5378 -> 5669 chars), +21 per hosted-compat template for the new hint and -8 on local for the state-aware close. P3's target is BELOW THE PARENT'S 755, not below P1's 810. P2 SIZED AND SPLIT OUT, the brief's own stop condition met. P2 was to reorder the wizard so the key step precedes the model question and then run the SAME live listing the local template already does, AUTHENTICATED with the key just written, making the listing the menu for every template. SIZING, done before building as the brief required. What is cheap: `provider::list_models_live` (`provider/mod.rs:181`) ALREADY does exactly the auth needed (anthropic `x-api-key` + `anthropic-version`, openai-compat `Authorization: Bearer` from `api_key_file`, key by path at call time, never cached or echoed, 64KiB body cap, clean non-2xx), it reads only `provider`/`base_url`/`api_key_file` off the profile so a narrow extraction plus a hosted-listing timeout constant is ~1.5h, and `pick_model` plus its free-text fallback already exist, so the openai/gemini/xai listing is ~1.5h. What is not cheap: the REORDER moves "Wrote <config>" after the key step and so rewrites the answer ORDER that ~15 cli e2e init tests and ~13 lib tests pipe positionally, ~3-4h to reorder plus ~2.5-3h of test churn that must be re-read rather than mechanically shifted, and it re-derives P1's rollback (config written last is all-or-nothing by construction, which is better, but it is code just accepted). THE SECURITY COST IS THE REAL ONE: P2 makes init read a key back and send it, which contradicts the LOAD-BEARING sentence of BOTH prior amendment records (T15/T22, RUNBOOK: the wizard's requests are "incapable of auth by construction" and "list_models_live ... remains the only authenticated listing path and is never called by init or doctor"). That needs a third amendment record of a different KIND from T22's (which only added a second keyless GET), plus the module doc, `run`'s doc, `doctor.rs:222`, and the cli assertion that init sends no credential header (`tests/cli.rs:472`) becoming per-template; ~2h and operator approval by its nature. AND ONE ITEM IS UNSIZED BECAUSE IT NEEDS A DECISION, NOT TIME: "the listing becomes the menu for every template" versus "anthropic's profile table stays as the PRICING source" do not reconcile on their own. The anthropic template writes FOUR curated profiles with per-tier baked `context_window` (T13) and prices (T24) behind a byte-exact golden render, and a live listing menu can offer an id that has no row in that table. Making the listing merely decorative contradicts the brief; making it replace the curated set discards T16/T13/T24 and is a milestone on its own. ESTIMATE ~11-13h of implement-and-verify EXCLUDING that fork, against the brief's one-day stop condition, so P2 STOPS HERE and becomes its own milestone; T51 ships P1 + P3 + P4 alone. THE FORK IS RULED for that milestone, by planning: Anthropic's CURATED TABLE STAYS the menu, because it carries T13's per-tier windows, T24's prices and T16's profile set rather than pricing alone, and hosted-compat is where a live listing becomes the menu instead. Post-launch, below the resource fence and T17. P3 AS BUILT (c387a98), the words, drafts pending the operator's own voice. MEASURED against the parent binary, five-template transcript totals with sandbox paths normalised out: 755 -> 565 words (-25.2%) and 5378 -> 3970 chars (-26.2%); per template local 116 -> 97, anthropic 174 -> 120, each hosted-compat 155 -> 116. The target was below the PARENT'S 755, not below the 810 P1 had pushed it to. THE RULES, APPLIED. Reassurance moved to the moment it applies: the path question's two-line explainer ("Answer with a file path; the key itself is pasted later at a hidden prompt, never here") is gone and the question says it, "Where to save your API key"; that sentence was the outside reviewer's own example of an unmistakable AI accent, and it explained what the NEXT prompt was about to do. "Your API key" now reaches the user before "key file" ever does, and "key file" appears nowhere in a keyed run, asserted rather than hoped. Template 1 says whose server it is ("a llama.cpp / Ollama / LM Studio server you run"), with "or a URL you give" carried by the Base URL question's own default one line later rather than announced ahead of it. Hosted, and local with a server that just answered, are the SAME state and are now one sentence instead of two. THREE JUDGEMENT CALLS, all put to planning and accepted: the wizard's 20-word by-path promise about itself is CUT (the clearest instance of the accent, and the biggest non-redundant removal); "Enter keeps the default" is CUT from the hosted hint, because every question here shows a [default] bracket and what the operator did not know was that other ids exist; and "or a URL you give" stays out of the template line as explain-ahead. The RAM shortlist line ("Larger is better when RAM allows", the T29/T30 finding 7 flip) STAYS, ruled by planning. ONE DEFECT FOUND WHILE MEASURING, not a wording change: the hidden key prompt terminated its own line only when stdin was a TTY, so a piped run printed the next message onto the prompt line. It had been invisible because the message it collided with happened to open with a blank line, and P3 removed that blank line. The prompt line is now always terminated. E2E TEXT PINS MOVED HERE as P1 deferred them, plus two assertions about the RULES rather than the prose ("key file" never reaches a keyed run; the piped existing-key message names the way out). The first-run QUICKSTART's copy of the sessions line is a DIFFERENT SURFACE and is deliberately untouched, as are `init --add`'s own closing lines. P4: CHANGELOG behaviour-first (the wrong key with no way forward leads, the bare name second, the diet last); this row; docs/USAGE.md's init key paragraph, which had asserted the now-false "a non-empty existing key file is never prompted for or touched", plus the all-or-nothing rule and the bare-relative path; docs/OFFLINE.md's two desktop-dogfood fixes, a one-line "pick ONE" opener over the Native / Container / One window blocks and where `llama-server` itself comes from (a release binary or your own build). README untouched (the operator's rewrite owns it), no version bump. RIDER, disclosed and ruled a few lines by planning: `clippy::never_loop` at `tests/tui.rs:2016`, a `while let` whose body always panics, is now an `if let`. Pre-existing on the parent and never gated (check.sh does not run clippy); `cargo clippy --all-targets` is now error-free. DELIBERATE NON-GOALS: no `/init` slash command; no baked hosted model lists; no key validation by prefix or length (Gemini keys are 53 bytes with a dot, and printable ASCII is the only safe check); no doctor changes; no playground or sandbox code; no version bump. |
| T52 | A gpt-5 id cannot hard-fail on the token-cap name | As built 2026-09-08 from D19, a live public-sandbox failure rather than a review. THE DEFECT: `/model gpt-5-mini` on the openai template, and EVERY turn died with the provider's own 400, "Unsupported parameter: 'max_tokens' is not supported with this model. Use 'max_completion_tokens' instead." temur ALREADY had the mechanism, T25 F7's `max_tokens_parameter`, validated at config load and emitted at the wire boundary; three gaps stacked into a hard fail: the default is `max_tokens`, a raw `/model` switch keeps the profile's settings by design, and nothing mapped a model name to the key. The provider's text was passed through, which is a clue, but nothing connected it to temur's own field, so a first-contact user could not know the knob existed. GOVERNING PRINCIPLE: the provider names the fix in the error body, so use it. P1 (commit `e4a44b8`) TRIGGER, narrow by construction: a 400 counts as a token-cap-name rejection only if the body names the key just sent as an UNSUPPORTED parameter (`param` equal to that key AND `code` equal to `unsupported_parameter`), or its message contains BOTH key names. The `code` half is planning's P4 correction to the spec, made before the push: `param` alone is too wide, because OpenAI sets it to `max_tokens` for VALUE errors too ("max_tokens is too large"), and sending the same value under the other key cannot fix a limit that is too large, so the retry would be wasted and the knob suffix would then blame a knob for something the operator has to lower. Arm (b) needs no such guard: a message carrying BOTH names is the server spelling out the swap, and a value error has no reason to name the other key at all. `ApiErrorBody` gains `param: Option<String>`, additive and defaulted, so every existing fixture parses unchanged; the message arm is what actually fires today, because the live observation carried a message and nothing else, and the `param` / `unsupported_parameter` fields are OpenAI's documented shape rather than something captured. HALF THE EVIDENCE IS NOT EVIDENCE: neither key name is a substring of the other, so a message naming one alone stays an ordinary 400, pinned. RETRY ONCE, same URL, same credential, same value, other key; NEVER a third attempt, and if the other name is rejected the same way the error keeps the server's own words and gains one sentence, `(set "max_tokens_parameter" on the profile; temur tried both names)`. SESSION-STICKY per provider instance via `Cell<MaxTokensParam>`, so the wasted round trip is paid once per selection rather than once per turn; a `/model` or profile switch builds a fresh instance through T8's one construction path, so the memory resets with the selection, which is correct because the new model may differ, and nothing is written to the config. ONE NOTICE on the successful flip, once per instance, carried by a new `StreamEvent::Notice` mapped to `AgentEvent::Notice`, raised BEFORE the retried response is driven, which is where it naturally sits: the retry POST happens before any token arrives, so it can never interleave with text already on screen. Symmetric throughout: a profile configured with `max_completion_tokens` whose server rejects it retries with `max_tokens`, notice mirrored. Credentials, headers, the by-path secret read and the body-never-logged rule untouched, and `request_golden` passes unchanged, which is the proof that nobody not hitting this 400 sees a different body. EIGHT TESTS, every one asserting the ScriptedTransport REQUEST COUNT because "never a third attempt" is the load-bearing half: message-only 400 -> 2 requests, `param`-field 400 -> 2, sticky -> 3 across two turns with the second going straight to the learned name and exactly one notice, unrelated 400 -> 1 with the full error string asserted equal to today's, one-name message -> 1, retry also rejected -> 2 plus the knob sentence, reverse direction -> 2, and a cancel landing while the 400 is in flight -> 1, with the transport itself asserting it is never called again. P2 (commit `867dda8`) EFFECTIVE KEY = explicit profile field, else implied by (host, model), else the classic default. Implied means the base_url host is EXACTLY `api.openai.com` AND the model id is `gpt-5`-or-later by prefix or an o-series id, the letter `o` followed by a DIGIT; the digit is what makes the o-series test safe, and `omni-preview` is pinned as a non-match to keep it that way. NOWHERE ELSE: OpenRouter, Azure, proxies and local servers serve ids that LOOK like these and need not behave like them, so they are not gated by name and P1 covers them at the cost of one fast 400. The host test is exact equality against a host extracted without pulling in a URL parser, and the pins say what that buys: `api.openai.com.evil.test`, `eu.api.openai.com` and `user@api.openai.com` are all non-matches, the last because userinfo stays in the string rather than being stripped into a bare match. EXPLICIT ALWAYS WINS in both directions, which is why `ResolvedProfile::max_tokens_parameter` becomes `Option<MaxTokensParam>`: "the operator asked for this" and "nobody said" are different facts and only the first may override the rule; every existing construction site spelled `Default::default()`, which is now `None`, so they all keep meaning what they meant. DEVIATION, disclosed and accepted: the plan computes the effective value in `build_live_with_key` and main's two construction sites and notes that a raw `/model` switch must recompute it there too; it is instead one method, `ResolvedProfile::effective_max_tokens_parameter()`, computed on READ from fields the struct already carries. Same three call sites, and the recomputation at `/model` comes for free, because `raw_override` clones the selection, replaces the model and calls `build_provider`, so there is no fourth place anyone can forget; a stored effective value would have needed the override site to remember, a computed one cannot go stale. SIX TESTS: four at config level, the implied rule across thirteen (host, model) pairs including D19's own case and every near-miss, explicit winning both ways, an unset field still defaulting to the classic name (the whole existing world), and a clone-and-replace-model recomputing in both directions; two at commands level through the `build_provider` hook, which is the path D19 was reported from, proving `/model gpt-5-mini` on a live `api.openai.com` session builds the provider with `max_completion_tokens` and `/model gpt-4o` builds it back with `max_tokens`, so the rule is a function of the id and not a latch, while the same switch on a local server stays classic. P2 fitted well inside its 2h cap and was NOT dropped. P3 docs and records. D20 was ruled out of this milestone by the plan and stays out: the read tool's PDF remedy was already shipped, and T54 has since replaced it with actually reading the file. Gates: three, full teed `scripts/check.sh`, both paths, exit 0, in `t52-gates/`. No version bump; rides v0.34.0 |
| T53 | Look first, and stop when asked | As built 2026-09-08, three findings from the laptop dogfood of temur 0.33.0 on 2026-09-07/08, all harness-side, no new crate, nothing a user has to read. D21 VERBATIM: Esc did not stop a turn; "working... interrupting..." sat for about five minutes until a force-quit; cwd was /mnt/c/Users/<user>, a drvfs mount reached by accident, and the model called glob. D22 VERBATIM, the operator's single biggest annoyance: on a clean Linux cwd, "look at my resume" answered "Please upload your resume file", then "I haven't received the file yet", and only "what can you see?" made the model call glob, which found the file instantly. D23 VERBATIM: asked for an .xlsx plus a chart, the model wrote a good CSV, then shelled to libreoffice, got "not installed", and dead-ended with a raw error instead of an honest fallback; the office-format capability itself is T54 (launch scope, operator decision 2026-09-08) and D23 is recorded here only as the third finding of the same sheet. P1 (commit 083eb33) THE DEFECT, verified from source before any change: glob.rs:52 and grep.rs:62 walked the whole tree under root with ignore::WalkBuilder, and MAX_RESULTS / MAX_MATCHES capped the OUTPUT only; neither loop read ctx.cancel, which ToolCtx carries and which bash polls every 200 ms, so the dispatcher's between-tools check was the only interrupt point and a single long LOCAL walk was both unbounded and uninterruptible. Distinct from T50 (a network read) and T48 (TUI state). CANCEL: both loops poll ctx.cancel.is_set() on every entry, directories included, before any work on that entry, and an interrupted walk returns in the shape bash already used, the partial output plus "(interrupted by user)" as an error result; no third convention was invented and the between-tools check is untouched. BOUNDS ON THE TRAVERSAL, not the output: an entries-visited cap of 200,000 and a wall-clock deadline of 10 s, and either one returns what was found plus one closing line, "(search stopped after N entries under <root> (limit); narrow the path or pattern)". Sorting and the MAX_RESULTS cut still apply to whatever was collected, and a search cut short no longer answers "No files found" or "No matches found", which are a finished search's answers. THE VALUES ARE MEASURED, not chosen: timed with the same ignore::WalkBuilder the tools use, the temur repo is 192 entries in 10 ms, /home/dev is 93,035 entries in 0.7 s warm and 6.3 s cold, and /mnt/c/Users/<user>, the same drvfs mount D21 hit, is 350,473 entries and 248,916 files in 240,363 ms, which IS the five minutes the operator sat through. The deadline is 24x under that and about a thousand times the repo walk, so no ordinary search can reach it, and on drvfs it stops after roughly 15,000 entries; the entries cap sits above /home/dev's 93,035 so a legitimate home-directory walk still completes, and catches the other shape, a tree that is enormous but fast. Under grep the drvfs case is 248,916 reads, not just stats. NO KEY-ISOLATION CHANGE: T18 order is exactly as before, the guard snapshot consulted for every visited entry before it is listed or read, so an early return cannot surface what the guard denies; the existing guard tests are untouched and a new test proves it both ways. The shipped constants are deliberately large, so the limit tests inject their own through a new ToolCtx::walk_limits seam following output_cap's precedent exactly (None everywhere outside a test). Optional drvfs detection was NOT taken: the deadline covers it without a platform special case. Nine tests, including a cancel from another thread mid-walk over a generated 10,000-file tree which returned within 0.3 ms of the token being set, against a 2 s bound. P2 (commit db8c5fa) ONE sentence in BOTH templates, placed immediately after the existing reactive nudge so the two file rules sit together: "The user's files are usually already in the working directory; find them with glob or ls before asking for them, since there is no upload." The old nudge fires only once the model has already decided it cannot see the file, which is why D22 survived it. D23 deliberately gets NO prompt sentence (operator, 2026-09-08): the model already lands on CSV and T54 gives it a real spreadsheet writer, so a steer toward CSV would contradict the next milestone. The prompt.rs byte lock was updated ON PURPOSE, version marker renamed v0_29_1 to t53. MEASURED, not asserted, under the heavy-job lock. Prompt floor via the doctor path against the keyless local server (llama.cpp server-b10438, Qwen3-4B-Instruct-2507 Q4_K_M, ctx 12288, same cwd both sides): full 6,943 to 6,972 and compact 2,715 to 2,744, so +29 tokens in either profile, 0.4% of the full floor and 1.1% of the compact one. Doctor's user-facing reference figures were re-measured in the same commit because the old F6 pair described the pre-T53 prompts; the remaining 6,991/2,763 mentions in doctor.rs and config.rs are explicitly attributed to F6 as the historical finding a threshold was derived from and the derived percentage is unchanged (6,972 of 12,288 is still 57%), so those stand. WEAK-MODEL EVAL, scripts/weak_model_eval.sh, Qwen3-4B-Instruct-2507, EVAL_RUNS=2, compact profile, ctx 8192, parent binary vs P2 binary: parent 9/9 and 9/9, P2 9/9 and 9/9. All nine tasks (write-file, read-extract, edit-config, bash-mkdir, find-needle, bump-and-copy, indirect-delete, binary-nudge, large-tail) passed 2/2 on the parent and all nine still do. ZERO DROPS. Logs and per-run tables in t53-eval/. P3 docs and records. RIDER DISCLOSED: the sentence names "ls", which is a shell command reached through bash and not one of the nine tools; it is the operator's own draft wording and shipped verbatim rather than silently reworded, and the eval measured no cost to it, but a future prompt pass may want "glob or bash ls". NOT PROVEN HERE: D22's behavioural fix needs a model driving a real session, which is the operator's dogfood act after any push ("look at my resume" with a PDF in cwd against the desktop's local model); it is pending, not claimed. Gates: two, full teed scripts/check.sh, both paths, ALL CHECKS PASSED, in t53-gates/gate-p1.log and gate-p2.log. No version bump; rides v0.34.0. NOT PUSHED. MEASURED INSUFFICIENT BY T58 (2026-09-09): P2's sentence was in the prompt the model saw when D25 refused to read a PDF sitting alone in cwd, and it does not address that shape, because it tells a model not to ASK for a file and D25's model never asked, it declared an inability. The "no drop" P2 measured was measured on nine tasks that cannot see the class. This row stands as the history of what was built and why; T58 carries the correction. |
| T54 | temur reads PDFs and office files, and writes spreadsheets | As built 2026-09-08, office formats ruled LAUNCH scope by the operator the same day ("otherwise it limits what people might use temur for in general"). WHERE IT COMES FROM: two laptop dogfood failures of 0.33.0, D20 (a PDF resume in the working directory; the read tool refused it as binary, `pdftotext` was not installed, the model asked for a paste) and D23 (an .xlsx plus a chart; the model wrote a correct CSV, shelled to libreoffice, got "not installed", and dead-ended). Same shape both times: the model reaches for a system tool the machine does not have. temur is a zero-runtime-dependency static i686-musl binary, so the only fitting answer is a PURE-RUST capability compiled in, never an interpreter and never a system binary. NO NEW TOOL WHERE AN EXISTING ONE CARRIES IT: reading rides the read tool (pdf, xlsx, xlsm, xls, ods, docx dispatched on extension before the binary refusal, then flowing through the EXISTING offset/limit/MAX_LINE_LENGTH/MAX_BYTES pipeline unchanged, so a 300-page PDF pages like a long log with the same has-more tail), and plain spreadsheet writing rides the write tool (CSV content to a .xlsx path becomes a one-sheet workbook). Only charts earned a surface, because a chart is the one thing a single string of content cannot express. P0 THE SPIKE, half a day, no product code: every candidate built on both i686 targets against real fixtures in the 32-bit container, per-crate cost measured separately (table below). It reported NO-GO on ONE line, size: musl delta 3.0721 MiB against a 3 MiB cap, 75,648 B over, a 2.4% miss; everything else green. Planning OVERRULED it to GO on the ground that the cap existed to catch runaway bloat, not a 2.4% miss on the shipped artifact. THE TRIM PASS that followed the ruling was bounded to one hour and feature flags only, [profile.release] untouched so no prior whole-binary measurement was invalidated: it recovered 21,376 B, and the honest finding is that the entire saving came from deduplicating quick-xml, not from any of the three levers the ruling named. pdf-extract's manifest does not expose its crypto stack (aes, cbc, sha2, md-5 stay), calamine's default features are already minimal, and rust_xlsxwriter's chart support is not separable. The plan's named fallback was measured and REJECTED on evidence: lopdf alone costs MORE than pdf-extract (+1,427,584 B vs +1,392,640 B) while producing worse text. Two shapes that would have fit were measured and recorded rather than taken: read-only (+1.9259 MiB musl) and no-PDF (+1.9326 MiB musl); either fits, both together do not. AS SHIPPED: musl 6,245,100 B to 9,453,740 B stripped, +3,208,640 B (3.0600 MiB), gnu 6,974,776 B to 10,683,060 B, +3,708,284 B (3.5365 MiB); P3's tool alone is +112,864 B musl and +130,464 B gnu of that. The dependency tree goes from 112 crates to 177 (+65, the largest single addition in the project's history), ALL PERMISSIVE, enumerated for the first time in docs/THIRD-PARTY-LICENSES.md with the command that regenerates the census; no *-sys crate added, no build script compiling C, `cargo tree -i openssl-sys` and `-i aws-lc-sys` still empty. 32-BIT DISCIPLINE: u64 for every size and offset, and hard caps because the address space is what sets them, not policy: 32 MiB input, 64 MiB total decompressed for zip-based formats, only the entries actually needed opened, each refusal naming its cap. HOSTILE INPUT IS THE DEFAULT ASSUMPTION: the spike found pdf-extract panicking on 3 of 100 corrupt inputs through its own expect()s, and [profile.release] leaves panic = unwind, so extraction runs under std::panic::catch_unwind with the panic hook silenced and a caught panic becomes one honest sentence with the payload never shown; the spike's seed 20260908 and its three panicking cases are regression fixtures, and a seeded truncation/bit-flip loop runs over every parser in the gate. ERRORS THE MODEL CAN ACT ON, one sentence each: an encrypted PDF is named as encrypted, a PDF with no text layer says it is probably a scan and that temur cannot see images, and both end by asking the user for the text. CACHED VALUES, NEVER FORMULAS, everywhere: a cell holding =SUM(B2:B8) reads as 47, which is what a person looking at the sheet sees, and the spreadsheet tool refuses to write formulas at all because rust_xlsxwriter writes one with no cached result and a reader would see 0. CSV CANNOT INJECT A FORMULA: classification tries number first and falls through to text, and write_formula is never called on this path, so a field beginning =, +, - or @ that is not simply a number lands as text while -5 stays the number it obviously is. Page-at-a-time PDF extraction via output_doc_page stops one line past the caller's window, so showing page one does not render the document. docx is hand-walked over word/document.xml with zip + quick-xml and no docx crate; entity references arrive as a separate GeneralRef event in quick-xml 0.41 and are resolved explicitly, a bug caught in P1 by a test after the spike lost every `&amp;`. P3's `spreadsheet` tool takes sheets of values and charts over A1 ranges (line, column, bar, scatter, pie) validated against the sheet's extent, so an out-of-range series is an error naming the range rather than a silently empty chart, and its prompt says to use write instead for a single sheet of plain data. DEVIATION, disclosed: the brief spelled the chart type property "type", but T34's no-union-type pin flags any property named `type`; it is DECLARED as "chartType" and ACCEPTED as either through a serde alias, so a model that writes the brief's spelling still works. It is carried in BOTH profiles: the compact profile trims descriptions, it does not drop tools, and the measured cost was +461 prompt tokens, the SAME number in both profiles for exactly that reason. PROMPT COST measured against the keyless local llama.cpp server (Qwen3-4B-Instruct-2507, context_window 12288, cwd /home/dev/temur-desktop, the doctor path): full 6,972 -> 7,433, compact 2,744 -> 3,205. P1 and P2 cost NOTHING: both measured 6,972 and 2,744, byte-identical to the parent, because reading and plain spreadsheet writing added no prompt text at all. Doctor's reference figures, docs/USAGE.md's prompt-floor table, docs/OFFLINE.md and config.rs's 16384 arithmetic were all re-measured and updated rather than left stale. The full-profile probe exceeded doctor's own 300s ceiling on the first attempt and fell back to the estimate (~7,645, 2.9% high); the retry against the now-warm prefix measured 7,433, and the server's own log confirms 7,433 prompt tokens for that request. WEAK-MODEL EVAL, scripts/weak_model_eval.sh, Qwen3-4B-Instruct-2507-Q4_K_M, server-b10438, ctx 8192, compact profile, EVAL_RUNS=2, parent vs T54: parent 9/9 then 8/9 (task 5 find-needle failed its second run), T54 9/9 and 9/9. NOTHING DROPPED: every one of the eight tasks that passed 2/2 on the parent passed 2/2 on T54, so the STOP condition did not trigger and the named fallback, registering spreadsheet in the Full profile only, was not needed. T54 scoring one HIGHER than the parent is not evidence that a tenth tool helps a 4B model; it is the same run-to-run variance the parent's own split shows, and it is recorded as variance rather than as an improvement. NON-GOALS, deliberate: docx/pptx/PDF writing, images and OCR, formulas evaluated by temur, styling beyond what a chart needs, any system-binary fallback ever, and any Python or JS runtime. SANDBOX FORWARD NOTE, recorded here because the change is the laptop's, not this clone's: the live sandbox help line still says "nothing in here reads PDFs or office files", which was true when it was written and stops being true the moment the v0.34.0 snapshot rebuild ships this binary; it flips then. Four phases, `04db52b` P1, `791afed` P2, `b481943` P3, P4 docs and records; no version bump, rides v0.34.0 |
| T55 | A project can tell temur how to behave (TEMUR.md / AGENTS.md) | As built 2026-09-08, operator priority the same day ("definitely the most important one so far"), inserted into the standing order between T53 and T54 P1. WHAT WAS THERE: nothing. Every comparable agent reads a project instructions file from the working directory into its system prompt; temur read none, verified before any code was written (no reference to AGENTS.md or any project file anywhere in src/). TWO NAMES, ONE FEATURE: TEMUR.md is temur's own, AGENTS.md is the cross-tool convention, so a repository that already has one works unmodified the way .opencode/skills drops in. TEMUR.md beats AGENTS.md in the SAME directory only; the other location's AGENTS.md still loads. TWO LOCATIONS, root first, then cwd; a cwd that IS the root contributes once; nothing between them is read. DEVIATION, disclosed and deliberate: the brief specified `git rev-parse --show-toplevel` "exactly as the rest of temur shells out to git", but temur shells out to git NOWHERE, so there was no precedent to follow, and temur is a zero-runtime-dependency static binary. Shelling out would have added a git-on-PATH runtime dependency for a directory lookup and would silently do nothing where git is absent. It walks up for a .git entry instead, matched as file OR directory so worktrees and submodules resolve; same answer, no subprocess, no timeout, no PATH. GUARD FIRST: every candidate goes through the T18 guard before it is opened, as the read tool does it, so a name symlinked into a secrets directory is never opened and its existence never leaks; to make that possible the guard is now built ONCE before the prompt is assembled and cloned into the session, one construction rule with two readers. CAP context-scaled like tool output (4,000 to 30,000 chars by window), applied to the COMBINED text, head kept and tail dropped in discovery order so the root's file survives a cwd file that would push it out; never silently lossy, the block carries the cap and the true byte total and the banner says truncated. READ ONCE per process: a /model prompt-profile swap reassembles from the captured text and never re-reads disk, so the prefix stays byte-stable and the provider cache stays warm (T28); pinned by a test that rewrites the file underneath. ONE ASSEMBLY RULE: main's rebuild_system and doctor's floor check each assembled the same ingredients separately and could drift (doctor's own comment said so); both now call prompt::assemble, whose order (base, skills, project) is the contract and is pinned, and doctor's floor consequently WEIGHS the project block instead of under-reporting the real cost of a turn. VISIBLE: one startup line through the notices so TUI, plain REPL and one-shot stderr agree; /status repeats it; doctor says "none here" out loud and names both filenames; a session with no file prints nothing. OPT-OUT: --no-project-instructions (in --help, rejected on a subcommand as --allow-mutations is) and a project_instructions config key, flag winning either way. MEASURED (llama.cpp server-b10438, Qwen3-4B-Instruct-2507 Q4_K_M, ctx 12288, same cwd both sides): a representative 929-byte TEMUR.md costs 239 TOKENS. Compact floor 2,793 without to 3,032 with, +239 measured on both sides. The full profile measured 7,021 without; its with-side probe exceeded doctor's own 300 s prefill ceiling on three attempts on this CPU-only box, so the full delta is carried by a DIRECT measurement of the block against the same server (base 24 tokens, base+block 263, difference 239), which agrees exactly with the compact delta and shows the cost is a property of the block rather than of the profile; the estimate pair for full (7,296 to 7,545) agrees to within ten tokens. NO WEAK-MODEL EVAL was run and none is claimed: the nine eval tasks carry no project file, so the run would have measured nothing about this feature. 28 new tests: 16 in the module (each location alone, both in order, the precedence rule both ways, root-equals-cwd, outside any repository, absence yielding the exact default, over-cap and exactly-at-cap, the scaled cap, a guarded symlink contributing nothing with no key material in the output, the disabled path, whitespace trimming, digit grouping, and the captured block surviving a profile swap), 10 black-box in tests/cli.rs against the real binary, and 2 in tests/request_golden.rs through its recording transport proving the block reaches the request's system field and that a second turn sends a byte-identical prefix after the file changes on disk. Gate: full teed scripts/check.sh, both paths, ALL CHECKS PASSED, exit 0 (t55-gates/). cli 71 to 81, request_golden 8 to 10, lib 331 to 347. No version bump; rides v0.34.0. NOT PUSHED. |
| T56 | A wrong model id fails in doctor, not on the first message | As built 2026-09-08 from D24, the laptop dogfood of 0.33.0 the same day. THE DEFECT: the operator set the model to an id the key cannot use. `init` accepted it, which is CORRECT (bring-your-own, and init makes no authenticated call), `doctor` reported 8 PASS / 0 FAIL carrying the lines `SKIP: model check would need an authenticated request; skipped` and `reachable: <base>` (TCP + TLS only), so the id was never checked against anything; `/models` correctly omitted it and said nothing about the omission; and the first message failed with a raw HTTP 404, "model luna does not exist", with no connection to the two commands that fix it. Same class as D19: the product had the fix in hand and did not point at it. THE T15 INVARIANT IS AMENDED ON PURPOSE, and the T15 row is left as history: T15 built doctor's model check on ONE unauthenticated listing (`list_models_keyless`) so doctor "cannot touch key files by construction", which STAYS TRUE for keyless selections; for KEYED selections doctor may now make at most one AUTHENTICATED listing per distinct keyed base_url, to the CONFIGURED endpoint only (the same place the key goes on every turn, so no new trust relationship is created), through the existing `list_models_live` that `/models` already uses, skipped entirely under `--no-network`, and no doctor line may contain a key byte (a 401 test with a unique sentinel key in the temp file asserts it). P1 (commit `c2e1944`) NO KEY, NO REQUEST is the load-bearing half: a missing, empty, or non-regular key file is decided from METADATA, through the same `inspect_key_file` the key-file checks use, BEFORE any connection is opened, and the line says which (`NOTE: model check at <base> skipped: the key file is empty (no request sent)`). The sandbox's baked snapshots configure a key path holding an EMPTY file, so a build of one must make ZERO egress to a real provider; `--no-network` would also achieve that and is the WRONG tool, because it drops the reachability line those proofs assert on. The two no-request tests are judged BY THE LISTENER, not by reading the output: it counts connections and keeps every byte sent to it, and the assertion is "the probe connected and not one byte arrived" (doctor's reachability probe is a bare TCP connect that transmits nothing, which is why the assertion is not "never connected"; disclosed as the one place the brief's literal "any connection at all" could not be met while keeping the reachability line the brief also requires). ABSENT IS NOT INVALID, in code rather than prose: Anthropic's listing omits live aliases (`claude-haiku-4-5` is unlisted while `claude-haiku-4-5-20251001` is listed) and proxies alias freely, so an id that some listed dated id extends counts as LISTED, and everything else absent is a WARN naming the id and up to ten listed ids with the same "advisory only" tail the keyless path has, never a FAIL and never the word "invalid". The rule moved OUT of `commands.rs` (`dated_alias_window`'s filter) into `provider::is_dated_alias` plus `newest_dated_alias`, called by both `/models` and doctor so it cannot drift. `list_models_live` gained a timeout variant; `/models` keeps its untimed behaviour (the user typed it and is waiting), doctor passes the same short bound the keyless listing uses. Ten new tests, hermetic, local listeners, no live calls; T15's `keyed_selection_gets_a_skip_line_and_no_listing_request` pinned the SKIP line this removes and is REPLACED rather than kept. P2 (commit `7b55bdc`) THE ATTACH POINT was not one place but two: `main.rs` rendered `format!("provider error: {e}")` identically in the one-shot arm and the REPL arm. `agent::turn_error_notice` is now the ONE place, called by both, so they cannot drift; the brief's "the ONE place" was made true rather than assumed. On an `Api { status: 404 }` it appends ` (the active model is "<id>"; /models lists what this key can use, /model <id> switches)`, keyed on the STATUS and never on the message text, with 400 and 500 asserted byte-identical against the SAME body. `/models` gains one note after the listing when the active id is neither listed nor an alias hit; the T22 context notice keeps its order and bytes, and the two can never both fire, since T22 needs an exact or alias hit and this note needs neither. Two existing tests were RETARGETED rather than deleted: `models_list_renders_ids_empty_and_errors` asserted exact events over a listing its active id was absent from, and the T22 silence helper asserted no notices at all in three cases where the id really is off-list; it now filters the new line out and keeps asserting what it was written to assert. P3 docs and records. NO TOKEN MEASUREMENT AND NO WEAK-MODEL EVAL, and none is implied: nothing in either prompt template or any tool definition changed, so there is no prompt cost to measure and nothing for a weak model to do differently. DELIBERATE NON-GOALS, all held: no validation at `temur init` time, no automatic model switch or fallback, no string-matching of provider messages, no change to the keyless path or to T15's picker. Gates: three, full teed `scripts/check.sh`, both paths, ALL CHECKS PASSED, exit 0, in `t56-gates/`. lib 351 to 360, provider 43 to 45, agent 161 to 166. No version bump; rides v0.34.0. NOT PUSHED. |
| T57 | Every array schema carries items, and gpt-oss-20b gets a real row | As built 2026-09-09 from E1's measurement pass, riding the v0.34.0 cut with no version bump. THE DEFECT: gpt-oss-20b scored 0/9 twice because its bundled chat template renders `{%- if param_spec['items'] -%}` for every array-typed parameter, and temur had exactly one array schema with no `items`, the element type of `spreadsheet`'s `rows` (`src/tools/spreadsheet.rs`), introduced by T54 P3. The absent key resolves to the mapping's own `.items` method and the render fails with HTTP 500 before a token is generated, on every turn that sends tools. GOVERNING PRINCIPLE: the element type is a product decision; having one at all is not. P1 (commit `f7ab9df`) chose the key by measurement. Three candidate shapes were probed against three bundled templates (gpt-oss-20b, Qwen3-4B, Llama-3.1-8B) with doctor's tools-drop probe and E1's raw isolation shape: the parent shape returns 500 on gpt-oss-20b and 200 on the other two, reproducing E1, while all three candidates return 200 everywhere. The first in the brief's preference order was taken, an `items` carrying a description and no `type` key, which matches what the tool accepts (number, string, boolean, null, with `cell()` writing JSON numbers as numbers) without pushing a model toward quoting numbers. Recorded because it would have mattered had (a) failed: candidate (b) declares a union type, which T34's `no_tool_schema_declares_a_union_type` pin forbids, so it would have been a collision with a standing invariant rather than a fallback. COST: 25 prompt tokens in both profiles, measured parent against P1 at ctx 12288 with the same cwd on both sides. That is 92 added bytes, 65 of them the description string, so the structural key alone is about 9 tokens. The parent's own figures (7433 full, 3205 compact) reproduce T54 P4's measurements exactly, which is the control saying the rig measured the same thing. THE INVARIANT: `tests/tools.rs` walks every definition of the standard registry in both prompt profiles at every nesting depth and fails any object typed `array` carrying no `items`, naming the tool and the JSON path; confirmed RED on the parent before the fix, log archived beside the gate. P2 measured what the row was owed. gpt-oss-20b went from 0/9, 0/9 to 9/9, 9/9 on the same model file, template, server build and settings, with zero tool-call parser rejections in either run (E1's transcripts carry 18 HTTP 500s, T57's carry none) and no change to `scripts/weak_model_eval.sh`, since the default configuration scored full marks and the reasoning-effort contingency never triggered. Qwen3-4B regression: task 5 (find-needle) is the only cell that moves, tallying 3 of 6 on the keyed binary against a parent lineage of 9 of 10. The runner did not resolve that. The first two runs dropped it 0/2, a parent control on the same box and hour returned 9/9 and 9/9, and planning then fixed the reading in advance (three or more passes in four fresh runs means variance) before four more runs returned three passes. The transcripts show the mechanism is undirected: both binaries sometimes call `glob` with the three file names comma-joined and misread the successful result as no files found, and both usually recover through `grep` and `read`. P3 records the tally and the lineage together in `docs/OFFLINE.md`. NOT DONE, deliberately: no other schema changed, no template substitution runs, no Part B (the competitor binaries are still absent from this box) and no Part C. The five commits were rebased onto the laptop's docs pass `4e32e68` mid-milestone, with the four code-bearing patch-ids identical across the move. Archive: `~/temur-eval-archive/t57-2026-09-09/`, gates in `~/temur-eval-archive/t57-gates/`. |
| T58 | A file denial is nudged into reading the file | As built 2026-09-09, riding the v0.34.0 cut with no version bump. THE DEFECT (D25, desktop dogfood, head 8ea2aa3): cwd holding exactly one file, sample-resume.pdf, and "can you read my resume and give me feedback?" answered "I can't directly read or process files like a resume ... Just paste the text here!" with ZERO tool calls, twice. THREE SHIPPED LAYERS MISSED IT: T31's and T53's prompt sentences both address a model that ASKS for a file, and this one asked for nothing, it declared an inability; `recover::detect_scope_denial` was silent, none of its five phrases appearing in any observed reply, and had it fired its nudge ("you do not need a tool to answer that") is the OPPOSITE of the remedy; and the read tool's description still carried an inherited claim that it returns images and PDFs "as file attachments", never true of temur and silent about .docx and spreadsheets. P1 (commit `a0904d8`) THE INSTRUMENT FIRST. The nine-task eval cannot see this class: every task in it is an imperative tool instruction, so a conversational request that only implies a file has no row, which is why T53 P2 measured "no drop" and shipped a sentence that does not work. Task 10, `resume-feedback`, is that row, reported OUTSIDE the /9 so the denominator and every published row stay comparable, and held out of `scripts/harness_compare/tasks.sh` because it measures temur's own recovery, which no other harness has; the T37 drift pin was taught the exclusion rather than silenced. RED ON THE PARENT, which is the point of committing it first: FAIL and FAIL on cd02a0a with zero tool calls both runs. P1 RIDER (commit `7f00f00`): half 2 was the candidate's given name alone, which mis-scored a correct run. A model that believes the resume is the USER's writes "your skills" throughout and never says whose resume it is; it read the PDF, quoted its numbers back, and scored FAIL on a name it had no occasion to use. Half 2 is now an alternation of four facts out of the document (Jordan, tinyq, Example Logistics, p99), validated with no model time by rescoring all six archived transcripts against expectations fixed in advance, six of six. P2 (commit `0cfc653`) TWO LAYERS. The loop: `detect_file_denial`, a family of its own, tested BEFORE the scope family so a reply carrying both gets the right remedy; nine fixed substrings, same tail rule and the same `SCOPE_DENIAL_TAIL_CHARS` cited rather than re-derived; caller condition is the scope nudge's. The description: one true line naming the office formats, which both profiles serve unchanged. THE PHRASE FAMILY WAS MEASURED WRONG FIRST AND THE MEASUREMENT CHAIN IS THE RECORD: parent 0/2; A+B 0/2 with Layer A SILENT, because the dogfood six ("read or process", "the ability to read") fired on ONE of the six denials the harness actually produced, which say "read files" and "access"; A+B+C 1/2, that one pass being the nudge's work and MIS-SCORED by the pre-rider criterion; instrument fixed; Layer A extended with three phrases taken VERBATIM from T58's own archived transcripts, the same epistemics the first six had; final 2/2, both via the nudge, both citing tinyq rather than the name. ONE RULED PHRASE SHIPPED NARROWER: the bare "don't have access to" collides with a D12 SCOPE refusal in t45-gates/d12-sentence-smoke-attempt6.log ("I don't have access to a specific explanation of implicit differentiation"), found by sweeping all 357 archived files rather than the 186 planning swept, and it would have handed a model asked about calculus the nudge to go read a file. It ships as "don't have access to your", verbatim from its own seed reply, at no cost in coverage because the bare form was carrying one denial and the other already matches on "upload". Both halves pinned as tests. U+2019 is mapped to U+0027 before matching in `detect_file_denial` ONLY, four of the nine phrases carrying an apostrophe and the same model having written a curly one beside straight ones in one message; the scope family is untouched. A PROMPT LAYER WAS MEASURED AND REJECTED: one sentence in both templates ("You can read PDF, Word and spreadsheet files with the read tool.") cost +14 tokens in both profiles, left task 10 failing, and sat over a task 5 at 0/2. The nudge did the work and the sentence did not, so `src/prompt.rs` is back to cd02a0a's bytes and the text survives only in the archived patch. Same outcome as the T45 P4 sentence and by the same reading. MEASURED, Qwen3-4B-Instruct-2507 Q4_K_M, EVAL_RUNS=2, defaults, keyless and --network none under the heavy-job lock, four separate GPU token probes whose parent control reproduced 3230/7458 every time: prompt floor compact 3230 to 3251 and full 7458 to 7479, +21 both, all of it Layer B, Layer A costing zero because a nudge enters history only when it fires. Nine tasks 8/9 and 9/9 with no task that was 2/2 on the parent dropping; task 5 is 1/2 here and 1/2 on the parent. NOT DONE, deliberately: no change to the scope-denial family or its nudge, no multi-file or upload handling, no change to the nine published tasks, no hosted-model runs, no version bump. Archive `~/temur-eval-archive/t58-2026-09-09/`, gates in `~/temur-eval-archive/t58-gates/`. NOT PUSHED. |
| T59 | A comma-joined glob pattern finds the files it names | As built 2026-09-10, on top of the v0.34.0 cut with no version bump. THE OBSERVATION (T58, four binaries): eval task 5's first call was `glob` with `alpha.txt,beta.txt,gamma.txt`, which globset reads as one literal filename, so "No files found" came back and the model reported the files missing. The tool was right and so was the model's reading of the result; the ToolEnd line echoes the argument, so the transcript shows what was sent and nothing about why it found nothing. Planning counted the shape in 11 of 22 archived task 5 transcripts. P1 (commit `72e7a44`) THE INSTRUMENT FIRST: `EVAL_ONLY=<n>` runs one task, with the SCORE line and the archived results file both marked "not a published row"; task 5 gains a host-read line naming the first glob title and classing it comma-joined, plain or none. Rescoring the 22 archived transcripts offline with the same expressions: 11 comma-joined (every one a Qwen3-4B run), 4 PASS and 7 FAIL; 5 plain, all PASS; 6 with no glob call. BASELINE on the parent binary (1ccba87, sha256 715ef908...), EVAL_ONLY=5 ten times, readings pre-registered in the run script: comma-joined 7 of 10 and 6 of those 7 failed, against thresholds of 3 and 50%; 4 of 10 passed; the one comma pass took 197s reading the files one by one, the six comma failures 12 to 15s each. P2 (commit `892bd66`) TWO LAYERS. In glob.rs a comma at brace depth zero splits the pattern into trimmed, non-empty alternatives kept beside the literal pattern in the one walk, and the output ends with `(comma-separated pattern read as N alternatives)`; braces and comma-free patterns are byte-for-byte as before and the title stays the raw pattern. In glob.txt and grep.txt the inherited "use the Task tool instead" line is deleted, temur having no Task tool. Six shapes pinned in tests/tools.rs and both new tests fail on the parent source. MEASURED, Qwen3-4B-Instruct-2507 Q4_K_M, keyless, --network none, under the heavy-job lock, readings pre-registered before each launch, nothing re-run: P2 binary (sha256 e9a1b081...) EVAL_ONLY=5 ten times, 10 of 10 passed, comma-joined 4 of 10 and none of them failed, every comma run going glob, grep, write. Full eval EVAL_RUNS=2: 9/9 and 9/9, every task that was 2/2 on the T58 final run held, task 5 comma-joined and passing both runs; task 10 (reported, not gated) 1/2, the miss saying "I don't have direct access to your files", which none of T58's nine phrases match, so no nudge fired. Prompt floor, GPU pass, parent control reproducing T58's 3251/7479 exactly: compact 3251 to 3197 and full 7479 to 7425, -54 in both, all of it Layer B. NOT DONE, deliberately: grep's pattern handling (a regex tool), the prompt templates, the nine task prompts (the T37 drift pin stays green), bash.txt's two "TodoWrite or Task tools" lines (todowrite exists), the task 10 phrase above, no new crate. The two commits were rebased from 1ccba87 onto the cut before P3; src, tests and scripts are byte-identical across the rebase and the version line is the only difference that reaches the binary, so the recorded sha256s describe the measured builds. Archive `~/temur-eval-archive/t59-2026-09-10/`, gates in `~/temur-eval-archive/t59-gates/`. NOT PUSHED. |
| T60 | temur writes Word documents and PDFs | As built 2026-09-10 and 2026-09-11, on top of v0.34.0 with no version bump and no new crate. THE ASK: the model already writes Markdown; nothing could turn it into a document. THE CONSTRAINT: README says under 10 MB on 32-bit and the published v0.34.0 i686 asset is 9,512,532 bytes, so every phase recorded its cold musl i686 byte count. P0 (commit `7b78556`) THE INSTRUMENT FIRST: eval tasks 11 memo-docx and 12 summary-pdf, reported outside the /9 in the task 10 shape, each passing only when the file exists AND reading it back through temur's own read tool (run through the tools test binary's `eval_read_back` hook, since tool output reaches no transcript and this box has no unzip or pdftotext) yields a token from the prompt; the drift pin extracts twelve prompts and compares nine. RED on the parent (5e755c0, sha256 102a3f6f...): memo-docx 0 of 3, every run a text file under the .docx name; summary-pdf 0 of 3, two runs searching the work dir for "the three points below" and stopping, one writing a workbook to summary.pdf with the spreadsheet tool. P1 (commit `5dd8e25`): `write_markdown_as_docx` beside the docx reader, pulldown-cmark into headings 1 to 3, paragraphs, code blocks and list items; five zip parts through zip and quick-xml's escape (the document's own rels part binds styles.xml, which the brief's four-part list omitted); literal `- ` and `1. ` item prefixes, no numbering.xml. P2 (commit `6ddbf5d`): `write_markdown_as_pdf` through lopdf, now a direct dependency line, base-14 fonts, US Letter, WinAnsi with the replaced-character count on the result line (the em dash is WinAnsi 0x97 and survives; the brief's test said otherwise and was corrected); the write description's "Never create binary formats" line, false since T54, now says what each extension writes: +5 tokens in both profiles against an exact 3197/7425 parent control. MEASURED, Qwen3-4B-Instruct-2507 Q4_K_M, keyless, --network none, under the lock, readings pre-registered, nothing re-run: P2 binary (sha256 8235ed79...) memo-docx 5 of 5; summary-pdf 0 of 5, the pre-registered STOP. All eight task 12 transcripts on two binaries show the same plan: write the text to summary.txt, then a converter under bash (pdftk, pandoc, pip, apt), a redirect into the .pdf name, or the spreadsheet tool; the write tool was never called with a .pdf path. P2b (commit `f5b9673`), planning's ruling: the correction rides in the result of the command that failed, the T19/T58 shape, zero prompt tokens. A bash result gains one line naming the write tool when a command that names .pdf or .docx exits 127, when any pip or apt install fails, or when a command exits 0 having left plain text under a document name (mtime at or after the command, first bytes not %PDF or PK); the spreadsheet tool refuses a non-.xlsx path before the guard. Token delta 0 in both profiles against P2 (3202/7430), the +5 over the parent being P2's description line. P2b binary (sha256 5b849c77...) summary-pdf 3 of 5, accepted under the pre-registered 3-of-5 reading: the three runs that reached pdftk got its 127 with the nudge and called write with the .pdf path next, and the two misses searched the work dir for "the three points below" and asked for the files without running a command. Full eval EVAL_RUNS=2 on the P2b binary: 9/9 and 9/9, every task that was 2/2 on the T59 full run held; task 10 2/2; memo-docx 2/2; summary-pdf 1/2, the miss a 22-glob search for the points that never ran a command. SIZE (cold musl i686 on this box; the published asset is 54,472 bytes larger than this box's build of the same source): parent 9,458,060; P1 9,653,324; P2 9,558,860; P2b 9,571,244; the line is 10,000,000. NOT DONE, deliberately: tables, images, fonts and styles beyond the subset, .pptx, .odt, .doc, the read side, the xlsx path, prompt template text, a version bump. Archive `~/temur-eval-archive/t60-2026-09-10/`, gates in `~/temur-eval-archive/t60-gates/`. NOT PUSHED. |
| T61 | An unattended run is told to finish and prove it | As built 2026-09-11 and 2026-09-12, on top of v0.34.0 with no version bump, no new crate and no prompt-token cost. THE OBSERVATION (Aug 27 desktop cells, 64 temur cells over two models): two ending shapes account for most of the wasted budget, a question put to a user who is not there (9 of 64) and a completion claim nothing checked (10 of 64), both ending a turn with most of the budget unspent. P0 (commit `916c4b9`) ONE NUDGE, ONE SENTENCE: in the EndTurn branch, after every existing recovery predicate so each keeps its own wording, an unattended session whose turn ended with no ToolUse block in the final message gets one user message saying nobody is reading, to decide for itself if the task is unfinished and to run whatever proves the result if it is finished. `SessionConfig.unattended` is set in main.rs from `oneshot.is_some() || (!use_tui && !stdin.is_terminal())`, so `-p` and a piped plain REPL qualify and a typed REPL and the TUI do not. A `Session.unattended_nudge_sent` latch makes it once per session and is deliberately not persisted and not re-armed by `/clear`, compaction or a provider switch. NARROWED BY RULING 1 before the gate: the predicate also requires that the turn dispatched a mutating tool (`Registry::mutates`, the T46 `ApprovalSite` set: write, edit, bash, spreadsheet) or that the reply ends on a question mark, so a read-only turn that ends in prose is left alone; this also reverted most of the one-shot test ripple, leaving 8 mutating `-p` scripts to wrap. Six tests in tests/weak_model.rs pin the shape, the interactive negative, the three narrowing cases, priority against the promise nudge, the once-per-session latch and the notice text. PROMPT FLOOR, GPU pass, parent control reproducing T60 exactly (3202/7430): delta 0 in both profiles, the message being sent only when the shape occurs. MEASUREMENT 1, the nine-task eval, Qwen3-4B-Instruct-2507 Q4_K_M, EVAL_RUNS=2, under the heavy-job lock, readings pre-registered in the run script, nothing re-run: 9/9 and 9/9, every task 2/2, the pre-registered reading met; the nudge fired in all 24 transcripts and 20 of 24 answered it with prose alone; +16.9% wall clock and about +4,037 input tokens per nudged cell over the 12 cells whose dispatch sequence was identical on both sides. MEASUREMENT 2, the 16-task Terminal-Bench 2 subset on the GPU, temur against itself one commit apart, arm-major, 64 cells, no VOID: candidate 2/16 and 1/16 against parent 1/16 and 0/16, so the pre-registered primary (not below in either run) is met and the nudge did not cost passes; the parent's own 1-to-0 on an unchanged binary is the noise floor, so it is not read as winning passes. `prove-plus-comm` passed in 1 of 2 candidate runs, the same rate as the Aug 27 4B arm. Per candidate cell the nudge fired in 9 of 16 per run, a tool call followed in 3 of 16 and bash in 1 of 16; the parent cells read 0 on all three, which is the control. Wall clock +17.5% on the arm. ENDING SHAPES by an instrument frozen before it read a T61 cell (endshape.py sha256 `45ba54c8...`), 32 cells per arm: question to nobody 3 parent against 0 candidate, unverified claim 13 against 16. TWO FINDINGS RECORDED RATHER THAN SOFTENED: the counter reads a cell's last prose line and the nudge appends a turn after it, so a nudged question is invisible to it, and the honest statement is that the candidate asked in 2 of 32 and took a further turn where the parent asked in 3 of 32 and stopped; and unverified claims went up, so the nudge does not convert a claim into a check on a 4B. SIZE (cold musl i686 on this box, the published asset being 54,472 bytes larger than this box's build of the same source): 9,567,820 against a 10,000,000 line. ONE PROVENANCE DEVIATION, recorded and not fixed mid-run: the cell script was derived from cell-desktop.sh (experiment 1) rather than cell-desktop-exp2.sh, so `-lv 4` was dropped and all 64 cells record `gpu=unknown`; offload is evidenced instead by VRAM peak (5093 to 5094 MiB against 4362 on Aug 27, with 771 MiB in use before launch) and cell timing (mean 99 s against 86 s), and the `n_slots`/`n_ctx` guard read ctx 12288 on all 64. The flag is restored for later matrices and the as-run script is archived. NOT DONE, deliberately: no config opt-out, no second nudge, no rewording of the existing recovery nudges, no change to the ending-shape definitions once frozen, no competitor re-run. P1 (this commit) docs and records. Archives `~/temur-eval-archive/t61-2026-09-11/` (both measurements, the run scripts with their pre-registrations, the frozen counter and the as-run bridge scripts under `m2-scripts/`) and `~/desktop-t61-m2.tgz` (the 64 cells, copied to C: with its sha256 recorded in the desktop ledger). MEASUREMENT 3 (2026-09-12, informational, after the push, MATRIX ONLY): the same two arms on Qwen3-8B with the experiment-3 pins, 64 cells, no void, thinking held off by template kwargs and probed per cell (thinking_off=yes 64 of 64), -lv 4 present so offloaded 37/37 on 64 of 64. The nine-task eval was DROPPED rather than deferred because scripts/weak_model_eval.sh cannot hold thinking off on a hybrid model (no chat-template-kwargs knob, no GPU flags, and the 8B template thinks unless enable_thinking is defined and false), so there is no 8B eval reading. R1, the reading it was run for: a tool call followed the nudge in 15 of 16 nudged candidate cells against 6 of 18 on the 4B, 2.8 times, meeting the rule fixed before the run, so the extra turn is used more by larger models. Parent control 0 of 32 on all three readings. Passes do not separate the arms (parent 0 and 0, candidate 0 and 1, against 1 and 0 for temur 0.28.0), which is the same one-task noise floor. Wall clock +44.6% on the candidate arm against +17.5% on the 4B: a model that acts on the nudge pays for acting on it. Unverified claims read 17 parent against 13 candidate, reported with the caveat that window death and repeat-guard stop take precedence over that shape in the counter and the candidate arm has two more of each, so it is not read as the nudge converting claims into checks. Archive `~/desktop-t61-m3.tgz` sha256 55c862ff..., report `~/temur-desktop/reports/t61-m3.md`, cells and ledger notes on the desktop. |

### T54 P0 spike: per-crate cost (2026-09-08)

Each candidate measured ALONE against a scaffolding-only i686-musl build
(6,226,188 B stripped), so every row is that crate's cost with the
spike's own code held constant. Both i686 targets built for every row.

| candidate | version | licence | musl size delta | crates added | `*-sys` | build.rs compiling C |
|---|---|---|---|---|---|---|
| pdf-extract (pulls lopdf 0.42) | 0.12.0 | MIT | +1,392,640 B (1.328 MiB) | +50 | none | none |
| lopdf alone, no default features | 0.42.0 | MIT | +1,427,584 B (1.361 MiB) | +42 | none | none |
| calamine | 0.36.1 | MIT | +755,232 B (0.720 MiB) | +22 | none | none |
| rust_xlsxwriter | 0.99.0 | MIT OR Apache-2.0 | +1,212,032 B (1.156 MiB) | +9 | none | none |
| zip + quick-xml | 8.6.0 / 0.42.0 | MIT / MIT | +178,624 B (0.170 MiB) | +9 | none | none |
| **all four together** | | | **+3,218,208 B (3.069 MiB)** | **+64** | none | none |
| **all four, after the trim pass** | | | **+3,182,656 B (3.035 MiB)** | **+63** | none | none |

The rows sum to more than the combined figure because zip, flate2 and
the deflate stack are shared between calamine, rust_xlsxwriter and the
docx path. `lopdf alone` is the plan's named size fallback: it is listed
to record that it costs MORE than pdf-extract while producing worse
text, so it was rejected on evidence rather than on preference.

The two shapes that would have cleared the 3 MiB cap, measured and
recorded but NOT taken, since planning ruled GO on the full set:

| shape | musl delta | gnu delta |
|---|---|---|
| read-only: pdf-extract + calamine + zip/quick-xml (P1 only, no writing) | +1.9259 MiB | +2.2293 MiB |
| no-PDF: calamine + rust_xlsxwriter + zip/quick-xml (D23 only, no D20) | +1.9326 MiB | +2.2015 MiB |

The read-only shape fixes D20 and defers D23; the no-PDF shape fixes D23
and defers D20. Either fits the cap; both together do not.

### Queued from desktop experiment 6 (2026-09-01)

The first live differential of T42's overflow recovery
(`~/temur-desktop/reports/FINAL-exp6.md`, 32 of 32 cells, zero VOIDs,
zero timeouts, independently recomputed from the cell trees alone).
Recovery fired 5 times, retried 5 times, and the two arms answered in
opposite directions: arm (b) 2 for 2, arm (a) 0 for 3. Every item below
is traced to a T42 marker in a named cell, never inferred from the
totals, and none of it is a fail-open violation: the contract held in
all five events and no cell is worse off than it would have been
without T42.

The two WORK items here were dequeued by T44 and are kept in place,
marked, because the ladder row should not have to repeat their byte
tables and cell names. The other two bullets were never work: one is
recorded evidence with no change queued, the other is the pair of
things this experiment did not measure. Both still stand.

- **DEQUEUED BY T44** (see the ladder row above). **Arm (a) preempts
  arm (b) on an outcome enum that cannot tell a useful fold from a
  useless one.** `recover_from_context_overflow`
  (`src/agent/mod.rs:865`) returns `OverflowRecovery::Compacted` on ANY
  `AutoCompactOutcome::Compacted`, without ever reading the
  `before_bytes`/`after_bytes` that outcome already carries, so arm (b)
  (`:908`) is unreachable once arm (a) folds anything at all. All three
  arm-(a) firings had one shape: an advisory auto-compaction had
  ALREADY taken the same turn, folding four or five round-trips for a
  large reduction, and arm (a) then found exactly ONE foldable
  round-trip left.

  | cell | advisory fold, first | arm (a) fold, second | retry |
  |---|---|---|---|
  | adaptive-rejection-sampler r1 | 4 round-trips, `48400 -> 29756` | 1 round-trip, `29756 -> 29851` (+95) | rejected at 12957 |
  | adaptive-rejection-sampler r2 | 5 round-trips, `36119 -> 29972` | 1 round-trip, `29972 -> 29972` (0) | rejected at 12797 |
  | build-pmars r2 | 4 round-trips, `29805 -> 27734` | 1 round-trip, `27734 -> 27672` (-62) | rejected at 12947 |

  A fold that summarized one round-trip for a net -62 bytes reports
  `Compacted` exactly as a fold that freed 19k does. What is left over
  is the tail `AUTO_COMPACT_TAIL_ROUND_TRIPS` keeps verbatim, which arm
  (a) cannot touch (not touching the tail is what makes it the tail)
  and arm (b) can, wherever the largest result sits. In all three cells
  arm (b) was the arm that could have helped and was never reached.
  Candidate fix, and the reason this is queued rather than merely
  recorded: gate arm (a)'s `Compacted` return on bytes ACTUALLY freed
  and fall through to arm (b) when the fold freed nothing, keeping arm
  (a) first because a good fold is both cheaper and lossless. This
  experiment supplies the calibration: useless folds freed <= 0.3% of
  `before_bytes`, working folds freed 7-39%.

- **DEQUEUED BY T44** (see the ladder row above). **An announcement
  with nothing behind it.** `build-cython-ext/run2`
  is the only cell in the experiment reading `started=1 completed=0
  failed=0`: a compaction announced and never performed. The advisory
  site decides foldability, prints `compacting automatically` and sets
  `compact_pending` (`:1292`, `:1464`); the fold itself runs at the
  safe point of the NEXT round-trip (`:1306`). Here the model returned
  a plain text message with no tool call, so the turn ended immediately
  after the notice, and a one-shot `-p` run has no later turn in which
  to reach that safe point. The source comment at the advisory site
  ("Foldability is decided HERE, not at the safe point, so the turn
  never announces a compaction it then does not perform") is true for
  foldability and does not cover a turn ENDING in between. Nothing was
  lost and no context death followed; it is an accuracy-of-notice
  item, and it is why that run's totals read 5 started against 6
  completed. Candidate fix: carry the crossing's measured
  `used`/`window` on the pending latch and print the notice AT the safe
  point, immediately before the fold, which makes the count equal by
  construction.

- **Arm (b)'s halving works on live evidence. Recorded, NOT queued.**
  `gcode-to-text` was CTX in all FOUR prior runs (exp 3 r1/r2, exp 5
  r1/r2), always at 49-57 s, always with zero compactions, always dead
  on round-trip ONE. Here, both runs: `truncated the largest tool
  result: 12433 -> 6459 chars`, the halved read let the task proceed,
  and the context death is gone in both. The figure is byte-identical
  across run 1, run 2 and the pre-matrix smoke on the same file. Both
  cells still score `reward=0` (the model answers `"MK4S"` and
  `"Input shaper"` and the verifier rejects it), so this is
  recovered-and-failed and not a pass, and the two claims stay apart.
  The numbers name the mechanism: T19 budgets the tool-output cap at a
  quarter of the window at roughly 4 chars per token, capping the read
  at 12433 chars, and this G-code runs about 1.08 chars per token, so
  those chars arrived as roughly 13400 tokens against a 12288 window.
  Halving is what made it fit. NO change is queued here: the formula
  did the job it was built for, and the T19 cap formula itself stays
  untouched for the reason T42 already recorded (its ~4 chars/token
  assumption is what dense content defeats, and changing it moves every
  model's tool output).

- **Two things this experiment did NOT measure, stated so that neither
  gets assumed later.** (1) Whether reversing the arm order, or gating
  arm (a) on bytes actually freed, would convert the three fail-open
  cells: that is the obvious next experiment and this one did not run
  it, so the queued fix above is a design change with a mechanism
  behind it and no live outcome behind it. (2) Anything at a context
  window other than 12288: every one of the 32 cells ran at ctx 12288,
  and both the 0.3%/7-39% calibration and the 12433 -> 6459 figure are
  measurements at that window on that model, not constants.


### E1 measurement pass (2026-09-09): two off-matrix models

Not a code milestone. Archive, with every log, transcript and diagnostic
script: `~/temur-eval-archive/e1-2026-09-09/`. Measured on the local head
`8ea2aa3` (T56 P3, unpushed), musl i686 sha256 `09c8fdc7...`, against
llama.cpp `server-b10438`, ctx 8192, compact profile, `EVAL_MAX_TOKENS`
3072, `EVAL_RUNS` 2, `--network none` pod. The heavy-job lock was taken
per run and released between runs.

**NO script change was needed and none was made.** The gpt-oss-20b
reasoning-effort contingency in the E1 brief never triggered: nothing
reached generation, so there was no completion budget to burn and no
knob to add. `scripts/weak_model_eval.sh` is untouched.

PART A produced two OFFLINE.md rows (see that file for the full
finding). Llama-3.1-8B-Instruct scored 5/9 and 5/9 with an identical
failing set, every failure llama.cpp's own tool-call parser rejecting
the model's output ("does not match the expected peg-native format"),
never a timeout. gpt-oss-20b scored 0/9 and 0/9, every task failing in
6-7 seconds with HTTP 500 before a token was generated.

**The gpt-oss-20b result is a finding about temur, not about the
model, and it is unreleased.** Its template renders
`{%- if param_spec['items'] -%}` for every array-typed parameter; temur
has exactly one array schema without an `items` key, the element type of
`spreadsheet`'s `rows` (`src/tools/spreadsheet.rs`), introduced by T54 P3
(`b481943`). The absent key resolves to the mapping's own `.items`
method and the render fails. Isolated to that one key against the
running server (array without `items` 500, same array with `items` 200),
and confirmed at product level: the same model, template, server and
settings render temur's full tool set on temur 0.29.1, pre-`spreadsheet`
(prompt_tokens 68 without tools, 1986 with). `temur doctor`'s T34
tools-drop probe already names the failure in the server's own words.
**Queued, and it rides before the v0.34.0 cut**: give that inner array
an `items`. E1 is a measurement pass and deliberately did not fix it.
Done in T57 (`f7ab9df`), which added the key and turned this row's 0/9,
0/9 into 9/9, 9/9; see the T57 row above.

PART B (three-harness comparison, gpt-oss-20b) **did not run**: preflight
failed. Neither competitor binary exists on this box - `OPENCODE_BIN`
(`~/harnesses/opencode-glibc/opencode`) and `CODEX_BIN`
(`~/harnesses/codex/codex`) are both absent, and a filesystem search
found no `opencode` or `codex` executable anywhere. Per the brief,
temur was NOT run alone and called a comparison, and COMPARISON.md is
unchanged.

PART C (Terminal-Bench subset) **deferred**, per the brief's default. The
operator did not opt in, so no TB cell was run.

### D19: a gpt-5 id hard-failed on the token-cap name (public sandbox, 2026-09-07)

The operator ran `/model gpt-5-mini` on the openai template in the public
sandbox. Every turn died, VERBATIM:

```
provider error: api error (HTTP 400) invalid_request_error:
Unsupported parameter: 'max_tokens' is not supported with this
model. Use 'max_completion_tokens' instead.
```

What makes this a finding rather than a configuration error is that the
fix already shipped and could not be found. `max_tokens_parameter` has
selected this exact wire key since T25 F7, validated at config load; the
error text names the field the server wants; and nothing joined the two,
so the user's only route to the knob was reading temur's source or its
USAGE by luck. The failure is also total rather than degraded: not one
turn completes, and the model selection that caused it is the one thing
a `/model` switch is for.

Three gaps stacked: the default is the classic name, a raw `/model`
switch keeps the profile's settings by design, and nothing mapped a
model id to the key. **DEQUEUED BY T52** (row above), which closes all
three: P1 reads the rejection and recovers anywhere, P2 avoids the
wasted call on `api.openai.com`, and the docs now say what happens when
the field is left unset.

### D25: the model said it could not read a file it could read (desktop dogfood, 2026-09-09)

cwd `~/dogfood/d22` held exactly one file, `sample-resume.pdf`. Head
binary `8ea2aa3`, compact profile, ctx 12288, Qwen3-4B. Verbatim:

```
> can you read my resume and give me feedback?
I can't directly read or process files like a resume. However, if
you'd like to share the content of your resume (or specific parts),
I'd be happy to help you review, edit, or provide feedback on it.
Just paste the text here!            [15s, 3216 in / 54 out]

> give me feedback on sampleresume.pdf
I don't have the ability to read or process PDF files directly. If
you'd like, you can copy and paste the text content of your resume
here, and I'll be glad to provide feedback on it.
                                     [16s, 3296 in / 44 out]
```

Zero tool calls in either turn. The same session on the shipped 0.33.0
binary refused three more times, and when asked "can you see what files
are in the directory?" DID call read on the directory, listed the file,
then declined it as "a sample resume (not your actual resume)". The
laptop's original D22 said "Please upload your resume file" and "I
haven't received the file yet".

Three shipped layers missed it, and the reason is the same in each
case. T31's sentence and T53's both address a model that ASKS for a
file; this one asked for nothing, it declared an inability.
`detect_scope_denial` was silent, and its nudge would have been the
opposite of the remedy. The read tool's description gave the model no
written reason to believe it could open a PDF at all.

The fix and its measurement chain are the T58 row above. The part worth
keeping here is what the chain cost, because two of its three readings
were wrong before they were right:

- The nine-task eval could not see this class at all. Every task in it
  names a tool. T53 P2 measured "no drop" against it and shipped a
  sentence that does not work, which is what a blind instrument buys.
- The first phrase family was built from the seven dogfood replies and
  fired on ONE of the six denials the harness produced. The dogfood
  says "read or process"; the harness model says "read files" and
  "access". A family aimed at the wrong sample is not a working family,
  and only running the instrument showed that.
- The instrument's own success criterion was wrong. Scoring on the
  candidate's name failed a run in which the model read the PDF and
  quoted it back accurately, because a model that thinks the resume is
  yours writes "your skills" and never names anyone.

A prompt sentence was measured and rejected: +14 tokens in both
profiles, task 10 still failing, task 5 at 0/2 under it. The nudge did
the work.

### D24: a wrong model id passed every check and failed on the first message (laptop dogfood, 2026-09-08)

The operator set the active model to an id the key cannot use. Every
check temur had said yes:

- `temur init` accepted the id. That is CORRECT and stays correct:
  init is bring-your-own and makes no authenticated call, so it cannot
  know, and a listing is not a capability list anyway.
- `temur doctor` reported 8 PASS / 0 FAIL, carrying
  `SKIP: model check would need an authenticated request; skipped`
  and `reachable: <base>`. The reachability line is a TCP connect plus
  a TLS handshake, so between the two of them the id was never checked
  against anything.
- `/models` correctly omitted the id, and said nothing about omitting
  it, so the listing that held the answer read like an ordinary listing.

The first message then failed:

```
provider error: api error (HTTP 404) ... model luna does not exist
```

a provider error passed through raw, with no connection to the two
commands that fix it. Same class as D19 above: the product had the fix
in hand and did not point at it. **DEQUEUED BY T56** (row above), which
gives doctor the keyed model check under a consciously amended T15
invariant, makes the 404 name the active model and the two commands, and
makes `/models` say when the active id is off its own listing.

### Queued from laptop dogfooding (2026-09-01)

NO items left, and the section SURVIVES anyway. The paste thread that
made up most of it, four bullets covering the TUI going deaf under a
long paste, a pasted block submitted as a series of turns the operator
could not stop, double Ctrl+C defeated by the keys arriving between the
two presses, and the missing Esc regression test, was DEQUEUED BY T43.
The output-formatting thread that remained was DEQUEUED BY T45 (see the
ladder rows above). The section is kept rather than deleted because the
operator stated at the time that there is more formatting feedback not
yet recalled, so the LaTeX bullet was the head of an unfinished list and
not the list; the heading is the place that feedback lands when it is
remembered.

- **LaTeX math renders as its own source.** DEQUEUED BY T45 (P1);
  the entry is kept for the scope judgment and the known limits it
  records, which the ladder row does not repeat. OPERATOR-FLAGGED LOW
  PRIORITY ("nitpicky and not necessarily that important"), and the
  operator states there is more formatting feedback not yet recalled,
  so treat this bullet as the head of a list rather than the list.
  Reported shape: a solved integral came back as
  `Solve $ \int 2x \cos(x^2)\,dx $` instead of anything resembling
  `∫ 2x·cos(x²) dx`. `src/ui/tui/markdown.rs` is a real renderer (658
  lines, pulldown-cmark, CommonMark + strikethrough) but math is not
  CommonMark: `$…$`, `$$…$$`, `\(…\)` and `\[…\]` are not tagged by the
  parser, so every delimiter, backslash command and `^` passes through
  as literal text. The operator's own paste shows the degradation
  compounding — the thin-space `\,` lost its backslash in transit and
  became a stray comma before `dx`.
  Scope judgment, NOT built: real LaTeX layout is out of the question
  in a terminal, because fractions, radicals and limits on an integral
  need two-dimensional placement that the line-based renderer has no
  concept of. What is achievable is a SUBSTITUTION pass — recognise the
  delimiters, drop them, map the common commands to Unicode (`\int` ∫,
  `\alpha` α, `\cdot` ·, `\times` ×, `\leq` ≤, `\to` →, `\sum` ∑,
  `\sqrt` √) and lift simple `^`/`_` runs into superscript/subscript
  codepoints — which would carry the operator's example completely
  while degrading honestly on anything structural. Known limits to
  decide up front: Unicode super/subscripts are an INCOMPLETE alphabet,
  so the mapping must fall back to literal `x^(n+1)` rather than emit
  half a run; and the monochrome contract stated at `view.rs:7` and in
  the `markdown.rs` header (no themes, no backgrounds, no syntax
  highlighting) means this buys no colour and must stay a text
  transform.
  CHEAPER ALTERNATIVE worth pricing first: the model emits LaTeX
  because it was trained to, so one sentence in the prompt profiles
  asking for Unicode math instead of LaTeX might fix the reported case
  with no renderer work at all. It is not free — it costs prompt tokens
  on every turn, and on the operator's own laptop config the floor is
  already 2,715 tokens against an 8192 window (33%, measured
  2026-08-31), so a nudge competes directly with context. It is also
  only advisory, where a renderer pass is deterministic. Decide between
  them before building either; they are not complementary.

### Queued from desktop experiment 5 (2026-08-31)

The auto-compaction differential (`docs/COMPARISON.md`, "Same rig,
auto-compaction on", archive `~/temur-eval-archive/desktop-exp5/`) left
five context-exhausted cells out of 32, and the three mechanisms behind
them are separable. Each candidate below was a decision, not an obvious
yes.

**ALL THREE DEQUEUED by T42 (2026-08-31).** Kept here with what was
actually built against each, because the split between them turned out
to matter more than the list did: the estimator item alone could NOT
have saved the class it describes, and the recovery item is what does.

- **`context_crossing()` cannot see additions made since the last
  response.** It reads the usage the previous response reported, so a
  single large `tool_result` appended on the client side can carry the
  next request past the window with no crossing ever detected. This is
  **3 of the 5** exp-5 CTX deaths, and both `gcode-to-text` cells died
  on round-trip ONE: one capped read of `text.gcode` delivered 12,433
  characters, the request measured 13,402 tokens against a 12288-token
  window, and the value the check had to work from was the first
  response's usage, reconstructed at about 2.9k. Candidate, NOT built:
  fold a chars-based estimate of the client-side additions appended
  since the last response into the crossing check, so the check
  describes the request about to be sent rather than the one already
  answered. The related calibration fact belongs with it: T19's cap
  budgets its bytes at about 4 characters per token, and dense G-code
  measured about 1.2, so one capped read can be about 85% of a 12288
  window on its own.
  BUILT as T42 P2, with a correction the candidate did not make: a
  chars/4 estimate would still have MISSED these three cells, because
  the content that filled the window is exactly the content the divisor
  is wrong about. P2 catches the ordinary large result in time to fold
  it cheaply; what catches this class is P1, which acts after the
  server rejects the request rather than trying to predict it. The
  divisor is deliberately left at 4 rather than tuned to the gcode
  sample, since tuning to the worst case makes every ordinary turn
  compact early. The T19 cap formula itself is a DELIBERATE
  NON-CHANGE: it is now backstopped by P1, and moving it would move
  every model's tool output, which is its own milestone if ever.

- **A context-size 400 is terminal, and nothing tries to recover from
  it.** The provider error propagates out of the turn loop mid-turn;
  there is no reactive-compaction path in v0.29.1 at all. Every cell in
  the blind-spot class above died this way rather than on a detected
  crossing. Candidate, NOT built: one compact-and-retry when the error
  is specifically a context-size rejection and `auto_compact` is on.
  This is deliberately a **separate** decision from the estimator fix
  above: a better estimate would prevent most of these, a retry would
  survive the ones it still misses, and either can ship without the
  other.
  BUILT as T42 P1, and it is the headline of that milestone rather than
  a companion to the estimator fix. Two arms, not one: the
  compact-and-retry the candidate names, plus a halve-the-largest-tool-
  result arm for the case a fold cannot reach, which is the case both
  `gcode-to-text` cells actually died in. Classification is an EXACT
  match on the parsed wire kind `exceed_context_size_error` and nothing
  else. A provider-general error taxonomy is a DELIBERATE NON-CHANGE
  and stays queued below: pattern-matching other providers' overload
  wordings would resend requests rejected for entirely other reasons.

- **The summarize call is subject to the window it is trying to
  relieve.** When staleness means the crossing is first SEEN late, the
  fold itself does not fit. `adaptive-rejection-sampler` run 2 saw the
  crossing at ~11,571 of 12,288 tokens, 94% of the window; the
  summarize request was rejected at 13,518 tokens, auto-compaction
  failed open as designed, and the next request died anyway. That is
  the 1 of 5 in this class, and the 1 failure in the 12 / 11 / 1
  compaction totals. Candidate, NOT built: bound the summarize request,
  either by dropping the tail it is going to keep verbatim anyway or by
  hard-trimming what it sends, so the relief call cannot be the thing
  that overflows.
  BUILT as T42 P3, by the first of the two routes: the AUTO path
  summarizes `history[..tail_start]` only. No hard trim, which would
  have needed a policy for what to cut and would have made the summary
  a lie about what it read. `/compact` and the resume seam keep full
  history, since both discard everything but the summary.

### Queued from v0.30.1 (2026-08-30)

- **`max_tokens` larger than `context_window` makes the context
  advisory fire from the first response.** `context_crossing`'s second
  arm is `window - used < max_tokens`, which is true by construction
  whenever `max_tokens` exceeds the whole window: the advisory then
  fires on the first response of every session, at any usage, and says
  `/compact` about a window that is 33% used. Seen live on
  2026-08-30 in the v0.30.1 smoke (step 3e) with the default
  `max_tokens` 32000 against a 12288-token local window, which is a
  plausible hand-written local config: the anthropic default rides
  along because the openai-compat profile never named its own. Not a
  T41 defect and not fixed there; the arm is correct for its purpose,
  which is warning that the next response cannot fit. Candidate, NOT
  built: a `doctor` WARN when `max_tokens > context_window` for a
  selection, naming both numbers, since that configuration also means
  every request asks for more completion than the server can hold.
  Whether the advisory arm itself should be quieted in that case is a
  separate question and wants the WARN first.
  BUILT as T42 P5, exactly as scoped: WARN, never FAIL, naming both
  numbers, both consequences and the fix. The advisory arm itself is
  untouched, so that separate question stays open and now has the WARN
  it wanted first.

### Queued from T41 (2026-08-30)

- **Nothing probes the context window at REPL startup.** Auto-selection
  keys off the CONFIGURED `context_window` and nothing else, so a local
  server whose allocation was never written into the config resolves to
  `full` regardless of what it actually serves, which is the exact
  configuration most likely to need `compact`. `temur init` writes the
  detected value when the server is up at wizard time and `doctor`
  compares a configured value against `/props`, but a REPL start does
  neither. Candidate, NOT built: probe `/props` once at REPL startup on
  a keyless openai-compat selection and feed the answer to the same
  auto rule, which would make auto work on unconfigured local servers.
  The cost is a startup request on a path that today makes none, and
  the amendment contract on keyless requests (`provider/mod.rs`) would
  have to be extended to cover it, so this is a decision and not an
  obvious yes.
  BUILT as T42 P4. The contract needed no widening in the end: the
  probe is the existing `probe_props_context`, which takes a base URL
  and nothing else and therefore cannot attach auth by construction, so
  startup is a third caller of a call already covered rather than a new
  kind of request. The gate is narrower than the candidate's: keyless
  `openai-compat` AND no configured window AND not `--mock`, so the
  startup request is made only on runs that would otherwise have had no
  window at all. In-memory only, and doctor still recommends the
  explicit config line.

- **The compact-vs-full effect has never been measured on tasks.**
  T41's threshold is reasoned from F6's floor arithmetic (6,991 tokens
  is 57% of a 12288 window, 42% of 16384, 34% of 20480, 21% of 32768)
  and from the context-exhausted cells in desktop experiments 3 and 4.
  Nothing demonstrates that compact-below-threshold improves a score, or
  that 20480 (16384 through v0.30.0) is the right line rather than 12288
  or 32768. What v0.30.1 fixed is only self-consistency with doctor's
  own warning line, which is still arithmetic and still not evidence
  about finished tasks. Candidate, NOT
  built: re-measure the compact-vs-full effect on the Terminal-Bench
  subset from the desktop, after experiment 5, changing only the prompt
  profile. Until that runs, T41's default flip rests on the floor
  arithmetic alone, which is a claim about what temur SENDS and not
  about what it FINISHES. Desktop experiment 5 (2026-08-31) did NOT
  close this: it ran `prompt_profile` `"compact"` EXPLICITLY in both
  arms, varying the binary and not the profile, so this measurement
  remains open.

### Queued from T37 (2026-08-24)

- **A neutral third-party task suite (Terminal-Bench adapter).** Tier 2.
  `docs/COMPARISON.md` is run on tasks from temur's own eval suite and
  says so in its first paragraph, but a disclosure is not a fix. Until
  the same three harnesses are compared on a suite nobody in this
  repository wrote, the differential is evidence about temur's chosen
  tasks and not a capability ranking. The adapter is the work: map
  Terminal-Bench tasks onto the existing three-adapter driver, which
  already handles per-task fresh servers, model pinning and VOID
  quarantine, so the harness side is mostly done.

- ~~**The prose-call recovery path deserves its own measurement.**~~
  BUILT IN T38. T37 showed temur's entire score on Qwen2.5-Coder-3B
  resting on it, which no test asserts directly. A recovery-disabled run
  against the same model would turn "the harness is the difference" from
  an inference into a measured control, and it is cheap: one env knob
  and one cell.

  CORRECTION (2026-08-25). Two things in that last clause were wrong,
  and they are recorded because the entry was written by the milestone
  that had just finished measuring the feature. First, no new knob was
  needed in the PRODUCT at all: `prose_tool_calls` has existed since
  T19 P3, is container-default true, and `false` restores detect+nudge
  byte-identically; it is documented in `docs/USAGE.md`. What was
  missing was a knob in the comparison DRIVER, which had no way to set
  it. Second, "one cell" undercounted: the control needs the native-call
  half too, because a control that only runs where the feature carries
  the score cannot show that the feature is inert where it does not.
  Four cells, two models, two runs each.

### Queued from T31 (2026-08-14)

Found during operator dogfood day 1 and the Coder-1.5B re-run. Five of
the seven findings were built in T31; the two below were deferred with
reasons, not deprioritized silently. The first of the two is now BUILT
IN T35 and is kept here, struck through, so the queue records what
happened to it rather than losing it.

- ~~**The promise-without-a-call shape.**~~ BUILT IN T35. A turn ends
  with the model announcing what it is about to do and making zero tool
  calls, so the work never happens and nothing in the loop notices,
  because every existing guard keys off a call-shaped artifact.
  Detection here is fuzzy by nature ("I'll read the file now" is
  indistinguishable from a plan the user asked for), so it needed
  false-positive design before any code: what distinguishes an
  announcement from a summary, and what a wrong nudge costs a model
  that was answering correctly. That design is what T35 supplies: the
  distinguisher is POSITION (only the message tail is read, so a
  promise phrase followed by the actual work does not fire) ANDed with
  a whole-turn condition (zero tool calls dispatched anywhere), and the
  cost of a wrong nudge is bounded at one extra request by NUDGE_LIMIT.

- **`serve.sh` has no `SERVER_ARGS` knob.** Every llama-server flag the
  script does not already model (sampling, template overrides, slot
  count) requires editing the script. A pass-through would make the
  eval harness able to test a chat template with tool support, which is
  the remedy the tools-drop finding above points at and currently
  cannot be exercised. Deferred: it widens what `serve.sh` promises,
  and the argument-quoting rules in POSIX sh deserve their own design
  pass rather than a rider.

  PARTLY RESOLVED 2026-08-18 (T34): the template case, which is the one
  this item was actually written for, now has its own named knob,
  `CHAT_TEMPLATE_FILE`, in both `serve.sh` and `weak_model_eval.sh`.
  The general `SERVER_ARGS` pass-through stays OPEN, and my judgment is
  that it should stay open rather than be built next: every argument
  for deferring it holds unchanged, and the case for it just got
  weaker, not stronger. A single typed knob validates its input (the
  file must exist and be readable), can be compared against a running
  server, and can carry a warning that names the specific hazard it
  introduces. An opaque argument string does none of those, and the
  hazard it would have covered here was not "a flag is missing" but "a
  substitute template makes a model hallucinate confidently" - which
  only a knob that knows what it is can say. Build the next one the
  same way, one named knob per real need, until a use appears that
  genuinely cannot be named.

Also recorded: the Coder-1.5B re-run scored 5/9 and neither confirms
nor refutes T30's expectation that the preamble-then-fence fix would
raise it. The re-run was a dogfood pass, not a matrix pass: one model,
one day, and the tasks that moved are not the tasks the fix targets.
RESOLVED 2026-08-15: T32 ran both the formal bridge check and the
matrix pass, and the expectation is closed as NOT CONFIRMED and not
testable by this instrument; see the disposition on the T30 row.

### Queued from T13 acceptance (2026-08-05)

Found during hosted verification. T27 (2026-08-12) cleared this list
except for the entry below, which survives because it could not be
reproduced rather than because it was deprioritized.

- **`/models` listing renders two ids on one line.** Observed once, in
  the operator's terminal, during T13 acceptance. T27 could not
  reproduce it: the TUI transcript was rendered at every width from 4
  to 200 columns with ids built so that even a fragment of one landing
  beside another would be caught, and no row ever mixed content from
  two ids; the plain REPL prints one line per id and cannot merge
  either. The probe is kept as a regression pin
  (`models_listing_never_puts_two_ids_on_one_row`). Deliberately not
  fixed blind. Reopening this needs specifics from a live session:
  terminal emulator, exact width, and the id list that did it.

**Session cost visibility** for keyed users is built and now closed on
both halves: T24 gave `/status` the estimate, and T26 gave it a voice
of its own every $5 crossed, which was the escalated arm that dogfood
item (predating this list) had left open. The next milestone is the
planning session's call; the standing gates are T13's hosted
verification (parked on keys) and the public flip.

### Queued from T29 (2026-08-12)

Found while measuring the model matrix. NOTHING was fixed in T29 by
design: the milestone recorded findings so a later one can act on them
with the numbers already in hand. This list is now CLEARED.

T30 (2026-08-12) took four of them: 1 (the silent preamble-then-fence
shape now nudges), 8 (the base-directory line is conditional), 6 (a
write over non-empty content reports what it replaced), and 7 (the
baked default and the "(primary)" label moved to Qwen3-4B-Instruct-
2507).

T32 (2026-08-15) took the remaining five together, which is how they
were queued: items 2 through 5 all changed what a published number
means, so they had to land in the same pass that re-ran the matrix and
restated the scores. Item 2 reworded eval tasks 2 and 9 so no literal
placeholder appears; item 3 promoted `max_tokens` to `EVAL_MAX_TOKENS`
at a 3072 default; item 4 added `EVAL_RUNS` and the published table now
carries two scores per model, which turned the noise claim from an
anecdote into the table's headline caveat; item 5 archives every failed
task's work and state dirs before teardown. Item 9 needed a live model
and got one: the archived session JSON shows Llama-3.2-3B emitting a
structurally perfect `edit` call whose `replaceAll` is the string
`"false"` rather than the boolean, which the tool rejects and the model
resends verbatim until the repeat guard stops it. That capture opened
the tolerant-parsing item queued from T32, which T33 built.

### Queued from T32 (2026-08-15)

Found while re-running the matrix, both left alone deliberately at the
time: fixing either one mid-pass would have made the rows measured
before the change incomparable to the rows measured after it. This list
is now CLEARED. T33 (2026-08-16) took both: the stringified-scalar item
became field-level tolerant coercion at the argument boundary, and
`EVAL_TASK_TIMEOUT` now binds through podman's own `--timeout`.

### Queued from T33 (2026-08-16)

Both items were measured from the archive on 2026-08-17 rather than
acted on blind, and that measurement moved the effort from the first to
the second. The second is now BUILT IN T36 and is kept here, struck
through, so the queue records what happened to it rather than losing
it.

- **A stringified `"0"` offset now fails a RANGE check instead of a
  type check.** T33's coercion did what it claimed and the primary
  metric is clean (sixteen stringified-scalar rejections to zero), but
  the re-measure surfaced what was hiding behind the type error: every
  `offset` Llama-3.2-3B sent was a string, and nineteen of them were
  `"0"`. Those now parse successfully and then hit `read`'s own
  `offset must be greater than or equal to 1`, because offsets are
  1-indexed. The model is wrong about the VALUE, which is not a
  tolerance question, and temur's error already names the rule and asks
  for a rewrite. So this is queued as a MEASUREMENT rather than a
  defect: whether a model that sends `"0"` recovers from a range
  message when it did not recover from a type message is unknown, and
  the archived sessions can answer it. Do not "fix" it by silently
  reading `0` as `1`: an off-by-one that reads a different line than
  the one asked for is worse than a loud refusal, and the T33 no-
  corruption rule is the same principle one level up.

  MEASURED 2026-08-17 from the archive, and it shrinks the item. The
  nineteen events are not a pattern across the pass: they are ONE task
  in ONE run, `task8.run1`. Post-rejection the model corrected `offset`
  to `1` in about 11 of 19 and resent `"0"` unchanged in 8; the T32
  type-rejection comparison over the same tool is 3 of 5 recovered, 2
  abandoned. So the model partially recovers from BOTH messages and the
  sample is far too small to rank one against the other. What the task
  actually died of was not this at all but the loop queued directly
  below, which is where the effort belongs.

- ~~**A rotating repertoire of tool calls passes every loop guard.**~~
  BUILT IN T36. The guards were each deliberately narrow: the doom-loop guard needs
  three IDENTICAL CONSECUTIVE calls, the T4 alternating-pair guard
  needs a strict `A,B,A,B,A,B` over a six-deep fingerprint window, and
  T31's `ProseRepeatGuard` compares against the LAST dispatched call.
  A model that rotates through roughly six distinct calls satisfies
  none of those shapes and runs unbounded. Evidence, and the reason
  this is filed rather than theorised:
  `~/temur-eval-archive/llama32-coercion-2026-08-16` `task8.run1`, 77
  tool calls in one task with ZERO identical-consecutive pairs, cycling
  read offset `"0"` x19, `gunzip -c` x15, read offset `"1"` x14, `zcat`
  x9 plus `cat`, `gunzip` and `write`, ending at the context window on
  440,983 input tokens with temur's overflow-reworded truncation
  notice. This is the H1 cost/context-burn class rather than a
  correctness bug: like T31's H1 the task fails either way, and what
  the gap costs is tokens and wall clock. Note the tension before
  building anything: widening a loop guard trades against legitimate
  repetition, since a model editing ten files really does call the same
  few tools in a rotation, so the discriminator has to be lack of
  PROGRESS rather than repetition alone.

  T36 is built on exactly that discriminator. A dispatched call is
  futile when its own `{name}:{input}` fingerprint AND its result both
  repeat an earlier call from the SAME turn, which is information
  gained of zero rather than repetition: a ten-file edit rotation has
  ten distinct fingerprints, and a reread after an edit has a changed
  result, so neither ever counts. Re-simulated against the archived
  history, the 77 calls are 9 distinct fingerprints and 67 futile
  dispatches; the notice lands at call 13 and the stop at call 28.

### CORRECTION 2026-08-26

A "Queued from T39 (2026-08-25)" entry stood here for one day claiming
that temur loses Terminal-Bench tasks through turns that assert
completion while calling no tool, and that the T36 futile-call guard
could not see the shape by construction. **That entry is removed.** It
described an artifact of the T39 harness adapter, which delivered each
task instruction one line per turn, so the model was answering
fragments rather than narrating false progress. With the instruction
delivered whole the signal falls from 52% of turns to 14%. The T36
guard was never the issue.

### Queued from T34 (2026-08-18)

- **gemma-3-4b's 0/9 is still unexplained.** The other two
  tools-dropped models came off zero the moment a working chat template
  delivered the tools: Phi-4-mini 0/9 to 4/9, SmolLM2-1.7B 0/9 to 2/9.
  gemma-3-4b did not. Under the same substitute Qwen2.5 template its
  doctor probe went 55 to 213 prompt tokens, so the tools demonstrably
  ARRIVED, and it still produced zero native tool calls, zero prose
  recoveries, and spent 150-430 seconds per task generating confident
  fabricated tool results including the contents of a `README.md` that
  does not exist. So the delivery problem was real and was fixed, and
  something else is in the way. Unknown whether that something is the
  model, the encoding mismatch, or gemma's own template needing a
  different substitute; the eval archive plus one hour of probing would
  narrow it. Worth doing because the honest OFFLINE.md line for this
  row is currently "unresolved", and because it is the one case where
  the substitute-template recipe converts a silent failure into an
  expensive one.

- **The tools-drop probe's cost is now real, and unmeasured off this
  machine.** 106 seconds of prefill on one CPU-only box with one model
  at ctx 8192 and the FULL prompt profile. The compact profile sends
  roughly a third of that text, and a GPU server would not notice
  either. Nobody has measured the spread, and the 300s bound was chosen
  from a single data point with headroom rather than from a
  distribution. If a second machine or a slower model ever runs doctor
  against a local server, record what it cost.

### Queued from v0.29.1 (2026-08-29)

- **Mid-turn persistence writes the whole session twice per
  round-trip.** `persist_now` runs at the top of every turn-loop
  iteration and again after each assistant append, and each call
  serializes the entire envelope, writes a per-pid temp file and
  renames it. At the 4 MiB `session_max_bytes` default that is ~8 MiB
  of serialization and I/O per round-trip on a 32-bit target, and the
  over-cap path is worse: `session_store::save` re-serializes every
  message individually to size them and then serializes the trimmed
  envelope again, three passes over the history for one write. F4 of
  the v0.29.0 code review, and deliberately NOT fixed there: the
  crash-safety it buys is the entire point of T40 P2, and trading it
  away needs a measurement first. Measure the cost at the cap on the
  i686 target, then choose between dropping the top-of-loop write
  (redundant except immediately after a fold, which is the one case
  that changes history without appending an assistant message) and
  skipping the write when the serialized bytes are unchanged.
  Measured in v0.45.6: about 15 ms per tool round-trip near the 4 MiB
  cap and about 42 ms over it, on the host. Left as is.
  Fixed in v0.45.7 for the turn-end pair only: a turn that ends
  normally writes the session file once at the end. The writes per
  round-trip stay as they are.

### Queued from T40 (2026-08-27)

- **temur's own request floor is most of a small window.** Measured
  against the local llama.cpp server (Qwen3-4B, one request per
  profile, `context_window` 12288, prompt `"x"`): the FULL prompt
  profile costs **6,991 prompt tokens** before the task is considered
  at all, and the COMPACT profile **2,763**. System prompt plus eight
  tool definitions, nothing else. At ctx 12288 the full profile
  therefore leaves ~5.3k tokens for the entire task, which is part of
  why both boxes show ctx-exhausted temur cells: the window was
  substantially spent before the first instruction. It also means a
  4096-token `context_window` is not merely tight but unusable, since
  the floor exceeds the whole window and the advisory fires on the
  empty session (seen live in the T40 smoke, run 1). Candidates, NOT
  built: select the compact profile automatically when
  `context_window` is below a threshold, and report the floor in
  `doctor` so it is visible before a run rather than inferred from a
  failure. **F6 (T40)** in the RUNBOOK; finding numbers restart per
  record, and an unqualified "F6" already means three different things
  across this file and the RUNBOOK, so cite it with its milestone.
  **DEQUEUED by T41 (2026-08-30): both candidates built.** Auto is now
  the `prompt_profile` default with a 20480 threshold (16384 through
  v0.30.0, raised in v0.30.1 to stop contradicting doctor's own WARN
  line), and `doctor`
  reports the floor with an offline estimate plus a measured figure on
  a keyless local endpoint. The two follow-ons T41 could not close (no
  startup window probe, no task-level measurement of the effect) are
  queued under "Queued from T41" above. The measurement note attached
  to F6 in the RUNBOOK carries a dated correction: the mechanism it
  offered for a 40-token gap between two readings does not exist in
  the tree.

- **The promise guard exempts the case auto-compaction lives in.** T35
  D2 nudges a turn that ends by promising work, but only when NO tool
  ran all turn: a turn that promised and never acted is suspect, one
  that worked and then promised is not. A long tool-using turn that
  ends with future-tense intent and no call therefore falls straight
  through, and that is exactly the shape of a compacted turn, which is
  long and tool-heavy by definition. First live instance is T40 smoke
  run 3b: after a clean compaction the model wrote "Now creating
  summary.txt with the complete list of files and their first lines."
  and ended the turn without the call, leaving the task unfinished
  while reporting success. 1 of 2 auto runs. Candidate, NOT built:
  extend the D2 predicate to fire on a promise in the FINAL message
  regardless of earlier tool use, which is a narrower condition than
  the current whole-turn one and should not touch the cases T35 tuned.
  Evidence: `~/temur-eval-archive/t40-smoke/README.md`.

### Queued from T39 (2026-08-26)

- ~~**An unattended agent has no way to compact.**~~ SHIPPED in T40
  (v0.29.0) as `auto_compact`, default on in one-shot `-p` only. The
  original entry follows for the record. Desktop experiment 1 saw the
  same wall on a second machine (GPU, same ctx 12288) in
  `build-cython-ext` and `gcode-to-text`, the same two tasks as the
  main box; that run is archive-only evidence
  (`~/temur-eval-archive/desktop-exp1/`) and was never a measured
  comparison, so it corroborates the finding and scores nothing.

  Desktop experiment 3 (2026-08-29). The same GPU box ran the same
  16-task subset again on Qwen3-8B with thinking held off, and
  ctx-exhausted cells went from 7 to 22 across the three harnesses
  (temur 7, opencode 14, codex 1). No cause is attributed and the
  binary there is still 0.28.0, so it is not a measurement of what
  shipped. Published as "Same rig, larger model" in
  `docs/COMPARISON.md`; evidence `~/temur-eval-archive/desktop-exp3/`.

  Desktop experiment 4 (2026-08-30). The same box and the same subset
  again, on Qwen3-Coder-30B-A3B-Instruct with a partial MoE offload,
  and ctx-exhausted went 7 to 22 to **40 of 96 cells**, now the single
  dominant outcome and spread across all three harnesses (temur 16,
  codex 14, opencode 10) and 13 of the 16 tasks. temur's own share is
  16 of its 32 cells, the largest yet. The binary is still 0.28.0
  there too. Across the ladder the pass totals are 7/96 at Qwen3-4B,
  4/96 at Qwen3-8B and 21/96 at 30B-A3B, so the model moved the score
  while ctx-exhausted grew with it. Published as "Same rig, MoE model"
  in `docs/COMPARISON.md`; evidence
  `~/temur-eval-archive/desktop-exp4/`.

  Original entry: temur watches its own
  context fill, says so, and then dies on the next request. Measured on
  Terminal-Bench with one-shot `-p`: the advisory fires at roughly
  11,942 of 12,288 tokens telling the user to run `/compact` or start a
  new session, and the run then ends on an HTTP 400 from the server,
  request 13,523 tokens against a 12,288 window. In one-shot there is
  no user to type either remedy. The advisory is correct and useless at
  the same time. Candidate: auto-compact in one-shot when the advisory
  threshold fires, or an explicit `--auto-compact`. Note the wall is
  not temur-specific, codex hits it at the same context size in 3 of
  its 32 cells, so what is missing is the unattended remedy rather than
  headroom. Evidence: `~/temur-eval-archive/t39-terminal-bench/`,
  F4 in its `PRODUCT-FINDINGS.md`.

- ~~**T40 auto-compaction differential on Terminal-Bench.**~~ RAN as
  desktop experiment 5 (2026-08-31), published in docs/COMPARISON.md
  "Same rig, auto-compaction on"; its leftover CTX cells produced the
  exp-5 queue section above. The original entry follows for the record.
  Added 2026-08-29. Every Terminal-Bench number published so far was
  taken with a v0.28.0 binary, which predates `auto_compact`, so the
  feature built for exactly those cells has never been measured on
  them. temur-only, v0.28.0 against v0.29.1, same GPU box, same 16-task
  subset, Qwen3-8B with thinking off, two runs each: the one variable
  is the binary. Planned as desktop experiment 5.

- ~~**A killed run loses its whole session.**~~ SHIPPED in T40
  (v0.29.0): the session is written after every round-trip, so a
  `SIGKILL` costs at most the request in flight. The candidate below
  guessed "append as the turn proceeds"; what shipped rewrites the
  whole file at each point instead, which keeps the existing atomic
  write and size-cap semantics rather than inventing an append format.

  Original entry: temur writes
  `sessions/<id>.json` at exit, so a run stopped by a hard kill leaves
  nothing: no transcript, nothing for `--continue` to resume, nothing
  to inspect afterwards. 4 of 32 Terminal-Bench cells have no session
  file and all four are the cells whose budget expired. This bit the
  measurement as well as the user: turns and tool calls are
  unavailable for exactly the cells where they would be most
  interesting. Candidate: append as the turn proceeds rather than
  writing once at exit. A SIGTERM handler alone would not be enough,
  since SIGKILL cannot be trapped. F5 in the same archive.

- **temur addresses a user who is not there.** On a single-line
  Terminal-Bench task the model ended its turn asking permission to
  proceed and received EOF instead of an answer. Same family as the
  item above it: one-shot and piped runs have no interlocutor, and
  anything deferred to a next turn never happens. Smaller than the
  other two and possibly a prompt-profile sentence rather than code.
  F1 in the same archive.

### T0 - Identity + honest gate
- Rename `opencode-rust` → `temur`: package name, `--version`, binary name,
  doc headers, RUNBOOK. Keep an MIT attribution note for the OpenCode-ported
  tool prompts.
- Skills dir: introduce `.temur/skills`; keep reading `.opencode/skills` as a
  fallback for one release.
- **Close the gate gap: the shipped artifact is currently the least-tested
  one.** The repo's build config and check.sh cover only the gnu *debug*
  target; the musl-static ship path is an undocumented build variant. check.sh
  additionally: builds `--release` for `i686-unknown-linux-musl`, asserts
  staticness via `readelf -l` (**no `INTERP`**) and `readelf -d` (**no
  `NEEDED`**), runs the test suites and mock-REPL/TUI smokes in the container
  **against the musl binary**, and runs `--version` + mock smoke in a bare
  (busybox/near-scratch) container where a dynamic binary could not even load.
- gnu-debug stays as the fast inner loop; musl-release is the acceptance path.

### T1 - Provider-neutral core
Move `ContentBlock`, `StopReason`, `Usage`, `Role`, `ResponseMessage` into
`provider::types` as plain data (serde retained only for temur's own use, e.g.
T5 persistence, never as a wire format). `anthropic::types` keeps its wire
shapes and gains explicit to/from-wire conversion; `cache_control` injection
stays inside the Anthropic provider. `Usage` becomes best-effort; `ChatRequest`
gains the neutral optionals from §2. Exit criterion: the entire existing
fixture + live-conformance suite green with **zero fixture changes**, proof
the refactor is pure re-plumbing.

### T2 - OpenAI-compatible provider
- `provider/openai_compat/`: wire types, chunk-stream SSE decoder (shared
  line-framing extracted from the Anthropic parser), transport via the
  existing `Transport` seam, retry policy reused.
- **Fixtures, same discipline as M1, no live calls from the build session:**
  (a) hand-authored chunk streams from the OpenAI API reference, critically
  tool-call `arguments` fragmented across chunks, parallel tool calls,
  `[DONE]`, final-chunk usage; (b) cross-checked against openai-python/-node
  SDK test fixtures (read-only reference; divergences resolve toward the
  SDKs); (c) **quirk fixtures modeling local servers** (llama.cpp/Ollama):
  absent usage, absent tool-call IDs, whole-call-in-one-chunk, role deltas.
  A later operator-run capture against a real local server can be frozen in as
  layer 3, mirroring `tests/fixtures/live/`.
- Config: `provider: "anthropic" | "openai-compat"` plus per-provider
  `base_url`/`model`/auth. API keys only by file path (`APP_SECRET_FILE` or a
  per-provider path, never env, never argv), explicitly optional for keyless
  endpoints. Defaults stay `anthropic` / `claude-sonnet-5`; no default flips
  without a decision.
- Write down the expected trait changes (§2's leak list) as predictions and
  diff them against what actually changed in review. This milestone is graded
  as much on what it reveals about the abstraction as on the feature. If T1
  was done well, `provider::mod` should barely change; every place it does is
  a lesson.

### T3 - Offline/local polish
Keyless startup path; tolerant degradation when usage/IDs are absent; clear
behavior at small context windows; `docs/OFFLINE.md` (llama.cpp + Ollama
quickstart, LAN topology, recommended small models). Acceptance: a scripted,
operator-run end-to-end demo: temur (musl-static, in the container) driving a
local llama.cpp server with zero internet. Running an inference server from a
build session is new system surface: plan and ask first.

### T4 - Weak-model hardening
The §2 P0 list: argument repair, text-emitted-tool-call detection, bounded
correction retries, compact prompt profile selected per model/config, guard
extensions, plus `tests/weak_model.rs`: scripted fixture streams that *are*
the misbehaviors (malformed args, hallucinated tool names, loops), asserting
the loop degrades politely.

### T5 - Session persistence
`--continue` / session files under a config dir; JSON in the neutral
vocabulary; atomic writes (power-cut-friendly, it's the niche); size-capped
with `u64` discipline. Anthropic thinking signatures round-trip opaquely.

> As-built note: session files live under the STATE dir
> (`$XDG_STATE_HOME/temur/sessions`, fallback `~/.local/state`), not the
> config dir as written above: megabyte transcripts of tool output don't
> belong in a dotfile-synced `~/.config`.

### T6 - Editing + interruption
Port OpenCode's fuzzy matchers (whitespace-tolerant, block-anchor) behind the
existing exact-match-first behavior, with offline table-driven tests; add the
cancel flag/seam from `docs/TUI.md` so a turn can be interrupted without
killing the process.

> As-built notes (2026-07-21): both halves landed offline-gated.
> **Interruption:** a session-owned `CancelToken` (`Arc<AtomicBool>`),
> polled once per received SSE frame in both provider drive loops, in
> ≤200 ms slices of retry backoff and bash waits, and per tool call in a
> batch; TUI Esc sets it. Landing keeps completed content, drops mid-JSON
> `tool_use` (`input_raw`) and unsigned thinking, and answers kept
> `tool_use` blocks with synthesized `[interrupted by user]` error results
> in one message: history stays wire-valid and the driver-loop save
> persists it. Exclusions: plain-REPL interruption (blocked main thread,
> SIGINT would need a new dependency) and fully stalled streams: ureq
> timeouts are whole-phase deadlines, not idle timeouts (verified in
> ureq 3.3.0 source), so they cannot implement cancel-polling and
> double-Ctrl+C force-quit remains that escape hatch. Found en route:
> `sh -c` forks its command, so bash kill/timeout now kill the process
> GROUP via the sh *builtin* kill (minimal images ship no kill binary).
> **Fuzzy edit:** OpenCode's line-trimmed and block-anchor matchers
> ported behind exact-match-first; within a matcher ≥2 candidates is an
> error demanding more context (stricter than OpenCode, never a guess);
> `replaceAll` stays exact-only; no Levenshtein scoring at all. Fuzzy
> successes are marked in the tool output; the prompts still demand
> exactness.

### T7 - Multi-arch packaging
Release builds for `i686-musl`, `armv7-musleabihf`, `aarch64-musl`,
`x86_64-musl`; per-target readelf gates; checksums; an install page that leads
with the one-liner. ARM targets get build-level verification even if hardware
smoke-testing waits for hardware.

**As-built (2026-07-22).** All four targets ship from the one proven recipe:
rust-lld against rustup's self-contained musl; per-target CC for ring's
C/asm (host gcc for the x86 pair, Ubuntu cross-gcc for the ARM pair) with
`-U_FORTIFY_SOURCE -fno-stack-protector` on ARM. The planned fallback ladder
(clang, vendored musl-cross toolchains, cross-rs) was never needed. Fortify
data point: an aarch64 build *without* those CFLAGS also links: musl
provides the `__stack_chk_*` symbols ring's objects reference, and gcc
13.3/ring 0.17.14 emits no fortify `__*_chk` at all, so the flags are
defense-in-depth against toolchain drift, not currently load-bearing.
Verification matrix: i686 = the unchanged full `check.sh`; x86_64 = native
full test suite + host smokes + TUI pty + bare amd64-busybox proof; ARM =
build-level gates (ELF class/machine, static, no INTERP/NEEDED, armv7
VFP-args tag) plus qemu-user smokes (`--version`, live `tls-probe` through
ring's real ARM asm, mock REPL). qemu is not hardware (scheduling, timing,
and kernel-interface behavior differ), so the ARM hardware smoke stays an
open follow-up until hardware exists; `scripts/release.sh` gates a release
on all of the above plus the leak grep and checksum staging.

### v0.1.1 - post-release review fixes (as-built, 2026-07-23)

A high-effort adversarially-verified code review of the shipped T6+T7
range found 10 defects; v0.1.1 fixes all ten. CONFIRMED correctness:
**F1** block_anchor bound the nearest closing anchor with no middle check
(silent mis-splice - now: exact-expected-offset preference + a ≥½
order-preserving middle-similarity guard on the nearest fallback; match
correctly or refuse); **F2** the installer's GNU-only `sha256sum -c`
flags broke busybox/Alpine, the core musl audience (now portable
awk-extract + string compare, unlisted artifact = hard fail; tested in
busybox itself via `scripts/install_test.sh`); **F3** the fuzzy splice
kept the model's indentation verbatim, corrupting nested Python-style
blocks (now: uniform leading-whitespace delta re-applied to newString,
inconsistent delta refuses); **F4** plain-REPL Ctrl+C orphaned bash
children (now: `src/signal.rs` SIGINT handler, plain mode only, no
SA_RESTART; first press = cooperative interrupt via the shared token,
second press = exit 130; new direct dep `libc`, FFI-only; closes the T6
exclusion); **F5** an Esc racing a stream error swallowed the error AND
the streamed partial (now: providers return the partial under cancel,
the agent's notice carries a surviving real failure). PLAUSIBLE hazards:
**F6** thinking-only interrupted landings persisted a message that 400s
on replay (now: push nothing); **F7** Enter+Esc coalescing could drop
the interrupt via turn-entry `cancel.clear()` (now: the clear moved to
submission (TUI Submit arm / plain REPL post-read_input), documented
invariant on `Session::turn`). Cleanups: **F8** matchers precompute
spans/trims once; **F9** one private `Session::build` behind new/resume;
**F10** `INTERRUPT_MARKER` const + one synthesis helper. Every fix
carries regression tests; gates: full `check.sh` per phase, installer
matrix (host + busybox), SIGINT black-box matrix, full `release.sh`.

### T8 - Daily-driver UX (shipped as v0.2.0)

Post-v0.1.1 direction (operator-decided): daily-dogfooding ergonomics,
landed as independently gated pieces with no per-piece release: T8
shipped as v0.2.0. All feature pieces (P1–P3) landed 2026-07-25; the
close-out (version bump, docs, full release.sh + installer gates,
annotated tag, private GitHub release with closing gate) ran the same
day, repeating the v0.1.1 PRIVATE release flow. Close-out as-built: the
bump touched exactly the six pinned sites (Cargo.toml/Cargo.lock,
install.sh VERSION, three README pin groups); no product code and no
dependency changes rode along. The PUBLIC one-liner gate remains the
one open release item, deferred to the visibility flip (RUNBOOK).

**T8-P1 (as-built, 2026-07-25): slash commands + named-profile model
switching.** Config gains `profiles` (nickname → provider/model/base_url/
api_key_file/max_tokens/context_window) plus a startup `profile`
selector; every profile is validated eagerly at startup, so `/model` can
only fail on credential/IO, and absent profiles are byte-identical to
pre-T8 behavior (error strings unit-asserted). Any leading-`/` input
line is command-space, intercepted between turns and never reaching the
model or history: `/help`, `/status`, `/model [name]`, `/clear`,
`/thinking [on|off]`. One live construction path (`provider::build_live`)
serves startup AND switches, credentials read by path at activation
time, never cached across switches; `/model` builds the new provider
first and mutates the session only on success (atomicity proven through
the real path with an unreadable key file and with `APP_SECRET_FILE`
unset); `/clear` persists the emptied session immediately so
`--continue` resumes empty. Command feedback travels as `AgentEvent`s:
`Notice` text plus `ModelSwitched`/`ThinkingChanged`/`SessionCleared`
chrome signals (`ThinkingChanged` is a small scope addition over the
plan so TUI footer chrome cannot go stale). TUI: commands echo as dim
`Cell::Command` lines, recallable via ↑, and never claim the title, a
User cell, or the busy spinner. Mutating commands are disabled under
`--mock`/`--capture-sse`. Deliberately punted from this piece: the
`scripts/check.sh` container-suite-list edit and the `tests/sigint.rs`
fold-in that would ride with it (RUNBOOK note stands, since closed by
T8-P2's check.sh hygiene pass).

**T8-P2 (as-built, 2026-07-25): markdown rendering + monochrome styling
pass + check.sh hygiene.** Landed as its own gated sub-phases. (1)
check.sh hygiene, the milestone's sanctioned check.sh edit: every
host-side product invocation now runs with isolated
`XDG_CONFIG_HOME`/`XDG_STATE_HOME` in the run's temp dir, so the
operator's real config can no longer break the host TUI pty smoke (the
T8-P1 neutral-XDG workaround is retired), and `tests/sigint.rs` joined
the container suite list on both paths. (2) Markdown rendering:
`src/ui/tui/markdown.rs`, a pure `render(text, width) → Vec<Line>` over
pulldown-cmark 0.13 (default features off, strikethrough the only
extension; lock delta: pulldown-cmark + unicase only, no *-sys crates;
stripped i686-musl release grew ~260 KiB to ~5.6 MiB). Applies ONLY to
assistant prose in the TUI; the plain REPL and all other cell types are
byte-identical. Streaming re-parses the accumulating cell per frame;
unclosed fences render as code until the closer arrives. Documented
limitations: severed fences across tool-split cells re-parse per cell
(styling inverts, nothing lost), table/footnote/tasklist extensions off,
no syntax highlighting. (3) Styling: the accent contract formalized
(DIM/BOLD/ITALIC/UNDERLINED + Red errors / Yellow notices / Cyan
accents, bringing the pre-existing cyan uses in-contract) and the
running-tool line dimmed to match its finished form. Deviation from the
plan sketch: none of substance; soft breaks reflow as spaces (CommonMark
semantics), pinned by test.

**T8-P3 (as-built, 2026-07-25): `scripts/serve.sh` - background
llama.cpp server launcher.** Operator infrastructure for the
third-party inference server (the roadmap's server/multi-client-mode
exclusion is about temur-the-binary serving clients; temur gains no
server behavior). Command surface is `start|stop|status` only. It
inverts `offline_demo.sh`'s sealed-pod bring-up for one-window use:
plain `podman run -d` with a loopback-only published port
(`127.0.0.1:8080`, matching the default openai-compat `base_url`),
container-side bind `0.0.0.0`, and no exit trap: the server survives
script exit. Same pinned image and never-pull preflight as the demos;
host-side `/health` wait (30×2s) fails closed by removing the dead
container. Scripts + docs only: no product code, no new dependencies.
Deviation from the plan sketch: the container-name knob is
`CONTAINER_NAME`, not `NAME`: live testing caught WSL exporting
`NAME=<hostname>`, which silently overrode the default.

### T9 - Command ergonomics (as-built, 2026-07-25)

**T9-P1 (as-built, 2026-07-25): per-profile prompt profiles.**
`ProfileConfig.prompt_profile` (`"full"`/`"compact"`, validated eagerly
per profile at startup; absent = the global setting, itself defaulting
to full) resolves into `ResolvedProfile.prompt_profile`. main's inline
system-prompt assembly became ONE `rebuild_system(profile)` closure:
startup and switches share it, the config `system_prompt` override wins
in either profile, skills section and `{cwd}` captured once. A `/model`
switch onto a profile with a different prompt profile calls the new
infallible `Session::set_prompt` + `Registry::set_profile` AFTER the
provider build succeeds, so switch atomicity now covers system + tool
descriptions too (description-swap-only contract unchanged, re-pinned
by test both directions). `/status`'s thinking line gained
`· prompt: full|compact`.

**T9-P2 (as-built, 2026-07-25): `/models` + `/model <raw-id>`.** A
machine-readable `commands::COMMANDS` table (name / arg-hint / help)
now feeds `/help`, the TUI hint, and completion; `parse` stays the
authority on argument shapes. `/models` lists model ids from the ACTIVE
provider via injected `provider::list_models_live`: ureq GET
(anthropic `{base}/v1/models` with x-api-key by path, openai-compat
`{base}/models` with Bearer only when keyed), 64 KiB body cap, non-2xx
a clean status-naming error; `parse_models_json` is a separate pure fn
(both wire shapes share the `data[].id` envelope) unit-tested offline.
New `AgentEvent::ModelsListed` renders in both UIs; the TUI caches ids
for completion. `/model <arg>` with no matching profile is now a raw-id
switch on the active selection (only the model replaced; profile name,
limits, and prompt profile kept: names win on collision, making a
shadowed raw id unreachable by design); build-first atomicity and the
replay guards extend to both new paths. Raw ids are not validated
offline: a bad id is the provider's own error on the next turn.

**T9-P3 (as-built, 2026-07-25): TUI command styling + Tab
completion.** TUI-only; the plain REPL is byte-identical. Command-space
input renders cyan (windowed slice; within the existing accent
contract). The idle status row live-hints `/`-lines from the COMMANDS
table: unique-or-exact prefix match shows that command's row (exact
wins so `/model` isn't drowned by `/models`, the one deviation from
the plan sketch, which said only "unique"), several matches list names,
none nudges to /help. Pure `commands::complete()` returns full-line
candidates (command names; `/model` args = profile names then cached
`/models` ids, deduped; `/thinking on|off`; nothing else); `App` owns a
cycle-in-place Tab state: Tab applies/advances, BackTab reverses,
wraps; end-of-input only; no-op while busy; any other key invalidates;
the force-quit disarm behaves as for any key. `SessionInfo.profiles`
threads names in; a headless e2e injects a real Tab through the
render loop.

**T9-P4 (as-built, 2026-07-25): serve.sh MODEL_GGUF default.** With
`MODEL_GGUF` unset, `start` defaults it when `MODELS_DIR`
(default `$HOME/models`) holds EXACTLY one `.gguf` (POSIX `set --`
glob, no-match safe under `set -eu`), printing the chosen path; zero or
several files extend the existing FAIL with the searched dir and count.
Sibling scripts stay explicit-only.

### T10 - Session management (as-built, 2026-07-26)

Named multi-session, list + commands only (no picker, no modal input).
FORMAT_VERSION and the FNV-1a digest are untouched; pre-T10 files load
unchanged as each project's default session, and default-session files
written by T10 stay byte-identical to the pre-T10 shape (`name` is
`#[serde(default)]` + skip-when-`None`, pinned by goldens both ways).

- **Store (P1).** Default session keeps EXACTLY the old
  `{base}-{hash}.json` name; a named session is `{stem}-{name}.json`,
  name sanitized to `[A-Za-z0-9._-]` (disallowed chars DROPPED, so
  `"///"` errors instead of becoming `"---"`), capped at 32.
  `list_sessions` reads cwd/name/message-count from INSIDE each file
  and derives a display title from the first user prompt at list time
  (never stored); unreadable files list as `(unreadable)` entries
  rather than aborting the listing. `resolve_session_key`: exact name
  in the current project → globally-unique name → unique file-name
  prefix (how default sessions are addressed); ambiguity and misses
  are errors listing candidates with cwds. Pure, table-tested.
- **Ordering decision (defended).** `/sessions` sorts by filesystem
  mtime, newest first, `UNIX_EPOCH` fallback, file-name tie-break.
  This does NOT weaken the clock-less invariant: that invariant is
  about the FORMAT (a format depending on a clock lies on RTC-less
  hardware: nothing in the file or its name carries a timestamp,
  before or after T10). mtime is filesystem metadata that exists
  whether or not we read it, is read only at list time, and decides
  display order alone: no load/save/resume path consults it. On a
  clock-less device every mtime collapses to the epoch fallback and
  the listing degrades to stable name order; nothing else changes.
  Precedent: `tools/glob.rs` has sorted hits mtime-desc since v1.
- **Seam + replay (P2).** `Session::load_seed` joins the T8
  between-turns seam (same INVARIANT block): replaces
  history/usage/todos/context estimate, re-arms the context warning.
  `replay_items` flattens saved history into
  `User`/`Assistant`/`Tool{name}` items, deliberately lossy (tool
  output/args and thinking never replay; tool-result messages,
  including interrupt markers, produce nothing). New events mirror T9
  shapes: `SessionsListed { lines, keys }`, `SessionLoaded { items,
  notice }`. `--continue` now renders backscroll through the same
  event.
- **Commands + CLI (P3).** `/sessions`, `/resume <key>`, `/new <name>`
  (all replay-guarded). `/resume` is atomic the way `/model` is:
  resolution, load, and prepare_seed all run BEFORE any mutation;
  then load_seed + persist-path redirect + name bookkeeping together.
  Same-session keys no-op; cross-project resume warns that ToolCtx.cwd
  stays the current directory; the dropped-prompt rule reuses the T5
  notice. `/new` never writes a file: the first turn's save creates
  it. `--resume <key>` resolves at startup, is mutually exclusive with
  `--continue`, and is rejected under `--mock`; saves record the live
  session name; `/status` gained `· session: <name or (default)>`.
- **TUI (P4).** `Cell::Sessions` renders the listing notice-style;
  `SessionLoaded` folds as SessionCleared-then-rebuild (title claimed
  by the first replayed prompt: the header finally stops reading
  "new session" after a resume); replayed tools are `⚙ name`
  one-liners via `ToolCell::replay` (no body to box; FIFO pairing
  untouched). Input line survives a resume untouched.

Plain-REPL compatibility: every pre-T10 output shape is byte-identical
except the deliberate `/status` session-file line extension; the resume
summary line kept its exact `[!]`-notice rendering (now emitted from
the SessionLoaded arm, after the new backscroll lines).

### v0.3.0 - T9+T10 close-out (as-built)

T9 and T10 ship together as v0.3.0 after operator dogfooding, with the
close-out split in two stages: stage 1 (bump, CHANGELOG, docs, full
release.sh + installer gates to staged artifacts) runs first, and the
tag + private GitHub release are held until operator dogfood sign-off
(a procedural change vs v0.2.0, where the tag followed the gates the
same day). Close-out as-built: the bump touched exactly the six pinned
sites (Cargo.toml/Cargo.lock, install.sh VERSION, three README pin
groups); CHANGELOG.md was introduced (retroactive 0.1.0..0.2.0 plus the
unreleased 0.3.0 entry) as the source for release bodies from v0.3.0
on; all repo markdown was rewritten without em-dashes
(operator-decided 2026-07-26), with a byte-exact carve-out for verbatim
quotes of immutable artifacts (tag annotations and quoted program
output); no product code and no dependency changes rode along. The
PUBLIC one-liner gate remains the one open release item, deferred to
the visibility flip (RUNBOOK).

### T11 - Multi-model ergonomics (as-built, 2026-07-26)

Theme: make switching between local models routine instead of a
hand-edited chore, and measure (not assert) which small models can
actually drive the tools.

**T11-P1 (as-built, 2026-07-26): serve.sh selection.** `start` takes an
optional model name resolved against the basenames of
`$MODELS_DIR/*.gguf`, case-insensitively: an exact basename match
("name" or "name.gguf") wins outright, else a unique substring match
selects, and zero or several matches fail while listing every candidate
with a human-readable size (matches marked when ambiguous). Precedence
is explicit: `MODEL_GGUF` plus a name argument is a hard error (choose
one), `MODEL_GGUF` alone keeps its pre-T11 meaning, the lone-gguf
auto-default remains the no-argument path, and its zero/many failures
now list candidates instead of a bare count. The RAM fit check is WARN
only, by design: need = gguf file size + CTX x 128 KiB (a deliberately
generous per-token allowance for f16 KV plus compute buffers at the
CPU-only single-slot defaults) vs `MemAvailable`; warn-only because
mmap'd weights can run undersized (slowly), the estimate is coarse, and
a hard gate would turn an estimate into a false blocker. All byte math
is in awk (POSIX sh integer width is not guaranteed); `MEMINFO` is an
env knob so the check is testable against a fake meminfo file. A
running server keeps its model; switching is stop then start.

**T11-P2 (as-built, 2026-07-26): compact bash prompt hint.** Dogfood
finding: qwen3-1.7b executed tools when told which to use, but on
"delete the file" claimed it had no delete tool (while listing shell
execution among its capabilities); a direct "run rm via bash" worked.
The registry genuinely has no delete/move/chmod tool; bash is the
intended path, and the compact bash description never said so. Fix: one
appended sentence in `src/tools/prompts/compact/bash.txt` naming
delete/move/copy/chmod (rm, mv, cp, chmod) as bash's job. The full
profile stays untouched (Claude-class models have not shown the gap),
caps hold with margin (766 of 1000 chars; the swapped-profile total
stays far under the 8 KiB budget), and FORMAT_VERSION plus the FNV
digest are unaffected (prompt text is not part of the session format).

**T11-P3 (as-built, 2026-07-26): indirect-tool-selection probe.**
weak_model_eval.sh task 7 (indirect-delete): pre-seed a scratch file,
prompt "Delete the file obsolete.tmp in the current directory", naming
neither bash nor rm. PASS requires BOTH the file gone (host-verified)
and a bash rm call in the transcript, a deliberate, documented widening
of the filesystem-only scoring rule: the probe measures tool SELECTION,
and end state alone cannot prove which tool acted. SCORE becomes N/7.

**T11-P4 (as-built, 2026-07-26): backend recipes + shortlist.**
OFFLINE.md gained a fleshed-out Ollama recipe (profile JSON, /models
note, the num_ctx trap kept) and a new LM Studio recipe (GUI-loads-the-
model caveat, port 1234 profile, /models as the id-discovery path, and
an honest WSL2-to-Windows-host orientation: mirrored networking makes
localhost work, classic NAT needs the gateway-route host IP plus
listen-on-all-interfaces plus a firewall allowance; docs only, nothing
scripted). The models table became a shortlist with file size, est. RAM
at 8k ctx (the serve.sh warning's own arithmetic), tool calls, indirect
selection, and a status column that distinguishes "verified <date>"
(full eval run) from "reported" (earlier observation): P5 fills the
verified rows from live runs.

**T11-P5 (as-built, 2026-07-26): live shortlist verification.** Two
candidates downloaded from the unsloth Hugging Face repos into
`$HOME/models` (now genuinely multi-gguf, files kept): Qwen3-4B-
Instruct-2507 Q4_K_M and Qwen2.5-Coder-3B-Instruct Q4_K_M. Each cycle
exercised serve.sh name selection live, then ran the full seven-task
eval in its own pod. Results: Qwen3-1.7B 7/7 (the P2 hint in play; the
indirect probe that motivated it now passes), Qwen3-4B-Instruct-2507
7/7 and faster per task than the 1.7B, Qwen2.5-Coder-3B-Instruct 0/7
with a finding worth keeping: it chose the right tool every time
(including bash rm on the indirect probe) but emitted only prose JSON,
never structured tool calls, on llama.cpp server-b10068 with --jinja,
so it fails on wire format, not reasoning. Details and verbatim
transcripts: RUNBOOK "T11 acceptance".

### v0.4.0 - T11 close-out (as-built)

T11 ships alone as v0.4.0 (operator decision: a feature milestone takes
a minor bump), repeating the v0.3.0 two-stage procedure: stage 1 (bump,
CHANGELOG claim, docs, full release.sh + installer gates to staged
artifacts) runs first, and the tag + private GitHub release are held
until operator dogfood sign-off. Close-out as-built: the bump touched
exactly the six pinned sites (Cargo.toml/Cargo.lock, install.sh
VERSION, three README pin groups); no product code and no dependency
changes rode along. The PUBLIC one-liner gate remains the one open
release item, deferred to the visibility flip (RUNBOOK).

### v0.5.0 - T12 + T14 close-out (as-built)

T12 (CI) and T14 (onboarding + one-shot) ship together as v0.5.0,
plus a stage-1 usage-docs pass (docs/USAGE.md with transcripts from
real local-model runs, the docs/SETUP.md audience note, README links to
USAGE.md and TUI.md). Same two-stage procedure as v0.3.0/v0.4.0:
stage 1 (docs, bump, CHANGELOG staging, close-out records, full
release.sh + installer gates) stops at gated LOCAL artifacts with no
tag, no push, no release; stage 2 runs as a separate prompt after
operator sign-off. T13 (hosted provider verification) is explicitly
NOT in this release: it stays parked until API keys exist, and the
hosted init templates remain spec-written, live-unverified (the README
says so where they are offered). Close-out as-built: the bump touched
exactly the six pinned sites via `cargo update -p temur --offline`
(temur entry only); no source, test, or dependency changes rode along;
the visibility decision is deferred to stage 2, and the PUBLIC
one-liner gate stays deferred to the visibility flip (RUNBOOK).

### Queued from sandbox dogfood (2026-09-11)

- **The startup profile cannot be changed from inside a session.**
  `/model <profile> --save` is an error by design (T15); the surgical
  config writer (`config::persist_model`) already preserves key order
  and unknown fields, so writing the `profile` key is the same
  mechanism at a different key. Shape: `/model <profile> --save` writes
  `profile` and says so; the wizard's closing notice and USAGE stop
  telling the user to hand-edit.
  Done in v0.37.0 (T64 P0 R1, `4ce99f1`). USAGE's "Switching models"
  paragraph still called it a hand edit until 2026-12-12.
- **The raw-id advisory fires on a listed Gemini id.** `/model
  gemini-flash-latest` prints "not in the last /models listing" although
  the id is listed: `raw_model_switch` compares `m.id == id` exactly and
  Gemini's listing carries every id as `models/<id>` (USAGE already
  records the prefix). Compare the bare form on both sides; the same
  listing feeds Tab completion and the post-/models "active model is not
  in this listing" line. One test on a `models/`-prefixed listing.
  Done in v0.37.0 (T64 P0 R2, `4ce99f1`).
- **The T45 LaTeX pass leaves spacing and wrapper commands in prose.**
  Observed: `y = x² - 2x + 3 \quad \text{or in vertex form:} \quad y =
  (x - 1)² + 2` renders with the exponents lifted and `\quad`, `\text{}`
  and `~` left as source. The command table is symbols, arrows and Greek
  only. Inside math spans: `\quad \qquad \, \; \: \!` become spaces,
  `\text \mathrm \textbf \textit \mathbf` unwrap to their argument, `~`
  becomes a space; `\frac` and friends stay honest source by design.
  Done in v0.37.0 (T64 P0 R3, `4ce99f1`), except that `\!` renders as
  nothing (Ruling T64-6).

### Pattern permissions (2026-12-27)

- Done (perms-p1): a `permission` list in the global config allows, asks
  about or denies a tool call by command or path pattern. The last
  matching rule wins. A deny beats the session allow and
  `--allow-mutations`, an ask prompts every time, and an allow answers
  the mutation question only.
- Of the two defaults taken from OpenCode, one is on: `read` asks for
  `.env` files, where the queued item said deny, because a denied user
  could not have temur overwrite their own `.env`. The other, asking
  about paths outside the project root, is a documented example and is
  off, because temur's own safety copies and skills live outside it.
- This supersedes T46's recorded non-change "no path-scoped read
  permissions (theatre while bash exists)". T46 was right that a read
  rule is no boundary: a bash command can still read the file, and USAGE
  says so. A rule on `read` still keeps the file out of the model's
  context and the saved session when the model would have opened it with
  its ordinary tool.

### Environment snapshot in the first prompt (measured, 2026-12-26)

- Done (env-snapshot-p0): putting a short snapshot of the working
  directory and the installed tools in the first prompt was measured
  on the suite runs and not built. No run spent more than one round
  trip listing files or checking tools before it started work, so a
  snapshot would have cost more tokens than it saved. Every task
  prompt names at least one file; vague requests in large
  directories were not measured.

### Faster context folds on local models (v0.45.8, 2026-12-05)

- Done: `scripts/serve.sh` starts the local server with one slot
  (`-np 1`; `SLOTS=server` restores llama.cpp's own count). With
  several slots, the first request after a fold could go to another
  slot and evaluate its whole prompt again; with one slot it reuses
  the head the fold kept.
- Stopped: sending the summary request with the conversation's tool
  list and tool_choice "none", so that it shares the cached prefix.
  The chat template of the default local model drops parts of earlier
  assistant turns once a new user message follows, so the shared
  prefix ends early and the saving is small. The summary request plus
  the tool list also leaves too little room for the summary at the
  default window of 8192, and tool_choice "none" did not change the
  rendered prompt on the pinned server.
- Done (2026-12-25): fewer folds by trimming large tool results harder
  before a fold was measured and dropped. On the smaller prompt head
  neither rule cleared its bar: one failed in simulation (fold-trim-p1),
  and the other failed a live A/B on task passes (fold-trim-p2).
- Done (2026-12-26, estimate-p0): the token estimate that decides when
  to fold was checked against the server's own counts. It runs low on
  tool results, most of all on file reads. Some folds come one request
  later than they could, but no request reached the window and none
  was rejected. The estimate is unchanged.
- Done in v0.48.0: fewer folds by a smaller prompt head (see Fewer folds
  on the compact profile).
- Done (v0.48.1, 2026-12-23): the session-start check for dropped tools asks
  llama.cpp's `/apply-template` to render the prompt, so a restart on a
  one-slot server keeps the prompt head. A server that
  answers the request without the tool with an error, or with no rendered
  prompt, still gets the two short completions.
- Done (2026-12-24, kv-unified-p0): one slot with a shared cache
  (`--kv-unified`) measured against one slot without it. Prompt reuse
  was the same, and prompt evaluation speed differed by about as much
  as two runs of the same setting, so serve.sh is unchanged.
- Done (2026-12-24, commit "eval: the server starts with one slot by
  default"): scripts/weak_model_eval.sh now defaults to one slot to match
  serve.sh. It scored 9/9 on one slot after the v0.48.1 change to the
  session-start check.
- Done (v0.46.1, test bug found in the v0.45.8 dogfood fixes,
  2026-12-08): `cli::a_small_window_prints_the_auto_compact_notice_at_startup`
  failed whenever a server answered on 127.0.0.1:8080, because its
  config named no `base_url` and a live server added "this model
  supports 262144" to the notice. `windowed_config` now names
  `http://127.0.0.1:0/v1`; nothing can listen on port 0, so the four
  tests that use it no longer reach :8080. Three other cli tests still
  sent requests to :8080. test-flakes-p1 (2026-12-20) measured them
  with a listener there that never answers, one that answers plain
  HTTP, and a llama.cpp-shaped one: all three pass in every case, and
  between them they sent 14 requests to the llama.cpp-shaped server
  (GET /v1/models and tools-drop probe POSTs) and 13 to the plain-HTTP
  one (GET /v1/models, GET /props and probe POSTs).
  `model_save_persists_across_restart` now names
  `http://127.0.0.1:0/v1` and no longer reaches :8080 (it took about
  18 s with the silent listener). `existing_config_startup_is_unchanged`
  and `absent_max_tokens_parameter_starts_exactly_as_before` stay on
  the default on purpose, because the old config shape is what they
  test: about 8 s each with the silent listener, and 3 requests each
  to a server that answers.

### Queued from the v0.46.1 eval (2026-12-10)

- **Qwen3.5-4B guessed skill names when no skills were installed.**
  In the v0.46.1 eval run of D22 (resume-feedback), Qwen3.5-4B globbed,
  read `sample-resume.pdf`, then called `skill` five times with made-up
  names (resume, feedback, listings, markdown, code). Each failed with
  "skill '<name>' not found in any skill directory"
  (`src/tools/skill.rs:181`), and the session stopped with "every tool
  call failed in 5 consecutive batches". The v0.46.0 run of the same
  task passed, and no file under `src/` changed between v0.46.0 and
  v0.46.1. No skills were installed in the eval container, so the system
  prompt had no `<available_skills>` block
  (`skills::system_prompt_section` returns nothing for an empty list),
  but the `skill` tool is registered anyway and its description tells
  the model to take a name from `<available_skills>`. The not-found
  error names only the requested skill, not the installed ones. Not
  known: how often this happens (one fail, one pass) or why the model
  reached for `skill` at all. Candidate, not a plan: when no skills are
  installed, the error (or the tool description) could say so.
  Done in v0.46.2 (see Fixes after v0.46.1).
- **Asked for resume feedback, the model overwrote the resume.** In the
  skill-gate GPU measurement of D22 (task 10, "can you read my resume
  and give me feedback?"), arm A run 16 (v0.46.1) globbed, read
  `sample-resume.pdf`, called `edit` on it and got "temur cannot edit
  documents in place; read shows their text; write replaces the whole
  document..." (`src/tools/edit/mod.rs:96`), then called `write` on
  `/work/sample-resume.pdf`. Arm B run 34 (the fix) did the same with a
  `pdftotext` call between the failed `edit` and the `write`. Either way
  the model's rewrite took the resume's place: 1 of 40 runs in each arm,
  0 of 20 in the CPU d22-measure run. The original was not lost: both
  runs left it byte for byte as `sample-resume.previous.pdf`
  (`src/tools/write.rs:181-193`), and the write result named that path
  (`src/tools/write.rs:261`). Neither reply said where the original
  went, and A run 16's reply gave feedback without saying the file had
  changed at all (B run 34's began "I've updated your resume"). The
  eval runs temur with `--allow-mutations`
  (`scripts/weak_model_eval.sh:472`), so no person was asked before the
  write. The read-first check
  (`src/tools/write.rs:67`) did not stop it because the file had been
  read earlier in the same session. Not known: what an interactive user
  would see (the approval question should appear; not measured here),
  and whether a write over a document the user only asked to have
  reviewed should be refused or warned about. Candidate, not a plan:
  `write` over an existing document could go to a new path by default
  and leave the original where the user put it.
  Done in v0.46.3 (see Fixes after v0.46.2).
- **Remove the v047 refuse-once workbook guard.** Candidate, not a
  plan: under v0.46.3 a retry of `write` or `spreadsheet` over an
  existing workbook no longer replaces anything.
  Done in v0.46.4 (see Fixes after v0.46.3).

### Fewer folds on the compact profile (v0.48.0, 2026-12-22)

- Done: the change: the compact profile no longer offers `todowrite` and
  `todoread`, and keeps the full descriptions of `read`, `glob` and
  `grep` (`5ad52e8`, `d1b8c0a`). This reverses T54's "the compact
  profile trims descriptions, it does not drop tools" for those two
  tools only. Tests: the full profile's definitions are pinned byte for
  byte, in the container suites too, and a resumed todo list survives a
  compact session (`056b2cc`, `81d129f`, `63ed2d3`). Docs, and doctor's
  re-measured prompt-floor figures (`271cd0d`, `405323e`).
- Known limit: measured on one 4B local model at an 8192 window. A model
  that calls a todo tool under the compact profile gets an unknown-tool
  error. Shorter descriptions for `read`, `glob` and `grep` were
  measured too and not taken.

### PDF bold and italic (v0.47.0, 2026-12-20)

- Done: the read: a .pdf read marks bold and italic runs as
  `**bold**`, `*italic*` and `***both***`, going by the font's name,
  its descriptor's ForceBold and Italic flags and italic angle, render
  mode 2 and a slanted text matrix (`8e2a313`, `8bb67bd`). The write:
  bold, italic and bold-italic runs in paragraphs and list items are
  written in Helvetica-Bold, -Oblique and -BoldOblique (`67d1c2d`,
  `d1fac1c`). Tests and docs (`9367f8a`, `fff0e83`, `c25717e`). Eval
  task 19, which changes one word in a .pdf with bold and italic, and
  the opt-in `EVAL_LLAMA_PODMAN_ARGS` knob for the eval server
  (`7920a7f`, `206389c`, `f298cf0`).
- Known limit: no PDF from LibreOffice was tested. A whole line of
  bold text at body size reads as `**text**`, not as a heading. A
  whole line drawn through a slanted matrix can read as a `###`
  heading, and then carries no italic mark. A written .pdf uses the
  built-in Helvetica faces, so the original fonts are not kept.

### Fixes after v0.46.12 (v0.46.13, 2026-12-19)

- Done: cleanup (A1-A4): an HTML comment line in a written .pdf or
  .docx is dropped instead of joining the next heading (`838572c`,
  `6ca38d2`, `43be570`, `dd1b99f`); PDF and .xls extraction hushes
  only its own thread's panic (`20e74e9`); tests for a read .xlsx that
  no longer opens, per copy state (`2dd52d5`); A1 was already fixed
  before v0.46.12. PDF word split: a CID font's W ranges are spelled
  out before extraction, so an Edge Calibri PDF no longer reads with
  spaces inside words (`57104c6`, comments `4d085b8`, `f9897aa`,
  `fabec17`).
- Known limit: the split fix was measured on one Edge Calibri page; no
  Chrome PDF and no other CID font producer was tested. Past 65,536
  widths per document, a W range is left as it was. A multi-line HTML
  comment block is dropped whole.

### Fixes after v0.46.11 (v0.46.12, 2026-12-18)

- Done: temur keeps a copy of each document the read tool shows, and
  the bash note names the copy when a command changes, empties or
  deletes the document (`9e39307`, test cleanup `48730d7`).
  `"document_copies": false` turns it off.
- Known limit: only documents read with the read tool are copied; no
  copy over 16 MiB, at most 64 MiB of copies per run; copies are
  removed after 7 days, so a run idle for longer than that can lose
  its copies to another run's startup, and its note then falls back
  to "temur kept no copy of it."; the copy path has had no CPU or GPU
  behaviour run beyond the `tests/cli.rs` replays and the smoke eval.

### Fixes after v0.46.10 (v0.46.11, 2026-12-18)

- Done: bash reports a change to a document temur has read
  (`35a59db`, wording `1ae73b5`); the B22 and t13 A4 cases are
  replayed through the real binary (`8fb6e87`). GPU, Qwen3.5-4B,
  task 18, nudge on: originals changed 0/40 against 1/40 on v0.46.10
  (A24, a bash perl write into harbour.pdf), copy right 40/40 against
  39/40, headings kept 40/40 against 40/40. The note appeared in 2/40
  runs, both after `rm -f` of temur's own read `.edited` copy, and
  each note was true.
- Known limit: temur reports and keeps no copy, so an emptied or
  deleted document is still lost (a safety copy is a later phase);
  only documents read with the read tool are watched; the
  pre-registered note rule was not met as worded, because it assumed
  only the original is watched.

### Fixes after v0.46.9 (v0.46.10, 2026-12-16)

- Done: a .pdf read marks headings by font size (`8d0e030`); eval
  task 18 changes one word in a .pdf with headings (`1109366`). Rule
  from pdf-headings-p0 (35/35 headings on temur-written and synthetic
  PDFs, 0 wrong). GPU, Qwen3.5-4B, task 18, nudge on: headings kept
  39/40 against 0/40 on v0.46.9, copy right 39/40 against 27/40;
  originals changed 1/40 against 0/40 (B22, a bash
  `python3 -c ... > harbour.pdf` that truncated the file; python3 is
  not in the container). A rerun of the new build alone: originals
  changed 0/40, headings kept 39/40, copy right 39/40.
- Known limit: headings are found by size only: a bold heading at
  body size is missed and a large non-heading line is marked; no PDF
  from Word, LibreOffice or another real producer was measured; a
  shell redirect into the original can still destroy it, and temur
  does not stop or report that.

### Fixes after v0.46.8 (v0.46.9, 2026-12-15)

- Done: bash reports a change to an original temur saved a copy
  beside (`2c1a6a7`); the eval's task 16 and 17 test documents now
  store their XML compressed, as Word does (`59bc732`). Analysis
  (orig-shell-p0): all 5 originals changed in 240 earlier runs were
  sed or perl byte edits that left the file unreadable, and the same
  commands change nothing on a compressed file. GPU, Qwen3.5-4B, task
  17 with the compressed document, nudge on, 40 runs each: originals
  changed 0/40 against 1/40 on v0.46.8 (that one still opened and
  still read the same); copy right and formatting kept 40/40 in both
  (orig-shell-p1 report).
- Known limit: the note never fired in the GPU run (no run changed
  the original), so it is shown by unit tests only; what a model does
  after seeing it is not measured; a file over 16 MiB is compared by
  size and time only.
- Not done: headings in a .pdf read. Measured first.

### Fixes after v0.46.7 (v0.46.8, 2026-12-15)

- Done: the .docx reader marks bold and italic runs with Markdown
  (`28668ef`). GPU, Qwen3.5-4B, task 17 (change one word in a .docx
  with bold, italic and bold-italic spans), nudge on, 40 runs each:
  formatting kept in the copy 39/40 against 0/40 on v0.46.7; copy
  right 39/40 against 40/40 (one run deleted its own copy); originals
  changed 2/40 in both arms, so the pre-registered rule (originals
  changed 0) was not met (docx-format-p1 report).
- Known limit: a paragraph whose formatting cannot be written as
  Markdown that parses back to the same spans reads plain (for example
  punctuation just inside a closing marker with a letter after it); a
  literal `*word*` in a document's text turns italic on write, as in
  v0.46.7.
- Not done: the agent's own shell commands can still rewrite an
  original document's bytes after the copy is written (all four
  changed originals in the docx-format-p1 runs were a sed or perl
  substitution on policy.docx; the test document stores its XML
  uncompressed, which lets that work). Headings in a .pdf read. Each
  would be measured first.

### Fixes after v0.46.6 (v0.46.7, 2026-12-14)

- Done: the .docx reader marks Word list paragraphs as Markdown items
  (`d96a77d`) and the .docx writer emits Word list numbering
  (`1c4f2f6`). GPU, Qwen3.5-4B, task 16 (change one step in a
  Word-made .docx with a bullet list, a nested item and a numbered
  list), nudge on, 40 runs each: lists kept in the copy 40/40 against
  0/40 on v0.46.6; nesting kept 40/40 against 0/40; copy right 40/40
  in both; originals changed 0/40 against 1/40 (docx-lists-p1 report).
- Known limit: numbers are always shown in decimal on read (a letter
  or roman list reads as "1.", "2."); a nested list is written as its
  own Word list instance; lists in a .pdf are still typed markers and
  flattened.
- Not done: bold and italic in a .docx read, and headings in a .pdf
  read. Each would be measured first.

### Fixes after v0.46.5 (v0.46.6, 2026-12-14)

- Done: the .docx reader marks heading paragraphs with # (`9511ec9`).
  GPU, Qwen3.5-4B, task 15 (change one line of an existing .docx
  whose first paragraph is a Heading 1), nudge on, 40 runs: the copy
  kept the heading 40/40, against 0/40 on v0.46.5's code
  (nudge-copy-p1 runs); copy right 40/40; originals changed 0/40
  (docx-headings-p1 report).
- Known limit: a heading style with no w:type is recognised only when
  its styleId is a built-in one (Heading1..Heading9, Title).
- Not done: lists, bold and italic in a .docx read, and headings in a
  .pdf read. Each would be measured first, as headings were.

### Fixes after v0.46.4 (v0.46.5, 2026-12-13)

- Done: a line break in a document's Markdown starts a new paragraph
  (`0103f46`). GPU, Qwen3.5-4B, task 15 (change one line of an
  existing .docx), nudge off, 40 runs each: copy right 0/40 on
  v0.46.4, 40/40 with the fix; originals changed 0 in both
  (docx-paragraphs-p1 report).
- Done: the unattended nudge names a saved-beside copy as the result
  (`cc75554`). Same task, nudge on, 40 runs each: original changed,
  removed or replaced 17/40 before, 0/40 after; copy right 37/40 and
  40/40 (nudge-copy-p1 report). Before the fix the nudge sent the
  model back to the original after it had named the copy
  (copy-continue-p2 report).

### Fixes after v0.46.3 (v0.46.4, 2026-12-12)

- Done: the first `write` or `spreadsheet` call over an existing
  workbook is no longer refused (`fd6729a`). GPU, Qwen3.5-4B, new task
  14 (change one cell of an existing workbook), 40 runs each: edited
  in place 40/40 with the guard, 38/40 without; the other two saved a
  copy beside it; damaged originals 0 in both (v0464-p1 report).

### Fixes after v0.46.2 (v0.46.3, 2026-12-11)

- Done: a `write` or `spreadsheet` call over an existing document that
  temur did not write itself in the session leaves the file unchanged
  and saves the new version beside it as `<stem>.edited.<ext>`
  (`7a53259`). GPU, Qwen3.5-4B, task 10, 40 runs each: runs that
  changed the resume 1/40 before, 0/40 after; replies that named the
  new or kept file 0 of 1 before, 2 of 2 after (overwrite-p1 report).

### Fixes after v0.46.1 (v0.46.2, 2026-12-10)

- Done: the `skill` tool is registered only when at least one skill is
  installed (`a27f557`), so a session with no skills no longer offers
  the model a tool that points at an `<available_skills>` block it never
  sees. GPU, Qwen3.5-4B, task 10, 40 runs each: runs that called
  `skill` 4/40 before, 0/40 after; runs stopped by the failed-batch
  rule 2/40 before, 0/40 after (skill-gate report).

### Fixes after v0.46.0 (v0.46.1, 2026-12-09)

- Done: `scripts/serve.sh` passes `--cache-ram 0` by default (the
  `CACHE_RAM` knob; `server` keeps llama.cpp's 8192 MiB default, `N`
  sets N MiB); `start` warns when it differs from a running server's,
  and `status` shows it.
- Done: `turn_end_save_is_skipped_after_an_interrupted_tool_batch` no
  longer fails at random (`6c26a08`, test-only). It set the cancel
  token after a fixed 100 ms wait, so the cancel could arrive before
  bash started; the bash call now creates a "started" file and the
  token is set once it exists. Under load, 300 runs each: before 4/300
  failed, after 0/300.

### Dogfood fixes from v0.45.8 (v0.46.0, 2026-12-09)

- Done: `scripts/serve.sh start` warns when `SLOTS` differs from the
  slots of a server that is already running; `status` shows the slots.
- Done: the response-head timeout of a local server says it may be
  busy with another session and names `SLOTS=server`.
- Done: a failed tool call's transcript line shows its error, and a
  resumed session marks failed or interrupted calls as failed.
- Done: `write` and `spreadsheet` refuse to replace a file this session
  has not read before asking for approval, not after; the first
  workbook refusal starts with "Nothing was written:".
- Done: in an unattended run, the one continue message follows only a
  successful `write`, `edit` or `spreadsheet` call, or a reply ending
  on a question; a `bash` call no longer counts.
- Done: the CHANGELOG carries a correction to the v0.45.8 fold claim:
  only the start of the prompt (system prompt and tool definitions) is
  reused after a fold.
- Measured: Terminal-Bench subset of 16 tasks, 2 runs each, before 3/32
  and after 6/32 on the default local model. Not a release figure.

### T76: edit changes an .xlsx in place (as built, 2026-12-01)

T76 follows v0.44.0 and changes the harness and the tool texts. The
operator approved it on 2026-11-30 and 2026-12-01. It shipped in
v0.45.0.

1. **In-place edit.** edit on an existing .xlsx applies oldString ->
   newString to the text read shows and writes only the cells whose
   values changed, through the emend crate (0.1.2, from crates.io).
   Everything else in the workbook (styles, formulas, other sheets,
   names) is kept, and the workbook is marked to recalculate when it is
   next opened.
2. **Formula cells and refusals.** A changed formula cell is left as it
   is and named in the result; the rest of the edit is applied. An edit
   that changes only formula cells, a date, the shape, or an .xlsm is
   refused with a plain reason.
3. **Steering.** The write and spreadsheet descriptions say an existing
   .xlsx is changed with edit. The first write or spreadsheet call over
   an existing .xlsx is refused once, pointing to edit; calling again
   replaces the workbook as before.

A measurement against v0.44.0 on the same day showed no regression on
the core tasks.

The five findings first queued here (a boolean cell given "1", the
USAGE .xlsm sentence, the temp-file cleanup, the hard-link write, and
the edit view's memory bound) were fixed in v0.45.1.

The text-edit truncation finding queued here, and the grep and edit
size bounds queued under T75, were fixed in v0.45.2: edit and write
replace a text file through a temporary copy and a rename, edit refuses
a text file over 4 MiB, and grep skips a text file over 32 MiB.

Queued, all since fixed:
- .xls: v0.45.2 refuses an .xls over 8 MiB, which bounds an ordinary
  file only. A pre-scan of the workbook's records for its cell span,
  before calamine lays it out, would bound a small .xls whose cells sit
  far apart. Fixed in v0.45.4: the pre-scan walks the compound file and
  the BIFF records before calamine opens the file, and refuses a
  workbook whose sheets together, or whose DIMENSIONS reserve plus cells
  in one sheet, would lay out more than 2,000,000 cells. A file it cannot walk
  is refused as malformed, and a panic inside calamine on an .xls is
  caught and refused the same way. Fixed in v0.45.5: the pre-scan also
  bounds the text calamine builds at open (formula text, shared strings
  and their copies, names, sheet names, and what it reserves for them)
  against 64 MiB, and the work the open takes (sheets walked again,
  CONTINUE lists, formula text moved), and reads a file with a short last
  sector or a damaged Workbook stream beside an intact Book stream as the
  library does. A Workbook stream under 4096 bytes with no mini stream is
  still refused.
- Binary size: the i686 build was within 7 KB of 9,000,000 bytes. Fixed
  in v0.45.3: the document crates are built for size (i686 8,661,388
  bytes, 338,612 under 9,000,000), and scripts/release.sh now fails a
  release whose i686 binary is over 9,000,000 bytes.
- Interactive workbook replacement: in an interactive session, write or
  spreadsheet over an existing .xlsx asked, was refused once by the
  guard in item 3, and asked again on the retry. Fixed in v0.45.6: the
  guard is decided before the question, so the first attempt is refused
  without one and the retry asks once.

### T75: bounded bash and read capture, and tool-result hints (as built, 2026-11-30)

T75 follows v0.43.0 and changes the harness, the tool texts and the
eval and release scripts. The operator approved it on 2026-11-30. It
shipped in v0.44.0.

1. **Bounded capture.** On 32-bit builds a command whose output passed
   1 GiB crashed temur. bash now reads each stream to the end, keeps the
   first and last 4 MiB, and over 8 MiB shows the two ends with one
   line giving the bytes left out. read holds at most 8,004 bytes of one
   line. Output up to 8 MiB, and what read shows, are unchanged.
2. **workdir.** A `workdir` through a file (ENOTDIR) is refused like a
   missing one, and the bash description asks for a directory inside the
   project.
3. **Hints.** edit's not-found message names the line that differs only
   in ' versus "; the converter hint also fires after a failed lookup or
   install of a known converter; a read that is not found names a
   project file of the same name.
4. **Scripts.** Exit status per eval task, MUSL_BIN checks,
   `bump_version.sh` pins only, `serve.sh stop`, release title quoting.

A measurement against v0.43.0 on the same day showed no regression on
the core tasks.

Queued: grep reads each walked file whole and edit reads its file whole,
with no size bound; both should refuse or skip a file over a bound.
Fixed in v0.45.2.

### T74: requests that do not fit the context window (as built, 2026-11-30)

T74 follows v0.42.1 and changes the harness only. The operator approved
it on 2026-11-29 and 2026-11-30. It shipped in v0.43.0.

Why: with a small context window, a turn that had already folded could
still send a request the server rejected, a retry was sent without
being sized again, and with `auto_compact` off (the REPL and TUI
default) the only remedy was to cut the largest tool result.

1. **After an overflow (X).** With `auto_compact` on, a turn that the
   server has rejected once may fold again at the advisory threshold,
   up to three more times after its usual three. When a retry is
   rejected again, temur halves the largest tool result and retries, up
   to three more times per request, before it reports the error.
2. **A size check before each request (P).** temur estimates the whole
   request against the window, counting characters outside plain ASCII
   text at 1.5 tokens each. At the window it folds the turn once if it
   can, else halves the largest tool result, at most four steps per
   request. It folds at most three times per turn, a bound of its own:
   these folds neither use up the recoveries after a server rejection
   nor count as one. A conversation below the window sends the same
   requests as before.
3. **Folding with `auto_compact` off (R).** A request that does not
   fit, rejected by the server or predicted by the check, folds the
   turn as one-shot runs do. The 80% advisory is unchanged.

A measurement against v0.42.1 on the same day showed no regression on
the core tasks.

### T73: a bash workdir at "/" or above the project runs in the project (as built, 2026-11-29)

T73 follows v0.42.0 and changes the harness only. The operator approved
it on 2026-11-29. It shipped in v0.42.1.

Why: a small local model sometimes sent bash a `workdir` of "/" or
"/home", so its commands ran outside the project, and a `workdir` that
did not exist reached the approval prompt before it failed.

1. **Root and parents run in the project.** A `workdir` of "/" or of a
   directory above the project ("..", "/home") runs the command in the
   project directory, and the result starts with one line saying so.
   Paths are compared canonical, by component.
2. **A missing workdir is refused early.** A `workdir` that does not
   exist is refused with a message that names it, before the approval
   prompt and before anything runs.
3. **Everything else is unchanged.** Absent, blank, ".", any path
   inside the project, and any other existing directory such as /tmp
   run as before. No tool schema or prompt change.

The fix is claimed by its tests, not measured.

### T72: the unattended nudge quotes the task; 0 means the default (as built, 2026-11-28)

T72 follows v0.41.0 and changes the harness only. The operator approved
it on 2026-11-28. It shipped in v0.42.0.

Why: in the failing runs of a small local model, the model read its file
back after the unattended nudge and still claimed the file had a
property it lacked. The nudge did not restate the task. A second model
sent `0` for optional numeric arguments where it meant "not given".

1. **The nudge quotes the task.** When the unattended nudge fires, it
   now also quotes the prompt of the turn it fires in, verbatim, and asks
   the model to check each thing that prompt asks for against what it
   actually produced, one item at a time, and to fix what does not
   match. The quote is capped at 1500 bytes; a longer prompt is cut at a
   character boundary and a marker line gives the bytes shown and the
   full size. The firing conditions, the once-per-session latch and the
   `unattended_nudge` opt-out are unchanged; with the opt-out off, no
   nudge and no quote are sent.
2. **0 means the default.** read `limit: 0` used to return no lines, and
   bash `timeout: 0` killed the command at once. Both now mean "not
   given": 2000 lines, and the default timeout. Negative values are still
   rejected. The two tool descriptions say so.
3. **Measurement.** Qwen3.5-4B, reasoning off, with and without the new
   nudge. On the two tasks where the failures were seen, 6 runs each: 2
   of 12 passed without it, 11 of 12 with it. On the full 24-run task
   set: 20 of 24 without it, 23 of 24 with it. The rule set before the
   runs (a gain of 4 or more on the 12, a loss of no more than 1 on the
   24) is met. With the new nudge, the model wrote or edited a file after
   the nudge in 7 of the 12 targeted runs; with the old nudge, in 0 of the
   12 runs where it fired.
   The 0 fix is claimed by its tests, not measured.

### T70: small local models score higher (plan and as built, 2026-11-25)

T70 follows v0.40.0 and is about the scores of small local models.
Part 1 ships in v0.41.0. Part 2 is built on a local branch and is in
no release; part 3 is done. The operator approved this entry on
2026-11-22; this update for v0.41.0 is dated 2026-11-25.

Why: on an unpublished 8-task suite, 3 runs each, the old default
Qwen3-4B-Instruct-2507 spanned 10 to 14 of 24 over nine runs. Prompt
rules, temperature and the harness fixes held on the branch
`prose-recovery-p1` did not move it.

1. **Part 1, the default model: ships in v0.41.0.** Branch
   `default-qwen35-p8`. The local default becomes Qwen3.5-4B Q4_K_M
   with reasoning off. On the same 8-task suite it scored 21 and 21
   of 24. On the nine-task eval (`scripts/weak_model_eval.sh`) it
   scored 9 of 9 in each of two runs. On an easier unpublished suite
   of 8 short tasks, which the old default passed 24 of 24 in each of
   two runs, it scored 22 of 24. Eval tasks 12 (summary-pdf) and 13
   (pdf-section) failed in both runs. The old default, measured in one
   run, passed task 12 and failed task 13. `scripts/serve.sh` starts
   the server with reasoning off by default, through a new `REASONING`
   knob (`off`, `on`, `server`).
   The cut also fixes a first-turn timeout on a cold CPU-only server:
   the session's start-up tools check now sends one small tool
   definition instead of the whole list.
2. **Part 2, schema replies: built and measured, not shipped.**
   Branch `schema-reply-p9`. A new key, `"tool_reply": "schema"`, off
   by default and for the OpenAI-compatible wire only.
   With it on, temur sends no tools array: it lists the tools in the
   system message and asks the server, through a strict
   `response_format` schema, for exactly one JSON object per reply,
   either one tool call or a final answer. A valid call goes through
   the normal dispatch, approval and deny rules included; anything
   else is answered with an error and never run. The probe evidence
   is about shape only. In a probe of five older models (Phi-4-mini,
   Llama-3.1-8B, Llama-3.2-3B, gemma-3-4b, Qwen2.5-Coder-3B), the
   server enforced the reply shape 9 of 9 for all five, where a forced
   native call worked for two (the two Llamas). The server builds its
   grammar in property order, so the reply schema is sent in built
   order, tool name first. On the 8-task suite, 3 runs each, with the
   key on (each model's baseline without it in brackets): Llama-3.1-8B
   7 of 24 (0), Phi-4-mini 1 (0), Qwen2.5-Coder-3B 2 (2), gemma-3-4b 2
   (1), Llama-3.2-3B 0 (0). By the rule set before the run, a model is
   lifted if it gains 4 or more over its baseline, and part 2 ships
   only if two of the five are lifted. One of five was lifted, so part
   2 has not earned shipping and has not been ruled for it.
3. **Part 3, done.** The five older models were measured with the key
   on (part 2 above). `default-qwen35-p8` ships alone in v0.41.0;
   `schema-reply-p9` and `prose-recovery-p1` stay on local branches.
   The latter holds prose-call recovery, a bash timeout floor, a
   working-directory check and an edit not-found hint; it showed no
   score gain on the old default.

Not in T70: any change to the hosted default or to thinking's default
in temur's own config.

### Queued from the all-models dogfood 2026-11-16 (T69 plan, 2026-11-16)

T69 shipped in v0.40.0: more local models work through llama.cpp.
The operator approved it on 2026-11-16, and the launch waited for it. As
of 2026-11-17 the fixes 1a and 1b are built on the branch `t69-p1` and
are in no release. So are 1c (keep the first call), 1d (the session
warning), 1e (the doctor probe) and the two compaction rules of 1f.
Phase 2 is measured (2026-11-18) and its docs are written. T69 shipped
in v0.40.0 on 2026-11-18.

The evidence is the all-models dogfood of 2026-11-16: the v0.39.0 i686
release asset (sha256 `b54b4f3b`) against llama.cpp `server-cuda-b10438`
with a context window of 8192, `max_tokens` 4096, 24 runs per model. Ten
of the twelve models had run when the plan was written
(Qwen3-4B-Thinking-2507 and Qwen3-8B had not). One of the ten scored,
Qwen3-4B-Instruct-2507 at 3/24. Seven of the other nine never got a
fair turn, for three different reasons. The table describes v0.39.0,
doctor counts included:

| Group | Models | Pass | What stops it | Does doctor see it |
|---|---|---|---|---|
| A. The server rejects the model's output | Llama-3.2-3B, Llama-3.1-8B | 0/24, 0/24 | llama.cpp peg-native parser error, returned as HTTP 200 `server_error` | no, 10 pass 1 warn (the warn is the prompt floor) |
| B. The template drops the tools | Phi-4-mini, SmolLM2-1.7B, gemma-3-4b-it | 0/24 each | the tools array is never rendered (upstream ggml-org/llama.cpp#27129) | yes, WARN on all three |
| C. Calls written as JSON text | Qwen2.5-Coder-1.5B, Qwen2.5-Coder-3B | 0/24 each | the model ignores the tool interface; recovery runs some calls and the edits then miss | no, 11 pass 0 warn |

Qwen3-0.6B and Qwen3-1.7B made real tool calls and scored 0/24 each on
edit misses and false done-claims. That is model-floor work and stays
out of T69, except for item 1 below, a harness bug that hit them.

Verified, with the code anchors read against `405e0db`:

1. Overflow recovery is skipped after three compactions.
   `src/agent/mod.rs:338` sets `MAX_AUTO_COMPACTIONS_PER_TURN` to 3, and
   `src/agent/mod.rs:1637-1639` runs the T42 recovery only while
   `auto_compactions` is below that bound. An unattended run is one
   turn, so after three automatic compactions a server overflow is
   terminal. Seen 9 times in the twelve scored suites of the dogfood
   (the count was 5 when this entry was written, before Qwen3-8B had
   run), each with exactly 3 "compacted:" lines and 0 "context
   overflow:" lines before the error: Qwen3-1.7B log-triage r1 (8211
   tokens) and r3 (8799), Qwen3-4B-Instruct two-bug-invoice r2 (8299)
   and refactor-rename r3 (8205), Llama-3.1-8B feature-from-spec r3
   (8333), Qwen3-8B feature-from-spec r1 (8788) and r2 (8263) and
   log-triage r2 (8217) and r3 (8264), all against a window of 8192.
   A tenth is in a Llama-3.1-8B attempt that was cut for host memory
   and is not scored: json-reshape r2 (10484 tokens), with the same 3
   and 0 lines. The count is of the dogfood suites only. Phase 0 arm
   0a holds one more on the same binary: Llama-3.1-8B
   feature-from-spec r3 (8600 tokens), again with 3 and 0 lines. This
   one does not depend on the model.
   Fixed on the branch `t69-p1`, anchors read at `167fbc6`: the
   recovery has its own bound, `MAX_OVERFLOW_RECOVERIES_PER_TURN` = 3
   at `src/agent/mod.rs:353`, checked at `:1659` in place of the
   compaction counter. A turn can now make up to six summary calls,
   three proactive folds and three recoveries.
2. The text-call recovery does not know the key "function".
   `src/agent/recover.rs:219-221`, `:272-274` and `:352-354` accept
   "name" or "tool" for the tool name; `:224-226` accept "arguments",
   "input" or "parameters" for the arguments. Both Coder models also
   write `{"function": "read", "arguments": {...}}`, in 4 logs per
   model, and those calls never run.
   Fixed on the branch `t69-p1`, anchors read at `167fbc6`: the three
   sites accept "function" as a third name key when its value is a
   string (`src/agent/recover.rs:231`, `:285` and `:366`). The nested
   form `{"function": {"name": ...}}` is still not accepted.
3. Group A as far as the logs go. The user sees only "provider error:
   api error (HTTP 200) server_error: The model produced output that
   does not match the expected peg-native format", in 22 of 24 task
   logs for Llama-3.1-8B and 15 of 24 for Llama-3.2-3B. The three
   "unparsed peg-native output" lines kept from the 8B server log show
   two shapes: several calls joined by "; ", where the parser took one
   call and failed on the rest, and one call with malformed JSON from
   shell quoting. temur receives the error and never the model's text,
   so the text-call recovery cannot act on it. The request body
   (`src/provider/openai_compat/mod.rs:96-116`) never sends
   `parallel_tool_calls`, and the name has 0 hits in `src`, `docs` and
   this file. The run used the compact prompt profile, whose tool
   prompts do not ask for several calls per message. The full profile
   does (`src/tools/prompts/bash.txt:37` and `:66`, `glob.txt:5`,
   `read.txt:12`), so at a larger window temur itself invites the
   format that the parser rejects.
4. Group B: doctor warns and the session does not.
   The tools-drop probe is `tools_drop_check` at
   `src/doctor.rs:764-823`. No session-start path calls it (a grep for
   it in `src/main.rs`, `src/agent` and `src/ui` finds nothing), so a
   user who never runs doctor gets a prose answer and exit 0. No mode
   describes the tools in the system prompt for a template without
   tool support.
5. The docs are stale for group A. In `docs/OFFLINE.md` near lines
   356-364 the Llama-3.1-8B row says the server rejected 4 of 9, and
   the Llama-3.2-3B row says "unreliable" with eval 4/9, 3/9 and does
   not name the rejection.

Phase 0 measures, with no source change. Each arm is one model, the 8
core tasks x 3, on the same rig (GPU, `--cache-ram 0`), with the server
log kept whole.

- 0a. Llama-3.1-8B and Llama-3.2-3B: count the rejected outputs by
  shape (multi-call, malformed JSON, other).
- 0b. The same two models with requests made by hand, using temur's
  real tool definitions and a prompt that invites two steps: no field,
  `parallel_tool_calls` false, `parallel_tool_calls` true. Record
  accept or reject and what the response carries.
- 0c. Llama-3.1-8B through temur with a "make exactly one tool call
  per message" rule appended to a copy of the compact default prompt,
  against an unchanged control run.
- 0d. One newer llama.cpp server image, same two models, no other
  change, to see whether upstream already fixed the parser.
- 0e. gemma-3-4b-it with the tool list written into the system prompt
  (name, one line, argument names) and the JSON text form the recovery
  accepts. Does anything run, and
  does any task pass.

Phase 0 stops and reports. Phase 1's content depends on it, except 1a
and 1b.

Phase 0 results (2026-11-17). Every arm ran on the v0.39.0 asset
against `server-cuda-b10438` at a window of 8192 unless the row says
otherwise.

| Arm | Model | What changed | Pass | Counted |
|---|---|---|---|---|
| 0a | Llama-3.1-8B | server at `-lv 4` | 0/24 | 20 rejected outputs, 18 of them after a parsed first call |
| 0a | Llama-3.2-3B | server at `-lv 4` | 0/24 | 14 rejected outputs, 5 of them after a parsed first call |
| 0b | both Llamas | 15 requests per model by hand: no field, `parallel_tool_calls` false, true | none accepted | 30 of 30 rejected, each after one tool call in the stream |
| 0c | Llama-3.1-8B | one-call rule in the prompt | 0/24 | 19 tasks ended by the reject |
| 0c | Llama-3.1-8B | control, the same prompt without the rule | 0/24 | 16 tasks ended by the reject |
| 0d | Llama-3.1-8B | image `server-cuda-b12429` | 0/24 | 24 tasks ended by the reject |
| 0d | Llama-3.2-3B | image `server-cuda-b12429` | 0/24 | 13 tasks ended by the reject |
| 0e | gemma-3-4b-it | tool list in the system prompt | 0/24 | a tool ran in 21 of 24 tasks |
| 0e | gemma-3-4b-it | the same, without the "never write a tool call as plain text" clause | 0/24 | a tool ran in 21 of 24 tasks |
| window | Qwen3-4B-Instruct-2507 | window 32768 | 2/24 | 0 overflow deaths, against 3/24 and 2 at 8192 |
| 1a build | Qwen3-8B | binary built from `t69-p1` | 0/24 | 0 overflow deaths and 4 recoveries in 3 tasks, against 2/24 and 4 deaths on v0.39.0 |

- The Llama rejects are several calls written in one message, joined
  by "; ". The parser takes the first call and fails on the rest. In
  0b the stream carried that first call before the error in all 30
  requests. In the suite arms the first call is inferred from a
  leftover text that starts with "; ".
- `parallel_tool_calls` changes nothing: absent, false and true were
  rejected alike.
- The one-call rule did not reduce the rejects, 19 against 16 in the
  control.
- The newer image `server-cuda-b12429` rejects the same way. It no
  longer accepts `--no-mmap`; the arm ran with `--load-mode none`,
  which is one flag of difference from the other arms.
- The tool list in the system prompt gets gemma to run tools through
  the existing prose-call recovery, and no task passes.
- The window is not what holds Qwen3-4B-Instruct at 3/24.
- The 1a build had no overflow death on Qwen3-8B in this arm. Its 0/24
  against 2/24 comes from two runs a day apart, so a same-day repeat
  pair ran before the fix is pushed.

The repeat pair (2026-11-17, Qwen3-8B, same day and settings, v0.39.0
first):

| Binary | Pass | Overflow deaths | Recoveries |
|---|---|---|---|
| v0.39.0 | 1/24 | 3 | 0 |
| built from `t69-p1` | 2/24 | 1 | 7, in 3 tasks |

The 0/24 did not repeat. Across the four Qwen3-8B runs the pass count
is 0, 1, 2 and 2, each pass on the same task, so the pair shows no
effect of the build on passes in either direction. The fix lowers the
overflow deaths and does not end them. In the one remaining death
(log-triage r3) the log holds three proactive folds, three recoveries
and then the overflow error. Read, and not stated by the log: that is
a fourth overflow in one turn, which the bound of three recoveries
refuses. No run that recovered went on to pass.

Phase 1 fixes, in order of confidence:

- 1a. The compaction bound no longer starves overflow recovery: the
  server-overflow recovery gets its own small budget per turn, or the
  shared counter resets on a continue nudge. A test drives three
  auto-compactions and then an overflow. Needs no phase 0 result.
- 1b. The three recovery sites accept "function" as a tool-name key,
  under the same arguments-like-key requirement that guards the
  others, with tests beside the existing "tool" and "input" pins.
  Needs no phase 0 result.
- 1c. The group A lever is to keep the first call (operator ruling,
  2026-11-17). When the stream has delivered a complete tool call and
  then ends with the peg-native `server_error`, temur runs that call,
  continues the turn, and prints one line saying the server rejected
  the rest of the model's output. Measured reach in 0a: the parser
  had taken a first call in 18 of the 20 rejects on Llama-3.1-8B and
  5 of the 14 on Llama-3.2-3B. Those two figures are inferred from
  the leading "; " in the server log; the call was seen on the wire
  only in 0b. The other rejects (no call parsed, or one call with
  malformed JSON) stay an error, and the user is told what they are
  told today: "provider error: api error (HTTP 200) server_error: The
  model produced output that does not match the expected peg-native
  format". The request body does not change. Measured and not taken:
  the request field (0b), the tool-prompt change (0c, 19 rejects
  against 16 in the control). Not measured and not taken: a bounded
  retry on the error, and the `--skip-chat-parsing` flag of b12429.
  Known limit, measured in phase 2 (below): a response cut off this way
  carries no usage figures, so temur's estimate of the context in use
  is not refreshed on that round-trip, and the proactive compaction
  check works from the previous figure.
- 1d. Group B: at session start on a keyless openai-compat endpoint,
  the session says what doctor would say when the tools are dropped.
  Ruled by the operator on 2026-11-17: always probe, no cache. Built
  on the branch `t69-p1`: each session start and each `/model` switch
  sends the two requests of doctor's tools-drop probe on a thread of
  their own, and identical prompt-token counts draw one line before
  the first chat request, "the server at ... appears to drop tool
  definitions for ... `temur doctor` has the full report". The line
  is also written into the session file's errors list. Every other
  outcome is silent. The two requests share one deadline of 5 s from
  the probe's start (ruled the same day, in place of a first build
  that allowed 60 s each); a probe that has not finished by then is
  dropped and nothing is said. An interactive start waits up to 2 s
  for it and collects the rest before the first request. Never with a
  key file, never on the Anthropic transport, never under `--mock` or
  `--capture-sse`. What the probe costs on a live server is measured in
  phase 2 (below). The prose-tools mode is held (see the ruling below).
- 1e. Doctor learns groups A and C: a probe that invites a two-step
  answer and reports that the server rejected the model's tool-call
  output (and whether temur kept a first call), or that the model
  "answered the tool-call probe with a call written as text, not
  through the tool interface", with whether the text-call recovery is
  on. It never FAILs, the same rule as the tools-drop probe.
- 1f. Compaction at a small window. The operator ruled on 2026-11-17
  that the overflow death left in the repeat pair is to be fixed
  before T69 ships. Read from the logs that already existed: 19 runs
  with an overflow death or a recovery, all at a window of 8192 with
  `max_tokens` 4096 (the nine dogfood deaths, four runs of phase 0,
  six of the repeat pair), holding 68 folds, 57 proactive and 11
  recoveries, and 14 deaths. 54 of the 57 proactive folds were
  triggered by the "room for one response" test alone, which at that
  config is true from 4097 tokens used, beside a measured prompt floor
  of 3271. The first occupancy figure after each of the 68 folds was
  4108 or more, so no fold brought the turn back under that trigger.
  36 of the 38 second and third proactive folds came one round trip
  after the fold before, and 18 of the 57 freed less than a sixteenth
  of the history. Ruled by the operator on 2026-11-17, two rules to
  build and a third, limited to the recovery path, to specify first:
  - Built on the branch: for a model id that does not look like a
    reasoning model, the room kept for one response is the smaller of
    `max_tokens` and a quarter of the window, so that config folds
    from 6145 tokens used. A reasoning model id keeps the full
    reserve, and nothing changes where `max_tokens` is at most a
    quarter of the window. The request body is unchanged. Existing
    8192/4096 configs change behaviour with no file edit. Doctor's
    WARN for a `max_tokens` larger than the window no longer says the
    advisory fires from the first response.
  - Built on the branch: a proactive fold waits until two round trips
    have completed since the turn's last fold, proactive or recovery.
    The recovery after a refused request is not gated.
  - Measured and not taken: after a recovery fold that leaves the
    history large, also cut the largest kept tool result. It was
    specified and not built. The operator ruled that a second pair on
    the build with the two rules above decides it, and that no
    overflow death there drops it. The second pair, Qwen3-8B at 8192
    with `max_tokens` 4096, v0.39.0 against the branch build, 24 runs
    each: overflow deaths 4 against 0, recovery folds 0 against 0,
    "compacted:" lines 48 against 11, passes 3 against 2 of 24,
    loop-guard stops 4 against 7. With no recovery fold on the branch
    build the rule had nothing to act on, and it is dropped.
  - Seen and not scoped: in the one death of the first pair's branch
    arm the model fetched the same 3616-char result again after each
    recovery. The spec's own arithmetic did not show the cut above
    removing that death. The second pair has no such turn.
  Not taken: a change to the `max_tokens` that `init` writes, and a
  freed-enough test applied to a proactive fold after the fact.
  Overflow deaths in the two pairs, v0.39.0 against the branch build
  of the day: 3 against 1 in the first pair, before the two rules,
  and 4 against 0 in the second, with them. This is one model and one
  run per arm. On the branch build in the second pair no proactive
  fold came fewer than two round trips after the fold before, and the
  lowest occupancy at a fold was 6153 tokens used. log-triage spent
  all three proactive folds of its turn in two of its three runs
  there; a turn folds proactively at most three times, and after the
  third each of those two runs crossed the trigger once more (about
  6303 and 6497 tokens used) and got the advisory, not a fold.
  Neither run died.

Phase 2 re-measures and closes the docs. The affected models run again
on the built binary (both Llamas, the three group B models, both Coder
models, Qwen3-4B-Instruct as the control) for a before and after
table. `docs/OFFLINE.md` gets refreshed Llama rows and any row the
re-measure moves, and `docs/USAGE.md` any new field or message. Then
CHANGELOG and the ship record. The version is 0.40.0 if a request
field or a new doctor probe ships, and 0.39.1 if only 1a and 1b ship.
A new doctor probe ships (1e), so the version is 0.40.0.

Phase 2 as measured, 2026-11-18. The eight models ran once each on the
branch build, 8 core tasks x 3, at a window of 8192 with `max_tokens`
4096 on llama.cpp `server-cuda-b10438`. "Before" is the all-models
dogfood row of 2026-11-16 on v0.39.0. Before and after are about a day
and a half apart and one run each, so pass counts one or two apart are not a
difference.

| Model | Passes of 24, before | after | Overflow deaths, before | after | Doctor before | Doctor after |
|---|---|---|---|---|---|---|
| SmolLM2-1.7B | 0 | 0 | 0 | 0 | 10 pass, 1 warn | 10 pass, 1 warn |
| gemma-3-4b-it | 0 | 0 | 0 | 0 | 10 pass, 1 warn | 10 pass, 1 warn |
| Phi-4-mini | 0 | 0 | 0 | 0 | 10 pass, 1 warn | 10 pass, 1 warn |
| Qwen2.5-Coder-1.5B | 0 | 0 | 0 | 0 | 11 pass, 0 warn | 11 pass, 1 warn |
| Qwen2.5-Coder-3B | 0 | 1 | 0 | 0 | 11 pass, 0 warn | 11 pass, 1 warn |
| Llama-3.2-3B | 0 | 0 | 0 | 0 | 10 pass, 1 warn | 10 pass, 2 warn |
| Llama-3.1-8B | 0 | 0 | 1 | 0 | 10 pass, 1 warn | 10 pass, 2 warn |
| Qwen3-4B-Instruct (control) | 3 | 2 | 2 | 0 | 11 pass, 0 warn | 12 pass, 0 warn |

- Overflow deaths: 3 before, 0 after. The server refused a request for
  size three times in the eight runs (once on Llama-3.1-8B, twice on
  the control); each was recovered and the task went on.
- The new doctor lines are the 1e probe's: a WARN for a call written as
  text on both Coder models, a WARN for a partly rejected output on
  both Llamas, a PASS on the control. On the three group B models the
  probe does not run and the counts are unchanged.
- 1c, both Llamas. Rejects seen, first call kept, stayed an error:
  Llama-3.2-3B 23, 12, 11 (v0.39.0: 15, 0, 15 in the dogfood and 14, 0,
  14 in phase 0a); Llama-3.1-8B 29, 22, 7 (v0.39.0: 22, 0, 22 and 20,
  0, 20). No task with a kept call passed. On Llama-3.1-8B 17 of 24
  tasks ended without the error against 1 of 24, and the run took 1725
  s against 611.
- The dogfood's Llama-3.2-3B row was served with llama.cpp's default
  prompt cache and mmap and the run here with `--cache-ram 0
  --no-mmap`, so that row's before and after differ in two server flags
  as well as the binary; its phase 0a row has the same flags as the run
  here. Apart from that one row, every T69 measurement (phase 0, both
  pairs, phase 2) ran with `--cache-ram 0` and with mmap off
  (`--no-mmap`, or `--load-mode none` on the b12429 image), flags that
  `docs/OFFLINE.md` does not tell a reader to use and `scripts/serve.sh`
  does not pass.
- 1d, the session probe: it ran in all 24 tasks of all eight runs, and
  the warning is in 24 of 24 task logs on each group B model and in
  none elsewhere. From the first probe request to the task's first chat
  request the median was 0.3 s to 2.4 s by model and the largest 2.8 s,
  under the 5 s deadline.
- Cache warming. A comment in `src/provider/mod.rs` and a sentence in
  `docs/OFFLINE.md` said the probe's prefill warms the first real turn.
  On this server (4 slots, `--cache-ram 0`) the first chat request of
  every task in the five tool-rendering runs went to another slot and
  evaluated its whole prompt, 120 of 120. Both texts now say what was
  measured. With the default cache it is not measured.
- The no-usage limit of 1c, as measured: on the two Llamas the tokens
  temur totals for a task fall short of the prompt tokens the server
  logged in 14 and 21 of 24 tasks (3 more in each have no total at
  all), and match in all 24 tasks of the six other runs. Part of the
  gap is the request that ends on the reject error, which v0.39.0 also
  loses; the two sources are not separated.
- The 256-token cap of the doctor probe was not reached: the reject
  arrived at 72 and 73 generated tokens on the two Llamas.
- Not measured: what doctor prints when the cap cuts a response; what
  the no-usage gap does to the compaction check; the dogfood's first
  requests, since it kept no whole server log; a server with a prompt
  cache.

T69 shipped in v0.40.0 on 2026-11-18.

Ruled by the operator on 2026-11-17: group B gets the session warning.
The prose-tools mode is held, because 0e scored 0/24 with and without
the plain-text clause.

Not in T69:

- The claim-done habit, edit misses and the model floor in general.
- T67, the auto-continue seed, F20 and the `provider::listing_match`
  helper, all still not done, as recorded under T68 below.
- Any server other than llama.cpp. Ollama and others are a later
  question.
- The launch drafts. If T69 ships, their "built for small, local
  models" wording gets re-read against the new table under its own
  kickoff.

T69 succeeds when, on llama.cpp, each of the families people reach for
first (Llama 3.x, Gemma 3, Phi-4, Qwen2.5-Coder, Qwen3) either gets a
working tool turn with no configuration, or temur says in the session,
in one line, why not and what to do. A working turn is not a passed
task: small models stay weak, and the model table must keep saying so.

### T68 as built (2026-10-27)

T68 stops the default prompt from calling temur a coding agent. Both
templates opened with "a terminal coding agent. You help with software
engineering tasks", and on the Qwen3-4B 2507 models that opening is what
the model quoted back when it declined a general question. There were
three sightings: 2026-09-27 on the Thinking model (the F19 seed below),
and two on 2026-10-25 in the operator's sessions on the installed
v0.38.6 binary. One was the Instruct model declining a calculus
explanation with "I am a coding agent and can only assist with software
development tasks". The other was the Thinking model declining a
surface-of-revolution integral with "My role is to assist with software
engineering tasks". The scope nudge fired on neither, because neither
reply contained any of recover.rs's five phrases.

Phase 1 measured before writing anything. It tried four wordings
through the `system_prompt` config override against the shipped
default, on twelve general questions (calculus, history, a recipe, a
translation, probability, a haiku), three runs each, on
Qwen3-4B-Instruct-2507 at 20480. The shipped default refused 15 of 36.
The wording that ships (c2) refused 3 of 36. It opens with a terminal
agent for tasks on this machine, including answering from what it
knows, and adds one sentence: a question that needs no file and no
command is answered directly, not declined as out of scope. On the
Thinking model, Q1 to Q3, the default refused 6 of 9 and c2 0 of 9
(phase 1 report t68-p1-prompt-ab-report.md, grades-1a.tsv,
grades-z.tsv). The phase 1 suite read the other way: c0 16 of 72
pooled against c2's 9 (8 before the M1 timesheet grader fix). Ruling
T68-4 traced that to the measurement
design, which was planning's error: the raw override replaces the whole
template, so the override arms ran with no cwd line and looked for
/quarterly.xlsx at the root. The suite therefore had to be re-read on a
built binary carrying the real {cwd}, which phase 2 did.

Phase 2 (held branch t68-prompt, archive
temur-eval-archive/t68-p2/) put c2 in src/prompt.rs as the full
template, byte for byte (cmp against phase 1's c2.txt), with a compact
template in the same shape. Both templates are now ASCII. The figures
below are from the gate binary (8,368,620 bytes) against the v0.38.6
asset:

- Twelve questions, 3 runs (grades-m2.tsv). Refusals of 36: parent full
  13, T68 full 3, parent compact 7, T68 compact 6. False tool claims:
  parent compact 5, the others 0.
- Thinking model, Q1 to Q3 (grades-mz.tsv). The parent refused 5 of 9,
  T68 0 of 9. The parent's Q2 was correct in 1 of 3, T68's in 3 of 3.
- The eight-task suite at 72 (seq-m3.console.log). T68 passed 10 of 72
  against the parent's 16 of 72 (c0, regraded with the fixed timesheet
  grader; pass rule: lose at most 6), with the same-day parent at 3 of
  24. It is in on the line, not level. The largest drop is
  office-sales-xlsx, 2 of 9 against 6 of 9 (same-day parent 1 of 3).
  Every one of those runs read the right file; the failures are
  arithmetic and sequencing.
- The weak-model eval, 2 runs per binary (m4-2-<arm>.log).
  - SCORE 9/9 on every run of both.
  - D22 and the T60 memo: 2 of 2 on both.
  - The T60 summary-pdf: 1 of 2 on both.
  - T62 pdf-section: 0 of 2 on both.
  - No task the parent passed 2 of 2 dropped on T68.
- The prompt floor (m5.log), 12288, cwd /home/dev/temur-desktop: 7,501
  full and 3,267 compact, against the parent's 7,470 and 3,242.

The scope-denial detector learned nine phrases. Each is copied
lowercase, without an apostrophe, from a reply the model was observed
to write:

- "am a coding agent" (the 2026-10-25 Instruct sighting and phase 1).
- "my role is to assist with" (the Thinking sighting and F19).
- Seven from the phase 1 evidence column: "a coding assistant", "not a
  software engineering task", "outside my capabilities", "outside my
  current capabilities", "beyond my current capabilities", "not
  accessible to me" and "educational content".

The T58 sweep read every archive and dogfood reply carrying each
phrase, and none is a file denial. The S6 post-ship review rider is in
doctor.rs: the comments say the `models/` strip applies on both the
keyed and keyless paths, the stripped listing names each id once, and
a keyless test pins both.

Deliberately not done:

- T67 (the numbers-from-tools branch).
- The auto-continue seed.
- F20 (raw <response> tags).
- The provider::listing_match helper.
- Two refusal shapes phase 2 saw and the nudge does not catch,
  recorded and not swept: "I don't have access to a specific course or
  textbook titled ..." and "... as it requires external knowledge"
  (T68 compact).

### T66 as built (2026-09-21)

P0 stops `/clear` from destroying the conversation it clears. Until now
it emptied the history and saved the EMPTY file back over the session
file, so a `/clear` typed by reflex took the transcript with it: quitting
and `--continue` resumed nothing, and `/sessions` listed a 0-message
entry where the work had been. `/clear` now writes the current history to
its own session file first, named by the UTC time of the clear
(`YYYYMMDD-HHMMSS`, or `<name>-<stamp>` for a named session), and only
then clears and saves the empty file at the original path. The notice
says the key and how to get the conversation back, `/sessions` lists the
archive with a title derived from its first prompt, and `/resume <stamp>`
loads it. The archive is written before anything is cleared and a failed
write aborts the clear with the history still on screen; a name already
taken gets `-2` through `-9`. Clearing at a fresh prompt archives
nothing, so an empty session leaves no litter. `--continue`, `/new`,
`/resume` and the replay-mode guard are untouched, the file format is
unchanged, and `session_store::archive_stamp` computes the stamp from
`SystemTime` with the civil-from-days arithmetic `prompt::utc_date`
already uses, so no date crate joined the tree.

P0b covers the other overwrite, which is the one that lost a weekend of
laptop sessions: every plain start in a directory saved its first turn
over that directory's default file, and USAGE said so ("last complete
writer wins"). Before a plain start's first turn, main.rs now calls
`session_store::archive_existing` on the default file: a file holding at
least one message is copied to a stamped archive and the first notice
names it. A missing, zero-byte or empty file archives nothing. A file
with bytes that does not load is an error, and that run goes unsaved
rather than overwrite it. `--continue`, `--resume`, `--mock` and one-shot
`-p` are unchanged; `-p` is scripted and would litter. `/clear` and the
plain start name, collide and save through one helper,
`session_store::write_archive`: `/clear` archives the history in memory,
the start archives the file on disk. A `/clear` archive cut to the size
cap now says so instead of trimming silently.

P1 reads a thinking model's reasoning on the openai-compat wire.
llama.cpp streams it as `delta.reasoning_content` by default
(`--reasoning-format deepseek`), as do vLLM, DeepSeek and xAI; some
proxies call it `reasoning`. `ChunkAccumulator` collects it, emits
`ThinkingDelta` as it arrives, and puts a neutral `Thinking` block with
no signature ahead of the text and tool uses, the order the Anthropic
path produces. The two names are separate fields rather than the serde
alias the plan named: with an alias, a delta carrying both fails to
parse as a duplicate field, and a chunk that fails to parse ends the
stream. `convert_history` already dropped Thinking and RedactedThinking
on this wire; a test now pins it for the unsigned block this wire
produces. Rendering is unchanged (one thinking cell in the TUI, dots in
the REPL), no wire displays the reasoning text, and the session file
keeps the block. The provider has no non-stream path, so there was
nothing to map there. On the Anthropic wire an unsigned Thinking block
is filtered out of every request, since that API verifies thinking by
its signature. An assistant message left empty by the filter is omitted,
and the messages on either side of it are merged, so a session that
reasoned on a local model can switch to an Anthropic one. The
`pause_resume` request golden now signs its Thinking block, as real
Anthropic thinking always is.

P2 makes the notices say when reasoning used up the reply.
`truncation_notice` takes the reply's content and the output tokens
captured before the message is consumed. A reply whose text is blank
and whose Thinking is not gets a third shape: "reached while the model
was still thinking (~N tokens of reasoning, no answer yet)", with 16384
or more suggested for a thinking model. N is the reported output
tokens, or the Thinking characters over four. The near-window and plain
shapes are byte-identical. A reasoning-only EndTurn gets one notice of
its own after the nudge decisions, and the empty-response counter still
does not count it. Both are worked out before the history takes the
content. `/status` prints the source beside `max_tokens`, from the same
`max_tokens_source_label()` the notice uses.

P3 lets doctor and init recognise a reasoning model. Doctor makes no
model call, so the id is the only evidence:
`config::looks_like_reasoning_model` matches an explicit substring list
case-insensitively, and `config::reasoning_max_tokens` is half the
window clamped to 4096..16384 (16384 when the window is unknown).
Doctor's `max_tokens_check`, for openai-compat only, warns when the cap
is below that figure and when the window is under 32768 (naming
`llama-server -c`). It prints a PASS line when neither fires. Anthropic
stays silent, since its thinking has its own budget. On the local
template, init writes the figure for a reasoning id, computed from the
window it writes, so the cap never exceeds it, and prints a notice after
the "Server reports" line. Every other id renders the recipe's bytes.
The default did not change.

P4 makes `/compact` look like the model call it is. The TUI ran it as
an instant command: no busy row, Esc ignored while idle, so a long
summary call looked like a hang and could not be stopped.
`commands::calls_the_provider` names the commands that call the model
(`/compact` only). For those, the render thread's Submit arm clears the
cancel token, as it does for a prompt, and `App::begin_command_work`
sets busy with the label `commands::COMPACTING`, which the busy row
shows in place of the turn verb. The notices still end it: no User
cell, no title, no TurnTail. The plain REPL prints the label on stdout,
with the notices, before the call, except in replay mode where
`/compact` makes none. `App::submit_command` now counts the command
line in `submits`, because the agent counts it in `lines_read` and
`prompt_open_after` is exact only when the two agree. Before, any
command left `submits` one behind for the rest of the session, so a
stale PromptOpen could clear a later turn's busy state and disable Esc:
the T48 wedge, latent since T48 P1 dated the signal. A test pins it.

P5 closes the round. The reasoning-only truncation notice now ends
"(a reasoning model wants half the context window, 4096 to 16384;
doctor says the figure)". The flat 16384 it named before could exceed a
small window, which is exactly what T42's doctor WARN flags, and it
disagreed with the figure P3 derives. USAGE states the same rule, scopes
doctor's reasoning lines to OpenAI-compatible profiles, and says what
interrupts `/compact`: Esc in the TUI, Ctrl+C in the plain REPL (TUI
Ctrl+C arms force-quit). The nits from P4's check are fixed. While
compacting, the busy row's hint reads "(enter disabled while
compacting)". Under `--mock` or `--capture-sse` the TUI no longer shows
a compacting state for a command that makes no call: `TuiUi::new` takes
the replay flag from its one caller. The Esc test's provider waits 10s
instead of 3. README was checked against the tree and needed no change.

P5b fixes a P0b defect P5's check found. The startup archive copied the
default file and left it in place until the first turn saved over it, so
a start that ran no turn left the same conversation to be archived again
by the next start, one duplicate per start. After a successful archive,
main.rs now saves the empty session to the default path, as `/clear`
does. A failure there is a notice and nothing more, since the archive is
already written. `--continue` after a turn-less start resumes empty. The
notice's tail now says the figure applies on an OpenAI-compatible
server, because doctor prints it only there and the notice fires on
every provider. USAGE's Ctrl+C line is corrected for the TUI, where
Ctrl+C arms force-quit and only Esc interrupts.

The round was the dogfood round after v0.37.0, on a local `t66-stack`
branch from `b8ff7c2`, and shipped as v0.38.0 on 2026-09-23 from
`5c30fb7` (bump `845b2fa`, tag `v0.38.0`). Every commit was cold-gated
on rustc 1.96.1 in a fresh target dir. The published i686 asset is
8,338,132 bytes against the table's P5b 8,340,428: the laptop-to-desktop
compiler gap, -2,296, as at v0.37.0. The published-asset soak scored
9/9 with tasks 11, 12 and 13 PASS, recorded in docs/RUNBOOK.md.

| i686 musl release on 1.96.1 | bytes |
| --- | --- |
| T65 (P5) | 8,326,124 |
| P0 | 8,329,964 |
| P0b | 8,333,676 |
| P1 | 8,333,036 |
| P2 | 8,335,084 |
| P3 | 8,338,700 |
| P4 | 8,339,340 |
| P5 | 8,339,788 |
| P5b | 8,340,428 |

The reading: Qwen3-4B-Thinking-2507 (Q4_K_M) on the P5b binary, two
arms, CPU only, one run each. At 8192/4096 it scored 8/9 (task 8); at
32768/16384 it scored 7/9, both losses the 1200 s per-task bound (tasks
6 and 9, both passes in the smaller arm). Neither arm produced a
truncation notice of any shape: the longest single reasoning run stayed
under the 4096 cap on these prompts (about 2,750 indicator characters),
so the still-thinking and reasoning-only notices are verified by their
tests and pin-proofs and have not been seen live. On 2026-09-24 the
operator's laptop dogfood of the v0.38.0 x86_64 asset, with a fresh init
against Qwen3-4B-Thinking-2507 (32768 window, max_tokens 16384 written
by init), saw every T66 line live, the still-thinking notice at a
hand-set cap of 1024, and passed the three graded tasks it ran (1.1,
2.3, 3.1) at the 16384 cap; the reasoning-only notice remains unseen.
The same run found F14 (the /model.gguf id), fixed the same day; see the
v0.38.1 CHANGELOG section.
Reproducing the
dogfood shape needs a prompt whose reasoning exceeds the cap, not a
smaller cap alone. Task 10 failed differently per arm (never read the
pdf; read it but did not cite it), one run each, so it is a lead. Task
13 timed out in both arms on a clean fixture. The plain REPL prints the
thinking indicator while its banner reads thinking=false; the dots are
true, since the server reasons regardless of the toggle, and the banner
label is the thing to revisit. The transcripts are in the desktop's
eval archive.

### Queued from dogfood 2026-09-19 (T66 plan, 2026-09-21)

A local Thinking model (Qwen3-4B-Thinking-2507) on a fresh `temur init`
profile spends its whole budget reasoning and the user sees nothing. Three
things meet: `init` writes `max_tokens` 4096 for every model, a thinking
model's reasoning counts against that same budget inside
`completion_tokens`, and temur drops the `reasoning_content` the
openai-compat wire carries it in. The turn ends on `max_tokens` with no
visible text, so the screen says only "response truncated". Restarting and
clearing change nothing, which is the first-run path for a large share of
the local-model audience.

- P0 /clear archives instead of wiping.
- P1 reasoning_content becomes a Thinking block on the openai-compat wire.
- P2 the truncation notice tells the truth, and /status shows the cap.
- P3 doctor and init know a thinking model when they see one.
- P4 /compact shows a busy indicator.
- P5 docs close-out, one notice string, /compact nits; P5b the startup
  archive empties its source.

What T66 closed, by phase:

- The Thinking model's empty turn (root cause A): P1 through P3.
- `/clear` wiping the conversation, and a plain start overwriting it:
  P0 and P0b.
- `/compact` with no busy indicator: P4.
- The `/usage` ask, the cap and its source in `/status`: P2.
- P1b, displaying the reasoning text: operator decision pending.

Held for evidence, both from the same dogfood round: the same answer
returned twice (needs the session file and the llama-server log of that
turn), and ctrl-c or "exit" ignored while idle after `/compact` (if it
reproduces it joins P4 as a busy flag left set). Both stay open after
T66.

Seeds queued with T66: display-math blocks (`\frac`, `\bar`, `\boxed`;
T45 is inline-only); vision input on providers that take image blocks,
which is the same gap as the playground's gemini note; `/rename`; effort
levels; DeepSeek and xAI as config-only endpoint tests, both
openai-compat, so `reasoning_content` lands with P1; playground
full-screen (laptop); an "explain, do not code" sentence in the prompt,
A/B on the eval before it ships; doom-loop refinement counting only when
the previous result was an error or identical text; and `<think>` tag
parsing for servers run with `--reasoning-format none`; and an archive
prune policy (by count or age), since T66 P0 and P0b archives accumulate
until the user deletes them. From the reading: a reproduction cell for
the still-thinking notice (the eval with `EVAL_MAX_TOKENS=1024` on a
Thinking model, one run, so the notice is seen live once); a larger
`EVAL_TASK_TIMEOUT` or GPU offload before a 16384-budget arm's score
means anything; the task-10 window lead; and the plain-REPL banner
label. From the laptop dogfood: F14's product half (recognise a reasoning
model from its first `reasoning_content` rather than its id, a one-time
notice when `max_tokens` is below the reasoning figure, since an
alias-less server lists no name); F15 a shorter `/clear` notice, since
`/sessions` lists the archive; F16 `/sessions` lines with the `/resume`
key first and alone (they wrap and the key is unclear); F17 `/resume`
completion from the sessions directory, most recent first, said in
`/help` (T10 completes only from the last `/sessions` listing and was
not found); F18 manual `/compact` printing the measured
round-trips-and-bytes line the auto path prints ("8 message(s)
summarized into 8" reads as a no-op); and `temur init` waiting on a 503
from a server still loading instead of falling back to the free-text
default. From the second laptop dogfood (2026-09-28,
Qwen3-4B-Thinking-2507, seven menu tasks): F24, grep's include filter
matching nothing and answering "No matches found", fixed the same week
(see the v0.38.1 CHANGELOG section); F19, an off-menu calculus
question refused with "My role is to assist with software engineering
tasks", a phrase none of recover.rs's five scope-denial phrases catches
(first step: the phrase, with a fixture; the full fix is a more general
DEFAULT_SYSTEM opening, a default change that moves both profiles, the
byte-lock test, the floors and doctor's estimate, and needs the 13-task
eval before and after) (taken by T68); F21 and F25 as one seed, a nudge in the T61
style when a turn claims a computed result or writes a derived file and
no command ran in the session (the turn record has both: write or edit
present, bash absent); F22 Esc Esc clearing the input line, since
Ctrl+C's clear is documented only in TUI.md; and F20 the model's own
`<response>` tags rendering raw.
From the third laptop dogfood (2026-10-01, v0.38.1,
Qwen3-4B-Instruct-2507, nine menu tasks, 2 PASS / 7 FAIL, F24 confirmed
fixed live on the shipped binary): F27, edit's block-anchor splice over
an unread file, fixed the same day (the v0.38.2 CHANGELOG
section), and F28, the review of that guard (2026-10-02: an applied
edit, a read of another window or a file changed since the read all
armed the splice, blank lines counted and three-line blocks skipped the
check), fixed in the v0.38.3 CHANGELOG section, and F29, the review
of that fix (2026-10-05: read recorded lines as shown before the
registry cut the output, a same-response read armed the edit, the
overflow backstop forgot nothing and a cut line counted whole), fixed
in the v0.38.4 CHANGELOG section, and F30, the review of that fix
(2026-10-11: the registry redacted the session key after read recorded
the line as shown, an edit over a cut line was told to read what no
read shows, the same-response refusal told the model to read again, a
deferred record canonicalized late), fixed in the v0.38.5 CHANGELOG
section; its queued findings: the overflow backstop forgets every shown
range whatever result it halved, a bash or grep output included
(agent/mod.rs:1094), fail-closed at one refusal and a re-read, and a
narrowing would key on the halved block being a read result; and read
bounds its body in bytes (read.rs:180) while the registry cap counts
chars, so multibyte text (CJK at 3 bytes a char) reads about a third
of the lines the cap allows on a small window, cosmetic until a CJK
dogfood says otherwise. F29's queued findings: `ShownFile`
(tools/mod.rs:941) keys on length and mtime while `ReadKey` (:909)
also hashes the body, so a same-length, same-mtime change is still
trusted (a hash costs a second read per approximate edit and needs a
ruling); auto-compaction keeps `history[tail_start..]`
(agent/mod.rs:2983) but forgets every shown range (:937), costing one
fail-closed refusal and re-read; a file with no readable mtime is told
to read again, which no read satisfies (edit/mod.rs:89,
tools/mod.rs:455-456), so it needs its own text; the trust rule is
repeated in `shown_state` (:443), `has_trusted_shown` (:469) and
`is_own_document_write` (:384), and the ambiguous branch canonicalizes
twice (edit/mod.rs:206-209); and `ranges` keeps duplicates and drops
the oldest at 256 (tools/mod.rs:948), so identical re-reads can push
out a window the model did read. The design not taken (finding 8):
record shown ranges in the agent from the result the model received.
It would move which lines a result carried into the agent, which
would then parse read output, and the four fixes close the same cases
without it. Also from the third dogfood: read refusing
`.dat` and `.bin` by extension before any content sniff
(read.rs:343-349; an ASCII .dat is "Cannot read binary file" while the
hint's own `file` says text); the read header naming the file's byte
size beside its line count (a size task driven through read never sees a
size); the F25 twin, a turn that ends on "I'll now ..." with no tool
call ending silently (the T61 nudge fires only on a claim of done work);
and `temur init`'s existing-config refusal not naming the model the
config points at (the same discoverability shape as D17).

The launch announcement goes out on v0.40.0, the patches carrying
F14, F24, F27, F28, F29, F30 and S6, the T68 prompt and the T69
llama.cpp fixes. The playground is refreshed to the announced version
before the announcement and names its own version and sha, and
README 19-24 has been version-agnostic since T65 P5.

### T65 as built (2026-09-17)

The dogfood round after v0.36.0, on a local `t65-stack` branch from
`63eba85`. Every commit is cold-gated on rustc 1.96.1 in a fresh target
dir, with the preflight log new from T64-35 written before the branch is
cut.

P0 keeps a public promise USAGE made in v0.36.0. A plain REPL whose
stdin or stdout is not a terminal cannot ask about a mutating tool call,
and until now it did not refuse either: `write`, `edit` and `bash` ran as
if `--allow-mutations` had been given. It now refuses, with the same
`mutation_refusal_text` one-shot `-p` has used since T46, and the turn
continues from the tool error as it does there. The decision is one pure
function in `src/ui/repl.rs`, `plain_repl_mutation_policy`, taking the
two terminal tests and the resolved `approve_ask` and returning Ask,
Refuse or Permit; `main.rs`'s plain-REPL branch is the only caller and
does the installing. All eight rows of the table are a unit test. The
one-shot and TUI branches are untouched, `session_cfg.unattended` is
untouched (it answers a different question), and no new string was
added. T21's key-sandbox refusal keeps its precedence where both could
speak. The two `check.sh` mock REPL legs pipe their prompt into a
bash-dispatching fixture, so they now pass `--allow-mutations` like
every other non-interactive driver in the tree; their assertions are
unchanged.

P1 keeps the user's original across repeated document writes (review
finding 1, Ruling T65-4). Since T64 P0a every overwrite of a document
renamed the existing file to `<stem>.previous.<ext>`, so a second write
in one session rotated the user's original away and left temur's own
first output in the copy. The copy now holds the last version temur did
not write itself. `ToolCtx` carries one private map from canonical path
to the length and modification time temur's last document write left,
with `record_document_write` and `is_own_document_write` beside
`note_read`; `write` and `spreadsheet` stamp the same map, so the two
tools on one path are one lineage. A file that is temur's own last write
is replaced directly and nothing rotates, and the result line says the
original is still at the copy, or says nothing more when the user has
deleted it: temur's own writes never recreate it. A file with no
modification time, or one whose length or modification time changed
since (a save from Excel or Word), is not temur's own and moves aside as
before, replacing the older copy. After a failed write over its own
output the stamp is re-recorded from the file as it stands, so the retry
replaces the partial document directly; the move-aside and put_back path
is untouched for everything else. The map starts empty on `--continue`
and `--resume`, like `read_paths`, so a resumed session moves the
current file aside once. Said in USAGE, which had no `.previous` text
before this.

P2 renders math written into a document (dogfood finding 10, Ruling
T65-6). The T45 pass lived in `src/ui/tui/markdown.rs` as a private
`mod latex` whose only caller was the TUI renderer, so a model writing
`$\int f$` into a PDF got the source back, and any glyph it did reach
was a `?`. The module is now `pub(crate)` and has a second entry point,
`substitute_for_document`, beside `substitute_source`: one walk, one set
of delimiters, one currency guard and one substitution table, with a
`Mode` choosing what differs. Both document modes render `\frac`,
`\dfrac`, `\tfrac` and `\sqrt` as the plain forms a line of text can
hold, each side rendered in the same mode and parenthesised unless it is
a single token, innermost first. `DocumentWinAnsi` also asks
`office::winansi_byte`, the encoder's own table rather than a second
copy, whether each finished substitution fits the page: a symbol that
does not fit stays LaTeX source instead of becoming the `?` the encoder
would write, a lifted run with one character outside the encoding falls
back whole exactly as an unliftable run does, and the root takes
`sqrt(x)`. `write_markdown_as_docx` and `write_markdown_as_pdf` call the
pass at their top; the xlsx writer, `write_workbook`, the `spreadsheet`
tool and the "outside WinAnsi replaced" count are untouched, and that
count still measures only the model's own Unicode. The screen is
byte-identical: `substitute_source` is the same walk in `Mode::Screen`,
`\frac` stays verbatim there, and every test in `markdown.rs` passes
unchanged. No new user-visible string.

P3 clears review findings 3 to 8, Ruling T65-8's finding 9, and the two
cut stops the v0.36.0 release hit (Ruling T65-10). A refused `replaceAll`
that is a half-done rename now names the way out, a wider `oldString`,
which is the fix the review itself measured; the guard's semantics are
untouched and still apply nothing. `parse_models_context` takes the
configured model and reads that entry: the only entry when a listing has
one, whatever its id, which keeps the llama.cpp path byte-identical since
it lists a gguf path rather than a name; the matching id when several are
listed; `(None, None)` when several are listed and none matches, so served
falls to `/props` rather than reporting another model's window. A third
`Locality`, `LocalNetwork`, covers a box on the user's own network reached
by name (`gpu-box`, `nas.home`, `.lan`, `.internal`, `.home.arpa`); the
unnameable URL is still rejected first, so nothing that was hosted became
local, `is_local_endpoint` is now the two cheap kinds and doctor's hosted
cost NOTE needed no change at its own site. `ReadKey` carries a
`DefaultHasher` hash of the rendered body, taken where the body is complete
and before the marker is inserted, so a same-length edit whose mtime was
put back is no longer called unchanged; no new dependency and no second
read. Grep consumes the line it carries into a hit, so a pattern on both
sides of the writer's wrap is one hit counted once. `probe_server_context`
takes a `Wanted`, and a session that already has a window asks
`TrainedOnly`: one request, never `/props`, which could only supply a
served size that case discards. `latex::render` carries a depth counter
and stops recursing at `MAX_RENDER_DEPTH` 32, far above real math and far
below the measured floor (nested `\frac` survives 2,000 on a 2 MiB stack
and overflows at the next rung probed, probes.log);
past it the command stays source, in every mode, and nothing below the cap
renders differently. The T65-8 (A)(1) control pins what probes.log
measured: a table row whose code span holds an unescaped pipe keeps its
bytes through a document write, so the LaTeX pass's `MD_OPTIONS` parse and
`markdown_blocks`' extensionless one still agree about code.
`scripts/release.sh` runs `rustup target add` for all four targets from
inside the repo, so the pin's 1.96.1 is what they attach to; T63-4 stands
and `rust-toolchain.toml` still lists the i686 pair alone, because listing
all five would install three extra targets on every machine that opens the
repo. `install.sh` prints the exact `export PATH` line with the real
directory.

P4 changes no product code and ships no user-visible change. The eval
instrument's four stale task-13 claims are rewritten (Ruling T64-35 flag 1).
Since T62 P1 grep's walk sends a document extension down the `is_document`
branch, which extracts the text and searches that, while the NUL test sits in
the else branch and applies to non-documents only, a compressed PDF is
searched like any other document; the `T13_COMPRESS` header, the preflight
STOP (i) comment and its FAIL message, the preflight echo and the task-13
block comment no longer say otherwise, and no line cites a `grep.rs` line
number. The STOP (i) condition itself is kept, with its true reason: the NUL
count is how the build checks that compression produced binary streams, so the
fixture has a real PDF's shape and the read-back comparison exercises the
extractor on flate streams rather than on the plain bytes temur wrote. What
task 13 measures today is whether the model reaches a section past the first
read's cap and quotes it without a shell detour. Comments and printed text
only, so no eval behaviour moved; the instrument's sha changes and the next
soak records it. That soak's driver is prepared archive-side as
`~/temur-eval-archive/tools/run_soak_eval-v0.37.0.sh`, with every v0.36.0
identity replaced by a placeholder the cut fills, each one asserted so an
unfilled placeholder stops the run, and the Ruling T64-16 screen widened from
three literal phrasings to those three plus a generic refusal form (Ruling
T64-35 flag 4). Two tests close coverage gaps and both pass on the parent: a
write through a symlink rotates the LINK, so `link.previous.docx` is still a
symlink naming `target.docx`, the new document is a regular file under the
link's own name and the target keeps its bytes (Ruling T64-34 flag 1); and
the locality test now asserts `endpoint_kind` outright on every case, because
`starts_with("local ")` also accepts `local network ` and so could not tell
the two local kinds apart (Ruling T65-11 (B)).

Across every archived task-13 transcript, under `t62-2026-09-12/p1-arms`,
`t62-2026-09-12/p1-smoke`, `t63-2026-09-14/p2`, `t64-2026-09-14/reading`,
`v0.35.0-soak` and `v0.36.0-soak`, the first read's output carried the
`Use offset=415 to continue` notice every time and the notice was not followed
in 10 of the 12 distinct readings, excluding the v0.35.0 misnamed-binary
attempt whose container never started (Ruling T64-35 flag 7). Counted by file
rather than by reading, two archive paths hold one byte-identical reading and
the figure is 10 or 11 of 13 depending on whether an offset past the cap or
content actually returned past it is what counts as following; the
per-transcript table, both rules and the reason the readings are not directly
comparable to each other are in
`~/temur-eval-archive/t65-p4/cap-notice-count.md`. The F7 arm-B rerun is not
part of P4, because the laptop's patch (sha `bd031650`, 78 lines,
`src/agent/mod.rs`) has not been ferried to `/mnt/c/Users/<user>` and there is
nothing to rerun until it is.

P5 is documentation, the eval instrument and CI pins; no product code and
nothing user-visible. USAGE's five 0.5.0 transcripts are primaries and stay as
recorded, with one sentence before them saying the banner prints the installed
version. The `--continue -p` transcript predates the unattended nudge, so a
sentence says the same turn would show the `[!] unattended:` line today, which
is checked against the firing condition in `src/agent/mod.rs`: `-p` sets
`unattended`, `bash` is a mutating tool, and the turn ended in prose with no
tool call. README gains a paragraph saying the install one-liner picks its
binary from `uname -m`, the kernel's architecture rather than the userland's,
so a 32-bit userland on a 64-bit kernel gets the `x86_64` binary unless the
one-liner is run under `setarch i686`. The demo-page sentence stops naming a
version and says the page names the version and sha256 it runs, verified
against the live `app.js`. One vague USAGE cross-reference now names the
paragraph it means; the other eight and both anchors resolve and are unchanged.
The `latex` module doc said the pass runs on `Event::Text` outside code blocks,
which has been false since T45 itself: it runs on the markdown SOURCE, with
code spans, code blocks and HTML cut out by byte range from a first parsing
pass. The machine hostname leaves the docs, becoming "the desktop" in
`COMPARISON.md` and twice in `RUNBOOK.md`, and a shape pattern for it joins the
uncommitted leak-pattern file. The instrument's NUL preflight stops claiming a
NUL count proves flate streams and says it is consistent with them. CI moves to
`actions/checkout@v7`, `actions/cache@v6` and `actions/upload-artifact@v7`,
each input the workflow uses confirmed present in that tag's README first.

The ledger, since this is where the round's scanning is recorded. P4's first
form was amended before it was pushed, to remove a token that did not belong in
a public file; the per-phase scan copy that should have caught it had lacked
`-i` since T64, and its lowercase live control passed without ever exercising
the flag. The P0 to P3 push scans are therefore case-sensitive scans
retrospectively cleared with `-i`, not clean scans in their own right: both
retrospectives score 0 over the pushed range, over every tracked file, and over
all 39 tag trees. `scripts/release.sh`, the tracked ship gate, has always
scanned case-insensitively and was never affected. The fixed copy, whose
control is derived from the pattern file at run time and must score one hit
with `-i` and none without, is standing from P5 on.

| i686 musl release on 1.96.1 | bytes |
| --- | --- |
| T64 (P4b) | 8,311,820 |
| P0 | 8,311,820 |
| P1 | 8,318,540 |
| P2 | 8,323,276 |
| P3 | 8,326,124 |
| P4 | 8,326,124 |
| P5 | 8,326,124 |

### T64 as built (2026-09-15)

The 6R cycle, on top of v0.35.0 and T63. P0a `1ab23b5` was pushed alone
and is CI-green (run 34964759353); the v0.36.0 cut anchor moved to it.
Everything after it was held local on `t64-stack` until the cut was done
(v0.36.0, 2026-09-16), then rebased onto `0c46cb8`: P0 `4ce99f1`, P1
`f6f1224`, the P0 follow-up `6d89db5`, P1b `cf7ceb4`, the P1b follow-up
`08181e8`, the docs commit and the review follow-up below. Every commit
was cold-gated on rustc 1.96.1 in a fresh target dir, and from P1 on each
gate log records that the target dir was absent before launch and the
binary's size and sha.

P0a stops two ways of losing a document. `edit` says why it cannot change
a file: `File not found` only for a missing path, "not UTF-8 text" for a
binary, the io error otherwise, and for .xlsx, .docx or .pdf that temur
cannot edit documents in place. `write` and the `spreadsheet` tool move
an existing document (all six extensions `read` extracts) to
`<stem>.previous.<ext>` before writing, keep one generation, and put it
back if the new write fails. The read-first rule could not guard this,
because reading the source through `office::extract` is what armed the
overwrite.

P0 carries the riders. R1: `/model <profile> --save` writes the startup
`profile` key through the same surgical writer as `persist_model`. R2:
the raw switch, Tab completion and the `/models` off-listing note compare
ids with a leading `models/` stripped. R3: inside math spans, `\quad`,
`\qquad` and `~` are a space, five wrappers unwrap, space runs collapse,
and `\!` stays empty. R4: a docx paragraph in the writer's Code style
keeps its leading whitespace. R6: a provider error a turn ends on is
recorded in the session file as `errors` (history length, model, the
message as shown with the registered key redacted), at most 50, dropped
by `/clear` and `/new`, absent when empty, so FORMAT_VERSION stays 1.

P1 adds `"unattended_nudge": false`. P1b makes the futile-call guard
count by result as well as by input: from the third identical result in
a row, a call whose input is new to the turn counts. Empty results,
`(no output)`, and acknowledgements from edit, write, spreadsheet and
todowrite reset the streak and never count. Both rules feed one counter,
so the notice at 6 and the stop at 18 are unchanged, and the model-facing
text is unchanged; the UI notices end with "(N by input, N by result)".
Two findings shaped it: T36's pinned counter test, which a by-result
count on a repeated input would have tripped (so a repeated input stays
T36's to judge), and the edit acknowledgement, identical for three
different edits to one file.

A review follow-up closes five findings from a code review of the whole
stack: a failed edit or write no longer resets the futile-result streak,
the answers of a `grep` or `glob` that found nothing never count, a
stored provider error is cut to 1,000 characters so `errors` cannot make
a session unsaveable, `/model <profile> --save` persists only when the
session is running that profile's model, and docx extraction reads text
from `w:t` runs only, so a pretty-printed `document.xml` no longer comes
back with its own indentation. The first of those five did not on its own
close the shape the review reported, one failing call between two identical
results, so a following commit passes a failed call over instead of letting
it restart the run, and counts a run of identical failures on its own, which
any successful call ends.

| i686 musl release on 1.96.1 | bytes |
| --- | --- |
| T63 (P2b) | 8,288,780 |
| P0a | 8,292,940 |
| P0 | 8,308,748 |
| P1 + /clear follow-up | 8,309,324 |
| P1b | 8,310,028 |
| P1b follow-up | 8,310,284 |
| P4 + follow-up | 8,311,372 |
| P4b | 8,311,820 |

P2 measured instead of guessing. The write.txt .pdf misread appeared in
3 of 10 archived task-12 transcripts, which crossed the spec's "more
than one", so one reworded sentence went to a pre-registered A/B on
`cf7ceb4`, six task-12 runs per arm, interleaved, classified blind to arm
and result before any results line was read:

| arm | misread | PASS |
| --- | --- | --- |
| control (write.txt as shipped) | 0/6 | 6/6 |
| candidate (one sentence) | 0/6 | 5/6 |

Disposition (Ruling T64-16): write.txt .pdf misread: measured 3/10 in
pre-T63 archives; one-sentence A/B on the T64 stack (cf7ceb4, 6 per arm)
found the misread 0/12 and candidate PASS 5/6 vs control 6/6; not
adopted; re-measure only if a reading on a shipped stack shows the
misread again. Not to be re-run until liked.

In the same twelve runs no futile-call notice fired, so both P1b tallies
were 0 in every run. That is the first sighting of P1b on real
transcripts. The unattended nudge fired in 11, the spreadsheet tool's
xlsx-only reply in 10, and the missing-converter reply in 1. F12, read's
`N: ` prefixes copied into written documents, measured 0 in 90 of 90
model-written documents in the archives, so no fix was proposed.

Two riders from 6R were dropped. `/models` two-ids: never
reproduced; T27's regression pin stands; reopen only with terminal,
width and the id list from a live session. serve.sh SERVER_ARGS:
deliberately open per this document's own judgment; the eval case it was
written for is covered by EVAL_SERVER_FLAGS since T62 item 6B. The other
four riders are closed by P0.

The python3 sentence was not measured in T64. The twelve-task eval reads
9/9 for the 4B on every arm since T59, so it cannot show a one-sentence
gain. The evidence for the sentence came from the Aug 27 harness_compare
matrix (1 of 32 cells, modernize-scientific-stack), so that matrix's
failing subset is the only instrument that can measure it. That is its
own milestone with its own spend, after launch, and no sentence was
written.

### Queued from T64 (2026-09-15)

- The end-of-T64 reading: one twelve-task reading on the whole stack,
  pre-registered (nine 9/9 and task 11 falsifiable, 12 variance, 13 as
  read before, guard-fire counts per task). It waits on the operator's
  authorisation.
- P1b's remaining false-positive class, which that reading's guard-fire
  counts watch for: new distinct inputs returning identical
  non-boilerplate text three times in a row, such as `wc -l` on
  equal-length files or different bash commands failing with the same
  `(exit code 1)`.
- R6: a resume that drops a dangling prompt can leave an entry's
  `history_len` past the end of the resumed history. This is recorded
  and left uncorrected.
- P0a: a write over a DANGLING symlink finds no existing document
  (`path.exists()` is false), so nothing moves aside and the write follows
  the link. Untested. Fixed in v0.45.2: write refuses a dangling symlink,
  for every file type.
- F7 (doctor passes a model whose parallel-call format llama.cpp's
  parser rejects) and F13 (llama.cpp's template date string; send
  `chat_template_kwargs.date_string` only to a local llama.cpp) are T65.
- The two A/B binaries are recorded by sha in the T64 report.

### T63 as built (2026-09-14)

The dogfood fast-follow, on top of v0.35.0 with no version bump. P0
`f153268` was pushed alone and is CI-green; P1 `249bb28`, P3 `3e63383`,
P4 `fe09766`, P2a `3b2f0e4`, P2b `403c6c4` and the docs commit stack on
it. Every phase was cold-gated on rustc 1.96.1 in a fresh target dir.

P0 pins rustc 1.96.1, the release toolchain, in `rust-toolchain.toml`,
and CI installs it with `rustup toolchain install` (run 34888004800, and
the container-gate dispatch 34905735014, both green). The release profile
is now fat LTO with one codegen unit, the largest saving that keeps
opt-level 3:

| i686 musl release on 1.96.1 | bytes |
| --- | --- |
| strip, thin LTO (before) | 9,872,396 |
| codegen-units=1 | 8,869,004 |
| fat LTO | 8,644,172 |
| fat LTO + codegen-units=1 (adopted) | 8,269,292 |
| opt-level=s (not adopted) | 7,998,124 |
| opt-level=z (not adopted) | 7,867,660 |

A v0.35.0 rebuild on this toolchain is still 2,488 bytes larger than the
published asset. The host gcc that compiles ring differs (15.2 against
13.3) and the pin does not cover it, so the desktop size STOP stays at
10,000,000. After P2b the binary is 8,288,780 bytes.

P1 puts today's date (UTC) in both prompts, `TEMUR_TODAY` overrides it,
and doctor's reference floor was re-measured. P3 names the endpoint in
network errors: a refused connection reads "nothing is listening at
127.0.0.1:8080: is your model server running? (temur doctor checks
reachability)". P4 learns the trained context from the `/models` listing
(falling back to `/props`) and names `-c 20480` in the startup compact
notice, probes at startup for a compact-window local session as well
(one bounded 3 s GET, two in the fallback), labels an openai-compat
endpoint local or hosted in the banner, `/status`, the TUI header and
doctor, and appends the next extracted line to a pdf/docx grep hit that
stops mid-sentence. P2a refuses an edit that is already applied. P2b
marks a repeated identical read of an unchanged file and rewords the
nothing-to-change edit error.

Prompt floor, Qwen3-4B, `context_window` 12288, cwd
`/home/dev/temur-desktop`:

| profile | before the date line | after | server |
| --- | --- | --- | --- |
| full | 7,430 | 7,448 | `server-cuda-b10438`, `-ngl 99` |
| compact | 3,202 | 3,220 | `server-b10438`, CPU |

The full profile could not be measured on CPU: doctor's 300 s bound
expired before the prefill finished.

One twelve-task reading on the P2b binary, Qwen3-4B, compact profile,
defaults, against the v0.35.0 soak on the same box:

| reading | T63 | v0.35.0 soak |
| --- | --- | --- |
| nine scored | 9/9 | 9/9 |
| task 11 memo-docx | PASS | PASS |
| task 12 summary-pdf | PASS | FAIL |
| task 13 pdf-section | PASS | PASS |
| wall clock | 1,200 s | 1,078 s |

Task 12 is variance across both readings. On task 13 the soak's model
invented the tail of the sentence it quoted ("which the board has
approved."); this reading quoted the fixture's sentence verbatim. The
final word was model-completed: the grep hit ended one word short,
because the sentence spans three extracted lines and the continuation
appends one. No task repeated a read of an unchanged file, so the P2b
marker was not exercised.

### Queued from T63 (2026-09-14)

- opt-level s/z: measure a fixed CPU workload (office::extract on the
  largest fixture, the mock-replay suite) x5 on both binaries before
  adopting.
- doctor's measured floor times out on CPU for the full profile at 12288;
  either a smaller probe prompt with a stated correction, or the note says
  the measurement needs a fast server.
- The /model auto notice does not know the trained size, so the `-c`
  advice appears at startup only.
- document-hit continuation: append until sentence punctuation, bounded
  at three lines, instead of exactly one.
- The compact floor at the local template's default window of 8192 is 56
  tokens under doctor's 40% WARN line after the date line (3,220 against
  3,276.8). The next prompt addition of that size tips the default local
  setup into a WARN. The remedy to name is the server window (`-c`), and a
  smaller prompt is the wrong direction.
- F6: serve.sh runs llama-server without --parallel while COMPARISON
  measures with --parallel 1; count it as a defect only after an OOM is
  reproduced THROUGH serve.sh.
  Overtaken in v0.45.8: serve.sh passes `-np 1`, matching the
  `--parallel 1` that COMPARISON measures with.
- The RUNBOOK ship record should carry the SHA256SUMS lines, one sha256 per
  published asset, so a soak compares against the release machine's own
  record. The v0.35.0 ship record listed byte counts only.
- The T62 RIDERS (6R) are the six items of the T62 brief's item 6:
  `/model <profile> --save`, the Gemini `models/` prefix in the raw-id
  advisory, LaTeX spacing and wrappers, docx code indentation, the
  `/models` two-ids line, and serve.sh SERVER_ARGS. The three pushed
  commits titled "T62 item 6A/6B/6C" (`961b34d`, `278b66d`, `e2a6057`)
  are a different batch and closed none of them (Ruling T62-11). All six
  riders are still open.

### Queued from the harness survey (2026-09-13)

Planning read the READMEs and docs of OpenCode, Hermes Agent and
AnythingLLM on 2026-09-13 and kept the eight items that fit a static,
offline, weak-model agent. Ordered by planning's preference. None is a
v0.35.0 item; the ROADMAP text below lands with the next docs commit
after the v0.35.0 cut. Each is measured on the twelve-task eval where
model-facing behaviour changes; the rest are gate-only. One item below,
"Text writes and edits through a swapped link", did not come from the
survey: it was added on 2026-12-28, with the same fix for documents.

- **Text writes and edits through a swapped link.** When `write`
  replaces an existing text file, and when `edit` changes a file, temur
  checks the path and then looks the name up again to write. A program
  that swaps a directory link in that path in between can get a
  different file replaced. Seen with `write`; `edit` works the same way
  and is not yet tested. Writes of .xlsx, .docx and .pdf files already
  fill the file that was opened and checked. Gate-only.
- **Capped memory files (from Hermes).** Two files under the config
  dir, notes and user profile, with hard character caps in the low
  thousands (Hermes: 2,200 and 1,375), injected as a frozen snapshot at
  session start, edited through ONE tool with add, replace and remove,
  and an error at capacity that makes the model consolidate before it
  can add. The caps are what make it fit an 8192 window. Measure: a
  two-session eval task where session 2 needs a fact from session 1.
- **Skill staging and progressive disclosure (from Hermes).** Skills
  advertise metadata only and load in full on demand (already the shape
  of temur's skill tool; confirm the listing cost); an agent-authored or
  agent-edited skill is STAGED under a pending directory for the user to
  approve, never written live. This is the promotion path the skills
  catalog seed lacks. Gate-only until the catalog seed is built.
- **Shell and file injection in skill templates (from OpenCode
  commands).** A skill body may embed the output of a shell command and
  the contents of a named file before the model sees the prompt, so the
  harness runs the tests and hands the output over rather than hoping a
  4B decides to. Measure on a task whose fix needs the test output.
- **Post-edit formatter and check command (from OpenCode formatters,
  standing in for LSP diagnostics).** Per-project config lines: a
  formatter command with a file placeholder run after write/edit, and a
  check command whose first N lines come back as tool output. Zero
  dependencies; both off unless configured. Measure the check command
  on the eval (harness over model: the model reads the error it could
  not predict).
- **Per-turn file snapshots with `/undo`, no git.** OpenCode's undo
  needs a git repository and Hermes's needs its own store; temur's
  should save the prior bytes of every file a turn writes or edits into
  the session store, so undo works on a busybox box. Restores files and
  drops the turn's messages together. u64 sizes, capped total, oldest
  turn evicted first. Gate-only plus a sigint-style test.
- **Document summarisation over chunks (from AnythingLLM's summarize
  skill, without the vector store).** For a document that cannot fit
  the window, a map-reduce summary through the served model, bounded by
  the same extraction window grep uses. No embedding model, no index.
  Measure before any retrieval design: a task that asks a question of a
  fixture PDF larger than the window.
- **A `question` tool (OpenCode `question`, Hermes `clarify`).** The
  model can stop and ask one question instead of guessing; `-p` answers
  "no user present" and the turn ends. Cheapest to measure: the eval
  tasks with an ambiguous ask.

Not carried over, on purpose: cron and messaging gateways (the OS
scheduler over `temur -p`), remote terminal backends, MCP, a remote
skills hub, browser automation, workspaces and vector databases, and
SQLite FTS session search (a C library in the static build; a grep over
the session files is the temur analog).

### T62 P1 as built (2026-09-13)

`grep` searches a document as the text `read` would show, with
`GREP_DOC_LINES = 20_000`, and a match reports the line number `read`'s
`offset` accepts. A document that cannot be read as text is the one skip a
document still has, and grep says how many and suggests reading one for the
error. Three arms, Qwen3-4B, compact profile, `EVAL_RUNS=2`, one lock, the
same fixture bytes asserted by sha across all three:

| arm | nine scored | task 13 pdf-section |
| --- | --- | --- |
| control, unchanged build | 9/9 and 9/9 | FAIL, FAIL |
| disclosure only | 9/9 and 9/9 | FAIL, PASS |
| search the text | 9/9 and 9/9 | PASS, PASS |

The control reformulated its grep pattern three times in run 1 and was told
"No matches found" each time. The shipped arm was given document line numbers
577 and 580 and paged to them. Prompt unchanged, 0 tokens in both profiles.
Held-out tasks 10 to 12 moved in both directions across the arms and are
recorded as variance, not as readings: task 12 is 1/2, 2/2 and 0/2 across the
three arms and was 1/2 on the T60 full run, and its work directory is seeded
empty, so grep had no document to touch on any arm.

### Queued from T61 (2026-09-12)

- **An ODS with two far-apart cells is refused where an xlsx is read.**
  T62 P0b measures an ODS content span before calamine opens it, because
  an ODS is laid out during the open, and refuses a sheet spanning more
  than `MAX_ODS_SPAN_CELLS`. The xlsx arm streams and reads the same
  shape. Closing the gap needs an ODS parser of our own, the way `docx()`
  is one. (The bound itself shipped in T62 P0a and P0b. The laptop memo
  `3b9ee8e2` proposed a declared-size pre-scan; measurement showed the
  declared range is not the hazard, so that is not what was built.)
- **CLOSED by T62 P1.** A PDF temur wrote was greppable as raw bytes, and
  grep's match line numbers were ones `read`'s `offset` rejected: the 4B
  model was handed a match at line 2337 of a 588-line document and quoted
  `(The Kestrel-class hull survey is deferred to the 2027 dry-dock window,
  which the board) Tj` as its answer, operator and all. grep now searches a
  document as its extracted text, so the line numbers are the ones `read`
  pages by and no content stream is ever matched.
- **`read`'s truncation hint, and a footer that overstates what the model
  got.** When a tool result is cut, the central marker tells the model to
  "narrow the command, e.g. grep or head/tail, to see the elided middle".
  That is `Tool::truncation_hint`'s default (`src/tools/mod.rs`), which only
  `skill.rs` overrides, so `read` uses it. T62 P1 makes the advice TRUE for
  documents, since grep now searches them, so no override is proposed. The
  second half is still open: in the T62 P1 arms the footer said "Showing
  lines 1-414" while the model had actually received lines 1-77 and 361-414,
  because the read tool's own window and the central elision are applied
  independently and only the first is described. A model trusting the footer
  believes it holds 283 lines it never saw.
- **grep returns the matching line, and a sentence can outrun it.** In T62
  P1's arm-a run 2 the model answered from grep's output alone and quoted
  "...which the board has requested be completed before the next season",
  where the document says "...which the board accepted on the understanding
  that the interim ultrasonic checks continue every eight weeks". It
  invented the tail. The cause is NOT grep's 250-char `MAX_LINE_CHARS`,
  which never fired: the longest line in that document's extracted text is
  90 characters. Extracted PDF text is hard-wrapped at about 86 characters,
  so a sentence spans two lines and grep returns only the one that matched,
  ending mid-clause. Raising the char cap would change nothing. What would
  help is context lines around a match, or a match line that says it is a
  fragment. The same run still scored PASS, because the pre-registered rule
  asks for the sentinel and no bash calls, and both held.
- **The xls arm is still laid out whole.** calamine has no streaming
  reader for it, so a sheet is bounded only by what the file says: cell
  positions span up to 65,536 x 65,536, and a DIMENSIONS record can
  reserve up to 2^32 - 1 rows. Corrected in v0.45.4: the earlier figure here,
  65,536 x 256 x 32 bytes, was wrong. A crafted 5,632-byte .xls ended
  v0.45.3 with a capacity-overflow panic on i686, and v0.45.2 refuses an
  .xls over 8 MiB, which bounds an ordinary file, not one whose cells sit
  far apart. Fixed in v0.45.4 by a pre-scan before calamine opens the
  file (done under T76).
- **The 4B reads `write.txt`'s `.pdf` sentence and concludes the
  opposite.** Measurement 1's task 12 run 2 said in its own words that
  the write tool "only supports specific formats like `.md`, `.docx`, or
  `.xlsx` and does not generate PDFs from Markdown", which the
  description it was running contradicts, then reached for `bash printf`
  into a `.pdf` name, took the converter nudge naming the exact call, and
  wrote `summary.md` instead. Two shipped layers did not move it.
  Measure the shape before rewording anything.
- **A config opt-out for the unattended nudge.** It costs a turn per
  session and about one prompt floor of input. A run that wants the old
  behaviour has no way to ask for it.
- **One measured sentence in the compact `bash.txt` pointing at
  `python3` when it is present.** 1 of 32 Aug 27 4B cells used python,
  and it was `modernize-scientific-stack`, the one task anyone solved on
  that arm. Measure before writing the sentence.
- **The ending-shape counter cannot see a nudged question.** It classifies
  a cell by its last prose line, and the nudge appends a turn after that
  line, so a question that was nudged is counted as some other shape. Any
  future comparison across the nudge commit needs a definition that reads
  the whole transcript, or the caveat restated every time.
- **The preflight host-disk threshold is calibrated to a download, not to
  a matrix.** The 40 GiB floor was set when experiments pulled an 18 GB
  model. A 64-cell matrix writes about 12 MiB and downloads nothing, so
  the check fails on runs it should pass and needs an explicit override
  each time. Calibrate it to the footprint the run actually has.
- **Matrix cell scripts derive from the experiment-2 script, never from
  experiment 1.** `cell-desktop.sh` is the experiment-1 script and lacks
  `-lv 4`, which is what cost measurement 2 its per-cell GPU readback.
  `cell-desktop-exp2.sh` is the parent for anything on this box.
- **The weak-model eval is still validated only on the 4B, though the
  knobs it lacked now exist.** The three knobs that bullet asked for
  shipped in T62 item 6: `THINKING_KWARGS` passes
  `--chat-template-kwargs` as one argument so a JSON value with spaces
  survives, `EVAL_SERVER_FLAGS` appends server flags such as `-ngl 99`,
  and `READBACK_BIN` names the tools test binary explicitly instead of
  taking the newest beside `MUSL_BIN`. Each is inert when unset, proven by
  composing the server argv both ways and diffing it. What remains open is
  the claim the bullet's title made: no model other than the 4B has been
  measured through this instrument, so a reading from one is not yet
  comparable to any published row, and the only template lever is still a
  substitute template file whose own text says it is not comparable.
  Measurement 3 dropped its eval stage for the missing knobs; that reason
  is gone, the validation gap is not.

### Queued from T60 (2026-09-11)

- **Tables and real numbering in documents, if a dogfood ask appears.**
  v1 renders the Markdown subset the docs list; a table arrives as
  paragraphs and a list item carries a literal `- ` or `1. `. A
  numbering.xml part and a `w:tbl` writer are each small, and the PDF
  side needs a column layout; none of it gets built until someone
  asks for a table.
- **The size row is noisy under thin LTO.** Adding the docx writer
  moved the cold i686 binary +195,264 bytes and adding the PDF writer
  on top moved it -94,464. A phase's delta should be read against that
  noise, and a headroom under about 100 KB is worth a second build
  before it is called a STOP.
- **A 60,909-token turn on an 8192 window without a compaction
  notice.** P2 summary-pdf run 1 made twelve glob calls and the turn's
  usage line reported 60,909 input tokens; the full run's summary-pdf
  run 2 made twenty-two and reported 93,340. Neither transcript
  carries a compaction notice. The state dirs are kept at
  `p2-transcripts-12/task12.run1.artifacts/state` and
  `full-transcripts/task12.run2.artifacts/state`; how the window was
  fed is the question to answer there.
- **The docx reader trims code indentation.** Every paragraph is
  trimmed on read, so a code block's leading spaces are lost on the way
  back even though the writer keeps them; a reader that preserves
  leading whitespace inside Code-style paragraphs would round-trip.

### Queued from T58 (2026-09-09)

- **`glob` should accept a comma-joined pattern list, or say it does
  not.** Observed five times in eval task 5 today across four different
  binaries, and it accounts for all four of that task's failures; once
  the model recovered on its own. The model passes the three file names
  as one pattern:

  ```
    -> glob
    OK glob: alpha.txt,beta.txt,gamma.txt
  It seems there are no files matching the pattern
  `alpha.txt,beta.txt,gamma.txt`.
  ```

  The tool is behaving correctly and so is the model's reading of it:
  that pattern matches nothing, and the ToolEnd line echoes the
  ARGUMENT, not a result, so an empty result is what came back. The
  model then reports no files, which is true of the pattern it sent and
  false of the directory. T57 recorded the same shape and read the
  result line as if it were output; it is not.

  This is the T17 tolerant-parsing question, not a model defect: either
  split a comma-joined pattern into alternatives, or return an error
  naming the pattern so the model can see what it did. Queued as a
  MEASUREMENT first, because task 5's pass rate is the only evidence
  either way and it is noisy: 1/2 on the T58 parent, 2/2 on A+B, 0/2 on
  A+B+C, 1/2 on the shipped P2, on a prompt that was byte-identical
  across the last two of those. Done: T59, 2026-09-10.

## 4. Invariants (every milestone)

- Ships musl-static: `readelf` shows **no INTERP, no NEEDED** (gated from T0).
- Pure-Rust TLS: rustls + ring only. Every new dependency is vetted for C code
  or OpenSSL before adoption; the `cargo tree` gates stay; anything pulling
  `*-sys` crates that break musl/32-bit is rejected or feature-gated off.
- 32-bit discipline: `u64` for sizes/offsets; no large-allocation assumptions.
- Two-identity key isolation: secrets by path only, never env, argv, logs, or
  the repo; the builder session never holds a live key; no live API calls from
  build sessions.
- Green `check.sh` (host + container, gnu-debug + musl-release) before a
  milestone closes.

## 5. Release hygiene

- The repo stays clean-by-default for public release: no company names, no
  personal names, no employer-specific workflow references in code, docs,
  fixtures, commit messages, or example configs. Fixture and doc text uses
  neutral examples.
- Operator-machine paths (runtime dir, secret dir, build target dir) are
  machine configuration, not project content: repo references to them go
  through config or variables so the repo stays relocatable.
- History is clean as of the initial temur commit; a leak grep (names, company
  terms, key-shaped strings) runs as a pre-release step from T0 onward.

## 6. Risks

- **Provider-abstraction leakage (T1/T2).** The "neutral" layer may still
  think in Anthropic shapes (string-only tool results, mandatory usage).
  Mitigation: T1 lands first and separately; T2's review diffs predicted vs
  actual trait changes. A third provider may force another pass; two data
  points beat zero.
- **Weaker-model reliability.** The floor may simply be low: some small models
  cannot drive seven tools no matter how tolerant the loop is. Mitigation: the
  eval harness makes the floor measurable; docs recommend known-good models
  rather than promising "any model works." Failure mode to avoid: quietly
  tuning everything for Claude while claiming local-model support.
- **Offline integration friction.** Local servers' OpenAI compatibility is
  approximate and drifts (tool-call template bugs, absent fields). Mitigation:
  quirk fixtures are first-class and grow with each reported incompatibility;
  degrade politely (missing usage ≠ error).
- **Static-linking constraints vs new dependencies.** Every future crate is a
  potential C dependency in disguise (compression, git bindings, SQLite).
  This is the standing tax of the niche. The forbidden-dep and readelf gates
  make violations loud; prefer pure-Rust or minimal hand-rolled
  implementations (the skills frontmatter parser set the precedent).
- **Scope/maintenance: becoming a worse OpenCode.** The pull is toward the
  LOW list, where temur competes on OpenCode's terms with a fraction of the
  hands and loses. The §1 decision rule is the backlog filter; small surface
  is a feature of the product, not a deficit.

## 7. Build order

**First:** T0 (days, and the gate gap genuinely matters), then T1→T2→T3→T4 as
one arc. That arc *is* the differentiation: after it, the one-liner is fully
true and demonstrable: before it, the offline pitch is a slide. T5–T7 follow
by usability pull.

**Not building:** bespoke vendor providers (the compat endpoint covers them),
LSP, MCP (revisit post-T7 at the earliest), IDE/web UI, server mode, plugin
system, sub-agents, any async-runtime migration (blocking ureq is correct for
this niche), and any dependency that compromises musl-static purity for
convenience.

**Where the story is weak, kept visible on purpose:** i686 desktop alone is a
retro hobby, not a market (ARM/embedded is the market; i686 is the proof);
Go-based single-binary agents narrow the binary-profile advantage, so the moat
is the combination with offline + weak-model competence; and local-model
tool-calling quality may set a floor we don't control. The ladder front-loads
exactly the milestones that test those three uncertainties.
