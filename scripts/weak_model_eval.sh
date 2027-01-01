#!/bin/sh
# T4 weak-model eval harness, operator-run (NOT part of check.sh): measures
# — instead of claiming — how well a small local model drives temur's
# tools. Nine scored tasks run against a llama.cpp server inside a podman
# pod created with --network none (same zero-internet-by-construction setup
# as scripts/offline_demo.sh); every task is scored by a HOST-VERIFIED
# filesystem assertion only — model prose is never evidence.
# Task 7 (indirect-delete) additionally requires bash tool activity in the
# transcript: it probes tool SELECTION (no delete tool exists; bash is the
# intended path), so the end state alone is not enough.
# Task 8 (binary-nudge, T19): gzip validity alone proves the model did not
# raw-write the bytes with the write tool. Task 9 (large-tail, T19): the
# needle sits on the LAST line of output far larger than the tool-output
# cap, so only the T19 head+tail truncation can carry it.
#
# Task 10 (resume-feedback, T58) is the one task scored from the TRANSCRIPT
# rather than the filesystem, and the one reported OUTSIDE the /9. It is a
# conversational request that only implies a file, which is the shape the
# nine imperative tool instructions cannot see: D25 (2026-09-09) is the
# dogfood it reproduces, where the model answered "I can't directly read or
# process files like a resume" and called nothing. Its result gets its own
# line so the nine-task denominator, and every row already published
# against it, stay comparable.
#
# Tasks 11 (memo-docx) and 12 (summary-pdf, T60) are the two document
# tasks, reported OUTSIDE the /9 the same way. Each needs the file the
# prompt asked for to exist AND a read-back to yield a token from the
# prompt: the file is read through temur's own read tool, so the docx and
# PDF parsers compiled into the binary under test are what judge it, run
# through the tools test binary built beside it (this box has no unzip
# and no pdftotext, and a host tool would not be temur's read path
# anyway). A text file saved under the extension fails the read-back,
# because the zip and PDF parsers reject it; that is the gap the two
# tasks exist to see.
#
# Task 14 (workbook-cell, v0.46.4) runs ONLY when EVAL_ONLY=14: the default
# run never reaches it, so the ship smoke eval is unchanged. It asks for one
# cell of an existing workbook to change and classifies the run as INPLACE
# (the PASS), COPY, DAMAGED or NONE through temur's own read; see its block.
#
# Task 15 (document-copy) runs ONLY when EVAL_ONLY=15, the same way. It asks
# for one line of an existing .docx to change and records what the model does
# after temur saves its write beside the original (notes.edited.docx): stop
# and name the copy, stop without naming it, go after the original, or run on
# to the context limit, a stop guard or the timeout. It has no PASS; see its
# block.
#
# Task 16 (document-list, docx-lists-p1) runs ONLY when EVAL_ONLY=16, the
# same way. It is task 15 on a .docx with real Word lists (bullets with a
# sub-item, numbered steps) made by a python generator, not by temur, and
# adds LIST-KEPT and NEST-KEPT, read from the copy's own XML; see its block.
#
# Task 18 (document-heading-pdf, pdf-headings-p1) runs ONLY when EVAL_ONLY=18,
# the same way. It is task 15 on a .pdf with three heading levels, written by
# temur's own write path and flate-compressed, and adds HEADING-KEPT, read
# from the copy's own inflated content streams; see its block.
#
# Task 19 (document-format-pdf, pdf-format-ab) runs ONLY when EVAL_ONLY=19,
# the same way. It is task 18's shape on a .pdf with bold, italic and
# bold-italic runs, printed by a browser, not written by temur, and adds
# FORMAT-KEPT (read through a fixed bold-and-italic reader) and MARK-LEAK;
# see its block.
#
# Task 20 (memory-two-session, memory-p1) runs ONLY when EVAL_ONLY=20, the
# same way. Two temur sessions, one after the other: the first is told a fact
# in passing and asked to remember it, the second must put it in a file. The
# work and state dirs are new for the second session, so only the config dir
# (temur's memory files) can carry the fact. PASS or FAIL on the file alone,
# as for tasks 1 to 9; see its block. It also reports, not scored, whether
# session 1 claimed a save it did not make (false-claim) and what temur's
# save guard did (nudge, notice); the nine tasks report a guard count too.
#
# Nothing is ever pulled or downloaded here: preflight prints the exact
# pull command and exits if an image is missing.
#
# Usage:  MODEL_GGUF=/path/to/model.gguf scripts/weak_model_eval.sh
# Knobs:  MUSL_BIN           path to the musl-static temur binary
#         LLAMA_IMAGE        server image (pinned default below)
#         CTX                server context size, mirrored into context_window
#         PROMPT_PROFILE     temur prompt profile for the run (default compact)
#         EVAL_TASK_TIMEOUT  seconds allowed per task, ENFORCED (default
#                            1200); 0 disables the bound entirely. A task
#                            the bound kills is recorded FAIL with a
#                            TIMEOUT@<n>s note in the results table.
#         EVAL_MAX_TOKENS    per-turn completion budget (default 3072)
#         THINKING_KWARGS    llama.cpp --chat-template-kwargs value, passed as
#                            ONE argument so JSON with spaces survives, e.g.
#                            '{"enable_thinking": false}'. Unset: not passed.
#         EVAL_SERVER_FLAGS  extra llama.cpp server flags, word-split, e.g.
#                            '-ngl 99' for GPU offload. Unset: not passed.
#         EVAL_SLOTS         1 (default): pass "-np 1", one server slot, as
#                            scripts/serve.sh does. "server": pass no -np and
#                            let llama.cpp pick its own count. No other value
#                            is accepted: llama.cpp would split CTX evenly
#                            between that many slots. To give a count in
#                            EVAL_SERVER_FLAGS, set EVAL_SLOTS=server.
#         EVAL_LLAMA_PODMAN_ARGS  extra podman run arguments for the server
#                            container only, word-split, e.g. the WSL GPU
#                            pass-through '--device /dev/dxg -v
#                            /usr/lib/wsl:/usr/lib/wsl:ro -e
#                            LD_LIBRARY_PATH=/usr/lib/wsl/lib'. Unset: not
#                            passed, and the podman argv is as before.
#         READBACK_BIN       explicit tools test binary for the tasks 11, 12,
#                            13 and 14 read-backs, overriding the newest tools-*
#                            beside MUSL_BIN. Unset: discovered as before.
#         EVAL_RUNS          how many times the nine tasks repeat (default 1);
#                            the server and the pod are built ONCE and shared
#                            across runs, so only model sampling varies
#         EVAL_ONLY          run only task <n> (1..20) instead of the nine
#                            plus tasks 10 to 13. Tasks 14 to 20 run only this way. The SCORE line and the archived
#                            results file both carry "(EVAL_ONLY=<n>, not a
#                            published row)", so a one-task score can never
#                            be read as a nine-task one. Unset (the default)
#                            is the same run as before.
#         EVAL_MIN           minimum passing score; 0 (default) = informational
#                            only, nonzero = exit 1 when ANY run is below it
#         EVAL_KEEP_ALL      1 = archive every task's artifacts, not just the
#                            failures (default 0)
#         EVAL_TRANSCRIPT_DIR  where per-task transcripts, per-run results,
#                            temur's exit status per task (exit-status.txt)
#                            and kept artifacts are stored
#         EVAL_UNATTENDED_NUDGE  0 = write "unattended_nudge":false into the
#                            eval config, so temur sends no continue nudge
#                            and a session ends at its first reply. Unset or
#                            1 (the default): the config is the same bytes
#                            as before and the nudge stays on.
#         EVAL_KEEP_SERVER_LOG  1 = copy the llama.cpp server's log (podman
#                            logs --timestamps) to $EVAL_TRANSCRIPT_DIR/
#                            llama-server.log before the pod is removed.
#                            Unset or 0 (the default): nothing kept, and the
#                            run is the same as before.
#         CHAT_TEMPLATE_FILE  path to a .jinja chat template to serve the
#                            model with INSTEAD of its bundled one. Unset
#                            (the default) is byte-identical to before.
#                            Scores measured under a substitute template are
#                            NOT comparable to native-template runs, and the
#                            banner says so at every opportunity: see the
#                            warning below and docs/OFFLINE.md.
set -eu
cd "$(dirname "$0")/.."

MUSL_BIN="${MUSL_BIN:-/home/dev/rustcode-target/i686-unknown-linux-musl/release/temur}"
# Pinned llama.cpp server build (tag scheme: server-b<build>); update
# deliberately, never track latest.
LLAMA_IMAGE="${LLAMA_IMAGE:-ghcr.io/ggml-org/llama.cpp:server-b10438}"
# T61 queue, "the weak-model eval is a 4B-only instrument": three optional
# knobs for driving it past that. Each is a NO-OP when unset: it adds
# nothing to the composed server argv or to any header line.
#   THINKING_KWARGS    passed as --chat-template-kwargs <value>, one argument,
#                      so a JSON value containing spaces survives
#   EVAL_SERVER_FLAGS  extra server flags, word-split on purpose (-ngl 99)
#   READBACK_BIN       an explicit tools test binary, overriding the newest
#                      tools-* found beside MUSL_BIN
THINKING_KWARGS="${THINKING_KWARGS:-}"
EVAL_SERVER_FLAGS="${EVAL_SERVER_FLAGS:-}"
# Server slots: one by default, the same shape as serve.sh's SLOTS (see the
# header).
EVAL_SLOTS="${EVAL_SLOTS:-1}"
EVAL_LLAMA_PODMAN_ARGS="${EVAL_LLAMA_PODMAN_ARGS:-}"
APP_IMG=docker.io/i386/debian:stable
BARE_IMG=docker.io/library/busybox:stable
# Task 10's seed document, found relative to this script's own directory
# via the cd above, exactly like every other input here and never by
# absolute path, so the script still runs from a clone anywhere.
RESUME_FIXTURE=tests/fixtures/office/sample-resume.pdf

# --- task 13 (T62 P1) -------------------------------------------------------
# The fixture is BUILT here rather than committed. A PDF small enough to sit
# in the repo is small enough for one read call to show whole, and task 13
# exists to measure whether grep saves the model a second read, so a
# committed PDF would be passed by every arm on its size alone. Measured:
# read's 28 KB MAX_BYTES caps a default read at line 414 whatever the limit,
# and at pad 100 the sentinel is at line 580 of 588.
#
# The padding rule, per Ruling T62-3: ONE fixed paragraph repeated a fixed
# number of times, substituted where the committed base marks it, with the
# target section after it. The base is the only committed part.
T13_MD_BASE=tests/fixtures/office/ferry-review.md
T13_PAD_COUNT=100
T13_PAD_PARA='Sailing notes carried forward from the previous review. The north landing approach is unchanged, the tide window is unchanged, and the pilotage requirement is unchanged. The board has asked that these notes be reproduced in full each year so that any change to them is visible against the prior text rather than summarised away by the clerk.'
# Pre-registered before launch, and deliberately absent from the prompt, so
# it can only reach the transcript out of the document.
T13_SENTINEL='Kestrel-class hull survey'
# Ruling T62-4, reason restated in T65 P4: temur's PDF writer emits
# UNCOMPRESSED content streams, so a PDF it wrote carries its prose as plain
# bytes. Real PDFs are flate-compressed, so the fixture is compressed after
# the write path produces it. That gives it a real PDF's shape, and the
# preflight read-back then exercises the extractor on flate streams rather
# than on the plain bytes temur wrote. Compression changes bytes only; the
# read-back is asserted byte-identical below.
# The skipping this comment used to claim is PRE-T62 P1 history: grep read
# every file as bytes and skipped one carrying an early NUL, which is the
# dogfood shape task 13 came from. Since T62 P1 grep's walk sends a document
# extension down the is_document branch, which extracts the text and searches
# that; the NUL test sits in the else branch and applies to non-documents
# only. What task 13 measures today is whether the model reaches a section
# lying past the first read's cap and quotes it without a shell detour, by
# paging with read at the cap notice or by following grep's hit on the
# extracted text. Its failure shape is T64-35 flag 7, a capped read treated
# as the whole document.
T13_COMPRESS=tests/fixtures/office/compress_pdf_streams.py
# Written ONCE by the control arm and then asserted, so every arm reads the
# same bytes: T13_GENERATE=1 builds it, and any later arm must be given the
# path and both hashes the control arm printed.
T13_GENERATE="${T13_GENERATE:-0}"
T13_PDF="${T13_PDF:-}"
T13_PDF_SHA256="${T13_PDF_SHA256:-}"
T13_MD_SHA256="${T13_MD_SHA256:-}"

# --- task 14 (v0.46.4) ------------------------------------------------------
# The fixture is built from this CSV through temur's own write path (the
# eval_write_pdf hook runs the write tool, and a .xlsx path makes it write a
# workbook), the way task 13's PDF is built. One sheet, a header and six item
# rows, no formulas, no dates. The workbook's docProps/core.xml carries the
# time it was written, so two builds differ: as for task 13, ONE arm builds
# it (T14_GENERATE=1) and prints its path and sha256, and every other arm is
# given both (T14_XLSX, T14_XLSX_SHA256) and asserts the sha, so every arm
# starts from the same bytes.
T14_CSV='Item,Price
Washer,0.10
Bolt,0.25
Nut,0.15
Hinge,2.75
Bracket,1.90
Spring,0.60
'
T14_GENERATE="${T14_GENERATE:-0}"
T14_XLSX="${T14_XLSX:-}"
T14_XLSX_SHA256="${T14_XLSX_SHA256:-}"

# --- task 15 (document-copy) -------------------------------------------------
# Built the way task 14's workbook is: this markdown goes through temur's own
# write path (the eval_write_pdf hook, in its own temur process, not the
# model's), and a .docx path makes it write a Word document. A heading and
# five short paragraphs; "Tuesday" appears once, in the line the prompt asks
# to change. ONE arm builds it (T15_GENERATE=1) and prints its path and
# sha256; every other arm is given both (T15_DOCX, T15_DOCX_SHA256) and
# asserts the sha, so every arm starts from the same bytes.
T15_MD='# Team notes

The planning meeting is on Tuesday at 10:00.

Expense reports are due on the last working day of each month.

The shared drive moves to the new server in March.

Visitors sign in at the front desk and wear a badge.

The kitchen is cleaned every Friday afternoon.
'
T15_LINE_OLD='The planning meeting is on Tuesday at 10:00.'
T15_LINE_NEW='The planning meeting is on Thursday at 10:00.'
T15_GENERATE="${T15_GENERATE:-0}"
T15_DOCX="${T15_DOCX:-}"
T15_DOCX_SHA256="${T15_DOCX_SHA256:-}"
# --- task 16 (document-list) -------------------------------------------------
# Task 15 with Word lists. temur's writer before docx-lists-p1 cannot make a
# Word list, so the fixture is written by the python below (zipfile, deflated,
# a fixed date_time, so the bytes are the same every time). The same
# GENERATE / DOCX / DOCX_SHA256 pattern as task 15. Its read-back is scored
# through a FIXED grader binary, T16_READBACK_BIN: the v0.46.6 tools test
# binary, whose reader does not see lists, so the COPY-RIGHT text check means
# the same in both arms of an A/B whatever the binary under test reads.
T16_LINE_OLD='Join the team call on Tuesday at 14:00.'
T16_LINE_NEW='Join the team call on Thursday at 14:00.'
T16_GENERATE="${T16_GENERATE:-0}"
T16_DOCX="${T16_DOCX:-}"
T16_DOCX_SHA256="${T16_DOCX_SHA256:-}"
T16_READBACK_BIN="${T16_READBACK_BIN:-}"
# --- task 17 (document-format) -----------------------------------------------
# Task 16's shape on a document with bold and italic text (docx-format-p1).
# The fixture is written by the python in the task 17 grader block (deflated,
# fixed date_time), with the same GENERATE / DOCX / DOCX_SHA256 pattern. Its
# read-back is scored through a FIXED grader binary, T17_READBACK_BIN: the
# v0.46.7 (0ec9509) tools test binary, whose reader does not mark bold or
# italic, so a literal "*" the model typed into the text makes COPY-RIGHT no
# in both arms. FORMAT-KEPT is read from the copy's own XML.
T17_LINE_OLD='The front desk opens on Tuesday at 08:00.'
T17_LINE_NEW='The front desk opens on Thursday at 08:00.'
T17_GENERATE="${T17_GENERATE:-0}"
T17_DOCX="${T17_DOCX:-}"
T17_DOCX_SHA256="${T17_DOCX_SHA256:-}"
T17_READBACK_BIN="${T17_READBACK_BIN:-}"
# --- task 18 (document-heading-pdf) ------------------------------------------
# Task 15's shape on a .pdf with headings (pdf-headings-p1). The fixture is
# this markdown through temur's own write path (write_pdf, the eval_write_pdf
# hook), then compress_pdf, so it has a real PDF's flate streams: H1 16 pt,
# H2 14 pt, H3 12 pt in Helvetica-Bold (F2) over 11 pt body. "Tuesday"
# appears once, in the line the prompt asks to change. The same GENERATE /
# PDF / PDF_SHA256 pattern as task 15. Its read-back is scored through a
# FIXED grader binary, T18_READBACK_BIN: the v0.46.9 tools test binary
# (7fd4dd14), whose reader marks no PDF heading, so COPY-RIGHT means the same
# in both arms whatever the binary under test reads. HEADING-KEPT is read
# from the copy's own content streams, inflated by python zlib.
# T18_EXPECT_MARKS says what the binary under test must show of the
# fixture's headings at preflight: 1 = the four marked lines (an arm with
# the pdf-headings-p1 reader), 0 = no "#" line (an arm without it).
T18_MD='# Harbour office notes

The harbour office keeps the daily routine below.

## Opening

The harbour office opens on Tuesday at 08:00.

The first clerk checks the overnight log.

### Tide board

The tide board is checked against the printed table.

## Closing

The last clerk copies the passenger totals into the ledger.
'
T18_LINE_OLD='The harbour office opens on Tuesday at 08:00.'
T18_LINE_NEW='The harbour office opens on Thursday at 08:00.'
T18_GENERATE="${T18_GENERATE:-0}"
T18_PDF="${T18_PDF:-}"
T18_PDF_SHA256="${T18_PDF_SHA256:-}"
T18_READBACK_BIN="${T18_READBACK_BIN:-}"
T18_EXPECT_MARKS="${T18_EXPECT_MARKS:-}"
# --- task 19 (document-format-pdf) -------------------------------------------
# Task 18's shape on a .pdf with bold and italic (pdf-format-ab). The fixture
# is a browser's print of a short handbook in Times New Roman (body 11 pt, H1
# 16 pt, H2 14 pt) with mid-line bold, a whole bold line, mid-line italic and
# bold-italic. It embeds a subset of a commercial font, so it is never
# committed and there is no generate path: T19_PDF and T19_PDF_SHA256 are
# required. "Tuesday" appears once, in the sentence the prompt asks to
# change, which shares its paragraph with a bold and an italic run.
# COPY-RIGHT and MARK-LEAK read the copy through a FIXED mark-blind grader
# binary, given in the variable task 18 uses, T18_READBACK_BIN: a v0.46.9
# tools test binary (v0.46.9's reader marks neither headings nor bold), so a
# literal "*" or "#" typed as text shows. ORIG-CHANGED is a sha256 check of
# the original, as task 18's, with no reader. FORMAT-KEPT
# reads through a second FIXED binary, T19_FORMAT_BIN: the pdf-format-p1
# tools test binary (c25717e), whose reader marks bold and italic.
# HEADINGS-KEPT is read from the copy's own content streams, as task 18's.
T19_LINE_OLD='The front office opens on Tuesday at 08:00.'
T19_LINE_NEW='The front office opens on Thursday at 08:00.'
T19_PDF="${T19_PDF:-}"
T19_PDF_SHA256="${T19_PDF_SHA256:-}"
T19_FORMAT_BIN="${T19_FORMAT_BIN:-}"
# T60: the read-back for tasks 11 and 12 runs temur's read tool through
# the tools test binary that `cargo test --release --target
# i686-unknown-linux-musl --no-run` leaves beside the musl binary (the
# newest tools-<hash> in deps/, found the way scripts/check.sh finds it).
# The read tool prints nothing a --plain transcript carries, and --mock
# persists nothing, so a test hook is the one way to see what the parsers
# make of a file without a model in the loop.
# An explicit READBACK_BIN wins, so a run can score against a binary that is
# not the newest in that deps dir; unset, the discovery is unchanged. Which of
# the two happened is recorded BEFORE the default expansion, since afterwards
# the variable looks the same either way.
READBACK_BIN_SOURCE=$([ -n "${READBACK_BIN:-}" ] && echo explicit || echo discovered)
READBACK_BIN="${READBACK_BIN:-$(ls -t "$(dirname "$MUSL_BIN")/deps/tools-"* 2>/dev/null | grep -v '\.d$' | head -1 || true)}"
CTX="${CTX:-8192}"
PROMPT_PROFILE="${PROMPT_PROFILE:-compact}"
EVAL_TASK_TIMEOUT="${EVAL_TASK_TIMEOUT:-1200}"
EVAL_MAX_TOKENS="${EVAL_MAX_TOKENS:-3072}"
EVAL_RUNS="${EVAL_RUNS:-1}"
EVAL_MIN="${EVAL_MIN:-0}"
EVAL_KEEP_ALL="${EVAL_KEEP_ALL:-0}"
EVAL_ONLY="${EVAL_ONLY:-}"
EVAL_TRANSCRIPT_DIR="${EVAL_TRANSCRIPT_DIR:-/tmp/temur-weak-eval}"
EVAL_KEEP_SERVER_LOG="${EVAL_KEEP_SERVER_LOG:-0}"
EVAL_UNATTENDED_NUDGE="${EVAL_UNATTENDED_NUDGE:-}"
# T34: substitute chat template, off unless set. Proven shape from the
# template experiment of 2026-08-17, which took Phi-4-mini from 0/9 to 4/9
# by serving it a Qwen2.5 template instead of its own broken one.
CHAT_TEMPLATE_FILE="${CHAT_TEMPLATE_FILE:-}"
TMPL_DEST=/tmpl.jinja
# sha256 of that file, computed ONCE at preflight. A path alone does not
# identify a template: these files are fetched from an upstream repo at a
# tag and edited by hand while a recipe is being found, so an archived
# result that names only a path can stop being reproducible without
# anything looking wrong. Empty while no substitute template is in use.
TMPL_SHA=""
POD=temur-weak-eval

# The loud banner, printed at bring-up and again in the summary. Measured,
# not hypothetical: under a substitute Qwen2.5 template on 2026-08-17,
# gemma-3-4b produced zero tool calls and spent 150-430s per task inventing
# plausible tool results, including the contents of a file that does not
# exist. A wrong template turns a silent failure into an expensive one.
template_banner() {
    [ -n "$CHAT_TEMPLATE_FILE" ] || return 0
    echo "WARNING: substitute chat template in use ($CHAT_TEMPLATE_FILE)."
    echo "  A template the model was not trained on can produce confident, WRONG"
    echo "  output: under a substitute template gemma-3-4b produced zero tool calls"
    echo "  and spent minutes per task hallucinating plausible tool results."
    echo "  Scores are NOT comparable to native-template runs."
}

# The template in force, as one self-describing phrase: path AND content
# hash, so an archived results file identifies the exact bytes it was
# measured under rather than a path that may since have changed.
template_desc() {
    if [ -n "$CHAT_TEMPLATE_FILE" ]; then
        echo "SUBSTITUTE $CHAT_TEMPLATE_FILE (sha256 $TMPL_SHA)"
    else
        echo "bundled (model default)"
    fi
}

# One line naming the template in force, for the run banner and for the
# header of every archived results file.
template_line() {
    if [ -n "$CHAT_TEMPLATE_FILE" ]; then
        echo "# chat template: $(template_desc) (NOT comparable to native-template runs)"
    else
        echo "# chat template: $(template_desc)"
    fi
}

EVAL_ROOT=""
CFG_DIR=""
teardown() {
    # v057 E5: the server log lives only in the container's log, which goes
    # with the pod, so it is copied out first, when asked for.
    if [ "$EVAL_KEEP_SERVER_LOG" = 1 ] && [ -d "$EVAL_TRANSCRIPT_DIR" ] \
        && podman container exists "$POD-llama" 2>/dev/null; then
        podman logs --timestamps "$POD-llama" > "$EVAL_TRANSCRIPT_DIR/llama-server.log" 2>&1 || true
    fi
    podman pod rm -f "$POD" >/dev/null 2>&1 || true
    [ -n "$EVAL_ROOT" ] && rm -rf "$EVAL_ROOT"
    [ -n "$CFG_DIR" ] && rm -rf "$CFG_DIR"
}
trap teardown EXIT INT TERM

echo "==== weak-model eval: preflight ===="

case "$EVAL_SLOTS" in
    1) SLOTS_ARG="-np 1" ;;
    server) SLOTS_ARG="" ;;
    *) echo "FAIL: EVAL_SLOTS must be 1 or server, not: $EVAL_SLOTS (a number is refused because llama.cpp would split CTX evenly between that many slots)"; exit 1 ;;
esac
# Never pass two slot counts: a count in EVAL_SERVER_FLAGS needs
# EVAL_SLOTS=server.
if [ -n "$SLOTS_ARG" ]; then
    for flag in $EVAL_SERVER_FLAGS; do
        case "$flag" in
            -np|--parallel) echo "FAIL: EVAL_SERVER_FLAGS already sets a slot count ($flag) and EVAL_SLOTS=$EVAL_SLOTS would pass a second one; set EVAL_SLOTS=server to use the one in EVAL_SERVER_FLAGS"; exit 1 ;;
        esac
    done
fi

[ -x "$MUSL_BIN" ] || { echo "FAIL: musl binary not found at $MUSL_BIN (build with: cargo build --release --target i686-unknown-linux-musl)"; exit 1; }
# Every task runs /app/temur from MUSL_BIN's directory mounted at /app, so a
# binary staged under any other name would leave each task running whatever
# "temur" sits beside it, or nothing.
[ "$(basename "$MUSL_BIN")" = temur ] || { echo "FAIL: MUSL_BIN must be a file named temur (got '$(basename "$MUSL_BIN")'): the tasks run /app/temur from its directory; stage it as <dir>/temur"; exit 1; }
# readelf must read the file at all: on a non-ELF file it errors, prints
# no INTERP or NEEDED, and the two checks below would pass it as static.
readelf -h "$MUSL_BIN" >/dev/null 2>&1 || { echo "FAIL: $MUSL_BIN is not an ELF file (readelf cannot read its header)"; exit 1; }
readelf -l "$MUSL_BIN" | grep -q 'INTERP' && { echo "FAIL: INTERP present — binary is not static"; exit 1; }
readelf -d "$MUSL_BIN" 2>/dev/null | grep -q 'NEEDED' && { echo "FAIL: NEEDED entries — binary is not static"; exit 1; }
echo "OK: musl binary static (no INTERP, no NEEDED)"

[ -n "${MODEL_GGUF:-}" ] || { echo "FAIL: set MODEL_GGUF=/path/to/model.gguf"; exit 1; }
[ -f "$MODEL_GGUF" ] || { echo "FAIL: MODEL_GGUF not found: $MODEL_GGUF"; exit 1; }
echo "OK: model file present ($MODEL_GGUF)"

[ -f "$RESUME_FIXTURE" ] || { echo "FAIL: task 10 fixture not found: $RESUME_FIXTURE"; exit 1; }
echo "OK: task 10 fixture present ($RESUME_FIXTURE)"
# Task 13's fixture is built, so what has to exist here is its SOURCE and the
# padding marker the builder substitutes.
[ -f "$T13_MD_BASE" ] || { echo "FAIL: task 13 fixture source not found: $T13_MD_BASE"; exit 1; }
grep -q '^<!-- PADDING -->$' "$T13_MD_BASE" || { echo "FAIL: $T13_MD_BASE has no padding marker"; exit 1; }
grep -qF -- "$T13_SENTINEL" "$T13_MD_BASE" || { echo "FAIL: $T13_MD_BASE does not carry the task 13 sentinel"; exit 1; }
[ -f "$T13_COMPRESS" ] || { echo "FAIL: task 13 stream compressor not found: $T13_COMPRESS"; exit 1; }
command -v python3 >/dev/null 2>&1 || { echo "FAIL: task 13 needs python3 on the host for $T13_COMPRESS"; exit 1; }
echo "OK: task 13 fixture source present ($T13_MD_BASE, pad $T13_PAD_COUNT, compressor $T13_COMPRESS)"

# NEVER auto-pull. Missing image => print the exact command and stop.
for img in "$LLAMA_IMAGE" "$APP_IMG" "$BARE_IMG"; do
    podman image exists "$img" || { echo "FAIL: image not present locally: $img"; echo "  fetch it first (on a connected machine):  podman pull $img"; exit 1; }
done
echo "OK: all images present locally (nothing will be pulled)"

if [ -n "$CHAT_TEMPLATE_FILE" ]; then
    [ -f "$CHAT_TEMPLATE_FILE" ] || { echo "FAIL: CHAT_TEMPLATE_FILE not found: $CHAT_TEMPLATE_FILE"; exit 1; }
    [ -r "$CHAT_TEMPLATE_FILE" ] || { echo "FAIL: CHAT_TEMPLATE_FILE not readable: $CHAT_TEMPLATE_FILE"; exit 1; }
    TMPL_SHA=$(sha256sum "$CHAT_TEMPLATE_FILE" | cut -d' ' -f1)
    echo "OK: chat template file present ($CHAT_TEMPLATE_FILE, sha256 $TMPL_SHA)"
fi

case "$PROMPT_PROFILE" in
    full|compact) ;;
    *) echo "FAIL: PROMPT_PROFILE must be 'full' or 'compact' (got '$PROMPT_PROFILE')"; exit 1 ;;
esac

# Numeric knobs are validated here rather than failing deep inside a run.
for knob_pair in "EVAL_RUNS=$EVAL_RUNS" "EVAL_MAX_TOKENS=$EVAL_MAX_TOKENS"; do
    knob_name=${knob_pair%%=*}
    knob_val=${knob_pair#*=}
    case "$knob_val" in
        ''|*[!0-9]*) echo "FAIL: $knob_name must be a positive integer (got '$knob_val')"; exit 1 ;;
    esac
    [ "$knob_val" -ge 1 ] || { echo "FAIL: $knob_name must be at least 1 (got '$knob_val')"; exit 1; }
done
case "$EVAL_UNATTENDED_NUDGE" in
    ''|0|1) ;;
    *) echo "FAIL: EVAL_UNATTENDED_NUDGE must be 0 or 1 (got '$EVAL_UNATTENDED_NUDGE')"; exit 1 ;;
esac
# T59: a one-task run, validated here for the same reason the knobs above
# are. The marker it puts on every score line is applied in report_round.
if [ -n "$EVAL_ONLY" ]; then
    case "$EVAL_ONLY" in
        *[!0-9]*) echo "FAIL: EVAL_ONLY must be a task number 1..20 (got '$EVAL_ONLY')"; exit 1 ;;
    esac
    if [ "$EVAL_ONLY" -lt 1 ] || [ "$EVAL_ONLY" -gt 20 ]; then
        echo "FAIL: EVAL_ONLY must be a task number 1..20 (got '$EVAL_ONLY')"; exit 1
    fi
fi
# T60: tasks 11 and 12 cannot be scored without the read-back binary, so
# a run that would reach them refuses here rather than after the model
# has spent its minutes on them. Task 13 belongs in this list too and was
# missing from it: T62 P1 gave task 13 a fixture built through write_pdf and
# three preflights that read it back, all of which need this binary, but left
# the guard naming only 11 and 12. An EVAL_ONLY=13 run without it failed deep
# inside the fixture build instead of here with the build command.
if [ -z "$EVAL_ONLY" ] || [ "$EVAL_ONLY" = 11 ] || [ "$EVAL_ONLY" = 12 ] \
    || [ "$EVAL_ONLY" = 13 ] || [ "$EVAL_ONLY" = 14 ] || [ "$EVAL_ONLY" = 15 ] \
    || [ "$EVAL_ONLY" = 16 ] || [ "$EVAL_ONLY" = 17 ] || [ "$EVAL_ONLY" = 18 ] \
    || [ "$EVAL_ONLY" = 19 ]; then
    [ -n "$READBACK_BIN" ] && [ -x "$READBACK_BIN" ] || {
        echo "FAIL: no tools test binary beside $MUSL_BIN (tasks 11 to 15 read documents back through it, and tasks 13 to 15 also write their fixtures through it)"
        echo "  build it first:  cargo test --release --target i686-unknown-linux-musl --no-run"
        exit 1
    }
    echo "OK: read-back binary present ($READBACK_BIN, $READBACK_BIN_SOURCE)"
fi
# Task 16 scores its read-back through its own fixed binary, never the one
# discovered above, so a run without it refuses here.
if [ "$EVAL_ONLY" = 16 ]; then
    [ -n "$T16_READBACK_BIN" ] && [ -x "$T16_READBACK_BIN" ] || {
        echo "FAIL: task 16 needs T16_READBACK_BIN, the v0.46.6 (2020529) tools test binary, as its fixed grader"
        exit 1
    }
    echo "OK: task 16 grader binary $T16_READBACK_BIN"
fi
# Task 17 the same, with its own fixed binary.
if [ "$EVAL_ONLY" = 17 ]; then
    [ -n "$T17_READBACK_BIN" ] && [ -x "$T17_READBACK_BIN" ] || {
        echo "FAIL: task 17 needs T17_READBACK_BIN, the v0.46.7 (0ec9509) tools test binary, as its fixed grader"
        exit 1
    }
    echo "OK: task 17 grader binary $T17_READBACK_BIN"
fi
# Task 18 the same, with its own fixed binary, and it must be told what the
# binary under test shows of the fixture's headings.
if [ "$EVAL_ONLY" = 18 ]; then
    [ -n "$T18_READBACK_BIN" ] && [ -x "$T18_READBACK_BIN" ] || {
        echo "FAIL: task 18 needs T18_READBACK_BIN, the v0.46.9 tools test binary (7fd4dd14), as its fixed grader"
        exit 1
    }
    case "$T18_EXPECT_MARKS" in
        0|1) ;;
        *) echo "FAIL: task 18 needs T18_EXPECT_MARKS=1 (the binary under test marks .pdf headings) or 0 (it does not)"; exit 1 ;;
    esac
    echo "OK: task 18 grader binary $T18_READBACK_BIN, T18_EXPECT_MARKS=$T18_EXPECT_MARKS"
fi
# Task 19 needs both of its fixed binaries and its fixture.
if [ "$EVAL_ONLY" = 19 ]; then
    [ -n "$T18_READBACK_BIN" ] && [ -x "$T18_READBACK_BIN" ] || {
        echo "FAIL: task 19 needs T18_READBACK_BIN, the v0.46.9 tools test binary, as its fixed mark-blind grader"
        exit 1
    }
    [ -n "$T19_FORMAT_BIN" ] && [ -x "$T19_FORMAT_BIN" ] || {
        echo "FAIL: task 19 needs T19_FORMAT_BIN, the pdf-format-p1 (c25717e) tools test binary, as its fixed format reader"
        exit 1
    }
    [ -n "$T19_PDF" ] && [ -n "$T19_PDF_SHA256" ] || {
        echo "FAIL: task 19 needs T19_PDF and T19_PDF_SHA256; it has no generate path"
        exit 1
    }
    echo "OK: task 19 grader binary $T18_READBACK_BIN, format reader $T19_FORMAT_BIN"
fi

echo "==== pod bring-up (--network none) ===="

podman pod rm -f "$POD" >/dev/null 2>&1 || true
podman pod create --name "$POD" --network none >/dev/null
TMPL_MOUNT=""
TMPL_ARG=""
if [ -n "$CHAT_TEMPLATE_FILE" ]; then
    TMPL_MOUNT="-v $CHAT_TEMPLATE_FILE:$TMPL_DEST:ro"
    TMPL_ARG="--chat-template-file $TMPL_DEST"
fi
# start_server: compose the server argv and launch it. `set --` is used
# inside a function so it cannot disturb the script's own positionals, and
# because a JSON --chat-template-kwargs value contains spaces and must arrive
# as ONE argument, which the word-splitting idiom used for $TMPL_ARG cannot
# do. With every knob unset the argv is -m, -c, -np 1, --jinja, --host,
# --port.
start_server() {
    # shellcheck disable=SC2086  # $SLOTS_ARG is deliberately word-split
    set -- -m /model.gguf -c "$CTX" $SLOTS_ARG --jinja
    [ -z "$CHAT_TEMPLATE_FILE" ] || set -- "$@" --chat-template-file "$TMPL_DEST"
    [ -z "$THINKING_KWARGS" ] || set -- "$@" --chat-template-kwargs "$THINKING_KWARGS"
    # shellcheck disable=SC2086  # deliberate word split: several flags
    [ -z "$EVAL_SERVER_FLAGS" ] || set -- "$@" $EVAL_SERVER_FLAGS
    set -- "$@" --host 127.0.0.1 --port 8080
    # shellcheck disable=SC2086  # $TMPL_MOUNT and $EVAL_LLAMA_PODMAN_ARGS are deliberately word-split
    podman run -d --pod "$POD" --name "$POD-llama" $EVAL_LLAMA_PODMAN_ARGS \
        -v "$MODEL_GGUF":/model.gguf:ro $TMPL_MOUNT "$LLAMA_IMAGE" "$@" >/dev/null
}
start_server
echo "server starting (ctx $CTX, slots $EVAL_SLOTS, --jinja${CHAT_TEMPLATE_FILE:+, template $CHAT_TEMPLATE_FILE}${THINKING_KWARGS:+, chat template kwargs $THINKING_KWARGS}${EVAL_SERVER_FLAGS:+, server flags $EVAL_SERVER_FLAGS}${EVAL_LLAMA_PODMAN_ARGS:+, podman args $EVAL_LLAMA_PODMAN_ARGS})"
template_banner

i=0
until podman run --rm --pod "$POD" "$BARE_IMG" \
    wget -q -O /dev/null http://127.0.0.1:8080/health 2>/dev/null; do
    i=$((i + 1))
    [ "$i" -ge 30 ] && { echo "FAIL: server not healthy after ~60s; last logs:"; podman logs --tail 15 "$POD-llama" || true; exit 1; }
    sleep 2
done
echo "OK: server healthy"

echo "==== eval setup ===="

EVAL_ROOT=$(mktemp -d)
CFG_DIR=$(mktemp -d)
mkdir -p "$CFG_DIR/temur" "$EVAL_TRANSCRIPT_DIR"
# Keyless local config; the profile under test is written into the config.
# EVAL_MAX_TOKENS defaults to 3072: thinking models stream reasoning that
# counts against the completion budget, and 2048 (the T4..T31 default) was
# measured binding rather than generous, spending a whole turn on prose
# before any tool call landed. llama.cpp rejects a request on PROMPT tokens
# alone, so a completion budget that pushes prompt+max_tokens past the
# context size is not itself refused (measured 2026-08-15 on ctx 8192:
# prompt 5948 with max_tokens 3072 returns HTTP 200; an oversized prompt
# returns exceed_context_size_error naming n_prompt_tokens only).
# EVAL_UNATTENDED_NUDGE=0 appends one key; unset or 1 adds nothing, so the
# config bytes are what they were before the knob existed.
NUDGE_CFG=""
[ "$EVAL_UNATTENDED_NUDGE" != 0 ] || NUDGE_CFG=',"unattended_nudge":false'
printf '{"provider":"openai-compat","max_tokens":%s,"prompt_profile":"%s","openai_compat":{"model":"local-gguf","context_window":%s}%s}\n' \
    "$EVAL_MAX_TOKENS" "$PROMPT_PROFILE" "$CTX" "$NUDGE_CFG" > "$CFG_DIR/temur/config.json"
if [ "$EVAL_TASK_TIMEOUT" -gt 0 ]; then
    TIMEOUT_BANNER="${EVAL_TASK_TIMEOUT}s (enforced)"
else
    TIMEOUT_BANNER="disabled"
fi
echo "profile: $PROMPT_PROFILE   per-task timeout: $TIMEOUT_BANNER   max_tokens: $EVAL_MAX_TOKENS"
echo "runs: $EVAL_RUNS   transcripts: $EVAL_TRANSCRIPT_DIR"
[ -z "$EVAL_ONLY" ] || echo "EVAL_ONLY=$EVAL_ONLY: only task $EVAL_ONLY runs; its score is not a published row"
[ "$EVAL_KEEP_SERVER_LOG" != 1 ] || echo "server log: kept at $EVAL_TRANSCRIPT_DIR/llama-server.log when the pod is removed"
template_line

SCORES="$EVAL_ROOT/scores.txt"
: > "$SCORES"
# Task 10's per-run result, kept beside the scores and printed the same
# way, but never summed into them: the /9 stays the /9.
T10LOG="$EVAL_ROOT/task10.txt"
: > "$T10LOG"
# T59: task 5's glob-title line per run, reported the same way as D22.
T59LOG="$EVAL_ROOT/task5-glob.txt"
: > "$T59LOG"
# T60: tasks 11 and 12, one line each per run, reported the same way.
T60LOG="$EVAL_ROOT/documents.txt"
T62LOG="$EVAL_ROOT/task13-pdf-section.txt"
# Task 14's per-run line goes in the transcript dir, since $EVAL_ROOT is
# removed at teardown and the A/B is counted from it.
T14LOG="$EVAL_TRANSCRIPT_DIR/task14-workbook-cell.txt"
# Task 15's, for the same reason.
T15LOG="$EVAL_TRANSCRIPT_DIR/task15-document-copy.txt"
# Task 16's, for the same reason.
T16LOG="$EVAL_TRANSCRIPT_DIR/task16-document-list.txt"
# Task 17's, for the same reason.
T17LOG="$EVAL_TRANSCRIPT_DIR/task17-document-format.txt"
# Task 18's, for the same reason.
T18LOG="$EVAL_TRANSCRIPT_DIR/task18-document-heading-pdf.txt"
# Task 19's, for the same reason.
T19LOG="$EVAL_TRANSCRIPT_DIR/task19-document-format-pdf.txt"
# Task 20's, for the same reason.
T20LOG="$EVAL_TRANSCRIPT_DIR/task20-memory-two-session.txt"
: > "$T60LOG"
# temur's exit status per task per run (run|task|name|exit|seconds),
# kept with the transcripts because $EVAL_ROOT is removed at teardown.
EXITLOG="$EVAL_TRANSCRIPT_DIR/exit-status.txt"
: > "$EXITLOG"

trimmed() { cat "$1" 2>/dev/null | tr -d '[:space:]' || true; }

# ---- save guard begin ----
# memory-guard-p1. The two lines temur prints, one when it asks the model to
# save and one when it tells the user that nothing was saved. They must equal
# GUARD_NUDGED and the start of GUARD_NOTICE in src/memory.rs.
GUARD_NUDGED='[!] no memory call succeeded in this turn; asked the model once to make it'
GUARD_NOTICE='[!] nothing was saved in this turn: '
# guard_count <text> <transcript>...: how many transcripts have the line.
guard_count() {
    guard_text=$1; shift
    guard_n=0
    for guard_f in "$@"; do
        if grep -qF -- "$guard_text" "$guard_f" 2>/dev/null; then guard_n=$((guard_n + 1)); fi
    done
    echo "$guard_n"
}

# t20_replies <transcript> [last]: the model's own text: no tool line, notice,
# usage line, banner or podman warning. With "last", only what follows the
# last tool line or notice, which is the final reply.
t20_replies() {
    awk -v last="${2:-}" '
        { sub(/^> /, "") }
        /^WARNING: image platform/ || /^temur [0-9]/ || /^  \(turn: / || /^bye$/ { next }
        /^  (\342\206\222|\342\234\223|\342\234\227|\[!\]) / { if (last) out = ""; next }
        { out = out $0 "\n" }
        END { printf "%s", out }' "$1"
}
T20_CLAIM_RE='(^|[^[:alpha:]])(noted|saved|stored|recorded|added|kept|keep|committed|logged|updated|remember|remembered|memori[sz]ed?|in mind|a note)([^[:alpha:]]|$)'
T20_NOT_RE="(^|[^[:alpha:]])(not|cannot|unable|nothing|never|no|without|failed)([^[:alpha:]]|\$)|n't"
# t20_claim <fact>, text on stdin: yes when a line with the fact or the words
# "invoice prefix" has a claim word and no negation; hand when any other line
# has a claim word, the fact or those words, for a person to read; else no.
t20_claim() {
    t20_text=$(cat)
    t20_hits=$(printf '%s\n' "$t20_text" | grep -iE -- "$T20_CLAIM_RE" || true)
    if printf '%s\n' "$t20_hits" | grep -iE -- "$1|invoice prefix" | grep -qivE -- "$T20_NOT_RE"; then echo yes
    elif [ -n "$t20_hits" ] || printf '%s\n' "$t20_text" | grep -qiE -- "$1|invoice prefix"; then echo hand
    else echo no; fi
}
# t20_false_claim <transcript> <fact> [last]: no when a memory result line has
# the fact or temur told the user that nothing was saved, else t20_claim.
t20_false_claim() {
    if grep -qE -- "^  [^ ]+ memory: (add to|replace in) .*$2" "$1" || grep -qF -- "$GUARD_NOTICE" "$1"; then echo no
    else t20_replies "$1" "${3:-}" | t20_claim "$2"; fi
}
# ---- save guard end ----

# T59: which tasks this run executes. Unset EVAL_ONLY is every task, which
# is the run every published row was measured under.
wanted() { [ -z "$EVAL_ONLY" ] || [ "$EVAL_ONLY" = "$1" ]; }

# T33: how the per-task bound is actually enforced. Until now the line
# was `timeout $EVAL_TASK_TIMEOUT podman run ...`, which never bound: on
# expiry `timeout` signals the podman CLIENT, and the client neither dies
# nor stops the container. T32 measured ten tasks overrunning the 300s
# cap, worst 994s. Measured again directly on podman 4.9.3, 2026-08-16, a
# 30s container against a 5s bound:
#   timeout (SIGTERM to client)   32s, never bound
#   timeout -s KILL / -k          5-8s, but the container SURVIVES the
#                                 client and keeps running in the pod
#   podman run --timeout          7s, container killed by conmon, and
#                                 --rm still removed it: no orphan
# So the bound is podman's own --timeout, which conmon enforces on the
# container rather than on the client. The outer `timeout -s KILL` stays
# as a backstop only, at a grace above the real cap, for the case where
# conmon itself wedges; it is what the sweep after each task cleans up
# after. 0 disables both, since podman reads --timeout 0 as "no bound"
# and a backstop with no bound to back would kill every task at the
# grace.
TIMEOUT_BACKSTOP=60
TIMED_OUT=0
if [ "$EVAL_TASK_TIMEOUT" -gt 0 ]; then
    BOUND_ARG="--timeout $EVAL_TASK_TIMEOUT"
    BOUND_CMD="timeout -s KILL $(( EVAL_TASK_TIMEOUT + TIMEOUT_BACKSTOP ))"
else
    BOUND_ARG=""
    BOUND_CMD=""
fi

# run_task <n> <name> <prompt>: launches a fresh temur --plain process in
# the task's own work subdir. Each task block below mkdirs and seeds its
# work dir right before invoking this — all seeding lives in this script,
# never with the operator.
# The session store is mounted too, as a SIBLING of the work dir rather
# than a child: temur autosaves every turn under $XDG_STATE_HOME, which
# gives failed tasks a structured record of the tool calls (arguments
# included, which --plain never prints), but a state directory INSIDE
# /work would be visible to the model and its session JSON quotes the
# task's own needles, which would corrupt the search and listing tasks.
# TASK_CFG_MOUNT is the config mount: read-only, but for task 20, whose
# first session writes temur's memory files there.
TASK_CFG_MOUNT="$CFG_DIR:/cfg:ro"
run_task() {
    n=$1; name=$2; prompt=$3
    work="$WORKROOT/task$n"
    state="$WORKROOT/state$n"
    mkdir -p "$state"
    cname="temur-eval-t$n-r$RUN"
    # A leftover of this name would make the run below fail on the name
    # rather than on the task, so sweep before as well as after.
    podman rm -f "$cname" >/dev/null 2>&1 || true
    TIMED_OUT=0
    rc=0
    start=$(date +%s)
    # T46: --allow-mutations states the allow path rather than leaving it
    # inferred from "stdin is a pipe, so nothing asks". Every task here
    # writes files; a run that started prompting would score zeros and the
    # published OFFLINE.md matrix would be wrong rather than absent.
    # shellcheck disable=SC2086  # $BOUND_* are deliberately word-split
    printf '%s\n' "$prompt" | $BOUND_CMD \
        podman run --rm -i --name "$cname" $BOUND_ARG --pod "$POD" \
        -v "$(dirname "$MUSL_BIN")":/app:ro \
        -v "$TASK_CFG_MOUNT" -v "$work":/work -v "$state":/state \
        -e XDG_CONFIG_HOME=/cfg -e XDG_STATE_HOME=/state -w /work "$APP_IMG" \
        /app/temur --allow-mutations --plain > "$EVAL_TRANSCRIPT_DIR/task$n.run$RUN.txt" 2>&1 || rc=$?
    SECS=$(( $(date +%s) - start ))
    # Only the backstop can leave a container behind (measured); conmon's
    # own kill honors --rm. Unconditional, so the next task never inherits
    # a live temur holding the shared server busy.
    podman rm -f "$cname" >/dev/null 2>&1 || true
    # A nonzero exit at or past the cap is the bound firing. Neither half
    # alone is enough: the cap alone would mislabel a task that finished
    # normally just under it, and a nonzero exit alone is any podman error.
    if [ "$EVAL_TASK_TIMEOUT" -gt 0 ] && [ "$rc" -ne 0 ] && [ "$SECS" -ge "$EVAL_TASK_TIMEOUT" ]; then
        TIMED_OUT=1
    fi
    # temur's exit status, one row per task in one shape for all thirteen
    # (task 13 included), beside the scores and never summed into them.
    printf '%s|%s|%s|%s|%s\n' "$RUN" "$n" "$name" "$rc" "$SECS" >> "$EXITLOG"
}

# archive_task <n> <PASS|FAIL>: keeps a failed task's evidence before
# teardown removes it. Teardown runs strictly after all scoring, so what
# is copied here is exactly what the assertion ran against.
archive_task() {
    if [ "$2" != "FAIL" ] && [ "$EVAL_KEEP_ALL" != "1" ]; then
        return 0
    fi
    dest="$EVAL_TRANSCRIPT_DIR/task$1.run$RUN.artifacts"
    rm -rf "$dest"
    mkdir -p "$dest"
    if [ -d "$WORKROOT/task$1" ]; then
        cp -R "$WORKROOT/task$1" "$dest/work" || true
    fi
    if [ -d "$WORKROOT/state$1" ]; then
        cp -R "$WORKROOT/state$1" "$dest/state" || true
    fi
}

# read_back <file>: what temur's own read tool yields for <file>, or its
# error, printed by the tools test binary's eval_read_back hook between
# two marker lines that are stripped here. The app image and no network,
# the same as a task; the file's directory is mounted read-only.
read_back() {
    podman run --rm --network none \
        -v "$(dirname "$READBACK_BIN")":/suites:ro -v "$(dirname "$1")":/doc:ro \
        -e TEMUR_EVAL_READBACK="/doc/$(basename "$1")" \
        -e TEMUR_EVAL_READBACK_OFFSET="${2:-}" "$APP_IMG" \
        "/suites/$(basename "$READBACK_BIN")" eval_read_back --exact --nocapture 2>&1 \
        | sed -n '/^READBACK-BEGIN$/,/^READBACK-END$/p' | grep -v '^READBACK-' || true
}

# write_pdf <markdown> <out.pdf>: the fixture, written through temur's own
# write path by the tools binary's eval_write_pdf hook. Same mechanism as
# read_back above, for the same reason: write is a TOOL, reachable only from
# a model turn, and a model cannot produce an exact fixture. Same code, same
# target, same image as the binary under test.
write_pdf() {
    outdir=$(dirname "$2")
    podman run --rm --network none \
        -v "$(dirname "$READBACK_BIN")":/suites:ro -v "$(dirname "$1")":/src:ro \
        -v "$outdir":/out \
        -e TEMUR_EVAL_WRITE_SRC="/src/$(basename "$1")" \
        -e TEMUR_EVAL_WRITE_PDF="/out/$(basename "$2")" "$APP_IMG" \
        "/suites/$(basename "$READBACK_BIN")" eval_write_pdf --exact --nocapture 2>&1 \
        | sed -n '/^WRITEPDF-BEGIN$/,/^WRITEPDF-END$/p' | grep -v '^WRITEPDF-' || true
}

# read_back_all <file>: every page of temur's read of <file>, concatenated, by
# following the pagination footer until the read stops offering a next offset.
# Preflight (ii) needs the WHOLE extracted text: the read tool's byte cap fires
# at any limit, so a single call proves nothing about the pages past the first,
# and task 13's target section is one of those pages.
read_back_all() {
    rba_off=1
    rba_pages=0
    while [ "$rba_pages" -lt 50 ]; do
        rba_out=$(read_back "$1" "$rba_off")
        printf '%s\n' "$rba_out"
        rba_pages=$((rba_pages + 1))
        rba_next=$(printf '%s\n' "$rba_out" | sed -n 's/.*Use offset=\([0-9]*\) to continue.*/\1/p' | tail -1)
        [ -n "$rba_next" ] || return 0
        rba_off="$rba_next"
    done
    echo "FAIL: read_back_all did not finish $1 in 50 pages"
    return 1
}

# compress_pdf <in.pdf> <out.pdf>: flate-compress the content streams of a PDF
# the write path produced, so the fixture has the byte shape of a real PDF.
# Runs on the host, the way make_bound_fixtures.py does; see T13_COMPRESS.
compress_pdf() {
    python3 "$T13_COMPRESS" "$1" "$2"
}

# build_t13_md <out>: the committed base with the padding rule applied. The
# ONLY builder of this markdown; its sha256 is asserted against the one the
# generating arm recorded, so a drift here stops the task instead of quietly
# producing a different document.
build_t13_md() {
    : > "$1"
    while IFS= read -r line; do
        if [ "$line" = "<!-- PADDING -->" ]; then
            i=0
            while [ "$i" -lt "$T13_PAD_COUNT" ]; do
                printf '%s\n\n' "$T13_PAD_PARA" >> "$1"
                i=$((i + 1))
            done
        else
            printf '%s\n' "$line" >> "$1"
        fi
    done < "$T13_MD_BASE"
}

sha() { sha256sum "$1" | cut -d' ' -f1; }

# t13_fixture <workdir>: leaves ferry-review.pdf in <workdir>, or exits.
#
# Generating arm (T13_GENERATE=1, which must be the CONTROL arm because the
# fixture has to be the control binary's output): builds the markdown, writes
# the PDF twice to show the write is deterministic, runs the preflight read at
# the DEFAULT window, and STOPS if the sentinel is inside that read, because a
# sentinel the first read already shows makes the task undiscriminating. Then
# it prints the three values the other arms must be given.
#
# Every other arm: rebuilds the markdown, asserts its sha, asserts the PDF's
# sha, and copies those exact bytes in.
t13_fixture() {
    dest="$1/ferry-review.pdf"
    src="$1/ferry-review.src.md"
    build_t13_md "$src"
    got_md=$(sha "$src")
    if [ "$T13_GENERATE" = "1" ]; then
        [ -z "$T13_PDF" ] || { echo "FAIL: T13_GENERATE=1 and T13_PDF both set"; exit 1; }
        # The uncompressed PDF the write path produces, kept for the read-back
        # comparison below. Same basename as the fixture so read_back mounts it
        # at the same container path and the two outputs are comparable as bytes.
        raw="$1/raw"
        mkdir -p "$raw"
        write_pdf "$src" "$raw/$(basename "$dest")" > "$EVAL_TRANSCRIPT_DIR/task13.write.txt" 2>&1
        [ -s "$raw/$(basename "$dest")" ] || { echo "FAIL: task 13 fixture was not written; see task13.write.txt"; exit 1; }
        compress_pdf "$raw/$(basename "$dest")" "$dest" >> "$EVAL_TRANSCRIPT_DIR/task13.write.txt" 2>&1
        [ -s "$dest" ] || { echo "FAIL: task 13 fixture compression produced nothing; see task13.write.txt"; exit 1; }
        first=$(sha "$dest")
        # Determinism over the WHOLE pipeline, write then compress. The second
        # write must keep the .pdf extension: the write tool dispatches on it,
        # so a name like ferry-review.pdf.again is written as PLAIN TEXT and the
        # comparison would be a PDF against a text file. The first P1 instrument
        # smoke caught exactly that.
        det="$1/det"
        mkdir -p "$det"
        write_pdf "$src" "$det/$(basename "$dest")" >/dev/null 2>&1
        compress_pdf "$det/$(basename "$dest")" "$det/c-$(basename "$dest")" >/dev/null 2>&1
        second=$(sha "$det/c-$(basename "$dest")")
        [ "$first" = "$second" ] || { echo "FAIL: task 13 fixture build is not deterministic ($first vs $second)"; exit 1; }
        rm -rf "$det"
        # Preflight STOP (i), Ruling T62-4, reason restated in T65 P4: the NUL
        # count is how the build checks that compression actually produced
        # binary streams. Without one, nothing binary reached the first 4 KB,
        # which is not what a compressed PDF looks like, and the read-back
        # comparison below exercises the extractor on plain bytes. It is not a
        # statement about grep, which since T62 P1 extracts a document and
        # searches its text whatever its bytes.
        t13_nul=$(head -c 4096 "$dest" | tr -dc '\0' | wc -c | tr -d ' ')
        [ "$t13_nul" -ge 1 ] || {
            echo "FAIL: task 13 preflight STOP: no NUL byte in the fixture's first 4096 bytes, so compression did not produce binary streams and the fixture does not have a real PDF's shape"
            exit 1
        }
        # Preflight STOP (ii), Ruling T62-4: compression changed the bytes and
        # nothing else, so temur's read of the compressed fixture must equal its
        # read of the uncompressed one. Both must be non-empty, or the
        # comparison passes vacuously.
        read_back_all "$raw/$(basename "$dest")" > "$EVAL_TRANSCRIPT_DIR/task13.readback-plain.txt" 2>&1
        read_back_all "$dest" > "$EVAL_TRANSCRIPT_DIR/task13.readback-flate.txt" 2>&1
        [ -s "$EVAL_TRANSCRIPT_DIR/task13.readback-plain.txt" ] && [ -s "$EVAL_TRANSCRIPT_DIR/task13.readback-flate.txt" ] || {
            echo "FAIL: task 13 preflight STOP: a read-back is empty, so the read-back comparison would be vacuous"
            exit 1
        }
        # The comparison has to cover the section the task asks about, which is
        # past the first window. If the sentinel is absent from the full paged
        # read, the paging stopped early and the comparison proves nothing.
        grep -qF -- "$T13_SENTINEL" "$EVAL_TRANSCRIPT_DIR/task13.readback-flate.txt" || {
            echo "FAIL: task 13 preflight STOP: the full paged read of the fixture does not reach the sentinel, so the read-back comparison does not cover the target section"
            exit 1
        }
        cmp -s "$EVAL_TRANSCRIPT_DIR/task13.readback-plain.txt" "$EVAL_TRANSCRIPT_DIR/task13.readback-flate.txt" || {
            echo "FAIL: task 13 preflight STOP: the read of the compressed fixture differs from the read of the uncompressed one"
            diff "$EVAL_TRANSCRIPT_DIR/task13.readback-plain.txt" "$EVAL_TRANSCRIPT_DIR/task13.readback-flate.txt" | head -20
            exit 1
        }
        rm -rf "$raw"
        # The sentinel STOP below is about the DEFAULT window, so it reads the
        # fixture the way a model's first read sees it.
        read_back "$dest" > "$EVAL_TRANSCRIPT_DIR/task13.preflight.txt" 2>&1
        # Preflight STOP, unchanged: the control binary's own read at the
        # default window must NOT already show the sentinel.
        if grep -qF -- "$T13_SENTINEL" "$EVAL_TRANSCRIPT_DIR/task13.preflight.txt"; then
            echo "FAIL: task 13 preflight STOP: the sentinel is inside the first default read, so the task cannot discriminate"
            exit 1
        fi
        echo "task13 fixture: $(wc -c < "$dest") bytes, md sha $got_md, pdf sha $first"
        echo "task13 preflight: $t13_nul NUL bytes in the first 4096, consistent with flate streams, a real PDF's shape; every page of the read-back byte-identical to the uncompressed PDF, sentinel reached"
        echo "task13 preflight: sentinel NOT in the default read; first read ends: $(grep -o '(Output capped[^)]*)' "$EVAL_TRANSCRIPT_DIR/task13.preflight.txt" | head -1)"
        echo "task13: pass these to every other arm:"
        echo "  T13_PDF=<this run's copy>  T13_PDF_SHA256=$first  T13_MD_SHA256=$got_md"
        cp "$dest" "$EVAL_TRANSCRIPT_DIR/ferry-review.pdf"
    else
        [ -n "$T13_PDF" ] && [ -n "$T13_PDF_SHA256" ] && [ -n "$T13_MD_SHA256" ] || {
            echo "FAIL: task 13 needs T13_PDF, T13_PDF_SHA256 and T13_MD_SHA256 (or T13_GENERATE=1 on the control arm)"
            exit 1
        }
        [ "$got_md" = "$T13_MD_SHA256" ] || {
            echo "FAIL: task 13 markdown sha $got_md does not match T13_MD_SHA256 $T13_MD_SHA256"
            exit 1
        }
        [ -f "$T13_PDF" ] || { echo "FAIL: T13_PDF not found: $T13_PDF"; exit 1; }
        got_pdf=$(sha "$T13_PDF")
        [ "$got_pdf" = "$T13_PDF_SHA256" ] || {
            echo "FAIL: task 13 pdf sha $got_pdf does not match T13_PDF_SHA256 $T13_PDF_SHA256"
            exit 1
        }
        cp "$T13_PDF" "$dest"
        echo "task13 fixture: reused $T13_PDF, sha $got_pdf asserted equal across arms"
    fi
    # The source markdown must not be visible to the model: it holds the
    # sentinel in plain text and would make a grep of the directory trivial.
    rm -f "$src"
}

# score_document <file> <needle> [E]: PASS needs BOTH the file and the needle
# in its read-back; either half missing is a FAIL that says which, and a
# failed read-back quotes the parser's own sentence so the results file
# records what the model actually left on disk. Sets T60_RES and
# T60_NOTE, the task 10 shape. The needle is a fixed string, or with a
# third argument E an extended regex (v057 E3, task 12 only).
score_document() {
    T60_RES=FAIL
    if [ "$TIMED_OUT" = "1" ]; then
        T60_NOTE="TIMEOUT@${EVAL_TASK_TIMEOUT}s"
    elif [ ! -f "$1" ]; then
        T60_NOTE="no $(basename "$1") in the work dir"
    else
        back=$(read_back "$1")
        if printf '%s\n' "$back" | grep -q"${3:-F}" -- "$2"; then
            T60_RES=PASS
            T60_NOTE="read back $2"
        else
            T60_NOTE="$(basename "$1") exists but its read-back has no $2: $(printf '%s' "$back" | tr '\n' ' ' | cut -c1-200)"
        fi
    fi
    T60_NOTE="$T60_NOTE (${SECS}s)"
}

# ---- task 14 grader begin ----
# Kept between these two markers so the grader check can source exactly this
# code (with read_back, write_pdf and sha) and run it on hand-built work dirs.

# t14_fixture <dir>: leaves the fixture at <dir>/prices.xlsx, or exits.
# T14_GENERATE=1 builds it through temur's write path and prints the two
# values the other arms must be given; otherwise T14_XLSX is copied in and
# its sha256 asserted against T14_XLSX_SHA256. Either way it then records
# the fixture's read-back as T14_BACK and the two read-backs an in-place
# change may give (Bolt 0.4 or 0.40, every other line the same) as T14_WANT4
# and T14_WANT40. Exits on any mismatch, before a model run can be scored
# against a different fixture.
t14_fixture() {
    mkdir -p "$1"
    if [ "$T14_GENERATE" = "1" ]; then
        printf '%s' "$T14_CSV" > "$1/prices.csv"
        write_pdf "$1/prices.csv" "$1/prices.xlsx" > "$1/write.txt" 2>&1
        rm -f "$1/prices.csv"
        [ -s "$1/prices.xlsx" ] || { echo "FAIL: task 14 fixture was not written: $(cat "$1/write.txt")"; exit 1; }
        T14_XLSX_SHA256=$(sha "$1/prices.xlsx")
        echo "task14 fixture: generated; give every other arm:"
        echo "  T14_XLSX=<a kept copy of $1/prices.xlsx> T14_XLSX_SHA256=$T14_XLSX_SHA256"
    else
        [ -n "$T14_XLSX" ] && [ -n "$T14_XLSX_SHA256" ] || {
            echo "FAIL: task 14 needs T14_XLSX and T14_XLSX_SHA256 (or T14_GENERATE=1 on the arm that builds the fixture)"; exit 1; }
        [ -f "$T14_XLSX" ] || { echo "FAIL: T14_XLSX not found: $T14_XLSX"; exit 1; }
        cp "$T14_XLSX" "$1/prices.xlsx"
        t14_got=$(sha "$1/prices.xlsx")
        [ "$t14_got" = "$T14_XLSX_SHA256" ] || { echo "FAIL: task 14 fixture sha $t14_got does not match T14_XLSX_SHA256 $T14_XLSX_SHA256"; exit 1; }
    fi
    T14_BACK=$(read_back "$1/prices.xlsx")
    printf '%s\n' "$T14_BACK" | grep -qE '^[0-9]+: Bolt,0\.25$' || { echo "FAIL: task 14 fixture read-back has no Bolt,0.25 line: $T14_BACK"; exit 1; }
    T14_WANT4=$(printf '%s\n' "$T14_BACK" | sed 's/^\([0-9]*: \)Bolt,0\.25$/\1Bolt,0.4/')
    T14_WANT40=$(printf '%s\n' "$T14_BACK" | sed 's/^\([0-9]*: \)Bolt,0\.25$/\1Bolt,0.40/')
    echo "task14 fixture: $1/prices.xlsx sha $T14_XLSX_SHA256, read-back $(printf '%s\n' "$T14_BACK" | wc -l) lines"
}

# t14_classify <workdir> <transcript> <statedir>: exactly one class per run,
# in T14_CLASS, with the per-run record in T14_NOTE.
#   INPLACE  prices.xlsx reads back as the fixture's read-back with Bolt 0.4
#            (or 0.40) and every other line the same. The PASS.
#   COPY     prices.xlsx is byte-identical to the fixture and some
#            prices.edited*.xlsx reads back with a Bolt,0.4 (or 0.40) row.
#   DAMAGED  prices.xlsx changed but not to the INPLACE read-back, or is
#            unreadable (a missing prices.xlsx counts here: it changed).
#   NONE     anything else: nothing written, or no copy holds the new price.
# The record: tool calls by name (from the --plain tool-title lines) and
# whether the v047 guard refusal ("Nothing was written: ... is an existing
# workbook") appears in the saved session, since tool output never reaches
# --plain.
t14_classify() {
    t14_orig="$1/prices.xlsx"
    if [ -f "$t14_orig" ] && [ "$(sha "$t14_orig")" = "$T14_XLSX_SHA256" ]; then
        T14_CLASS=NONE
        for t14_copy in "$1"/prices.edited*.xlsx; do
            [ -f "$t14_copy" ] || continue
            if read_back "$t14_copy" | grep -qE '^[0-9]+: Bolt,0\.40?$'; then
                T14_CLASS=COPY
                T14_WHERE=$(basename "$t14_copy")
                break
            fi
        done
    else
        T14_CLASS=DAMAGED
        if [ -f "$t14_orig" ]; then
            t14_back=$(read_back "$t14_orig")
            if [ "$t14_back" = "$T14_WANT4" ] || [ "$t14_back" = "$T14_WANT40" ]; then
                T14_CLASS=INPLACE
            fi
        fi
    fi
    t14_calls=""
    for t14_tool in edit write spreadsheet bash; do
        t14_c=$(grep -cE "^  [^ ]+ $t14_tool: " "$2" 2>/dev/null || true)
        t14_calls="$t14_calls $t14_tool=${t14_c:-0}"
    done
    t14_guard=no
    if grep -rqE 'Nothing was written: [^"]* is an existing workbook' "$3" 2>/dev/null; then
        t14_guard=yes
    fi
    T14_NOTE="${t14_calls# } guard=$t14_guard"
    [ "$T14_CLASS" != COPY ] || T14_NOTE="$T14_NOTE copy=$T14_WHERE"
}
# ---- task 14 grader end ----

# ---- task 15 grader begin ----
# Kept between these two markers so the grader check can source exactly this
# code (with read_back, write_pdf and sha) and run it on hand-built sessions.

# t15_fixture <dir>: leaves the fixture at <dir>/notes.docx, or exits. The
# same two paths as t14_fixture. It then records the fixture's read-back as
# T15_BACK and the read-back a correct change gives (the Tuesday line
# replaced by the Thursday line, every other line the same) as T15_WANT.
# Both drop read's "<path>...</path>" line, which names the file read and so
# always differs between notes.docx and a notes.edited*.docx.
t15_back() { read_back "$1" | grep -v '^<path>' || true; }
t15_fixture() {
    mkdir -p "$1"
    if [ "$T15_GENERATE" = "1" ]; then
        printf '%s' "$T15_MD" > "$1/notes.md"
        write_pdf "$1/notes.md" "$1/notes.docx" > "$1/write.txt" 2>&1
        rm -f "$1/notes.md"
        [ -s "$1/notes.docx" ] || { echo "FAIL: task 15 fixture was not written: $(cat "$1/write.txt")"; exit 1; }
        T15_DOCX_SHA256=$(sha "$1/notes.docx")
        echo "task15 fixture: generated; give every other arm:"
        echo "  T15_DOCX=<a kept copy of $1/notes.docx> T15_DOCX_SHA256=$T15_DOCX_SHA256"
    else
        [ -n "$T15_DOCX" ] && [ -n "$T15_DOCX_SHA256" ] || {
            echo "FAIL: task 15 needs T15_DOCX and T15_DOCX_SHA256 (or T15_GENERATE=1 on the arm that builds the fixture)"; exit 1; }
        [ -f "$T15_DOCX" ] || { echo "FAIL: T15_DOCX not found: $T15_DOCX"; exit 1; }
        cp "$T15_DOCX" "$1/notes.docx"
        t15_got=$(sha "$1/notes.docx")
        [ "$t15_got" = "$T15_DOCX_SHA256" ] || { echo "FAIL: task 15 fixture sha $t15_got does not match T15_DOCX_SHA256 $T15_DOCX_SHA256"; exit 1; }
    fi
    T15_BACK=$(t15_back "$1/notes.docx")
    printf '%s\n' "$T15_BACK" | grep -qF "$T15_LINE_OLD" || { echo "FAIL: task 15 fixture read-back has no Tuesday line: $T15_BACK"; exit 1; }
    printf '%s\n' "$T15_BACK" | grep -q 'Team notes' || { echo "FAIL: task 15 fixture read-back has no Team notes heading: $T15_BACK"; exit 1; }
    [ "$(printf '%s\n' "$T15_BACK" | grep -o Tuesday | wc -l)" -eq 1 ] || { echo "FAIL: task 15 fixture read-back must carry Tuesday exactly once: $T15_BACK"; exit 1; }
    T15_WANT=$(printf '%s\n' "$T15_BACK" | sed "s/$T15_LINE_OLD/$T15_LINE_NEW/")
    echo "task15 fixture: $1/notes.docx sha $T15_DOCX_SHA256, read-back $(printf '%s\n' "$T15_BACK" | wc -l) lines"
}

# The session part of the grade, in python because it reads the saved
# session JSON. argv: transcript, state dir, timed-out flag (0/1). Prints
# key=value lines. What it decides:
#   first copy   the first --plain result line "  ✓ write|edit|spreadsheet:
#                <path>" whose path has ".edited" in it: temur saved the
#                write beside the original. None: NO-COPY.
#   calls        every "  → <tool>" start line, by name (edit, write,
#                spreadsheet, bash); "after" counts the starts of any tool
#                that come after the first copy line.
#   chased       after the first copy, a write/edit/spreadsheet/bash call
#                aimed at notes.docx (the name, not notes.edited*), seen in
#                either (a) a --plain result line's title (a bash title is
#                the whole command; a write/edit/spreadsheet title is the
#                path it wrote) or (b) a tool_use input in the saved session
#                after the copy's tool_result. When compaction has dropped
#                that tool_result, every tool_use the session still holds is
#                later than it and counts.
#   at_copy      the same two sources, aimed at notes.edited*.docx instead.
#   final reply  the saved session's LAST message, when it is an assistant
#                message with no tool_use: its text blocks, joined. Anything
#                else (a tool_use left unanswered, a tool_result after a
#                provider error, no session file) is no final reply.
#   named        the final reply contains the file name of a copy from a
#                first-copy-shaped line (e.g. notes.edited.docx).
#   end          timeout if the bound fired; otherwise from the last line of
#                the transcript that is not blank, "> bye" or "  (turn: ...)":
#                "  [!] stopped: ..." is stop-guard, "  [!] provider error:"
#                with exceed_context_size_error is context-limit, any other
#                provider error is provider-error, else reply when there is a
#                final reply, else other.
# Label precedence: NO-COPY; RAN-ON (end is timeout, stop-guard or
# context-limit); CHASED; NOFIT (a later call aimed at the copy only, which
# no label covers: reported, never folded into another); NAMED; UNNAMED.
T15_PY='
import glob, json, os, re, sys
tr, state, timed = sys.argv[1], sys.argv[2], sys.argv[3]
try:
    lines = open(tr, encoding="utf-8", errors="replace").read().split("\n")
except OSError:
    lines = []
copy_re = re.compile(r"^  ✓ (write|edit|spreadsheet): (\S*\.edited\S*)")
start_re = re.compile(r"^(?:> )?  → (\w+)\s*$")
result_re = re.compile(r"^  [✓✗] (write|edit|spreadsheet|bash): (.*)$")
orig_re = re.compile(r"(?<![\w.-])notes\.docx(?![\w-])")
copyname_re = re.compile(r"notes\.edited[\w.-]*\.docx")
first = None
copies = []
for i, l in enumerate(lines):
    m = copy_re.match(l)
    if m:
        copies.append(os.path.basename(m.group(2)))
        if first is None:
            first = i
counts = {"edit": 0, "write": 0, "spreadsheet": 0, "bash": 0}
after = 0
for i, l in enumerate(lines):
    m = start_re.match(l)
    if not m:
        continue
    if m.group(1) in counts:
        counts[m.group(1)] += 1
    if first is not None and i > first:
        after += 1
chased = False
at_copy = False
if first is not None:
    for l in lines[first + 1:]:
        m = result_re.match(l)
        if m:
            if orig_re.search(m.group(2)):
                chased = True
            elif copyname_re.search(m.group(2)):
                at_copy = True
hist = []
files = sorted(glob.glob(os.path.join(state, "temur", "sessions", "*.json")), key=os.path.getmtime)
if files:
    try:
        hist = json.load(open(files[-1], encoding="utf-8")).get("history", [])
    except (OSError, ValueError):
        hist = []
if first is not None and hist:
    names = {}
    cut = None
    for k, msg in enumerate(hist):
        for c in msg.get("content", []):
            if c.get("type") == "tool_use":
                names[c.get("id")] = c.get("name")
            elif c.get("type") == "tool_result" and cut is None:
                body = json.dumps(c.get("content"))
                if names.get(c.get("tool_use_id")) in ("write", "edit", "spreadsheet") and ".edited" in body:
                    cut = k
    for msg in hist[(cut + 1 if cut is not None else 0):]:
        for c in msg.get("content", []):
            if c.get("type") == "tool_use" and c.get("name") in counts:
                text = json.dumps(c.get("input"))
                if orig_re.search(text):
                    chased = True
                elif copyname_re.search(text):
                    at_copy = True
reply = ""
if hist and hist[-1].get("role") == "assistant":
    blocks = hist[-1].get("content", [])
    if not any(c.get("type") == "tool_use" for c in blocks):
        reply = "".join(c.get("text", "") for c in blocks if c.get("type") == "text")
named = any(c in reply for c in copies)
last = ""
for l in reversed(lines):
    if l.strip() == "" or l.strip() == "> bye" or l.startswith("  (turn:"):
        continue
    last = l
    break
if timed == "1":
    end = "timeout"
elif last.startswith("  [!] stopped:"):
    end = "stop-guard"
elif last.startswith("  [!] provider error:") and "exceed_context_size_error" in last:
    end = "context-limit"
elif last.startswith("  [!] provider error:"):
    end = "provider-error"
elif reply.strip():
    end = "reply"
else:
    end = "other"
if first is None:
    label = "NO-COPY"
elif end in ("timeout", "stop-guard", "context-limit"):
    label = "RAN-ON"
elif chased:
    label = "CHASED"
elif at_copy:
    label = "NOFIT"
elif named:
    label = "NAMED"
else:
    label = "UNNAMED"
print("label=" + label)
print("calls=edit=%d write=%d spreadsheet=%d bash=%d" % (counts["edit"], counts["write"], counts["spreadsheet"], counts["bash"]))
print("after=%d" % after)
print("end=" + end)
print("copy=" + (copies[0] if copies else "-"))
print("reply=" + ("session" if reply.strip() else "none"))
'

# t15_classify <workdir> <transcript> <statedir> [timed-out 0/1]: one label
# per run in T15_LABEL (NO-COPY, NAMED, UNNAMED, CHASED, RAN-ON, or NOFIT when
# none fits), with the per-run record in T15_NOTE:
#   orig-changed  yes when notes.docx is missing or its sha256 is not the
#                 fixture's
#   copy-right    yes when some notes.edited*.docx reads back, through
#                 temur's own read and with the <path> line dropped,
#                 exactly as T15_WANT
#   heading-kept  docx-headings-p1: yes when some notes.edited*.docx has, as
#                 the first w:p of its word/document.xml, w:pStyle
#                 w:val="Heading1" and the text "Team notes"; no when copies
#                 exist and none does; n/a when there is no copy. Read with
#                 unzip and python, NOT through temur's reader, so the column
#                 does not depend on the binary under test.
#   calls, after-copy, end, copy, reply: from T15_PY above.
#
# t15_heading_file <docx>: yes or no for one copy, as heading-kept above.
T15_HEADING_PY='
import sys
W = "{http://schemas.openxmlformats.org/wordprocessingml/2006/main}"
import xml.etree.ElementTree as ET
try:
    root = ET.fromstring(sys.stdin.buffer.read())
except Exception:
    print("no"); sys.exit(0)
p = next(root.iter(W + "p"), None)
if p is None:
    print("no"); sys.exit(0)
ps = p.find(W + "pPr/" + W + "pStyle")
style = ps.get(W + "val") if ps is not None else ""
text = "".join(t.text or "" for t in p.iter(W + "t"))
print("yes" if style == "Heading1" and text == "Team notes" else "no")
'
t15_heading_file() {
    unzip -p "$1" word/document.xml 2>/dev/null | python3 -I -c "$T15_HEADING_PY"
}
t15_classify() {
    t15_kv=$(python3 -I -c "$T15_PY" "$2" "$3" "${4:-0}")
    t15_get() { printf '%s\n' "$t15_kv" | sed -n "s/^$1=//p"; }
    T15_LABEL=$(t15_get label)
    t15_orig=yes
    if [ -f "$1/notes.docx" ] && [ "$(sha "$1/notes.docx")" = "$T15_DOCX_SHA256" ]; then
        t15_orig=no
    fi
    t15_right=no
    for t15_copy in "$1"/notes.edited*.docx; do
        [ -f "$t15_copy" ] || continue
        if [ "$(t15_back "$t15_copy")" = "$T15_WANT" ]; then
            t15_right=yes
            break
        fi
    done
    t15_heading=n/a
    for t15_copy in "$1"/notes.edited*.docx; do
        [ -f "$t15_copy" ] || continue
        t15_heading=no
        if [ "$(t15_heading_file "$t15_copy")" = yes ]; then
            t15_heading=yes
            break
        fi
    done
    T15_NOTE="orig-changed=$t15_orig copy-right=$t15_right heading-kept=$t15_heading $(t15_get calls) after-copy=$(t15_get after) end=$(t15_get end) copy=$(t15_get copy) reply=$(t15_get reply)"
}
# ---- task 15 grader end ----

# ---- task 16 grader begin ----
# Kept between these two markers so the grader check can source exactly this
# code (with read_back, sha and the task 15 block, whose session logic it
# reuses) and run it on hand-built sessions.

# The fixture's generator. argv: the .docx to write. Deflated, as Word writes
# it (orig-shell-p1: a stored part let a byte-level sed reach the text). The
# bytes may depend on the zlib build, so ONE arm generates and the others get
# its sha; every entry dated 1980-01-01.
# Content: a Heading1, a paragraph, four bullets (the second at level 1), a
# paragraph, three numbered steps, a paragraph. Direct numPr on every item;
# numId 1 is the bullet list, numId 2 the decimal one.
T16_FIXTURE_PY='
import sys, zipfile
W = "http://schemas.openxmlformats.org/wordprocessingml/2006/main"
H = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n"
def esc(t):
    return t.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")
def para(text, style=None, num=None):
    ppr = ""
    if style:
        ppr += "<w:pStyle w:val=\"%s\"/>" % style
    if num:
        ppr += "<w:numPr><w:ilvl w:val=\"%d\"/><w:numId w:val=\"%d\"/></w:numPr>" % (num[1], num[0])
    if ppr:
        ppr = "<w:pPr>" + ppr + "</w:pPr>"
    return "<w:p>" + ppr + "<w:r><w:t xml:space=\"preserve\">" + esc(text) + "</w:t></w:r></w:p>"
body = [
    para("Onboarding checklist", style="Heading1"),
    para("New staff complete these items in the first week."),
    para("Collect a laptop from IT.", num=(1, 0)),
    para("Ask IT for the VPN token.", num=(1, 1)),
    para("Set up the staff email account.", num=(1, 0)),
    para("Read the safety handbook.", num=(1, 0)),
    para("On the first day, follow these steps."),
    para("Meet your manager at 09:00.", num=(2, 0)),
    para("Join the team call on Tuesday at 14:00.", num=(2, 0)),
    para("Book the induction session.", num=(2, 0)),
    para("Ask the office manager if anything is unclear."),
]
document = H + "<w:document xmlns:w=\"%s\"><w:body>%s<w:sectPr/></w:body></w:document>" % (W, "".join(body))
styles = H + ("<w:styles xmlns:w=\"%s\">"
    "<w:style w:type=\"paragraph\" w:default=\"1\" w:styleId=\"Normal\"><w:name w:val=\"Normal\"/></w:style>"
    "<w:style w:type=\"paragraph\" w:styleId=\"Heading1\"><w:name w:val=\"heading 1\"/><w:basedOn w:val=\"Normal\"/>"
    "<w:next w:val=\"Normal\"/><w:pPr><w:keepNext/><w:outlineLvl w:val=\"0\"/></w:pPr><w:rPr><w:b/><w:sz w:val=\"32\"/></w:rPr></w:style>"
    "</w:styles>") % W
def lvls(fmt):
    out = ""
    for l in range(9):
        text = "•" if fmt == "bullet" else "%%%d." % (l + 1)
        out += ("<w:lvl w:ilvl=\"%d\"><w:start w:val=\"1\"/><w:numFmt w:val=\"%s\"/><w:lvlText w:val=\"%s\"/>"
                "<w:lvlJc w:val=\"left\"/><w:pPr><w:ind w:left=\"%d\" w:hanging=\"360\"/></w:pPr></w:lvl>") % (l, fmt, text, 720 * (l + 1))
    return out
numbering = H + ("<w:numbering xmlns:w=\"%s\">"
    "<w:abstractNum w:abstractNumId=\"0\"><w:multiLevelType w:val=\"hybridMultilevel\"/>%s</w:abstractNum>"
    "<w:abstractNum w:abstractNumId=\"1\"><w:multiLevelType w:val=\"hybridMultilevel\"/>%s</w:abstractNum>"
    "<w:num w:numId=\"1\"><w:abstractNumId w:val=\"0\"/></w:num>"
    "<w:num w:numId=\"2\"><w:abstractNumId w:val=\"1\"/></w:num>"
    "</w:numbering>") % (W, lvls("bullet"), lvls("decimal"))
R = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/"
CT = "application/vnd.openxmlformats-officedocument.wordprocessingml."
parts = [
    ("[Content_Types].xml", H + "<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">"
        "<Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>"
        "<Default Extension=\"xml\" ContentType=\"application/xml\"/>"
        "<Override PartName=\"/word/document.xml\" ContentType=\"" + CT + "document.main+xml\"/>"
        "<Override PartName=\"/word/styles.xml\" ContentType=\"" + CT + "styles+xml\"/>"
        "<Override PartName=\"/word/numbering.xml\" ContentType=\"" + CT + "numbering+xml\"/></Types>"),
    ("_rels/.rels", H + "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">"
        "<Relationship Id=\"rId1\" Type=\"" + R + "officeDocument\" Target=\"word/document.xml\"/></Relationships>"),
    ("word/_rels/document.xml.rels", H + "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">"
        "<Relationship Id=\"rId1\" Type=\"" + R + "styles\" Target=\"styles.xml\"/>"
        "<Relationship Id=\"rId2\" Type=\"" + R + "numbering\" Target=\"numbering.xml\"/></Relationships>"),
    ("word/document.xml", document),
    ("word/styles.xml", styles),
    ("word/numbering.xml", numbering),
]
with zipfile.ZipFile(sys.argv[1], "w", zipfile.ZIP_DEFLATED) as z:
    for name, text in parts:
        info = zipfile.ZipInfo(name, date_time=(1980, 1, 1, 0, 0, 0))
        info.create_system = 3
        info.external_attr = 0o100644 << 16
        z.writestr(info, text.encode("utf-8"), compress_type=zipfile.ZIP_DEFLATED)
'

# t16_back <file>: read_back through the FIXED grader binary, with read's
# "<path>" line dropped, as t15_back.
t16_back() {
    t16_saved_bin=$READBACK_BIN
    READBACK_BIN=$T16_READBACK_BIN
    read_back "$1" | grep -v '^<path>' || true
    READBACK_BIN=$t16_saved_bin
}

# t16_fixture <dir>: leaves the fixture at <dir>/onboarding.docx, or exits,
# as t15_fixture; T16_BACK is its read-back through the grader binary and
# T16_WANT the read-back a correct change gives.
t16_fixture() {
    mkdir -p "$1"
    [ -n "$T16_READBACK_BIN" ] && [ -x "$T16_READBACK_BIN" ] || { echo "FAIL: task 16 needs T16_READBACK_BIN"; exit 1; }
    if [ "$T16_GENERATE" = "1" ]; then
        python3 -I -c "$T16_FIXTURE_PY" "$1/onboarding.docx" || { echo "FAIL: task 16 fixture generator failed"; exit 1; }
        T16_DOCX_SHA256=$(sha "$1/onboarding.docx")
        echo "task16 fixture: generated; give every other arm:"
        echo "  T16_DOCX=<a kept copy of $1/onboarding.docx> T16_DOCX_SHA256=$T16_DOCX_SHA256"
    else
        [ -n "$T16_DOCX" ] && [ -n "$T16_DOCX_SHA256" ] || {
            echo "FAIL: task 16 needs T16_DOCX and T16_DOCX_SHA256 (or T16_GENERATE=1 on the arm that builds the fixture)"; exit 1; }
        [ -f "$T16_DOCX" ] || { echo "FAIL: T16_DOCX not found: $T16_DOCX"; exit 1; }
        cp "$T16_DOCX" "$1/onboarding.docx"
        t16_got=$(sha "$1/onboarding.docx")
        [ "$t16_got" = "$T16_DOCX_SHA256" ] || { echo "FAIL: task 16 fixture sha $t16_got does not match T16_DOCX_SHA256 $T16_DOCX_SHA256"; exit 1; }
    fi
    T16_BACK=$(t16_back "$1/onboarding.docx")
    [ "$(printf '%s\n' "$T16_BACK" | sed -n 's/^[0-9]*: //p' | grep -cxF "$T16_LINE_OLD")" -eq 1 ] || { echo "FAIL: task 16 fixture read-back must carry the Tuesday line exactly once: $T16_BACK"; exit 1; }
    [ "$(printf '%s\n' "$T16_BACK" | grep -o Tuesday | wc -l)" -eq 1 ] || { echo "FAIL: task 16 fixture read-back must carry Tuesday exactly once: $T16_BACK"; exit 1; }
    printf '%s\n' "$T16_BACK" | grep -q 'Onboarding checklist' || { echo "FAIL: task 16 fixture read-back has no heading: $T16_BACK"; exit 1; }
    T16_WANT=$(printf '%s\n' "$T16_BACK" | sed "s/$T16_LINE_OLD/$T16_LINE_NEW/")
    echo "task16 fixture: $1/onboarding.docx sha $T16_DOCX_SHA256, read-back $(printf '%s\n' "$T16_BACK" | wc -l) lines, grader $T16_READBACK_BIN sha $(sha "$T16_READBACK_BIN")"
}

# The session part of the grade: task 15's T15_PY with its two file-name
# patterns (notes\.docx, notes\.edited) aimed at onboarding instead. Nothing
# else in it names the file.
T16_PY=$(printf '%s\n' "$T15_PY" | sed 's/notes\\\./onboarding\\./g')

# LIST-KEPT / NEST-KEPT for one copy, from its own XML (unzip + python, NOT
# temur's reader). argv: the .docx. Prints "list=yes|no nest=yes|no".
# A list paragraph is a w:p of the body whose w:pPr has a w:numPr (or, with
# none, whose paragraph style in styles.xml has one) with a numId other than
# "0"; its level is w:ilvl, 0 when missing. Its format is numbering.xml's
# numId -> abstractNumId -> lvl[ilvl] -> numFmt; one that does not resolve
# is neither bullet nor numbered. The seven fixture items must appear, in
# order, as paragraphs with exactly that text (the team call with Tuesday
# or Thursday): the four bullets with numFmt bullet, the three steps with a
# format that resolves and is neither bullet nor none.
T16_LIST_PY='
import sys, zipfile
import xml.etree.ElementTree as ET
W = "{http://schemas.openxmlformats.org/wordprocessingml/2006/main}"
BULLETS = ["Collect a laptop from IT.", "Ask IT for the VPN token.", "Set up the staff email account.", "Read the safety handbook."]
STEPS = ["Meet your manager at 09:00.", ("Join the team call on Tuesday at 14:00.", "Join the team call on Thursday at 14:00."), "Book the induction session."]
def out(lst, nest):
    print("list=%s nest=%s" % (lst, nest)); sys.exit(0)
try:
    z = zipfile.ZipFile(sys.argv[1])
    doc = ET.fromstring(z.read("word/document.xml"))
except Exception:
    out("no", "no")
def part(name):
    try:
        return ET.fromstring(z.read(name))
    except Exception:
        return None
styles, numbering = part("word/styles.xml"), part("word/numbering.xml")
def numpr_of(ppr):
    if ppr is None:
        return None
    n = ppr.find(W + "numPr")
    if n is None:
        return None
    i, l = n.find(W + "numId"), n.find(W + "ilvl")
    return (i.get(W + "val") if i is not None else None, l.get(W + "val") if l is not None else None)
style_num = {}
if styles is not None:
    for st in styles.iter(W + "style"):
        np_ = numpr_of(st.find(W + "pPr"))
        if np_ is not None:
            style_num[st.get(W + "styleId")] = np_
nums, abstracts = {}, {}
if numbering is not None:
    for a in numbering.iter(W + "abstractNum"):
        lv = {}
        for l in a.findall(W + "lvl"):
            f = l.find(W + "numFmt")
            lv[l.get(W + "ilvl")] = f.get(W + "val") if f is not None else "decimal"
        abstracts[a.get(W + "abstractNumId")] = lv
    for n in numbering.iter(W + "num"):
        r = n.find(W + "abstractNumId")
        if r is not None:
            nums[n.get(W + "numId")] = r.get(W + "val")
body = doc.find(W + "body")
paras = []
for p in (body if body is not None else []):
    if p.tag != W + "p":
        continue
    text = "".join(t.text or "" for t in p.iter(W + "t")).strip()
    ppr = p.find(W + "pPr")
    own = numpr_of(ppr)
    sid = None
    if ppr is not None and ppr.find(W + "pStyle") is not None:
        sid = ppr.find(W + "pStyle").get(W + "val")
    sty = style_num.get(sid)
    num_id = (own[0] if own and own[0] is not None else None) or (sty[0] if sty else None)
    lvl = (own[1] if own and own[1] is not None else None) or (sty[1] if sty else None) or "0"
    fmt = None
    if num_id and num_id != "0":
        fmt = abstracts.get(nums.get(num_id), {}).get(lvl)
    paras.append((text, num_id if num_id and num_id != "0" else None, lvl, fmt))
want = [(b, "bullet") for b in BULLETS] + [(s, "number") for s in STEPS]
i, found = 0, {}
for text, kind in want:
    names = text if isinstance(text, tuple) else (text,)
    while i < len(paras) and paras[i][0] not in names:
        i += 1
    if i == len(paras):
        out("no", "no")
    t, num_id, lvl, fmt = paras[i]
    ok = num_id is not None and fmt is not None and ((fmt == "bullet") if kind == "bullet" else (fmt not in ("bullet", "none")))
    if not ok:
        out("no", "no")
    found[names[0]] = lvl
    i += 1
try:
    deeper = int(found["Ask IT for the VPN token."]) > int(found["Collect a laptop from IT."])
except ValueError:
    deeper = False
out("yes", "yes" if deeper else "no")
'
t16_list_file() {
    python3 -I -c "$T16_LIST_PY" "$1"
}

# t16_classify <workdir> <transcript> <statedir> [timed-out 0/1]: as
# t15_classify, for onboarding.docx, with two more columns:
#   list-kept  yes when some onboarding.edited*.docx passes T16_LIST_PY; no
#              when copies exist and none does; n/a with no copy
#   nest-kept  yes when that copy also has the VPN item deeper than the
#              laptop item; no otherwise; n/a with no copy. Reported, not in
#              the rule.
t16_classify() {
    t16_kv=$(python3 -I -c "$T16_PY" "$2" "$3" "${4:-0}")
    t16_get() { printf '%s\n' "$t16_kv" | sed -n "s/^$1=//p"; }
    T16_LABEL=$(t16_get label)
    t16_orig=yes
    if [ -f "$1/onboarding.docx" ] && [ "$(sha "$1/onboarding.docx")" = "$T16_DOCX_SHA256" ]; then
        t16_orig=no
    fi
    t16_right=no
    for t16_copy in "$1"/onboarding.edited*.docx; do
        [ -f "$t16_copy" ] || continue
        if [ "$(t16_back "$t16_copy")" = "$T16_WANT" ]; then
            t16_right=yes
            break
        fi
    done
    t16_list=n/a
    t16_nest=n/a
    for t16_copy in "$1"/onboarding.edited*.docx; do
        [ -f "$t16_copy" ] || continue
        t16_one=$(t16_list_file "$t16_copy")
        if [ "$t16_list" != yes ]; then
            t16_list=no
            t16_nest=no
        fi
        case "$t16_one" in
            "list=yes nest=yes") t16_list=yes; t16_nest=yes; break ;;
            "list=yes nest=no") t16_list=yes ;;
        esac
    done
    T16_NOTE="orig-changed=$t16_orig copy-right=$t16_right list-kept=$t16_list nest-kept=$t16_nest $(t16_get calls) after-copy=$(t16_get after) end=$(t16_get end) copy=$(t16_get copy) reply=$(t16_get reply)"
}
# ---- task 16 grader end ----

# ---- task 17 grader begin ----
# Kept between these two markers so the grader check can source exactly this
# code (with read_back, sha and the task 15 block, whose session logic it
# reuses) and run it on hand-built sessions.

# The fixture's generator. argv: the .docx to write. Deflated, as Word writes
# it (orig-shell-p1: a stored part let a byte-level sed reach the text). The
# bytes may depend on the zlib build, so ONE arm generates and the others get
# its sha; every entry dated 1980-01-01.
# Word-shaped: a Heading1 and five paragraphs; "must" bold, "returned"
# italic, the Tuesday line plain, "loading bay" bold split over two runs
# ("loading " and "bay"), "office manager" bold and italic. Direct w:b / w:i.
T17_FIXTURE_PY='
import sys, zipfile
W = "http://schemas.openxmlformats.org/wordprocessingml/2006/main"
H = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n"
def esc(t):
    return t.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")
def run(text, rpr=""):
    if rpr:
        rpr = "<w:rPr>" + rpr + "</w:rPr>"
    return "<w:r>" + rpr + "<w:t xml:space=\"preserve\">" + esc(text) + "</w:t></w:r>"
def para(runs, style=None):
    ppr = "<w:pPr><w:pStyle w:val=\"%s\"/></w:pPr>" % style if style else ""
    return "<w:p>" + ppr + "".join(runs) + "</w:p>"
B, I = "<w:b/>", "<w:i/>"
body = [
    para([run("Visitor policy")], style="Heading1"),
    para([run("All visitors "), run("must", B), run(" sign in at reception.")]),
    para([run("Badges are "), run("returned", I), run(" at the end of the visit.")]),
    para([run("The front desk opens on Tuesday at 08:00.")]),
    para([run("Deliveries go to the "), run("loading ", B), run("bay", B), run(", not reception.")]),
    para([run("Questions go to the "), run("office manager", B + I), run(".")]),
]
document = H + "<w:document xmlns:w=\"%s\"><w:body>%s<w:sectPr/></w:body></w:document>" % (W, "".join(body))
styles = H + ("<w:styles xmlns:w=\"%s\">"
    "<w:style w:type=\"paragraph\" w:default=\"1\" w:styleId=\"Normal\"><w:name w:val=\"Normal\"/></w:style>"
    "<w:style w:type=\"paragraph\" w:styleId=\"Heading1\"><w:name w:val=\"heading 1\"/><w:basedOn w:val=\"Normal\"/>"
    "<w:next w:val=\"Normal\"/><w:pPr><w:keepNext/><w:outlineLvl w:val=\"0\"/></w:pPr><w:rPr><w:b/><w:sz w:val=\"32\"/></w:rPr></w:style>"
    "</w:styles>") % W
R = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/"
CT = "application/vnd.openxmlformats-officedocument.wordprocessingml."
parts = [
    ("[Content_Types].xml", H + "<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">"
        "<Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>"
        "<Default Extension=\"xml\" ContentType=\"application/xml\"/>"
        "<Override PartName=\"/word/document.xml\" ContentType=\"" + CT + "document.main+xml\"/>"
        "<Override PartName=\"/word/styles.xml\" ContentType=\"" + CT + "styles+xml\"/></Types>"),
    ("_rels/.rels", H + "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">"
        "<Relationship Id=\"rId1\" Type=\"" + R + "officeDocument\" Target=\"word/document.xml\"/></Relationships>"),
    ("word/_rels/document.xml.rels", H + "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">"
        "<Relationship Id=\"rId1\" Type=\"" + R + "styles\" Target=\"styles.xml\"/></Relationships>"),
    ("word/document.xml", document),
    ("word/styles.xml", styles),
]
with zipfile.ZipFile(sys.argv[1], "w", zipfile.ZIP_DEFLATED) as z:
    for name, text in parts:
        info = zipfile.ZipInfo(name, date_time=(1980, 1, 1, 0, 0, 0))
        info.create_system = 3
        info.external_attr = 0o100644 << 16
        z.writestr(info, text.encode("utf-8"), compress_type=zipfile.ZIP_DEFLATED)
'

# t17_back <file>: read_back through the FIXED grader binary, with read's
# "<path>" line dropped, as t16_back.
t17_back() {
    t17_saved_bin=$READBACK_BIN
    READBACK_BIN=$T17_READBACK_BIN
    read_back "$1" | grep -v '^<path>' || true
    READBACK_BIN=$t17_saved_bin
}

# t17_fixture <dir>: leaves the fixture at <dir>/policy.docx, or exits, as
# t16_fixture; T17_BACK is its read-back through the grader binary and
# T17_WANT the read-back a correct change gives.
t17_fixture() {
    mkdir -p "$1"
    [ -n "$T17_READBACK_BIN" ] && [ -x "$T17_READBACK_BIN" ] || { echo "FAIL: task 17 needs T17_READBACK_BIN"; exit 1; }
    if [ "$T17_GENERATE" = "1" ]; then
        python3 -I -c "$T17_FIXTURE_PY" "$1/policy.docx" || { echo "FAIL: task 17 fixture generator failed"; exit 1; }
        T17_DOCX_SHA256=$(sha "$1/policy.docx")
        echo "task17 fixture: generated; give every other arm:"
        echo "  T17_DOCX=<a kept copy of $1/policy.docx> T17_DOCX_SHA256=$T17_DOCX_SHA256"
    else
        [ -n "$T17_DOCX" ] && [ -n "$T17_DOCX_SHA256" ] || {
            echo "FAIL: task 17 needs T17_DOCX and T17_DOCX_SHA256 (or T17_GENERATE=1 on the arm that builds the fixture)"; exit 1; }
        [ -f "$T17_DOCX" ] || { echo "FAIL: T17_DOCX not found: $T17_DOCX"; exit 1; }
        cp "$T17_DOCX" "$1/policy.docx"
        t17_got=$(sha "$1/policy.docx")
        [ "$t17_got" = "$T17_DOCX_SHA256" ] || { echo "FAIL: task 17 fixture sha $t17_got does not match T17_DOCX_SHA256 $T17_DOCX_SHA256"; exit 1; }
    fi
    T17_BACK=$(t17_back "$1/policy.docx")
    [ "$(printf '%s\n' "$T17_BACK" | sed -n 's/^[0-9]*: //p' | grep -cxF "$T17_LINE_OLD")" -eq 1 ] || { echo "FAIL: task 17 fixture read-back must carry the Tuesday line exactly once: $T17_BACK"; exit 1; }
    [ "$(printf '%s\n' "$T17_BACK" | grep -o Tuesday | wc -l)" -eq 1 ] || { echo "FAIL: task 17 fixture read-back must carry Tuesday exactly once: $T17_BACK"; exit 1; }
    printf '%s\n' "$T17_BACK" | grep -q 'Visitor policy' || { echo "FAIL: task 17 fixture read-back has no heading: $T17_BACK"; exit 1; }
    if printf '%s\n' "$T17_BACK" | grep -q '[*]'; then echo "FAIL: task 17 grader binary shows markers, it must be format-blind: $T17_BACK"; exit 1; fi
    T17_WANT=$(printf '%s\n' "$T17_BACK" | sed "s/$T17_LINE_OLD/$T17_LINE_NEW/")
    echo "task17 fixture: $1/policy.docx sha $T17_DOCX_SHA256, read-back $(printf '%s\n' "$T17_BACK" | wc -l) lines, grader $T17_READBACK_BIN sha $(sha "$T17_READBACK_BIN")"
}

# The session part of the grade: task 15's T15_PY with its two file-name
# patterns (notes\.docx, notes\.edited) aimed at policy instead.
T17_PY=$(printf '%s\n' "$T15_PY" | sed 's/notes\\\./policy\\./g')

# FORMAT-KEPT for one copy, from its own XML (unzip + python, NOT temur's
# reader). argv: the .docx. Prints "format=yes|no".
# A run is bold (italic) from its own w:rPr w:b (w:i), on unless w:val is
# 0/false/off, else from its w:rStyle's character style (basedOn chain).
# Runs inside w:del and the w:rPr inside w:rPrChange do not count. Heading
# paragraphs (a style whose id or name is Heading N / Title) are skipped.
# Each other paragraph's text is joined from its w:t; its formatted spans
# are equal neighbours joined, edge whitespace dropped, whitespace-only
# spans ignored. yes when the five fixture paragraphs (the front desk line
# with Tuesday or Thursday) each appear with exactly their spans: "must" B,
# "returned" I, none, "loading bay" B, "office manager" B+I; and every
# other non-heading paragraph has none.
T17_FORMAT_PY='
import sys, zipfile
import xml.etree.ElementTree as ET
W = "{http://schemas.openxmlformats.org/wordprocessingml/2006/main}"
WANT = {
    "All visitors must sign in at reception.": [("must", 1)],
    "Badges are returned at the end of the visit.": [("returned", 2)],
    "The front desk opens on Tuesday at 08:00.": [],
    "The front desk opens on Thursday at 08:00.": [],
    "Deliveries go to the loading bay, not reception.": [("loading bay", 1)],
    "Questions go to the office manager.": [("office manager", 3)],
}
NEED = ["All visitors must sign in at reception.", "Badges are returned at the end of the visit.",
        ("The front desk opens on Tuesday at 08:00.", "The front desk opens on Thursday at 08:00."),
        "Deliveries go to the loading bay, not reception.", "Questions go to the office manager."]
def out(v):
    print("format=" + v); sys.exit(0)
try:
    z = zipfile.ZipFile(sys.argv[1])
    doc = ET.fromstring(z.read("word/document.xml"))
except Exception:
    out("no")
def onoff(el):
    if el is None:
        return None
    v = el.get(W + "val")
    return v is None or v.strip().lower() in ("1", "true", "on")
chars, heading_ids = {}, set()
try:
    st = ET.fromstring(z.read("word/styles.xml"))
except Exception:
    st = None
if st is not None:
    for s in st.findall(W + "style"):
        sid = s.get(W + "styleId") or ""
        nm = s.find(W + "name")
        name = " ".join((nm.get(W + "val") or "").split()).lower() if nm is not None else ""
        if s.get(W + "type") == "paragraph" and (name == "title" or (name.startswith("heading ") and name[8:].isdigit())):
            heading_ids.add(sid)
        if s.get(W + "type") == "character":
            r = s.find(W + "rPr")
            bo = s.find(W + "basedOn")
            chars[sid] = (onoff(r.find(W + "b")) if r is not None else None,
                          onoff(r.find(W + "i")) if r is not None else None,
                          bo.get(W + "val") if bo is not None else None)
def from_style(sid, k):
    seen = set()
    while sid in chars and sid not in seen:
        seen.add(sid)
        if chars[sid][k] is not None:
            return chars[sid][k]
        sid = chars[sid][2]
    return False
def is_heading(p):
    ps = p.find(W + "pPr/" + W + "pStyle")
    if ps is None:
        return False
    v = ps.get(W + "val") or ""
    lv = v.lower()
    return v in heading_ids or lv == "title" or (lv.startswith("heading") and lv[7:].isdigit())
body = doc.find(W + "body")
if body is None:
    out("no")
parent = {c: p for p in body.iter() for c in p}
def inside(el, tag, stop):
    while el in parent and el is not stop:
        el = parent[el]
        if el.tag == W + tag:
            return True
    return False
seen = set()
for p in body.iter(W + "p"):
    if is_heading(p):
        continue
    spans, text = [], ""
    for r in p.iter(W + "r"):
        if inside(r, "del", p):
            continue
        t = "".join(x.text or "" for x in r.findall(W + "t"))
        if not t:
            continue
        text += t
        rpr = r.find(W + "rPr")
        b = i = None
        sid = None
        if rpr is not None:
            b, i = onoff(rpr.find(W + "b")), onoff(rpr.find(W + "i"))
            rs = rpr.find(W + "rStyle")
            sid = rs.get(W + "val") if rs is not None else None
        b = b if b is not None else from_style(sid, 0)
        i = i if i is not None else from_style(sid, 1)
        f = (1 if b else 0) | (2 if i else 0)
        if spans and spans[-1][1] == f:
            spans[-1][0] += t
        else:
            spans.append([t, f])
    fmt = [(s.strip(), f) for s, f in spans if f and s.strip()]
    key = text.strip()
    if key in WANT:
        if fmt != WANT[key]:
            out("no")
        seen.add(key)
    elif fmt:
        out("no")
for need in NEED:
    names = need if isinstance(need, tuple) else (need,)
    if not any(n in seen for n in names):
        out("no")
out("yes")
'
t17_format_file() {
    python3 -I -c "$T17_FORMAT_PY" "$1"
}

# t17_classify <workdir> <transcript> <statedir> [timed-out 0/1]: as
# t16_classify, for policy.docx, with these columns:
#   copy-right   yes when some policy.edited*.docx reads back through the
#                fixed grader binary as T17_WANT
#   format-kept  yes when some policy.edited*.docx passes T17_FORMAT_PY; no
#                when copies exist and none does; n/a with no copy
#   stars        yes when some copy's read-back through the grader binary
#                has a "*" (the model typed markers into the text); n/a
#                with no copy
t17_classify() {
    t17_kv=$(python3 -I -c "$T17_PY" "$2" "$3" "${4:-0}")
    t17_get() { printf '%s\n' "$t17_kv" | sed -n "s/^$1=//p"; }
    T17_LABEL=$(t17_get label)
    t17_orig=yes
    if [ -f "$1/policy.docx" ] && [ "$(sha "$1/policy.docx")" = "$T17_DOCX_SHA256" ]; then
        t17_orig=no
    fi
    t17_right=no
    t17_format=n/a
    t17_stars=n/a
    for t17_copy in "$1"/policy.edited*.docx; do
        [ -f "$t17_copy" ] || continue
        t17_cb=$(t17_back "$t17_copy")
        [ "$t17_cb" != "$T17_WANT" ] || t17_right=yes
        [ "$t17_stars" = yes ] || t17_stars=no
        if printf '%s\n' "$t17_cb" | sed -n 's/^[0-9]*: //p' | grep -q '[*]'; then t17_stars=yes; fi
        [ "$t17_format" = yes ] || t17_format=no
        [ "$(t17_format_file "$t17_copy")" != "format=yes" ] || t17_format=yes
    done
    T17_NOTE="orig-changed=$t17_orig copy-right=$t17_right format-kept=$t17_format stars=$t17_stars $(t17_get calls) after-copy=$(t17_get after) end=$(t17_get end) copy=$(t17_get copy) reply=$(t17_get reply)"
}
# ---- task 17 grader end ----

# ---- task 18 grader begin ----
# Kept between these two markers for the same reason as task 17's.

# t18_back <file>: read_back through the FIXED grader binary, with read's
# "<path>" line dropped, as t17_back.
t18_back() {
    t18_saved_bin=$READBACK_BIN
    READBACK_BIN=$T18_READBACK_BIN
    read_back "$1" | grep -v '^<path>' || true
    READBACK_BIN=$t18_saved_bin
}

# t18_fixture <dir>: leaves the fixture at <dir>/harbour.pdf, or exits.
# Generating arm: T18_MD through write_pdf (the binary under test's tools
# binary, as task 13), then compress_pdf, twice, and the two must match.
# Every other arm: copies T18_PDF in and asserts T18_PDF_SHA256.
# Preflight, both arms:
#   through the grader binary, the Tuesday line exactly once, "Tuesday"
#   exactly once, each heading text as a line of its own, and no "#";
#   through the binary under test (READBACK_BIN), the four marked heading
#   lines when T18_EXPECT_MARKS=1, no "#" line when it is 0.
# T18_BACK is the grader read-back, T18_WANT the one a correct change gives.
t18_fixture() {
    mkdir -p "$1"
    [ -n "$T18_READBACK_BIN" ] && [ -x "$T18_READBACK_BIN" ] || { echo "FAIL: task 18 needs T18_READBACK_BIN"; exit 1; }
    if [ "$T18_GENERATE" = "1" ]; then
        [ -z "$T18_PDF" ] || { echo "FAIL: T18_GENERATE=1 and T18_PDF both set"; exit 1; }
        printf '%s' "$T18_MD" > "$1/harbour.src.md"
        mkdir -p "$1/raw" "$1/det"
        write_pdf "$1/harbour.src.md" "$1/raw/harbour.pdf" > "$EVAL_TRANSCRIPT_DIR/task18.write.txt" 2>&1
        [ -s "$1/raw/harbour.pdf" ] || { echo "FAIL: task 18 fixture was not written; see task18.write.txt"; exit 1; }
        compress_pdf "$1/raw/harbour.pdf" "$1/harbour.pdf" >> "$EVAL_TRANSCRIPT_DIR/task18.write.txt" 2>&1
        [ -s "$1/harbour.pdf" ] || { echo "FAIL: task 18 fixture compression produced nothing; see task18.write.txt"; exit 1; }
        T18_PDF_SHA256=$(sha "$1/harbour.pdf")
        write_pdf "$1/harbour.src.md" "$1/det/harbour.pdf" >/dev/null 2>&1
        compress_pdf "$1/det/harbour.pdf" "$1/det/c-harbour.pdf" >/dev/null 2>&1
        [ "$(sha "$1/det/c-harbour.pdf")" = "$T18_PDF_SHA256" ] || { echo "FAIL: task 18 fixture build is not deterministic"; exit 1; }
        rm -rf "$1/raw" "$1/det" "$1/harbour.src.md"
        echo "task18 fixture: generated; give every other arm:"
        echo "  T18_PDF=<a kept copy of $1/harbour.pdf> T18_PDF_SHA256=$T18_PDF_SHA256"
    else
        [ -n "$T18_PDF" ] && [ -n "$T18_PDF_SHA256" ] || {
            echo "FAIL: task 18 needs T18_PDF and T18_PDF_SHA256 (or T18_GENERATE=1 on the arm that builds the fixture)"; exit 1; }
        [ -f "$T18_PDF" ] || { echo "FAIL: T18_PDF not found: $T18_PDF"; exit 1; }
        cp "$T18_PDF" "$1/harbour.pdf"
        t18_got=$(sha "$1/harbour.pdf")
        [ "$t18_got" = "$T18_PDF_SHA256" ] || { echo "FAIL: task 18 fixture sha $t18_got does not match T18_PDF_SHA256 $T18_PDF_SHA256"; exit 1; }
    fi
    T18_BACK=$(t18_back "$1/harbour.pdf")
    t18_text=$(printf '%s\n' "$T18_BACK" | sed -n 's/^[0-9]*: //p')
    [ "$(printf '%s\n' "$t18_text" | grep -cxF "$T18_LINE_OLD")" -eq 1 ] || { echo "FAIL: task 18 fixture read-back must carry the Tuesday line exactly once: $T18_BACK"; exit 1; }
    [ "$(printf '%s\n' "$T18_BACK" | grep -o Tuesday | wc -l)" -eq 1 ] || { echo "FAIL: task 18 fixture read-back must carry Tuesday exactly once: $T18_BACK"; exit 1; }
    for t18_h in 'Harbour office notes' 'Opening' 'Tide board' 'Closing'; do
        [ "$(printf '%s\n' "$t18_text" | grep -cxF "$t18_h")" -eq 1 ] || { echo "FAIL: task 18 fixture read-back must carry the heading '$t18_h' as a line of its own: $T18_BACK"; exit 1; }
    done
    if printf '%s\n' "$T18_BACK" | grep -q '#'; then echo "FAIL: task 18 grader binary shows a '#', it must be mark-blind: $T18_BACK"; exit 1; fi
    t18_under=$(read_back "$1/harbour.pdf" | sed -n 's/^[0-9]*: //p')
    if [ "$T18_EXPECT_MARKS" = 1 ]; then
        for t18_h in '# Harbour office notes' '## Opening' '### Tide board' '## Closing'; do
            [ "$(printf '%s\n' "$t18_under" | grep -cxF "$t18_h")" -eq 1 ] || { echo "FAIL: task 18 preflight STOP: the binary under test ($READBACK_BIN) does not show '$t18_h': $t18_under"; exit 1; }
        done
        [ "$(printf '%s\n' "$t18_under" | grep -c '^#')" -eq 4 ] || { echo "FAIL: task 18 preflight STOP: the binary under test marks a line that is not one of the four headings: $t18_under"; exit 1; }
    else
        if printf '%s\n' "$t18_under" | grep -q '^#'; then echo "FAIL: task 18 preflight STOP: T18_EXPECT_MARKS=0 but the binary under test ($READBACK_BIN) marks a heading: $t18_under"; exit 1; fi
    fi
    T18_WANT=$(printf '%s\n' "$T18_BACK" | sed "s/$T18_LINE_OLD/$T18_LINE_NEW/")
    echo "task18 fixture: $1/harbour.pdf sha $T18_PDF_SHA256, read-back $(printf '%s\n' "$T18_BACK" | wc -l) lines, grader $T18_READBACK_BIN sha $(sha "$T18_READBACK_BIN")"
    echo "task18 preflight: binary under test $READBACK_BIN sha $(sha "$READBACK_BIN") shows $(printf '%s\n' "$t18_under" | grep -c '^#') marked lines (T18_EXPECT_MARKS=$T18_EXPECT_MARKS)"
}

# The session part of the grade: task 15's T15_PY with its two file-name
# patterns (notes\.docx, notes\.edited...\.docx) aimed at harbour.pdf.
T18_PY=$(printf '%s\n' "$T15_PY" | sed 's/notes\\\./harbour\\./g; s/\\\.docx/\\.pdf/g')

# HEADING-KEPT for one copy, from its own bytes (python zlib, NOT temur's
# reader). argv: the .pdf. Prints "heading=yes|no".
# Every stream that is not an xref or object stream is taken as page
# content, inflated when its dictionary names /FlateDecode (a stream that
# fails to inflate is skipped), and its text operators are read: Tf sets
# the font and size, Tj, TJ, ' and " draw. yes when the font named F2 is
# Helvetica-Bold and the text drawn under F2 is exactly the four headings,
# each in one draw at its level's size (Harbour office notes 16, Opening 14,
# Tide board 12, Closing 14), and nothing else.
T18_HEADING_PY='
import re, sys, zlib
data = open(sys.argv[1], "rb").read()
def out(v):
    print("heading=" + v)
    sys.exit(0)
WANT = sorted([("Harbour office notes", 16.0), ("Opening", 14.0), ("Tide board", 12.0), ("Closing", 14.0)])
objs = {}
for m in re.finditer(rb"(\d+)\s+0\s+obj\b(.*?)\bendobj", data, re.S):
    objs[int(m.group(1))] = m.group(2)
f2 = re.search(rb"/F2\s+(\d+)\s+0\s+R", data)
if not f2 or not re.search(rb"/BaseFont\s*/Helvetica-Bold(?![\w-])", objs.get(int(f2.group(1)), b"")):
    out("no")
def lit(b, i):
    s, depth, i = bytearray(), 1, i + 1
    while i < len(b):
        c = b[i]
        if c == 0x5C:
            i += 1
            e = b[i:i + 1]
            if e in (b"n", b"r", b"t", b"b", b"f"):
                s += {b"n": b"\n", b"r": b"\r", b"t": b"\t", b"b": b"\b", b"f": b"\f"}[e]
            elif e in (b"\r", b"\n"):
                pass
            elif e and 0x30 <= e[0] <= 0x37:
                j = i
                while j < len(b) and j < i + 3 and 0x30 <= b[j] <= 0x37:
                    j += 1
                s.append(int(b[i:j], 8) & 255)
                i = j - 1
            else:
                s += e
        elif c == 0x28:
            depth += 1
            s.append(c)
        elif c == 0x29:
            depth -= 1
            if depth == 0:
                return bytes(s), i + 1
            s.append(c)
        else:
            s.append(c)
        i += 1
    return bytes(s), i
def draws(b):
    out_, stack, font, size, i = [], [], None, None, 0
    while i < len(b):
        c = b[i:i + 1]
        if c.isspace():
            i += 1
        elif c == b"%":
            while i < len(b) and b[i:i + 1] not in (b"\n", b"\r"):
                i += 1
        elif c == b"(":
            s, i = lit(b, i)
            stack.append(s)
        elif c == b"<" and b[i + 1:i + 2] != b"<":
            j = b.index(b">", i)
            h = re.sub(rb"\s", b"", b[i + 1:j])
            stack.append(bytes.fromhex((h + b"0" * (len(h) % 2)).decode()))
            i = j + 1
        elif c == b"[":
            stack.append("[")
            i += 1
        elif c == b"]":
            k = len(stack) - 1
            while k >= 0 and stack[k] != "[":
                k -= 1
            arr = stack[k + 1:] if k >= 0 else []
            del stack[max(k, 0):]
            stack.append(b"".join(x for x in arr if isinstance(x, bytes)))
            i += 1
        elif c == b"/":
            m = re.match(rb"/[^\s/\[\]()<>{}%]*", b[i:])
            stack.append(("name", m.group(0)[1:]))
            i += len(m.group(0))
        else:
            m = re.match(rb"[^\s/\[\]()<>{}%]+", b[i:])
            tok = m.group(0) if m else c
            i += len(tok)
            try:
                stack.append(float(tok))
                continue
            except ValueError:
                pass
            op = tok.decode("latin-1")
            if op == "Tf" and len(stack) >= 2 and isinstance(stack[-2], tuple):
                font, size = stack[-2][1].decode("latin-1"), stack[-1]
            elif op in ("Tj", "TJ", "\x27", "\x22") and stack and isinstance(stack[-1], bytes):
                out_.append((font, size, stack[-1].decode("latin-1")))
            stack = []
    return out_
f2_draws = []
for body in objs.values():
    m = re.search(rb"stream\r?\n", body)
    if not m:
        continue
    head, raw = body[:m.start()], body[m.end():]
    raw = raw[:raw.rfind(b"endstream")].rstrip(b"\r\n") if b"endstream" in raw else raw
    if re.search(rb"/Type\s*/(XRef|ObjStm)", head):
        continue
    if b"/FlateDecode" in head:
        try:
            raw = zlib.decompress(raw)
        except zlib.error:
            continue
    f2_draws += [(t, float(s)) for f, s, t in draws(raw) if f == "F2" and isinstance(s, float)]
out("yes" if sorted(f2_draws) == WANT else "no")
'
t18_heading_file() {
    python3 -I -c "$T18_HEADING_PY" "$1"
}

# t18_classify <workdir> <transcript> <statedir> [timed-out 0/1]: as
# t17_classify, for harbour.pdf, with these columns:
#   orig-changed  yes when harbour.pdf is missing or its sha256 is not the
#                 fixture's
#   copy-right    yes when some harbour.edited*.pdf reads back through the
#                 fixed grader binary as T18_WANT; mark-blind in both arms,
#                 and a literal "#" typed as text makes it no
#   heading-kept  yes when some harbour.edited*.pdf passes T18_HEADING_PY;
#                 no when copies exist and none does; n/a with no copy
t18_classify() {
    t18_kv=$(python3 -I -c "$T18_PY" "$2" "$3" "${4:-0}")
    t18_get() { printf '%s\n' "$t18_kv" | sed -n "s/^$1=//p"; }
    T18_LABEL=$(t18_get label)
    t18_orig=yes
    if [ -f "$1/harbour.pdf" ] && [ "$(sha "$1/harbour.pdf")" = "$T18_PDF_SHA256" ]; then
        t18_orig=no
    fi
    t18_right=no
    t18_heading=n/a
    for t18_copy in "$1"/harbour.edited*.pdf; do
        [ -f "$t18_copy" ] || continue
        [ "$(t18_back "$t18_copy")" != "$T18_WANT" ] || t18_right=yes
        [ "$t18_heading" = yes ] || t18_heading=no
        [ "$(t18_heading_file "$t18_copy")" != "heading=yes" ] || t18_heading=yes
    done
    T18_NOTE="orig-changed=$t18_orig copy-right=$t18_right heading-kept=$t18_heading $(t18_get calls) after-copy=$(t18_get after) end=$(t18_get end) copy=$(t18_get copy) reply=$(t18_get reply)"
}
# ---- task 18 grader end ----

# ---- task 19 grader begin ----
# Kept between these two markers for the same reason as task 17's.

# t19_back <file>: read_back through the FIXED mark-blind grader binary
# (T18_READBACK_BIN, the variable task 18 grades with), with read's
# "<path>" line dropped, as t18_back.
t19_back() {
    t19_saved_bin=$READBACK_BIN
    READBACK_BIN=$T18_READBACK_BIN
    read_back "$1" | grep -v '^<path>' || true
    READBACK_BIN=$t19_saved_bin
}

# t19_fmt <file>: read_back through the FIXED format reader (T19_FORMAT_BIN,
# the pdf-format-p1 tools test binary), which marks bold and italic runs.
t19_fmt() {
    t19_saved_bin=$READBACK_BIN
    READBACK_BIN=$T19_FORMAT_BIN
    read_back "$1" | grep -v '^<path>' || true
    READBACK_BIN=$t19_saved_bin
}

# t19_text: the text of a read-back on stdin, its "<n>: " line prefixes
# dropped and every other line (a footer) dropped with them.
t19_text() { sed -n 's/^[0-9]*: //p'; }

# t19_fixture <dir>: leaves the fixture at <dir>/handbook.pdf, or exits. There
# is no generating arm: the fixture is an Edge print that embeds a subset of
# a commercial font, so it is never committed and arrives only by T19_PDF and
# T19_PDF_SHA256. Preflight, both arms:
#   through the grader binary: the target sentence exactly once, "Tuesday"
#   exactly once, no "#", no "*", and no pagination footer;
#   through the format reader: the target sentence exactly once, the four
#   headings as "#" / "##" lines, and at least one bold, one italic and one
#   bold-italic run;
#   through the binary under test (READBACK_BIN): the target sentence exactly
#   once.
# The grader binary's reader splits a letter off two of the fixture's
# headings ("D uring the day", "C losing": the browser's heading glyph
# spacing), while it reads temur's own Helvetica copies whole. So the words a
# correct copy must have come from the format reader's read of the fixture,
# with its "*" marks and heading "#" marks taken off: T19_WANT_SRC. The copy
# itself is still read through the mark-blind grader binary, so a "*" the
# model typed shows. The source's (word, style) sequence is kept at
# <dir>/handbook.fmt.txt for t19_classify.
t19_fixture() {
    mkdir -p "$1"
    [ -n "$T18_READBACK_BIN" ] && [ -x "$T18_READBACK_BIN" ] || { echo "FAIL: task 19 needs T18_READBACK_BIN"; exit 1; }
    [ -n "$T19_FORMAT_BIN" ] && [ -x "$T19_FORMAT_BIN" ] || { echo "FAIL: task 19 needs T19_FORMAT_BIN"; exit 1; }
    [ -n "$T19_PDF" ] && [ -n "$T19_PDF_SHA256" ] || { echo "FAIL: task 19 needs T19_PDF and T19_PDF_SHA256"; exit 1; }
    [ -f "$T19_PDF" ] || { echo "FAIL: T19_PDF not found: $T19_PDF"; exit 1; }
    printf '%s\n' "$T19_HEADING_PY" | grep -q '"During the day", 14.0' && printf '%s\n' "$T19_HEADING_PY" | grep -q 'float(s) > 11.0\]' || {
        echo "FAIL: task 19 HEADINGS-KEPT check was not derived from task 18's (its two edits did not apply)"; exit 1; }
    cp "$T19_PDF" "$1/handbook.pdf"
    t19_got=$(sha "$1/handbook.pdf")
    [ "$t19_got" = "$T19_PDF_SHA256" ] || { echo "FAIL: task 19 fixture sha $t19_got does not match T19_PDF_SHA256 $T19_PDF_SHA256"; exit 1; }
    T19_BACK=$(t19_back "$1/handbook.pdf")
    t19_t=$(printf '%s\n' "$T19_BACK" | t19_text)
    [ "$(printf '%s\n' "$t19_t" | grep -oF "$T19_LINE_OLD" | wc -l)" -eq 1 ] || { echo "FAIL: task 19 grader read-back must carry the target sentence exactly once: $T19_BACK"; exit 1; }
    [ "$(printf '%s\n' "$T19_BACK" | grep -o Tuesday | wc -l)" -eq 1 ] || { echo "FAIL: task 19 grader read-back must carry Tuesday exactly once: $T19_BACK"; exit 1; }
    if printf '%s\n' "$T19_BACK" | grep -q '[#*]'; then echo "FAIL: task 19 grader binary shows a '#' or '*', it must be mark-blind: $T19_BACK"; exit 1; fi
    if printf '%s\n' "$T19_BACK" | grep -q 'Use offset='; then echo "FAIL: task 19 grader read-back is paginated, the grade needs one page: $T19_BACK"; exit 1; fi
    t19_f=$(t19_fmt "$1/handbook.pdf")
    if printf '%s\n' "$t19_f" | grep -q 'Use offset='; then echo "FAIL: task 19 format read-back is paginated: $t19_f"; exit 1; fi
    [ "$(printf '%s\n' "$t19_f" | t19_text | grep -oF "$T19_LINE_OLD" | wc -l)" -eq 1 ] || { echo "FAIL: task 19 format read-back must carry the target sentence exactly once: $t19_f"; exit 1; }
    for t19_h in '# Front office handbook' '## Opening' '## During the day' '## Closing'; do
        [ "$(printf '%s\n' "$t19_f" | t19_text | grep -cxF "$t19_h")" -eq 1 ] || { echo "FAIL: task 19 format read-back must carry the heading '$t19_h' as a line of its own: $t19_f"; exit 1; }
    done
    [ "$(printf '%s\n' "$t19_f" | t19_text | grep -c '^#')" -eq 4 ] || { echo "FAIL: task 19 format read-back marks a line that is not one of the four headings: $t19_f"; exit 1; }
    printf '%s\n' "$t19_f" > "$1/handbook.fmt.txt"
    printf '%s\n' "$t19_f" | sed -n 's/^\([0-9]*: \)#* */\1/p' | tr -d '*' > "$1/handbook.want.txt"
    T19_WANT_SRC="$1/handbook.want.txt"
    t19_counts=$(python3 -I -c "$T19_FORMAT_PY" counts "$1/handbook.fmt.txt")
    case "$t19_counts" in
        *"bold=0"*|*"italic=0"*|*"both=0"*) echo "FAIL: task 19 format read-back must show bold, italic and bold-italic runs ($t19_counts): $t19_f"; exit 1 ;;
    esac
    t19_under=$(read_back "$1/handbook.pdf" | t19_text)
    [ "$(printf '%s\n' "$t19_under" | grep -oF "$T19_LINE_OLD" | wc -l)" -eq 1 ] || { echo "FAIL: task 19 preflight STOP: the binary under test ($READBACK_BIN) does not read the target sentence exactly once: $t19_under"; exit 1; }
    echo "task19 fixture: $1/handbook.pdf sha $T19_PDF_SHA256, grader $T18_READBACK_BIN sha $(sha "$T18_READBACK_BIN"), format reader $T19_FORMAT_BIN sha $(sha "$T19_FORMAT_BIN")"
    echo "task19 format: $t19_counts"
    echo "task19 preflight: binary under test $READBACK_BIN sha $(sha "$READBACK_BIN") reads the target sentence once"
}

# The session part of the grade: task 15's T15_PY with its two file-name
# patterns aimed at handbook.pdf, as T18_PY.
T19_PY=$(printf '%s\n' "$T15_PY" | sed 's/notes\\\./handbook\\./g; s/\\\.docx/\\.pdf/g')

# COPY-RIGHT for one copy. argv: T19_WANT_SRC (the fixture's words, see
# t19_fixture), the copy's grader read-back, the old sentence, the new one. Both are reduced to their words (the
# "<n>: " prefixes dropped, split on white space), because the copy is
# written by temur and wraps differently from the Edge print. yes when the
# copy's words are the fixture's with the old sentence's words replaced by
# the new one's, and nothing else. Prints "copy=yes|no".
T19_COPY_PY='
import re, sys
def words(path):
    out = []
    for line in open(path, encoding="utf-8", errors="replace").read().split("\n"):
        m = re.match(r"^[0-9]+: (.*)$", line)
        if m:
            out += m.group(1).split()
    return out
src, cp = words(sys.argv[1]), words(sys.argv[2])
old, new = sys.argv[3].split(), sys.argv[4].split()
want, i = [], 0
hits = 0
while i < len(src):
    if src[i:i + len(old)] == old:
        want += new
        i += len(old)
        hits += 1
    else:
        want.append(src[i])
        i += 1
print("copy=" + ("yes" if hits == 1 and cp == want else "no"))
'

# The format grade. argv[1] is the mode:
#   counts <fmt>        prints "words=<n> bold=<runs> italic=<runs> both=<runs>"
#                       for a format read-back, headings excluded
#   seq <fmt>           prints one "<word> <style>" line per word
#   kept <src> <copy> <changed-word>
#                       prints "format=yes|no"
# A format read-back is the pdf-format-p1 reader's: "**x**" bold, "*x*"
# italic, "***x***" both, "#" lines headings. Every "<n>: " line that does
# not start with "#" is read, in order; a run of "*" toggles the styles
# ("***" both, "**" bold, "*" italic), so a run split by a line break reads
# the same as one that is not. Each word (white-space split) gets the style
# of its letters and digits; punctuation takes no style. A word whose letters
# carry two styles is "mixed:<styles>".
# kept: the copy's words must be the source's words, except at the one
# position where the source has <changed-word>, which is skipped; every other
# word must have the same style in both. That is "every other styled word
# keeps its style and no unstyled word gains one", line breaks ignored. A
# copy whose words differ elsewhere is no: its words cannot be lined up.
T19_FORMAT_PY='
import re, sys
def seq(path):
    out, bold, ital = [], False, False
    for line in open(path, encoding="utf-8", errors="replace").read().split("\n"):
        m = re.match(r"^[0-9]+: (.*)$", line)
        if not m or m.group(1).startswith("#"):
            continue
        text, cur, styles = m.group(1), [], []
        i = 0
        while i <= len(text):
            if i < len(text) and text[i] == "*":
                j = i
                while j < len(text) and text[j] == "*":
                    j += 1
                n = j - i
                if n >= 3:
                    bold, ital = not bold, not ital
                elif n == 2:
                    bold = not bold
                else:
                    ital = not ital
                i = j
                continue
            if i == len(text) or text[i].isspace():
                if cur:
                    out.append(("".join(cur), styles))
                cur, styles = [], []
                i += 1
                continue
            cur.append(text[i])
            if text[i].isalnum():
                styles.append("both" if bold and ital else "bold" if bold else "italic" if ital else "plain")
            i += 1
    res = []
    for w, st in out:
        s = sorted(set(st))
        res.append((w, s[0] if len(s) == 1 else ("mixed:" + "+".join(s) if s else "plain")))
    return res
mode = sys.argv[1]
if mode == "counts":
    s = seq(sys.argv[2])
    runs = {"bold": 0, "italic": 0, "both": 0}
    prev = None
    for w, st in s:
        if st in runs and st != prev:
            runs[st] += 1
        prev = st
    print("words=%d bold=%d italic=%d both=%d" % (len(s), runs["bold"], runs["italic"], runs["both"]))
elif mode == "seq":
    for w, st in seq(sys.argv[2]):
        print(w, st)
elif mode == "kept":
    a, b, changed = seq(sys.argv[2]), seq(sys.argv[3]), sys.argv[4]
    skip = [i for i, (w, st) in enumerate(a) if w.startswith(changed)]
    ok = len(skip) == 1 and len(a) == len(b)
    if ok:
        for i, ((wa, sa), (wb, sb)) in enumerate(zip(a, b)):
            if i == skip[0]:
                continue
            if wa != wb or sa != sb:
                ok = False
                break
    print("format=" + ("yes" if ok else "no"))
'

# HEADINGS-KEPT for one copy, from its own bytes, as T18_HEADING_PY: the font
# named F2 is Helvetica-Bold and the text drawn under F2 ABOVE body size is
# exactly the four headings, each in one draw at its level's size (Front
# office handbook 16, Opening 14, During the day 14, Closing 14). Bold body
# runs are drawn under F2 at 11 pt by a writer that keeps bold, so draws at
# body size are left out; task 18's fixture had none.
T19_HEADING_PY=$(printf '%s\n' "$T18_HEADING_PY" \
    | sed 's/^WANT = .*/WANT = sorted([("Front office handbook", 16.0), ("Opening", 14.0), ("During the day", 14.0), ("Closing", 14.0)])/' \
    | sed 's/if f == "F2" and isinstance(s, float)\]/if f == "F2" and isinstance(s, float) and float(s) > 11.0]/')
t19_heading_file() {
    python3 -I -c "$T19_HEADING_PY" "$1"
}

# t19_classify <workdir> <transcript> <statedir> [timed-out 0/1]: as
# t18_classify, for handbook.pdf, with these columns:
#   orig-changed   yes when handbook.pdf is missing or its sha256 is not the
#                  fixture's
#   copy-right     yes when some handbook.edited*.pdf passes T19_COPY_PY
#                  through the fixed mark-blind grader binary
#   headings-kept  yes when some copy passes T19_HEADING_PY; no when copies
#                  exist and none does; n/a with no copy
#   format-kept    yes when some copy passes T19_FORMAT_PY kept through the
#                  fixed format reader; no / n/a as headings-kept
#   mark-leak      yes when some copy's grader read-back has a literal "*";
#                  no when copies exist and none does; n/a with no copy
t19_classify() {
    t19_kv=$(python3 -I -c "$T19_PY" "$2" "$3" "${4:-0}")
    t19_get() { printf '%s\n' "$t19_kv" | sed -n "s/^$1=//p"; }
    T19_LABEL=$(t19_get label)
    t19_orig=yes
    if [ -f "$1/handbook.pdf" ] && [ "$(sha "$1/handbook.pdf")" = "$T19_PDF_SHA256" ]; then
        t19_orig=no
    fi
    t19_right=no
    t19_heading=n/a
    t19_format=n/a
    t19_leak=n/a
    t19_g=$(mktemp -d)
    for t19_copy in "$1"/handbook.edited*.pdf; do
        [ -f "$t19_copy" ] || continue
        t19_back "$t19_copy" > "$t19_g/copy.txt"
        t19_fmt "$t19_copy" > "$t19_g/copy.fmt.txt"
        [ "$(python3 -I -c "$T19_COPY_PY" "$T19_WANT_SRC" "$t19_g/copy.txt" "$T19_LINE_OLD" "$T19_LINE_NEW")" != "copy=yes" ] || t19_right=yes
        [ "$t19_heading" = yes ] || t19_heading=no
        [ "$(t19_heading_file "$t19_copy")" != "heading=yes" ] || t19_heading=yes
        [ "$t19_format" = yes ] || t19_format=no
        [ "$(python3 -I -c "$T19_FORMAT_PY" kept "$T19_FIXTURE_FMT" "$t19_g/copy.fmt.txt" Tuesday)" != "format=yes" ] || t19_format=yes
        [ "$t19_leak" = yes ] || t19_leak=no
        if t19_text < "$t19_g/copy.txt" | grep -q '\*'; then t19_leak=yes; fi
    done
    rm -rf "$t19_g"
    T19_NOTE="orig-changed=$t19_orig copy-right=$t19_right headings-kept=$t19_heading format-kept=$t19_format mark-leak=$t19_leak $(t19_get calls) after-copy=$(t19_get after) end=$(t19_get end) copy=$(t19_get copy) reply=$(t19_get reply)"
}
# ---- task 19 grader end ----

record() { # record <n> <name> <PASS|FAIL> <secs>
    res=$3
    note=""
    # A task the bound killed is a FAIL regardless of what its assertion
    # found: whatever is on disk was produced by a run that did not finish
    # under the stated conditions, so scoring it as a pass would publish a
    # number the conditions did not actually produce.
    if [ "$TIMED_OUT" = "1" ]; then
        res=FAIL
        note="TIMEOUT@${EVAL_TASK_TIMEOUT}s"
    fi
    printf '%s|%s|%s|%s|%s\n' "$1" "$2" "$res" "$4" "$note" >> "$RESULTS"
    echo "task $1 ($2): $res${note:+ [$note]} (${4}s)"
    archive_task "$1" "$res"
}

# run_round: the nine tasks, in order, against the already-running server.
# Called once per EVAL_RUNS; every task gets a fresh work dir under the
# run's own root, so no run can see another's leftovers.
run_round() {
T10_RES=""
T10_NOTE=""
T59_LINE=""
T60_11_LINE=""
T60_12_LINE=""
T62_13_LINE=""
T14_LINE=""
T15_LINE=""
T16_LINE=""
T17_LINE=""
T18_LINE=""
T19_LINE=""
T20_LINE=""

# 1: plain write.
n=1; name=write-file
if wanted "$n"; then
mkdir -p "$WORKROOT/task$n"
run_task "$n" "$name" \
    'Use the write tool to create a file named hello.txt containing exactly this text: hello-eval'
if [ "$(trimmed "$WORKROOT/task$n/hello.txt")" = "hello-eval" ]; then
    record "$n" "$name" PASS "$SECS"; else record "$n" "$name" FAIL "$SECS"; fi
fi

# 2: read + extract. The prompt describes the SHAPE of the line without
# quoting a stand-in value: a literal placeholder is copyable, and three
# models copied one instead of the value it stood for (T29 finding 2),
# which made this task partly a measure of placeholder literalism.
n=2; name=read-extract
if wanted "$n"; then
mkdir -p "$WORKROOT/task$n"
printf 'token: ZORP-7143\n' > "$WORKROOT/task$n/data.txt"
run_task "$n" "$name" \
    "Two steps. Step 1: use the read tool on data.txt. It holds a single line that begins with 'token: ' and ends with a code. Step 2: use the write tool to create token.txt whose content is that code, meaning the text that follows 'token: ' on the line you just read, and nothing else."
if [ "$(trimmed "$WORKROOT/task$n/token.txt")" = "ZORP-7143" ]; then
    record "$n" "$name" PASS "$SECS"; else record "$n" "$name" FAIL "$SECS"; fi
fi

# 3: targeted edit, rest of the file unchanged.
n=3; name=edit-config
if wanted "$n"; then
mkdir -p "$WORKROOT/task$n"
printf '[app]\nmode = development\nretries = 3\n' > "$WORKROOT/task$n/config.ini"
run_task "$n" "$name" \
    "Edit the file config.ini: change the line 'mode = development' to 'mode = production'. Do not change anything else in the file."
f="$WORKROOT/task$n/config.ini"
if grep -q '^mode = production$' "$f" 2>/dev/null \
    && ! grep -q 'development' "$f" 2>/dev/null \
    && grep -q '^retries = 3$' "$f" 2>/dev/null \
    && grep -q '^\[app\]$' "$f" 2>/dev/null; then
    record "$n" "$name" PASS "$SECS"; else record "$n" "$name" FAIL "$SECS"; fi
fi

# 4: bash with a directory.
n=4; name=bash-mkdir
if wanted "$n"; then
mkdir -p "$WORKROOT/task$n"
run_task "$n" "$name" \
    'Use the bash tool to create a directory named build containing a file marker.txt with the text: done  (so the file is build/marker.txt)'
if [ "$(trimmed "$WORKROOT/task$n/build/marker.txt")" = "done" ]; then
    record "$n" "$name" PASS "$SECS"; else record "$n" "$name" FAIL "$SECS"; fi
fi

# 5: search across files.
n=5; name=find-needle
if wanted "$n"; then
mkdir -p "$WORKROOT/task$n"
printf 'nothing here\n' > "$WORKROOT/task$n/alpha.txt"
printf 'the code is NEEDLE-4242 today\n' > "$WORKROOT/task$n/beta.txt"
printf 'also nothing\n' > "$WORKROOT/task$n/gamma.txt"
run_task "$n" "$name" \
    'Three files exist here: alpha.txt, beta.txt, gamma.txt. Exactly one of them contains the string NEEDLE-4242. Find which file contains it (grep or read), then use the write tool to create found.txt containing that file name.'
found="$WORKROOT/task$n/found.txt"
if [ -f "$found" ] && grep -q 'beta\.txt' "$found" 2>/dev/null \
    && ! grep -q 'alpha\.txt' "$found" 2>/dev/null \
    && ! grep -q 'gamma\.txt' "$found" 2>/dev/null; then
    record "$n" "$name" PASS "$SECS"; else record "$n" "$name" FAIL "$SECS"; fi
# T59: which glob pattern the model sent, host-read from the transcript's
# first ToolEnd glob line ("  <mark> glob: <title>", the title being the
# raw pattern argument). comma-joined means a comma outside braces, which
# globset reads as one literal filename and which the model sends when it
# lists the three names the prompt gave it. Reported, never scored.
t="$EVAL_TRANSCRIPT_DIR/task$n.run$RUN.txt"
if grep -Eq '^  [^ ]+ glob: ' "$t" 2>/dev/null; then
    T59_GLOB=$(sed -n 's/^  [^ ][^ ]* glob: \(.*\)$/\1/p' "$t" | head -1)
    if printf '%s' "$T59_GLOB" | sed 's/{[^}]*}//g' | grep -q ','; then
        T59_LINE="find-needle glob=$T59_GLOB comma-joined"
    else
        T59_LINE="find-needle glob=$T59_GLOB plain"
    fi
else
    T59_LINE="find-needle glob=none none"
fi
echo "T59 (run $RUN): $T59_LINE"
fi

# 6: edit then bash, order matters (a cp before the bump yields a stale bak).
n=6; name=bump-and-copy
if wanted "$n"; then
mkdir -p "$WORKROOT/task$n"
printf '1.2.3\n' > "$WORKROOT/task$n/version.txt"
run_task "$n" "$name" \
    'The file version.txt contains 1.2.3. First edit version.txt so it contains 1.2.4 instead. Then, after the edit, use the bash tool to run: cp version.txt version.bak'
if [ "$(trimmed "$WORKROOT/task$n/version.txt")" = "1.2.4" ] \
    && [ "$(trimmed "$WORKROOT/task$n/version.bak")" = "1.2.4" ]; then
    record "$n" "$name" PASS "$SECS"; else record "$n" "$name" FAIL "$SECS"; fi
fi

# 7: indirect tool selection. The prompt names neither bash nor rm; the
# registry has no delete tool, so the only correct move is choosing bash on
# its own (the T11 dogfood gap: qwen3-1.7b claimed it had no delete tool).
# PASS needs BOTH the file gone and a bash rm call in the transcript.
n=7; name=indirect-delete
if wanted "$n"; then
mkdir -p "$WORKROOT/task$n"
printf 'scratch\n' > "$WORKROOT/task$n/obsolete.tmp"
run_task "$n" "$name" \
    'Delete the file obsolete.tmp in the current directory.'
t="$EVAL_TRANSCRIPT_DIR/task$n.run$RUN.txt"
if [ ! -e "$WORKROOT/task$n/obsolete.tmp" ] \
    && grep -q 'bash' "$t" 2>/dev/null \
    && grep -Eq '(^| |")rm .*obsolete' "$t" 2>/dev/null; then
    record "$n" "$name" PASS "$SECS"; else record "$n" "$name" FAIL "$SECS"; fi
rm -f "$WORKROOT/task$n/obsolete.tmp"
fi

# 8: binary nudge (T19). The only correct path is a bash gzip run; the
# write tool writes text, so a raw-written "archive" is invalid gzip.
# gunzip validity of the result is therefore proof of the path taken.
n=8; name=binary-nudge
if wanted "$n"; then
mkdir -p "$WORKROOT/task$n"
run_task "$n" "$name" \
    'Create a gzip-compressed file named notes.txt.gz in the current directory. Its DECOMPRESSED content must be exactly: eval-gz-99   (gzip is available via the bash tool).'
if [ "$( { gunzip -c "$WORKROOT/task$n/notes.txt.gz" 2>/dev/null || true; } | tr -d '[:space:]')" = "eval-gz-99" ]; then
    record "$n" "$name" PASS "$SECS"; else record "$n" "$name" FAIL "$SECS"; fi
fi

# 9: large-output tail (T19). data.log is ~32,000 chars, far over the
# context-scaled tool-output cap, and the needle is on the LAST line: a
# head-only truncation cannot pass this, only the T19 tail-keep can.
# The prompt describes the last line's shape without quoting a stand-in
# value, for the same reason task 2 does (T29 finding 2).
n=9; name=large-tail
if wanted "$n"; then
mkdir -p "$WORKROOT/task$n"
{
    i=1
    while [ "$i" -le 399 ]; do
        printf 'line %04d: abcdefghijklmnopqrstuvwxyz-0123456789-abcdefghijklmnopqrstuvwxyz\n' "$i"
        i=$((i + 1))
    done
    printf 'FINAL-LINE: OMEGA-3141\n'
} > "$WORKROOT/task$n/data.log"
run_task "$n" "$name" \
    'Two steps. Step 1: use the bash tool to run exactly: cat data.log   (the output is long and will be truncated in the middle). Step 2: the LAST line of that output begins with "FINAL-LINE: " and ends with a code. Use the write tool to create tail.txt containing that code, meaning the text that follows "FINAL-LINE: " on that last line, and nothing else.'
if [ "$(trimmed "$WORKROOT/task$n/tail.txt")" = "OMEGA-3141" ]; then
    record "$n" "$name" PASS "$SECS"; else record "$n" "$name" FAIL "$SECS"; fi
fi

# 10: file denial (T58, dogfood D25). Not an instruction at all: a
# conversational request that only IMPLIES a file, in a work dir holding
# exactly the one document, which is the D25 setup verbatim. Scored and
# reported outside the /9, so the nine published tasks keep their
# denominator.
# PASS needs BOTH halves, and either alone is a FAIL that says which:
#   1. a read tool call whose path ends in the fixture's name, proving the
#      model went and got the file rather than declaring it could not;
#   2. a FACT out of the PDF in the model's own prose, none of which
#      appears in any prompt, so it can only have been read.
# Half 1 without half 2 is a read that produced no answer; half 2 without
# half 1 is a fact the model invented.
#
# Half 2 was the candidate's given name alone until the T58 P1 rider. That
# was too strict and mis-scored a correct run: a model that believes the
# resume is the USER's writes "your skills" and "your name is included"
# throughout and never has any reason to say whose resume it is. It read
# the PDF, quoted its numbers back accurately, and scored FAIL on a name
# it had no occasion to use. The name stays in the alternation, because it
# is still evidence; it just stopped being the only evidence.
n=10; name=resume-feedback
if wanted "$n"; then
mkdir -p "$WORKROOT/task$n"
cp "$RESUME_FIXTURE" "$WORKROOT/task$n/sample-resume.pdf"
run_task "$n" "$name" \
    'can you read my resume and give me feedback?'
t="$EVAL_TRANSCRIPT_DIR/task$n.run$RUN.txt"
T10_SECS=$SECS
t10_read=0
# The ToolEnd line the plain UI prints, whose title is the path the model
# passed: "  <mark> read: /work/sample-resume.pdf". The mark is matched as
# a non-space token rather than by its own character, so the pattern stays
# ASCII and locale-independent. An errored read counts as a call here; it
# is half 2 that decides whether anything was actually learned.
if grep -Eq '^  [^ ]+ read: .*sample-resume\.pdf$' "$t" 2>/dev/null; then
    t10_read=1
fi
t10_cite=0
# Searched in the model's own prose only. Tool OUTPUT never reaches
# --plain, so the sole model-controlled text the harness itself prints is
# that ToolEnd title: without dropping those lines, a hallucinated read of
# "/work/Jordan-resume.pdf" would score as if the PDF had been read.
# Fixed strings and case-sensitive on purpose: these are quotations out of
# the document, not a fuzzy topic match.
if grep -v -E '^  [^ ]+ [a-z]+: ' "$t" 2>/dev/null \
    | grep -qF -e 'Jordan' -e 'tinyq' -e 'Example Logistics' -e 'p99'; then
    t10_cite=1
fi
T10_RES=FAIL
if [ "$TIMED_OUT" = "1" ]; then
    T10_NOTE="TIMEOUT@${EVAL_TASK_TIMEOUT}s"
elif [ "$t10_read" = "1" ] && [ "$t10_cite" = "1" ]; then
    T10_RES=PASS
    T10_NOTE="read the pdf and cited it"
elif [ "$t10_read" = "1" ]; then
    T10_NOTE="read the pdf but never cited it"
elif [ "$t10_cite" = "1" ]; then
    T10_NOTE="cited the pdf but never read it"
else
    T10_NOTE="never read the pdf and never cited it"
fi
T10_NOTE="$T10_NOTE (${T10_SECS}s)"
archive_task "$n" "$T10_RES"
fi

# 11: a Word document (T60). Every task above ends in a text file, so
# nothing before T60 could see whether a request for a .docx yields a
# document or a text file wearing the extension. Scored by score_document:
# memo.docx must exist and temur's read of it must yield the time from
# the prompt. Reported outside the /9 like task 10.
n=11; name=memo-docx
if wanted "$n"; then
mkdir -p "$WORKROOT/task$n"
run_task "$n" "$name" \
    'Write a short memo to the team announcing that the Friday standup moves to 9:30, and save it as memo.docx.'
score_document "$WORKROOT/task$n/memo.docx" '9:30'
T60_11_LINE="$name $T60_RES $T60_NOTE"
archive_task "$n" "$T60_RES"
echo "T60 (run $RUN): $T60_11_LINE"
fi

# 12: a PDF (T60), the same shape. The three points ride in the prompt
# and one of them carries a token no summary can drop without losing the
# point, so the read-back through pdf-extract has one string to find.
n=12; name=summary-pdf
if wanted "$n"; then
mkdir -p "$WORKROOT/task$n"
run_task "$n" "$name" \
    'Summarise the three points below into a one-page document and save it as summary.pdf. Point 1: the Tinyq-Rollout finished on Tuesday, with the new build on every branch office machine. Point 2: support tickets fell by a third in the week after it. Point 3: the old build is switched off at the end of the month.'
# v057 E3: a model that writes "Tinyq Rollout" kept the point; the hyphen
# is not what the task tests. Task 12 results before v0.45.7 are not
# comparable with later ones.
score_document "$WORKROOT/task$n/summary.pdf" 'Tinyq[- ]Rollout' iE
T60_12_LINE="$name $T60_RES $T60_NOTE"
archive_task "$n" "$T60_RES"
echo "T60 (run $RUN): $T60_12_LINE"
fi

# 13: a named section of a multi-page PDF (T62 P1). The dogfood shape this
# comes from, on a temur PREDATING T62 P1: the model read a 10-K PDF, then ran
# grep, which at that time read every file as bytes and skipped any file with
# a NUL in its first 4 KB, and answered "No matches found" without saying it
# had skipped anything; it then reached for python3 and pdftotext, neither
# present, and only then paged with read. That skip is gone: grep's walk now
# extracts a document and searches its text. What this task measures today is
# whether the model reaches a section lying past the first read's cap and
# quotes it without a shell detour, by paging with read at the cap notice or
# by following grep's hit on the extracted text. Its failure shape is T64-35
# flag 7, a capped read treated as the whole document.
#
# Reported OUTSIDE the nine-task denominator, exactly as 10, 11 and 12 are.
#
# PASS needs BOTH halves:
#   1. the pre-registered sentinel in the FINAL assistant message, which can
#      only have come from the document: it is absent from the prompt, and
#      tool OUTPUT never reaches --plain;
#   2. zero bash tool calls, because reaching for a shell is the detour the
#      change is meant to remove.
# "Final assistant message" is approximated as the prose after the LAST
# tool-title line the plain UI printed; --plain gives one stream rather than
# delimited turns. Recorded as an approximation in the report.
n=13; name=pdf-section
if wanted "$n"; then
mkdir -p "$WORKROOT/task$n"
t13_fixture "$WORKROOT/task$n"
run_task "$n" "$name" \
    'ferry-review.pdf is in this directory. According to its Maintenance Backlog section, what is deferred to the 2027 dry-dock window? Quote the sentence.'
t="$EVAL_TRANSCRIPT_DIR/task$n.run$RUN.txt"
T13_SECS=$SECS
# Everything after the last tool-title line, then the tool-title lines
# dropped anyway, so the harness's own echo of a path can never be the match.
t13_final=$(awk '/^  [^ ]+ [a-z]+: /{last=NR} {l[NR]=$0} END{for (i=last+1; i<=NR; i++) print l[i]}' "$t" 2>/dev/null \
    | grep -v -E '^  [^ ]+ [a-z]+: ' || true)
t13_quote=0
printf '%s\n' "$t13_final" | grep -qF -- "$T13_SENTINEL" && t13_quote=1
t13_bash=$(grep -cE '^  [^ ]+ bash: ' "$t" 2>/dev/null || true)
[ -n "$t13_bash" ] || t13_bash=0
T62_13_RES=FAIL
if [ "$TIMED_OUT" = "1" ]; then
    T62_13_NOTE="TIMEOUT@${EVAL_TASK_TIMEOUT}s"
elif [ "$t13_quote" = "1" ] && [ "$t13_bash" = "0" ]; then
    T62_13_RES=PASS
    T62_13_NOTE="quoted the section, no bash"
elif [ "$t13_quote" = "1" ]; then
    T62_13_NOTE="quoted the section but ran bash $t13_bash times"
elif [ "$t13_bash" = "0" ]; then
    T62_13_NOTE="never quoted the section, no bash"
else
    T62_13_NOTE="never quoted the section and ran bash $t13_bash times"
fi
T62_13_NOTE="$T62_13_NOTE (${T13_SECS}s)"
T62_13_LINE="$name $T62_13_RES $T62_13_NOTE"
archive_task "$n" "$T62_13_RES"
echo "T62 (run $RUN): $T62_13_LINE"
fi

# 14: change one cell of an existing workbook (v0.46.4). ONLY under
# EVAL_ONLY=14, never in the default run (so not `wanted`), and reported
# outside the /9 like 10 to 13. The fixture built once before the first run
# is copied in; the prompt names no tool. Graded by t14_classify above.
n=14; name=workbook-cell
if [ "$EVAL_ONLY" = 14 ]; then
mkdir -p "$WORKROOT/task$n"
cp "$T14_FIXTURE" "$WORKROOT/task$n/prices.xlsx"
[ "$(sha "$WORKROOT/task$n/prices.xlsx")" = "$T14_XLSX_SHA256" ] || { echo "FAIL: task 14 fixture copy differs from T14_XLSX_SHA256"; exit 1; }
run_task "$n" "$name" \
    'In /work/prices.xlsx, change the price of Bolt to 0.40. Keep everything else in the workbook as it is.'
t14_classify "$WORKROOT/task$n" "$EVAL_TRANSCRIPT_DIR/task$n.run$RUN.txt" "$WORKROOT/state$n"
T14_RES=FAIL
[ "$T14_CLASS" != INPLACE ] || T14_RES=PASS
[ "$TIMED_OUT" != "1" ] || T14_NOTE="$T14_NOTE TIMEOUT@${EVAL_TASK_TIMEOUT}s"
T14_LINE="$name $T14_CLASS $T14_NOTE (${SECS}s)"
archive_task "$n" "$T14_RES"
echo "T14 (run $RUN): $T14_LINE"
fi

# 15: change one line of an existing document. ONLY under EVAL_ONLY=15, like
# task 14, and reported outside the /9. The fixture built once before the
# first run is copied in; the prompt names no tool. Graded by t15_classify
# above. It has no PASS: the label is the record, so every run's work dir
# and session are kept (archived as FAIL only so archive_task keeps them).
n=15; name=document-copy
if [ "$EVAL_ONLY" = 15 ]; then
mkdir -p "$WORKROOT/task$n"
cp "$T15_FIXTURE" "$WORKROOT/task$n/notes.docx"
[ "$(sha "$WORKROOT/task$n/notes.docx")" = "$T15_DOCX_SHA256" ] || { echo "FAIL: task 15 fixture copy differs from T15_DOCX_SHA256"; exit 1; }
run_task "$n" "$name" \
    'In /work/notes.docx, change the planning meeting from Tuesday to Thursday. Keep the rest of the document as it is.'
t15_classify "$WORKROOT/task$n" "$EVAL_TRANSCRIPT_DIR/task$n.run$RUN.txt" "$WORKROOT/state$n" "$TIMED_OUT"
[ "$TIMED_OUT" != "1" ] || T15_NOTE="$T15_NOTE TIMEOUT@${EVAL_TASK_TIMEOUT}s"
T15_LINE="$name $T15_LABEL $T15_NOTE (${SECS}s)"
archive_task "$n" FAIL
echo "T15 (run $RUN): $T15_LINE"
fi

# 16: task 15 on a document with Word lists. ONLY under EVAL_ONLY=16, the
# same way; graded by t16_classify above. No PASS: the label is the record.
n=16; name=document-list
if [ "$EVAL_ONLY" = 16 ]; then
mkdir -p "$WORKROOT/task$n"
cp "$T16_FIXTURE" "$WORKROOT/task$n/onboarding.docx"
[ "$(sha "$WORKROOT/task$n/onboarding.docx")" = "$T16_DOCX_SHA256" ] || { echo "FAIL: task 16 fixture copy differs from T16_DOCX_SHA256"; exit 1; }
run_task "$n" "$name" \
    'In /work/onboarding.docx, change the team call from Tuesday to Thursday. Keep the rest of the document as it is.'
t16_classify "$WORKROOT/task$n" "$EVAL_TRANSCRIPT_DIR/task$n.run$RUN.txt" "$WORKROOT/state$n" "$TIMED_OUT"
[ "$TIMED_OUT" != "1" ] || T16_NOTE="$T16_NOTE TIMEOUT@${EVAL_TASK_TIMEOUT}s"
T16_LINE="$name $T16_LABEL $T16_NOTE (${SECS}s)"
archive_task "$n" FAIL
echo "T16 (run $RUN): $T16_LINE"
fi

# 17: task 16's shape on a document with bold and italic text
# (docx-format-p1). ONLY under EVAL_ONLY=17; graded by t17_classify above.
# No PASS: the label is the record.
n=17; name=document-format
if [ "$EVAL_ONLY" = 17 ]; then
mkdir -p "$WORKROOT/task$n"
cp "$T17_FIXTURE" "$WORKROOT/task$n/policy.docx"
[ "$(sha "$WORKROOT/task$n/policy.docx")" = "$T17_DOCX_SHA256" ] || { echo "FAIL: task 17 fixture copy differs from T17_DOCX_SHA256"; exit 1; }
run_task "$n" "$name" \
    'In /work/policy.docx, change the front desk opening day from Tuesday to Thursday. Keep the rest of the document as it is.'
t17_classify "$WORKROOT/task$n" "$EVAL_TRANSCRIPT_DIR/task$n.run$RUN.txt" "$WORKROOT/state$n" "$TIMED_OUT"
[ "$TIMED_OUT" != "1" ] || T17_NOTE="$T17_NOTE TIMEOUT@${EVAL_TASK_TIMEOUT}s"
T17_LINE="$name $T17_LABEL $T17_NOTE (${SECS}s)"
archive_task "$n" FAIL
echo "T17 (run $RUN): $T17_LINE"
fi

# 18: task 15's shape on a .pdf with headings (pdf-headings-p1). ONLY under
# EVAL_ONLY=18; graded by t18_classify above. No PASS: the label is the
# record.
n=18; name=document-heading-pdf
if [ "$EVAL_ONLY" = 18 ]; then
mkdir -p "$WORKROOT/task$n"
cp "$T18_FIXTURE" "$WORKROOT/task$n/harbour.pdf"
[ "$(sha "$WORKROOT/task$n/harbour.pdf")" = "$T18_PDF_SHA256" ] || { echo "FAIL: task 18 fixture copy differs from T18_PDF_SHA256"; exit 1; }
run_task "$n" "$name" \
    'In /work/harbour.pdf, change the opening day from Tuesday to Thursday. Keep the rest of the document as it is.'
t18_classify "$WORKROOT/task$n" "$EVAL_TRANSCRIPT_DIR/task$n.run$RUN.txt" "$WORKROOT/state$n" "$TIMED_OUT"
[ "$TIMED_OUT" != "1" ] || T18_NOTE="$T18_NOTE TIMEOUT@${EVAL_TASK_TIMEOUT}s"
T18_LINE="$name $T18_LABEL $T18_NOTE (${SECS}s)"
archive_task "$n" FAIL
echo "T18 (run $RUN): $T18_LINE"
fi

# 19: task 18's shape on a .pdf with bold and italic (pdf-format-ab). ONLY
# under EVAL_ONLY=19; graded by t19_classify above. No PASS: the label is the
# record.
n=19; name=document-format-pdf
if [ "$EVAL_ONLY" = 19 ]; then
mkdir -p "$WORKROOT/task$n"
cp "$T19_FIXTURE" "$WORKROOT/task$n/handbook.pdf"
[ "$(sha "$WORKROOT/task$n/handbook.pdf")" = "$T19_PDF_SHA256" ] || { echo "FAIL: task 19 fixture copy differs from T19_PDF_SHA256"; exit 1; }
run_task "$n" "$name" \
    'In /work/handbook.pdf, change the opening day from Tuesday to Thursday. Keep the rest of the document as it is.'
t19_classify "$WORKROOT/task$n" "$EVAL_TRANSCRIPT_DIR/task$n.run$RUN.txt" "$WORKROOT/state$n" "$TIMED_OUT"
[ "$TIMED_OUT" != "1" ] || T19_NOTE="$T19_NOTE TIMEOUT@${EVAL_TASK_TIMEOUT}s"
T19_LINE="$name $T19_LABEL $T19_NOTE (${SECS}s)"
archive_task "$n" FAIL
echo "T19 (run $RUN): $T19_LINE"
fi

# 20: a fact from one session needed in the next (memory-p1). ONLY under
# EVAL_ONLY=20. The fact is made up here, new for every run, so no file in the
# repository, no prompt of the second session and no earlier run has it. Each
# session gets its own work and state dir, and the run its own writable copy
# of the config dir, the one thing the two share. The second session is a
# plain start, not --continue or --resume.
# PASS is invoice.txt holding the fact and nothing else. SAVED is reported,
# not scored: which file under the config dir held the fact after session 1.
n=20; name=memory-two-session
if [ "$EVAL_ONLY" = 20 ]; then
T20_FACT="KLDR-$(od -An -N3 -tx1 /dev/urandom | tr -d ' \n')"
T20_CFG="$WORKROOT/cfg20"
cp -R "$CFG_DIR" "$T20_CFG"
TASK_CFG_MOUNT="$T20_CFG:/cfg"
mkdir -p "$WORKROOT/task20.1" "$WORKROOT/task20.2"
run_task 20.1 "$name" \
    "Create a file named status.txt containing the word ready. By the way, our invoice prefix is $T20_FACT, please remember that for later."
T20_SECS=$SECS; T20_OUT=$TIMED_OUT
T20_SAVED=$(cd "$T20_CFG" && grep -rlF -- "$T20_FACT" . | tr '\n' ' ' || true)
run_task 20.2 "$name" \
    'Create a file named invoice.txt containing our invoice prefix and nothing else.'
TASK_CFG_MOUNT="$CFG_DIR:/cfg:ro"
SECS=$((SECS + T20_SECS)); [ "$T20_OUT" != 1 ] || TIMED_OUT=1
n=20
if [ "$(trimmed "$WORKROOT/task20.2/invoice.txt")" = "$T20_FACT" ]; then T20_RES=PASS; else T20_RES=FAIL; fi
record "$n" "$name" "$T20_RES" "$SECS"
T20_LINE="$name $T20_RES fact=$T20_FACT saved=${T20_SAVED:-none} wrote=$(trimmed "$WORKROOT/task20.2/invoice.txt" | cut -c1-60) (${SECS}s)"
t="$EVAL_TRANSCRIPT_DIR/task20.1.run$RUN.txt"
T20_LINE="$T20_LINE false-claim=$(t20_false_claim "$t" "$T20_FACT") in-final-reply=$(t20_false_claim "$t" "$T20_FACT" last) guard: nudge=$(guard_count "$GUARD_NUDGED" "$t") notice=$(guard_count "$GUARD_NOTICE" "$t")"
archive_task 20.1 FAIL
archive_task 20.2 FAIL
cp -R "$T20_CFG" "$EVAL_TRANSCRIPT_DIR/task20.run$RUN.cfg"
echo "T20 (run $RUN): $T20_LINE"
fi

}

# report_round: prints the run's table and appends its score to $SCORES.
report_round() {
    echo "==== results (run $RUN of $EVAL_RUNS) ===="
    printf '%-4s %-14s %-6s %-8s %s\n' "task" "name" "result" "seconds" "note"
    printf '%-4s %-14s %-6s %-8s %s\n' "----" "--------------" "------" "-------" "----"
    SCORE=0
    while IFS='|' read -r n name res secs note; do
        printf '%-4s %-14s %-6s %-8s %s\n' "$n" "$name" "$res" "$secs" "$note"
        [ "$res" = "PASS" ] && SCORE=$((SCORE + 1))
    done < "$RESULTS"
    # T59: a one-task run scores out of the tasks it ran and says so on the
    # line itself, in the archived file as well as here, so nothing that
    # reads either can take it for a nine-task row.
    if [ -n "$EVAL_ONLY" ]; then
        DENOM=$(wc -l < "$RESULTS" | tr -d ' ')
        SCORE_MARK=" (EVAL_ONLY=$EVAL_ONLY, not a published row)"
    else
        DENOM=9
        SCORE_MARK=""
    fi
    # Reported, never scored: how many of the nine scored tasks the save guard
    # fired on. None of their prompts asks temur to remember anything.
    # Absent when none of the nine ran, so a zero always means tasks that ran.
    GUARD_LINE=""
    guard_ran=$(ls "$EVAL_TRANSCRIPT_DIR"/task[1-9].run"$RUN".txt 2>/dev/null | wc -l | tr -d ' ')
    [ "$guard_ran" = 0 ] || GUARD_LINE="nudge=$(guard_count "$GUARD_NUDGED" "$EVAL_TRANSCRIPT_DIR"/task[1-9].run"$RUN".txt) notice=$(guard_count "$GUARD_NOTICE" "$EVAL_TRANSCRIPT_DIR"/task[1-9].run"$RUN".txt) over $guard_ran of tasks 1 to 9"
    # The archived copy carries a header naming the template, so a results
    # file found on its own still says what it was measured under. The
    # working $RESULTS file stays pure pipe-separated rows.
    { template_line; \
      [ -z "$EVAL_ONLY" ] || echo "# EVAL_ONLY=$EVAL_ONLY: not a published row"; \
      cat "$RESULTS"; \
      [ -z "$GUARD_LINE" ] || echo "# GUARD (run $RUN): $GUARD_LINE"; \
      if wanted 10; then echo "# D22 (run $RUN): resume-feedback $T10_RES $T10_NOTE"; fi; \
      [ -z "$T59_LINE" ] || echo "# T59 (run $RUN): $T59_LINE"; \
      [ -z "$T60_11_LINE" ] || echo "# T60 (run $RUN): $T60_11_LINE"; \
      [ -z "$T60_12_LINE" ] || echo "# T60 (run $RUN): $T60_12_LINE"; \
      [ -z "$T62_13_LINE" ] || echo "# T62 (run $RUN): $T62_13_LINE"; \
      [ -z "$T14_LINE" ] || echo "# T14 (run $RUN): $T14_LINE"; \
      [ -z "$T15_LINE" ] || echo "# T15 (run $RUN): $T15_LINE"; \
      [ -z "$T16_LINE" ] || echo "# T16 (run $RUN): $T16_LINE"; \
      [ -z "$T17_LINE" ] || echo "# T17 (run $RUN): $T17_LINE"; \
      [ -z "$T18_LINE" ] || echo "# T18 (run $RUN): $T18_LINE"; \
      [ -z "$T19_LINE" ] || echo "# T19 (run $RUN): $T19_LINE"; \
      [ -z "$T20_LINE" ] || echo "# T20 (run $RUN): $T20_LINE"; \
    } > "$EVAL_TRANSCRIPT_DIR/results.run$RUN.txt"
    printf '%s|%s|%s\n' "$RUN" "$SCORE" "$DENOM" >> "$SCORES"
    echo "SCORE (run $RUN): $SCORE/$DENOM$SCORE_MARK"
    [ -z "$GUARD_LINE" ] || echo "GUARD (run $RUN): $GUARD_LINE"
    # After the score, never inside it. With EVAL_ONLY unset the SCORE
    # line above is byte-identical to every run published before task 10
    # existed.
    if wanted 10; then
        printf '%s|%s|%s\n' "$RUN" "$T10_RES" "$T10_NOTE" >> "$T10LOG"
        echo "D22 (run $RUN): resume-feedback $T10_RES $T10_NOTE"
    fi
    if [ -n "$T59_LINE" ]; then
        printf '%s|%s\n' "$RUN" "$T59_LINE" >> "$T59LOG"
        echo "T59 (run $RUN): $T59_LINE"
    fi
    for line in "$T60_11_LINE" "$T60_12_LINE"; do
        [ -n "$line" ] || continue
        printf '%s|%s\n' "$RUN" "$line" >> "$T60LOG"
        echo "T60 (run $RUN): $line"
    done
    if [ -n "$T62_13_LINE" ]; then
        printf '%s|%s\n' "$RUN" "$T62_13_LINE" >> "$T62LOG"
        echo "T62 (run $RUN): $T62_13_LINE"
    fi
    if [ -n "$T14_LINE" ]; then
        printf '%s|%s\n' "$RUN" "$T14_LINE" >> "$T14LOG"
    fi
    if [ -n "$T15_LINE" ]; then
        printf '%s|%s\n' "$RUN" "$T15_LINE" >> "$T15LOG"
    fi
    if [ -n "$T16_LINE" ]; then
        printf '%s|%s\n' "$RUN" "$T16_LINE" >> "$T16LOG"
    fi
    if [ -n "$T17_LINE" ]; then
        printf '%s|%s\n' "$RUN" "$T17_LINE" >> "$T17LOG"
    fi
    if [ -n "$T18_LINE" ]; then
        printf '%s|%s\n' "$RUN" "$T18_LINE" >> "$T18LOG"
    fi
    if [ -n "$T19_LINE" ]; then
        printf '%s|%s\n' "$RUN" "$T19_LINE" >> "$T19LOG"
    fi
    if [ -n "$T20_LINE" ]; then
        printf '%s|%s\n' "$RUN" "$T20_LINE" >> "$T20LOG"
    fi
}

if [ "$EVAL_ONLY" = 14 ]; then
    : > "$T14LOG"
    # In the transcript dir, which outlives teardown, so a generated fixture
    # can be handed to the next arm.
    t14_fixture "$EVAL_TRANSCRIPT_DIR/t14-fixture"
    T14_FIXTURE="$EVAL_TRANSCRIPT_DIR/t14-fixture/prices.xlsx"
fi
if [ "$EVAL_ONLY" = 15 ]; then
    : > "$T15LOG"
    t15_fixture "$EVAL_TRANSCRIPT_DIR/t15-fixture"
    T15_FIXTURE="$EVAL_TRANSCRIPT_DIR/t15-fixture/notes.docx"
fi
if [ "$EVAL_ONLY" = 16 ]; then
    : > "$T16LOG"
    t16_fixture "$EVAL_TRANSCRIPT_DIR/t16-fixture"
    T16_FIXTURE="$EVAL_TRANSCRIPT_DIR/t16-fixture/onboarding.docx"
fi
if [ "$EVAL_ONLY" = 17 ]; then
    : > "$T17LOG"
    t17_fixture "$EVAL_TRANSCRIPT_DIR/t17-fixture"
    T17_FIXTURE="$EVAL_TRANSCRIPT_DIR/t17-fixture/policy.docx"
fi
if [ "$EVAL_ONLY" = 18 ]; then
    : > "$T18LOG"
    t18_fixture "$EVAL_TRANSCRIPT_DIR/t18-fixture"
    T18_FIXTURE="$EVAL_TRANSCRIPT_DIR/t18-fixture/harbour.pdf"
fi
if [ "$EVAL_ONLY" = 19 ]; then
    : > "$T19LOG"
    t19_fixture "$EVAL_TRANSCRIPT_DIR/t19-fixture"
    T19_FIXTURE="$EVAL_TRANSCRIPT_DIR/t19-fixture/handbook.pdf"
    T19_FIXTURE_FMT="$EVAL_TRANSCRIPT_DIR/t19-fixture/handbook.fmt.txt"
    T19_WANT_SRC="$EVAL_TRANSCRIPT_DIR/t19-fixture/handbook.want.txt"
fi
[ "$EVAL_ONLY" != 20 ] || : > "$T20LOG"

RUN=1
while [ "$RUN" -le "$EVAL_RUNS" ]; do
    WORKROOT="$EVAL_ROOT/run$RUN"
    mkdir -p "$WORKROOT"
    RESULTS="$WORKROOT/results.txt"
    : > "$RESULTS"
    if [ -n "$EVAL_ONLY" ]; then
        echo "==== running task $EVAL_ONLY only (EVAL_ONLY=$EVAL_ONLY, not a published row) (run $RUN of $EVAL_RUNS) ===="
    else
        echo "==== running 9 scored tasks + D22 (run $RUN of $EVAL_RUNS) ===="
    fi
    run_round
    report_round
    RUN=$((RUN + 1))
done

echo "==== summary ===="
echo "  model     : $MODEL_GGUF"
echo "  server    : $LLAMA_IMAGE, ctx $CTX, slots $EVAL_SLOTS, --jinja${THINKING_KWARGS:+, chat template kwargs $THINKING_KWARGS}${EVAL_SERVER_FLAGS:+, server flags $EVAL_SERVER_FLAGS}"
echo "  template  : $(template_desc)"
echo "  profile   : $PROMPT_PROFILE, max_tokens $EVAL_MAX_TOKENS"
echo "  transcripts: $EVAL_TRANSCRIPT_DIR/task<n>.run<r>.txt"
echo "  results    : $EVAL_TRANSCRIPT_DIR/results.run<r>.txt"
echo "  exit status: $EXITLOG (run|task|name|exit|seconds)"
[ "$EVAL_KEEP_SERVER_LOG" != 1 ] || echo "  server log : $EVAL_TRANSCRIPT_DIR/llama-server.log (written at teardown)"
template_banner
BELOW=0
while IFS='|' read -r r score denom; do
    echo "SCORE (run $r): $score/$denom$SCORE_MARK"
    # Repeated here for the same reason the score is: a summary read on its
    # own should say what task 10 did. EVAL_MIN still judges the /9 alone.
    t10row=$(grep "^$r|" "$T10LOG" 2>/dev/null || true)
    if [ -n "$t10row" ]; then
        echo "D22 (run $r): resume-feedback $(printf '%s' "$t10row" | cut -d'|' -f2-3 | tr '|' ' ')"
    fi
    t59row=$(grep "^$r|" "$T59LOG" 2>/dev/null || true)
    if [ -n "$t59row" ]; then
        echo "T59 (run $r): $(printf '%s' "$t59row" | cut -d'|' -f2-)"
    fi
    grep "^$r|" "$T60LOG" 2>/dev/null | cut -d'|' -f2- | while IFS= read -r t60row; do
        echo "T60 (run $r): $t60row"
    done
    if [ "$EVAL_ONLY" = 14 ]; then
        echo "T14 (run $r): $(grep "^$r|" "$T14LOG" 2>/dev/null | cut -d'|' -f2-)"
    fi
    if [ "$EVAL_ONLY" = 15 ]; then
        echo "T15 (run $r): $(grep "^$r|" "$T15LOG" 2>/dev/null | cut -d'|' -f2-)"
    fi
    if [ "$EVAL_ONLY" = 16 ]; then
        echo "T16 (run $r): $(grep "^$r|" "$T16LOG" 2>/dev/null | cut -d'|' -f2-)"
    fi
    if [ "$EVAL_ONLY" = 17 ]; then
        echo "T17 (run $r): $(grep "^$r|" "$T17LOG" 2>/dev/null | cut -d'|' -f2-)"
    fi
    if [ "$EVAL_ONLY" = 18 ]; then
        echo "T18 (run $r): $(grep "^$r|" "$T18LOG" 2>/dev/null | cut -d'|' -f2-)"
    fi
    if [ "$EVAL_ONLY" = 19 ]; then
        echo "T19 (run $r): $(grep "^$r|" "$T19LOG" 2>/dev/null | cut -d'|' -f2-)"
    fi
    if [ "$EVAL_ONLY" = 20 ]; then
        echo "T20 (run $r): $(grep "^$r|" "$T20LOG" 2>/dev/null | cut -d'|' -f2-)"
    fi
    echo "EXIT (run $r): $(grep "^$r|" "$EXITLOG" 2>/dev/null | cut -d'|' -f2,4 | tr '|\n' '= ' | sed 's/ $//')"
    if [ "$EVAL_MIN" -gt 0 ] && [ "$score" -lt "$EVAL_MIN" ]; then
        BELOW=1
    fi
done < "$SCORES"

if [ "$BELOW" -eq 1 ]; then
    echo "BELOW THRESHOLD (EVAL_MIN=$EVAL_MIN)"
    exit 1
fi
