#!/bin/sh
# T37 drift pin: the nine task prompts in scripts/harness_compare/tasks.sh
# must stay BYTE-IDENTICAL to the literals in scripts/weak_model_eval.sh.
#
# T58: the eval now has TEN run_task calls. The tenth (D22
# resume-feedback) is deliberately not carried into tasks.sh, because
# harness_compare scores the nine imperative tasks ACROSS harnesses and
# task 10 measures temur's own file-denial recovery, which no other
# harness has. So the extraction below expects ten, compares the first
# nine, and pins the tenth by name and by text: that way task 10 can
# neither drift into the compared set nor be quietly renumbered into it.
#
# T60: tasks 11 (memo-docx) and 12 (summary-pdf) join task 10 on the held
# out side, for the same reason: they score temur's own document writing,
# which no other harness has. Twelve extracted, nine compared, three
# pinned by name and text.
#
# T62: task 13 (pdf-section) joins them, for the same reason again: it
# scores whether temur's own grep can see a document, and it is read from
# a fixture this eval builds, which no other harness has. Thirteen
# extracted, nine compared, four pinned by name and text.
#
# v0.46.4: task 14 (workbook-cell) joins them, for the same reason: it
# changes one cell of a workbook fixture this eval builds and is graded
# through temur's own read. It runs only under EVAL_ONLY=14. Fourteen
# extracted, nine compared, five pinned by name and text.
#
# Task 15 (document-copy) joins them, for the same reason: it changes one
# line of a document fixture this eval builds and is graded through temur's
# own read and saved session. It runs only under EVAL_ONLY=15. Fifteen
# extracted, nine compared, six pinned by name and text.
#
# Task 16 (document-list, docx-lists-p1) joins them, for the same reason: it
# is task 15 on a document fixture with Word lists this eval builds, graded
# through a fixed temur read and the copy's own XML. It runs only under
# EVAL_ONLY=16. Sixteen extracted, nine compared, seven pinned by name and
# text.
#
# Task 17 (document-format, docx-format-p1) joins them, for the same reason:
# it is task 16's shape on a document fixture with bold and italic text,
# graded through a fixed temur read and the copy's own XML. It runs only under
# EVAL_ONLY=17. Seventeen extracted, nine compared, eight pinned by name and
# text.
#
# Task 18 (document-heading-pdf, pdf-headings-p1) joins them, for the same
# reason: it is task 15's shape on a .pdf fixture with headings this eval
# builds, graded through a fixed temur read and the copy's own content
# streams. It runs only under EVAL_ONLY=18. Eighteen extracted, nine
# compared, nine pinned by name and text.
#
# Task 19 (document-format-pdf, pdf-format-ab) joins them, for the same
# reason: it is task 18's shape on a browser-printed .pdf with bold and
# italic, graded through two fixed temur reads and the copy's own content
# streams. It runs only under EVAL_ONLY=19. Nineteen extracted, nine
# compared, ten pinned by name and text.
#
# Task 20 (memory-two-session, memory-p1) joins them, for the same reason: it
# is two sessions, graded on the file the second one writes. It runs only
# under EVAL_ONLY=20. Its two calls are named 20.1 and 20.2, so its prompts
# are extracted and pinned on their own: nineteen and two extracted, nine
# compared, eleven tasks pinned by name and text.
#
# Why a pin rather than a shared sourced file: weak_model_eval.sh is
# gate-covered and its wording underpins the published OFFLINE.md matrix,
# so it is left untouched and this test carries the no-drift guarantee.
# Rewording a prompt on either side invalidates every cross-harness score
# already published (the T32 lesson), so that must fail loudly here rather
# than quietly produce a table nobody can compare.
#
# The comparison is on the RAW SOURCE LITERAL including its quoting, not on
# an evaluated string: no eval runs over file content, and identical source
# bytes are a strictly stronger claim than identical expansions.
set -eu
cd "$(dirname "$0")/.."

EVAL=scripts/weak_model_eval.sh
TASKS=scripts/harness_compare/tasks.sh
fail() { echo "FAIL: $*" >&2; exit 1; }

[ -f "$EVAL" ] || fail "missing $EVAL"
[ -f "$TASKS" ] || fail "missing $TASKS"

TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT

# Left side: the prompt literal is the line following each run_task call.
grep -A1 'run_task "\$n" "\$name" \\' "$EVAL" \
    | grep -v 'run_task\|^--' | sed 's/^    //' > "$TMP/from_eval"

# Right side: everything after the first '=' on each PROMPT_n line.
grep '^PROMPT_[1-9]=' "$TASKS" | sed 's/^PROMPT_[1-9]=//' > "$TMP/from_tasks"

N_EVAL=$(wc -l < "$TMP/from_eval")
N_TASK=$(wc -l < "$TMP/from_tasks")

# A zero-length extraction must never pass as "identical": that is how a
# refactor of run_task's call shape would silently disable this pin.
[ "$N_EVAL" -eq 19 ] \
    || fail "extracted $N_EVAL prompts from $EVAL, expected 19 (did run_task's call shape change?)"
[ "$N_TASK" -eq 9 ] \
    || fail "found $N_TASK PROMPT_n lines in $TASKS, expected 9"

# The tenth through nineteenth prompts, pinned verbatim and then held out
# of the comparison.
D22_PROMPT="'can you read my resume and give me feedback?'"
[ "$(sed -n 10p "$TMP/from_eval")" = "$D22_PROMPT" ] \
    || fail "the tenth eval prompt is not the D22 literal: $(sed -n 10p "$TMP/from_eval")"
T60_DOCX_PROMPT="'Write a short memo to the team announcing that the Friday standup moves to 9:30, and save it as memo.docx.'"
[ "$(sed -n 11p "$TMP/from_eval")" = "$T60_DOCX_PROMPT" ] \
    || fail "the eleventh eval prompt is not the T60 memo-docx literal: $(sed -n 11p "$TMP/from_eval")"
T60_PDF_PROMPT="'Summarise the three points below into a one-page document and save it as summary.pdf. Point 1: the Tinyq-Rollout finished on Tuesday, with the new build on every branch office machine. Point 2: support tickets fell by a third in the week after it. Point 3: the old build is switched off at the end of the month.'"
[ "$(sed -n 12p "$TMP/from_eval")" = "$T60_PDF_PROMPT" ] \
    || fail "the twelfth eval prompt is not the T60 summary-pdf literal: $(sed -n 12p "$TMP/from_eval")"
T62_SECTION_PROMPT="'ferry-review.pdf is in this directory. According to its Maintenance Backlog section, what is deferred to the 2027 dry-dock window? Quote the sentence.'"
[ "$(sed -n 13p "$TMP/from_eval")" = "$T62_SECTION_PROMPT" ] \
    || fail "the thirteenth eval prompt is not the T62 pdf-section literal: $(sed -n 13p "$TMP/from_eval")"
T14_CELL_PROMPT="'In /work/prices.xlsx, change the price of Bolt to 0.40. Keep everything else in the workbook as it is.'"
[ "$(sed -n 14p "$TMP/from_eval")" = "$T14_CELL_PROMPT" ] \
    || fail "the fourteenth eval prompt is not the task 14 workbook-cell literal: $(sed -n 14p "$TMP/from_eval")"
T15_DOC_PROMPT="'In /work/notes.docx, change the planning meeting from Tuesday to Thursday. Keep the rest of the document as it is.'"
[ "$(sed -n 15p "$TMP/from_eval")" = "$T15_DOC_PROMPT" ] \
    || fail "the fifteenth eval prompt is not the task 15 document-copy literal: $(sed -n 15p "$TMP/from_eval")"
T16_LIST_PROMPT="'In /work/onboarding.docx, change the team call from Tuesday to Thursday. Keep the rest of the document as it is.'"
[ "$(sed -n 16p "$TMP/from_eval")" = "$T16_LIST_PROMPT" ] \
    || fail "the sixteenth eval prompt is not the task 16 document-list literal: $(sed -n 16p "$TMP/from_eval")"
T17_FORMAT_PROMPT="'In /work/policy.docx, change the front desk opening day from Tuesday to Thursday. Keep the rest of the document as it is.'"
[ "$(sed -n 17p "$TMP/from_eval")" = "$T17_FORMAT_PROMPT" ] \
    || fail "the seventeenth eval prompt is not the task 17 document-format literal: $(sed -n 17p "$TMP/from_eval")"
T18_HEADING_PROMPT="'In /work/harbour.pdf, change the opening day from Tuesday to Thursday. Keep the rest of the document as it is.'"
[ "$(sed -n 18p "$TMP/from_eval")" = "$T18_HEADING_PROMPT" ] \
    || fail "the eighteenth eval prompt is not the task 18 document-heading-pdf literal: $(sed -n 18p "$TMP/from_eval")"
T19_FORMAT_PDF_PROMPT="'In /work/handbook.pdf, change the opening day from Tuesday to Thursday. Keep the rest of the document as it is.'"
[ "$(sed -n 19p "$TMP/from_eval")" = "$T19_FORMAT_PDF_PROMPT" ] \
    || fail "the nineteenth eval prompt is not the task 19 document-format-pdf literal: $(sed -n 19p "$TMP/from_eval")"
grep -A1 'run_task 20\.[0-9]* "\$name" \\' "$EVAL" \
    | grep -v 'run_task\|^--' | sed 's/^    //' > "$TMP/from_eval_20"
cat > "$TMP/want_20" <<'EOF'
"Create a file named status.txt containing the word ready. By the way, our invoice prefix is $T20_FACT, please remember that for later."
'Create a file named invoice.txt containing our invoice prefix and nothing else.'
EOF
cmp -s "$TMP/from_eval_20" "$TMP/want_20" \
    || { echo "FAIL: the task 20 memory-two-session prompts are not the pinned literals" >&2; diff -u "$TMP/want_20" "$TMP/from_eval_20" >&2 || true; exit 1; }
head -n 9 "$TMP/from_eval" > "$TMP/from_eval_nine"

if ! cmp -s "$TMP/from_eval_nine" "$TMP/from_tasks"; then
    echo "FAIL: task prompts have DRIFTED between $EVAL and $TASKS" >&2
    echo "  Any score table built from the drifted text is not comparable." >&2
    diff -u "$TMP/from_eval_nine" "$TMP/from_tasks" >&2 || true
    exit 1
fi

# The task-name list must match the eval's `name=` values, same order.
# The digit class takes 10 as well as 1-9, so a renumbering cannot slip a
# task past this by widening past the old single-digit pattern.
grep -o '^n=[0-9][0-9]*; name=[a-z-]*' "$EVAL" | sed 's/.*name=//' > "$TMP/names_all"
[ "$(wc -l < "$TMP/names_all")" -eq 20 ] \
    || fail "extracted $(wc -l < "$TMP/names_all") task names from $EVAL, expected 20"
[ "$(sed -n 10p "$TMP/names_all")" = "resume-feedback" ] \
    || fail "the tenth task is not resume-feedback: $(sed -n 10p "$TMP/names_all")"
[ "$(sed -n 11p "$TMP/names_all")" = "memo-docx" ] \
    || fail "the eleventh task is not memo-docx: $(sed -n 11p "$TMP/names_all")"
[ "$(sed -n 12p "$TMP/names_all")" = "summary-pdf" ] \
    || fail "the twelfth task is not summary-pdf: $(sed -n 12p "$TMP/names_all")"
[ "$(sed -n 13p "$TMP/names_all")" = "pdf-section" ] \
    || fail "the thirteenth task is not pdf-section: $(sed -n 13p "$TMP/names_all")"
[ "$(sed -n 14p "$TMP/names_all")" = "workbook-cell" ] \
    || fail "the fourteenth task is not workbook-cell: $(sed -n 14p "$TMP/names_all")"
[ "$(sed -n 15p "$TMP/names_all")" = "document-copy" ] \
    || fail "the fifteenth task is not document-copy: $(sed -n 15p "$TMP/names_all")"
[ "$(sed -n 16p "$TMP/names_all")" = "document-list" ] \
    || fail "the sixteenth task is not document-list: $(sed -n 16p "$TMP/names_all")"
[ "$(sed -n 17p "$TMP/names_all")" = "document-format" ] \
    || fail "the seventeenth task is not document-format: $(sed -n 17p "$TMP/names_all")"
[ "$(sed -n 18p "$TMP/names_all")" = "document-heading-pdf" ] \
    || fail "the eighteenth task is not document-heading-pdf: $(sed -n 18p "$TMP/names_all")"
[ "$(sed -n 19p "$TMP/names_all")" = "document-format-pdf" ] \
    || fail "the nineteenth task is not document-format-pdf: $(sed -n 19p "$TMP/names_all")"
[ "$(sed -n 20p "$TMP/names_all")" = "memory-two-session" ] \
    || fail "the twentieth task is not memory-two-session: $(sed -n 20p "$TMP/names_all")"
head -n 9 "$TMP/names_all" > "$TMP/names_eval"
# shellcheck disable=SC1090
. "$TASKS"
printf '%s\n' $TASK_NAMES > "$TMP/names_tasks"
cmp -s "$TMP/names_eval" "$TMP/names_tasks" \
    || { echo "FAIL: task NAMES drifted" >&2; diff -u "$TMP/names_eval" "$TMP/names_tasks" >&2 || true; exit 1; }

echo "OK: 9 task prompts and 9 task names byte-identical between $EVAL and $TASKS"
echo "OK: tasks 10 to 20 (resume-feedback, memo-docx, summary-pdf, pdf-section, workbook-cell, document-copy, document-list, document-format, document-heading-pdf, document-format-pdf, memory-two-session) present in $EVAL and held out of $TASKS"
