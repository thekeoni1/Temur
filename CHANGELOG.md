# Changelog

Newest first. Dates are release dates; "Unreleased" ships next.

## v0.50.1 - 2027-01-01

- When you ask temur to remember or forget something and the model ends
  its turn without a successful `memory` call, temur now asks it once
  more, unless memory calls are refused in that run. If nothing is
  saved, temur tells you so. Before, a small model could say it had
  noted a fact when it had not. This works for requests in English.
  `"memory": false` turns it off together with the tool. USAGE.md,
  "Memory", has the details.
- The i686 binary is about 4 KB larger.

## v0.50.0 - 2026-12-31

- temur can remember facts between sessions. A new `memory` tool keeps
  short entries in two text files beside the config, `memory/user.md`
  (1,375 characters) and `memory/notes.md` (2,200), and every new session
  reads them into its system prompt. It is on by default and asks before
  it saves, as `write` does; `"memory": false` in the config turns it off.
  USAGE.md, "Memory", has the details.
- The tool makes the prompt longer: 7,630 tokens for the full profile
  (7,264 before) and 2,876 for the compact one (2,650 before), counted
  with Qwen3-4B-Instruct-2507 and nothing saved. What is saved adds to
  that.
- The i686 binary is about 38 KB larger. scripts/release.sh now fails when
  it is over 9,250,000 bytes; the limit was 9,000,000.

## v0.49.3 - 2026-12-30

- `write` over an existing text file now refuses, on most file systems,
  if the path no longer holds the file this session last read or wrote,
  for example because another program saved a new file there. That
  includes `sed -i`, `patch` or `git checkout` run through bash. Read the
  file again and `write` works. Before, `write` replaced the other file
  without a word.

## v0.49.2 - 2026-12-29

- `write` over an existing text file, and `edit`, no longer go through a
  link that another program swaps into the path after their checks. Before,
  that could get a different file replaced. The key file check and the
  permission rules are asked again about the file itself, also for a new
  text file.
- `edit` now refuses if another program replaced the file after `edit`
  read it, as many editors do when they save. It says so, and the other
  program's version stays. Before, `edit` overwrote that version.

## v0.49.1 - 2026-12-29

- `temur doctor` now fails on an unknown `approve_mutations` value or a
  bad `cost_advisory_step_usd`, as startup already did.
- `write` and `spreadsheet` now fill the .xlsx, .docx or .pdf file they
  opened, not whatever its name leads to by then. Another program that
  swaps the name or its directory at that moment no longer gets a
  different file replaced, and the key file check and the permission
  rules are asked again about the opened file. Writing over an existing
  text file, and `edit`, still go by name; that fix is queued.
- When writing a new file fails, `write` and `spreadsheet` remove the
  file they created, if it is still where they created it. That no
  longer removes a different file if another program swaps the directory
  at that moment.

## v0.49.0 - 2026-12-27

- New `permission` list in `config.json`: rules that allow, ask about or
  deny a tool call by command or path pattern. The last matching rule
  wins. A `deny` beats a session allow and `--allow-mutations`, an `ask`
  prompts every time, and an `allow` skips the mutation question. The
  rules do not stop a bash command from reading a file. See "Permission
  rules" in docs/USAGE.md.
- Reading a `.env` or `.env.*` file now asks first, and so does a grep of
  one. Runs that cannot ask (`-p`, piped) refuse, even with
  `--allow-mutations`. `.env.example`, `.env.sample` and `.env.template`
  are not affected. To turn this off, add two `allow` rules on `read`,
  for `.env` and `.env.*`.
- `/status` and `temur doctor` show the permission rules.
- A tool call whose input is not a JSON object is refused, for every
  tool. Before, a tool with parameters also accepted a list of values and
  matched them to its parameters by position.
- `"permission": null` in `config.json` is a startup error, as any other
  value that is not a list of rules is. Leave the key out to have no
  rules of your own.

## v0.48.2 - 2026-12-27

- `scripts/weak_model_eval.sh` starts its llama.cpp server with one slot
  by default, as `scripts/serve.sh` does. `EVAL_SLOTS=server` restores
  llama.cpp's own count.
- With a key file configured and the key sandbox working, bash now asks
  before it runs, as the docs said, and `-p` and piped runs refuse it
  without `--allow-mutations`.
- File tools refuse a path that goes through a missing directory and then
  `..`, such as `missing/../report.xlsx`. Before, `spreadsheet` and
  `write` could replace an existing .xlsx, .docx or .pdf file that way
  (`spreadsheet` only .xlsx) without the usual checks, and both could
  create a file where a key file was configured but absent. An existing
  configured key file was reachable only if its name ended in one of those
  three; no key could be read.
- `spreadsheet` no longer creates a file through a symlink whose target
  does not exist, as `write` already did not. When either tool creates an
  .xlsx, .docx or .pdf file, it now refuses if a file has appeared under
  that name since it checked. Another program that swaps the name or its
  directory at that very moment can still get a file replaced.

## v0.48.1 - 2026-12-23

- Starting temur again on a llama.cpp server with one slot, the default
  of `scripts/serve.sh`, no longer makes the server read the whole prompt
  again. The check a session makes at its start, for a chat template that
  drops the tools, now asks the server to render the prompt instead of
  running two short completions. A server that answers the request without
  the tool with an error, or with no rendered prompt, still gets the two
  completions.

## v0.48.0 - 2026-12-22

- The compact prompt profile (the default below a 20480 window) no
  longer offers the todowrite and todoread tools. That leaves 562 more
  tokens for the task: the compact prompt now measures 2,650 tokens
  before the task starts. A model that calls a todo tool anyway gets an
  unknown-tool error. The full profile is unchanged.
- `temur doctor` quotes re-measured reference figures for the prompt:
  7,264 tokens for the full profile and 2,650 for the compact one. The
  old figures dated from v0.39.0.

## v0.47.0 - 2026-12-20

- Reading a .pdf now marks bold and italic text as Markdown
  `**bold**`, `*italic*` and `***both***`, as reading a .docx does.
  Headings keep their `#` marks and get no bold marks.
- Writing a .pdf now keeps bold and italic, so a .pdf that is read,
  changed and written back keeps its bold and italic text. Before, the
  written copy was plain.

## v0.46.13 - 2026-12-19

- A PDF printed from Microsoft Edge in some fonts, such as Calibri,
  no longer reads with spaces inside words.
- An HTML comment line in a document temur writes (.pdf, .docx) is
  dropped, and no longer joins the heading after it.

## v0.46.12 - 2026-12-18

- temur now keeps a copy of a document it has read, so a document a
  shell command empties or deletes can be recovered. The command's
  note names the copy.
- `"document_copies": false` in the config turns the copies off.

## v0.46.11 - 2026-12-18

- When a shell command changes, empties or deletes a document
  temur has read, the command's result now says so.

## v0.46.10 - 2026-12-16

- Reading a .pdf now marks headings with "#", "##" and "###" by font
  size, so a .pdf rewritten from what temur read keeps its
  headings.

## v0.46.9 - 2026-12-15

- When temur has saved an edited document beside the original and
  a later shell command changes that original, the command's
  result now says so and names both files. temur reports it and
  does not restore the file.

## v0.46.8 - 2026-12-15

- Word documents keep bold and italic. Reading one now shows bold
  and italic text as Markdown, so a copy written from it keeps the
  formatting. Before, a read dropped it and the copy came out
  plain.

## v0.46.7 - 2026-12-14

- Word documents keep their lists. Reading one now shows bulleted
  and numbered items as Markdown list items, and writing a .docx
  makes real Word lists, nested where the Markdown is nested.
  Before, a read showed list items as plain lines and the written
  copy lost the lists.

## v0.46.6 - 2026-12-14

- Reading a Word document now shows its headings as Markdown
  headings, so a document that is read, changed and written back
  keeps them. Before, headings were read as plain lines and the
  written copy lost them.

## v0.46.5 - 2026-12-13

- Writing a Word or PDF document now keeps each line of text as its
  own paragraph. Before, lines with no blank line between them were
  joined into one paragraph, so reading a document and writing it back
  merged all its paragraphs.
- When an unattended run has saved a document beside the original,
  temur's continue nudge now names the new file as the result and says
  the original must stay unchanged.

## v0.46.4 - 2026-12-12

- README: "Where it fits" is now "When to use it", with worked
  examples and a note on when another agent is the better choice.
- temur's write and spreadsheet tools no longer refuse the first call
  over an existing workbook. The call goes ahead and, as for any
  document temur did not create in that session, the workbook is left
  unchanged and the new one is saved beside it.
- The write, spreadsheet and edit texts the model reads now say that a
  write saves a new workbook beside the old one, except one temur wrote
  in the same session.

## v0.46.3 - 2026-12-11

- When temur's write or spreadsheet tool targets an existing document
  or workbook that temur did not create in that session, the file is
  now left unchanged and the new version is saved beside it as
  `<name>.edited.<ext>`. Before, the file was replaced and the original
  kept as `<name>.previous.<ext>`.
- The eval's summary-pdf check ignores case.

## v0.46.2 - 2026-12-10

- When no skills are installed, temur no longer offers the model the
  `skill` tool. Before, a small local model could call it with made-up
  skill names until the turn stopped.

## v0.46.1 - 2026-12-09

- `scripts/serve.sh` now starts the local server with `--cache-ram 0`,
  which turns off llama.cpp's host prompt cache. The pinned llama.cpp
  build allows that cache 8192 MiB by default, and in our test runs the
  default filled a 10 GB Linux VM. `CACHE_RAM=server` brings back
  llama.cpp's default, and `CACHE_RAM=N` sets N MiB. `start` warns when
  a running server's size differs, and `status` shows it.

## v0.46.0 - 2026-12-09

- `scripts/serve.sh start` now warns when `SLOTS` differs from the slots
  of a server that is already running, and says to stop and start it to
  apply the change. `scripts/serve.sh status` shows the slots.
- When a local server takes too long to start answering, the error now
  says it may be busy with another session, and that `SLOTS=server` lets
  two sessions run at once.
- A failed tool call's line in the transcript now shows its error
  instead of repeating the tool's name. When a session is resumed, a
  failed or interrupted tool call is marked as failed.
- Replacing a file this session has not read is now refused before the
  approval question, by both `write` and `spreadsheet`. Before, temur
  asked first and then refused the call whatever the answer.
- When temur refuses to replace an existing workbook the first time, the
  message now starts with "Nothing was written:".
- In an unattended run (`-p`, or piped input), the one continue message
  after a turn ends now follows only a successful `write`, `edit` or
  `spreadsheet` call, or a reply that ends on a question. A `bash` call
  no longer counts, so a turn that only looked at files through `bash`
  and then answered ends with its answer.
- Correction to v0.45.8: the first request after a context fold reuses
  only the start of the prompt the server already holds, the system
  prompt and tool definitions (3,090 tokens with the default local model
  and tools), not all of it. The rest is evaluated again, and the fold's
  own summary request is evaluated from the start.

## v0.45.8 - 2026-12-05

- `scripts/serve.sh` now starts the local server with one slot, so the
  first request after a context fold reuses the prompt the server
  already holds instead of evaluating all of it again. `SLOTS=server`
  brings back llama.cpp's own slot count, for example to serve two
  sessions at once. A server that is already running keeps its slots
  until it is restarted.

## v0.45.7 - 2026-12-04

- The hint that no document converter is installed now also follows a
  lookup that exits 0 because it is piped or ends in `|| true`
  (`which pdflatex | head`), when its output shows that nothing was
  found.
- Sessions: a turn that ends normally writes the session file once at
  the end, not twice.

## v0.45.6 - 2026-12-03

- In an interactive session, replacing an existing .xlsx workbook now
  asks once instead of twice: the first attempt is refused before any
  question, and the retry asks once.

## v0.45.5 - 2026-12-03

- An .xls file built to swell memory through its text, formulas or names,
  or to make opening it slow, is refused with a message instead of
  crashing or stalling temur. Before opening an .xls, temur now also
  bounds the memory its text takes, refusing one over 64 MiB, and the
  work opening it would take. An .xls whose last sector is cut short after
  its data, or whose "Workbook" stream is damaged while a "Book" stream in
  the same file is intact, is now read.

## v0.45.4 - 2026-12-03

- A crafted or unusual .xls file is refused with a message instead of
  crashing temur. Before opening an .xls, temur now measures what it
  would lay out and refuses one over 2,000,000 cells or one whose
  structure it cannot walk; a panic inside the spreadsheet library while
  reading an .xls is caught and refused the same way.

## v0.45.3 - 2026-12-02

- The release binaries are smaller: the libraries that read and write
  documents (spreadsheets, PDFs and Word files, and the zip and deflate
  code under them) are now built for size. The i686 binary is 331,680
  bytes smaller. Reading and writing documents may be slightly slower.
- scripts/release.sh now fails when the i686 binary is over 9,000,000
  bytes.

## v0.45.2 - 2026-12-02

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

## v0.45.1 - 2026-12-01

- edit on an `.xlsx`: a boolean cell given anything but `true` or
  `false` now becomes text; before, a number such as `1` became a
  number.
- edit may now refuse a very large workbook that it accepted before,
  with "it is over the 64 MiB memory limit for an in-place edit". The
  limit counts the memory the edit's own view of the workbook needs, not
  only its text, so a crafted workbook is refused before that view is
  built. read and write are unchanged.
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

## v0.45.0 - 2026-12-01

- edit changes an existing `.xlsx` in place, cell by cell. It applies
  `oldString` -> `newString` to the text read shows and writes only the
  cells whose values changed; the other cells and sheets, styles,
  column widths, formulas and defined names are kept. A formula cell
  whose value the new text changes is left as it is and named in the
  result; the other changes are written. It refuses, and writes nothing,
  a change that adds or removes rows, columns or sheets, a change to
  formula cells only or to a date cell, and text it cannot read as CSV.
  After a change the workbook flags its formulas for recalculation when
  it is next opened. No `.previous` copy is made. An `.xlsm` is refused
  with its own sentence; `.docx` and `.pdf` are refused as before.
- The first write or spreadsheet call over an existing `.xlsx` in a
  session is refused once, with nothing written, and the result points
  at edit for changing cells; calling the same tool again with the same
  path replaces the workbook as before. A workbook created in the same
  session, and every other file type, are not affected.
- The write and spreadsheet tool descriptions say that an existing
  `.xlsx` is changed with edit and that they replace the whole workbook.
- New dependency: the `emend` crate 0.1.2 (MIT OR Apache-2.0), which
  edit uses to rewrite the changed cells of a workbook.

## v0.44.0 - 2026-11-30

- A bash command with very large or endless output no longer crashes
  temur on 32-bit builds; in v0.43.0 and earlier it did once a stream
  passed 1 GiB. bash now reads each output stream to the end and keeps
  its first and last 4 MiB. Over 8 MiB, the result shows the start and
  the end of the stream with one line between them giving the bytes left
  out, for example `[... 8373609 bytes of output omitted ...]`, followed
  by the exit-code or timeout line as before. Output up to 8 MiB per
  stream is shown exactly as before.
- read holds at most 8,004 bytes of any one line, so a file with a huge
  single line no longer crashes it. A long line is shown as before: its
  first 2000 characters and `... (line truncated to 2000 chars)`.
- bash refuses a `workdir` whose path goes through a file (`f.txt/x`,
  `f.txt/`) the same way as one that does not exist.
- When edit's `oldString` is not found but matches one place in the file
  once ' and " are treated as the same, the not-found message names that
  line and asks for the file's exact quotes.
- The bash tool description now asks for a `workdir` inside the project
  and not "/" or the home directory.
- The hint that no document converter is installed also appears after a
  failed lookup or install of a known converter (for example `which
  pandoc` or a failed `pip install` of one).
- A read of a path that does not exist names a file of the same name in
  the project directory when there is one.
- Eval and release scripts: the eval records temur's exit status for
  every task and its preflight checks that MUSL_BIN is an ELF named
  `temur`; `bump_version.sh` rewrites only the README pin lines;
  `serve.sh stop` stops with a timeout, then forces, and says which it
  did; `release.sh` prints the release title shell-quoted.

## v0.43.0 - 2026-11-30

- Before each request is sent, temur now estimates its full size against
  the context window, counting characters outside plain ASCII text at
  1.5 tokens each instead of a quarter. If the estimate reaches the
  window it makes room first: it folds the turn once if it can, else it
  halves the largest tool result, at most four steps per request, each
  with a line ending "(pre-send k of 4)". It folds at most three times
  per turn, a bound of its own, then only halves; these folds do not
  use up the recoveries after a server rejection and do not count as
  one. A conversation that stays below the window sends the same
  requests as before.
- With `auto_compact` off (the default in the REPL and TUI), a request
  that does not fit, whether the server rejected it or the check above
  predicts it, now folds the turn as one-shot runs do, instead of only
  cutting the largest tool result. The 80% advisory is unchanged.
- After the server rejects a retry again, temur halves the largest tool
  result and retries up to three more times before reporting the error.
  With `auto_compact` on, a turn that has been rejected once may fold
  again at the advisory threshold up to three more times after its usual
  three.

## v0.42.1 - 2026-11-29

- A bash `workdir` of "/" or of a directory above the project (such as
  ".." or "/home") now runs the command in the project directory, and
  the result starts with one line saying so. A `workdir` that does not
  exist is refused with a message that names it, before the approval
  prompt. Any other directory, such as /tmp, and a `workdir` inside the
  project run as before.

## v0.42.0 - 2026-11-28

- When the unattended nudge fires, it now quotes the prompt of the turn
  it fires in and asks the model to check each thing that prompt asks
  for against what it actually produced, one item at a time, and to fix
  what does not match. The quote is capped at 1500 bytes; a longer
  prompt is cut at a character boundary, with a line giving the bytes
  shown. The firing conditions and the `unattended_nudge` opt-out are
  unchanged. With Qwen3.5-4B, on the two tasks where the failures were
  seen, 11 of 12 runs passed with the new nudge and 2 of 12 without it;
  on the full 24-run task set, 23 of 24 with it and 20 of 24 without.
- read `limit: 0` and bash `timeout: 0` now mean the default (2000
  lines, and the default timeout). Before, `limit: 0` returned no lines
  and `timeout: 0` killed the command at once. Negative values are
  still rejected.

## v0.41.0 - 2026-11-25

- The default local model is Qwen3.5-4B (Q4_K_M), replacing
  Qwen3-4B-Instruct-2507. `temur init`'s local template offers
  `qwen3.5-4b`, and its offline shortlist leads with it. On the
  nine-task eval it scored 9/9 in two runs, served with reasoning off.
- `scripts/serve.sh` starts the server with `--reasoning off` by
  default, because Qwen3.5-4B thinks otherwise. The new `REASONING`
  knob takes `off` (the default), `on`, or `server` (pass neither and
  keep the model's own default); any other value fails before the
  server starts. The "server starting" line shows the value.
- The first turn on a cold CPU-only llama.cpp server no longer times
  out. Since v0.40.0 the start-up check for a template that drops tool
  definitions sent the session's whole tool list, which such a server
  could take over a minute to read before it answered anything else; it
  now sends one small tool definition. `temur doctor` still sends the
  whole list.

## v0.40.0 - 2026-11-18

- A request the server rejects for exceeding the context window is now
  recovered up to three times per turn on a count of its own: temur
  compacts, or cuts the largest tool result, and retries. In v0.39.0
  that recovery shared the turn's three automatic compactions, so a
  turn that had already compacted three times ended on the server's
  error.
- Text-call recovery accepts `"function"` as the key naming the tool,
  as in `{"function": "read", "arguments": {...}}`, under the same
  rule as `"name"` and `"tool"`: only beside an arguments-like key.
  The nested OpenAI form, an object under `"function"`, is still not a
  call.
- When a llama.cpp server rejects a response as not matching "the
  expected peg-native format" after delivering one whole tool call,
  temur runs that call and the turn goes on, with one line saying the
  server rejected the rest. Llama 3.1 and 3.2 write several calls in
  one message and draw this. The calls after the first are lost, and a
  reject with no whole call still ends the turn. A response cut this
  way reports no usage, so the session's token totals undercount.
- `temur doctor` has a tool-call probe. Where the tools-drop probe
  PASSes on a keyless OpenAI-compatible endpoint, doctor sends one
  request that invites two tool calls, capped at 256 generated tokens,
  and reports how the answer came back: a PASS for a call through the
  tool interface, a WARN for a call written as text (with whether
  text-call recovery is on), a WARN when the server rejected part or
  all of the model's tool-call output. It never FAILs.
- A session on a keyless OpenAI-compatible endpoint now sends doctor's
  two tools-drop requests at start and on every `/model` switch, and
  prints one warning before the first chat request when the server
  drops the tool definitions. Both requests share 5 seconds; a probe
  that has not finished by then is dropped and nothing is said.
- Automatic compaction triggers later at a small context window. For a
  model id that does not look like a reasoning model, the room kept for
  one response is the smaller of `max_tokens` and a quarter of the
  window, so a window of 8192 with `max_tokens` 4096 compacts from 6145
  tokens used where v0.39.0 compacted from 4097. A turn also waits for
  two round trips after a fold before it folds again on its own.
  Existing configs change behaviour with no file edit.
- Measured across eight local models, 24 task runs each, against
  v0.39.0: runs that ended on a context-overflow error went from 3 to
  0. Pass counts did not move beyond run-to-run noise.

## v0.39.0 - 2026-10-27

- The default prompt no longer calls temur a coding agent for software
  engineering tasks. That opening is what Qwen3-4B 2507 quoted back
  when it declined a general question (a calculus explanation, a
  recipe, a translation). Both templates now open with a terminal agent
  for tasks on this machine, including answering from what it knows,
  and say that a question needing no file and no command is answered
  directly. On twelve general questions, three runs each, the full
  profile refused 3 of 36 against 13 for the old prompt the same day.
  The suite passed 10 of 72 against the old prompt's 16 of 72 (pass
  rule: lose at most 6), with the same-day old prompt at 3 of 24. Both
  templates are now ASCII.
- The scope-denial nudge recognises nine more refusal wordings, each
  copied from a reply the model was observed to write. None of them
  matches an observed file denial.
- doctor's comments about the `models/` strip now say it applies on
  both the keyed and keyless paths, and a keyless test pins it. The
  stripped listing names each id once. The prompt-floor reference
  figures are re-measured for the new prompt: 7,501 tokens full and
  3,267 compact at a 12288 window.

## v0.38.6 - 2026-10-16

- doctor's model check now strips a leading `models/` on both sides
  before comparing ids, as the REPL's three surfaces have since T64:
  Gemini lists every id as `models/<id>`, so every bare Gemini id, the
  correct one included, drew a WARN; the listing excerpt in that WARN
  shows bare ids too (found on the 2026-10-16 hosted suite run).

## v0.38.5 - 2026-10-11

- edit's approximate (block-anchor) match no longer trusts a line the
  tool registry altered before the model saw it: a line carrying the
  session key, which read's output shows as [redacted], now counts as
  not shown, like a line cut at 2000 characters, so an edit copying the
  redacted text cannot write it over the real key. An edit over such a
  line, and over a cut line, is refused with a message that names the
  line and says edit cannot change it, instead of asking for a read
  that cannot show it. An edit sent in the same response as the first
  read of its file is told to resend it, not to read again. (review of
  the v0.38.4 guard, 2026-10-11, eight findings: six fixed, two
  queued).

## v0.38.4 - 2026-10-05

- edit's block-anchor (approximate) match now trusts only lines the
  model actually received: a read cut to the model's context window, a
  line cut at 2000 characters, a read whose result was shortened after a
  context overflow, and a read in the same response as the edit no
  longer count as shown. read also stops at the registry's cap for the
  active model, so a long read on a small window ends with a
  continuation offset instead of an elided middle (review of the v0.38.3
  guard, 2026-10-05, ten findings: four fixed, five queued, one
  alternative not taken).

## v0.38.3 - 2026-10-03

- edit's block-anchor (approximate) match now splices only inside lines
  a read showed in this session, of the file as it was at that read. An
  applied edit or a write no longer counts as a read for it, a file
  changed since the read (by a command, a checkout, a formatter or
  temur's own edit) must be read again, and `/compact`, `/clear` and
  `/resume` forget what was shown. Before, one read of any part of a
  file, or one applied edit, trusted approximate edits anywhere in it for
  the rest of the session (review of the v0.38.2 guard, 2026-10-02, five
  bypasses, three shown by test).
- The block-anchor middle check counts only lines with a letter or
  digit, and applies to three-line blocks too: an invented one-line body
  is "not found" instead of replacing the real one.

## v0.38.2 - 2026-10-01

- edit's block-anchor fallback (first and last lines of oldString found,
  middle differing) now refuses a file the session has not read, and,
  for a block of four or more lines, binds at the expected offset only
  when at least half of oldString's middle lines appear in the file's,
  in order. Before, an invented oldString whose first and last lines
  happened to match was spliced over real code with only a note (laptop
  dogfood, 2026-10-01: two files overwritten after a grep with no read).
  An edit arms write's read-first check only when it applied; a refused
  edit no longer counts as a read.

## v0.38.1 - 2026-09-29

- `scripts/serve.sh` and the container recipe in docs/OFFLINE.md now pass
  `-a`, so the server lists the model by its file name instead of
  `/model.gguf`. Without it `temur init` never recognised a reasoning
  model on the documented path and wrote `max_tokens` 4096 (found on the
  first dogfood of v0.38.0). A config written against the old id keeps
  working, since llama-server ignores the request's model field; running
  `temur init` again or `/model <name>` picks up the new id, and
  `temur doctor`'s listing check names the mismatch as advisory.
- grep's `include` filter now says when it matched none of the files it
  walked, where it used to answer "No matches found" as if the tree had
  been searched. It also accepts a comma list ("README.md,*.py") as the
  alternation the model meant. In globset a comma is a literal, so that
  include matched nothing, and a rename task ended by reporting no
  instances over nine hits (laptop dogfood, 2026-09-28).

## v0.38.0 - 2026-09-23

- `/clear` keeps the conversation instead of destroying it. The history is
  saved to its own session file first, named by the UTC time of the clear
  (`20260921-160000`, or `<name>-<stamp>` when the session has a name),
  and the notice prints the key: `/resume <key>` brings it back and
  `/sessions` lists it. The session itself is emptied and persisted
  immediately as before, so `--continue` still resumes empty. Clearing at
  a fresh prompt archives nothing, and a failed archive leaves the
  conversation alone rather than clearing it.

- Starting `temur` again in the same directory keeps the last
  conversation. A plain start used to save its first turn straight over
  the directory's session file; it now copies that file to a timestamped
  archive first and prints the key, so `/resume <key>` brings it back.
  The archived file is emptied at the same time, so a start that runs no
  turn does not archive it again.
  A session file that exists but cannot be read is left untouched and
  that run goes unsaved. `--continue`, `--resume` and one-shot `-p` behave
  as before. A `/clear` archive cut to the session size cap now says so.

- A thinking model's reasoning on an OpenAI-compatible server is no
  longer dropped. llama.cpp (by default), vLLM, DeepSeek and xAI stream
  it as `reasoning_content`, and some proxies as `reasoning`. It shows as
  the thinking indicator, as on the anthropic provider, and is kept in
  the session file. A reply cut off by `max_tokens` mid-thought used to
  come back empty and now keeps what the model thought. The reasoning is
  never sent back to the server, and it is left out of requests to an
  Anthropic model too, which verifies thinking by a signature this
  reasoning does not have. A session that reasoned on a local model can
  switch to an Anthropic model; a reply that was only reasoning is
  dropped from that request, and the prompts on either side of it are
  sent as one message.

- The notices say when reasoning used up the reply. A reply cut off by
  `max_tokens` before the model wrote any answer now reads "reached while
  the model was still thinking (~N tokens of reasoning, no answer yet)"
  and says that on an OpenAI-compatible server a reasoning model wants
  half the context window, 4096 to 16384 (next bullet); N is the server's
  output count, or the reasoning's length over four when the server
  reports none. A reply that finished with reasoning and no answer gets
  one notice saying so. The other truncation notices are unchanged.
  `/status` shows where `max_tokens` came from, as in
  `max_tokens: 1024 (from config)`.

- `temur init` and `temur doctor` recognise a reasoning model by its id
  (Qwen3 Thinking, DeepSeek-R1, QwQ, the o-series, `gpt-5`). On the local
  template, init writes `max_tokens` as half the context window, between
  4096 and 16384, and prints a line saying why; below a 32768-token
  window it suggests restarting `llama-server` with `-c 32768`. Doctor
  warns when a reasoning model on an OpenAI-compatible server has a
  smaller `max_tokens` than that, or a window under 32768. Every other
  model id gets the same config and output as before.

- `/compact` shows that it is working. Its summary call can take as long
  as a turn, and the TUI used to sit at an idle prompt meanwhile. The
  busy row now reads `compacting` until the notice arrives, and Esc
  cancels the call as it cancels a turn; the plain REPL prints a
  `compacting` line before the call. The same change fixes a latent
  hang where, after any command, a later turn could drop its busy row
  early and stop answering Esc.

## v0.37.0 - 2026-09-18

- A refused `replaceAll` now says how to finish the rename. When some
  match sites already carry newString and some do not, the refusal adds
  the way out: widen oldString with the text around it, for example the
  character that follows it, so it no longer occurs inside newString.
  Nothing is applied, as before.

- A model listing with more than one entry is read at the model you
  configured, not at whichever entry came first. A server that lists one
  model is read as before, whatever that entry calls itself, which is the
  llama.cpp case; when several are listed and none matches, temur reports
  no window rather than another model's.

- `/status` has a third endpoint form, `local network gpu-box:8080`, for a
  machine on your own network reached by name. It used to read `hosted`,
  which is the wording for somewhere requests cost money. A LAN endpoint
  does not get doctor's hosted cost NOTE.

- The "identical to your previous read" marker now compares the text as
  well as the length and the modification time. An edit that kept the
  file's length and had its timestamp put back, which is what a build step
  or a checkout can leave, used to read as unchanged.

- A grep hit that carries the rest of a wrapped sentence no longer reports
  that sentence twice. The carried line is consumed, so a pattern matching
  on both sides of the wrap gives one hit, counted once.

- A session that already has a `context_window` makes one startup request
  instead of two. It only needs the model's trained size to word the
  compact notice, and the second request could only supply a served size
  it would discard.

- LaTeX nested past 32 levels stays source instead of exhausting the
  stack. Nothing shallower renders differently.

- `install.sh` prints the exact line to run when the install directory is
  not on your PATH, with the real directory, and says to put it in your
  shell's startup file.

- Math written into a `.docx` or a `.pdf` is rendered instead of left as
  LaTeX source. The pass is the one the transcript has used since
  v0.34.0, so a document reads the way a reply reads: `$...$`,
  `$$...$$`, `\(...\)` and `\[...\]` under the same money guard,
  symbols, Greek letters, lifted exponents, spacing commands and
  wrappers. Fractions and roots, which the screen leaves as source, take
  a plain form in a document: `\frac{1}{4}` is `1/4`, `\frac{x+1}{2}`
  is `(x+1)/2`, `\sqrt{x+1}` is `√(x+1)`. A PDF's page is WinAnsi and
  substitutes only what the encoding can hold, so `x^2` becomes `x²`
  while `x^4` and `\int` keep their source rather than becoming `?`, and
  a root reads `sqrt(x)`. Code spans and code blocks are untouched, as
  they are on screen.

- Writing a document more than once in a session no longer costs you the
  original. The copy beside it, `<stem>.previous.<ext>`, now holds the
  last version temur did not write itself: your document moves aside on
  the first write, and temur's later writes replace only their own
  output, with the result line saying the original is still there. In
  v0.36.0 every overwrite rotated the copy, so a second write left
  temur's own first draft there and nothing of yours. A file changed
  outside temur since its last write, a save from Excel or Word, still
  moves aside as your newest version, and a session resumed with
  `--continue` or `--resume` moves the current file aside once more. The
  `spreadsheet` tool follows the same rule on the same path. Delete the
  copy when you are done; temur's own writes never recreate it.

- A plain REPL whose stdin or stdout is a pipe now refuses mutating tool
  calls instead of running them. It has nobody to ask, so it answers the
  way `temur -p` has since the approval default arrived: the first
  `write`, `edit` or `bash` call fails with the message naming
  `--allow-mutations` and `"approve_mutations": "allow"`, and the turn
  continues. A REPL on a real terminal still asks, and read-only piped
  runs are untouched. Scripts that pipe prompts into `temur --plain` and
  expect mutations need the flag or the config value; every script in
  this repository already passes it.

- `/model <profile> --save` switches to the profile and makes it the
  startup default by writing the `profile` key into config.json. It is
  the same careful edit `/model <id> --save` makes: your key order and
  unknown fields survive, and nothing is written if the switch fails.
  The setup wizard's closing line now says this instead of telling you
  to edit the file.

- A Gemini model id no longer draws the "not in the last /models
  listing" or "not in this listing" note. Gemini lists ids as
  `models/<id>`, and temur now ignores that prefix when it compares ids.
  Tab completion offers the bare id.

- Math in replies reads better in the TUI. Inside a formula, `\quad`,
  `\qquad` and `~` render as a space; `\text`, `\textbf`, `\textit`,
  `\mathrm` and `\mathbf` render their argument; and runs of spaces
  collapse to one. `\frac` and similar commands still show as source.

- Reading a `.docx` that temur wrote keeps the indentation of its code
  blocks.

- When a turn ends on a provider error, the session file now records it:
  the message as shown, the model, and how far the history had got. A
  registered API key in the error text is replaced with `[redacted]`, on
  screen and on disk. A session keeps the most recent 50 entries, each
  stored message cut to 1,000 characters (what the screen showed is
  not), `/clear` and `/new` drop them, and a session with no errors
  saves exactly as before.

- `"unattended_nudge": false` in the config turns off the continue nudge
  that an unattended run (`-p`, or a REPL fed from a pipe) gets when a
  turn ends without a tool call.

- The futile-call guard now also catches a model that changes its tool
  input slightly and gets the same result back. From the third identical
  result in a row, a call whose input is new to the turn counts as
  futile. An empty result and `(no output)` never count, and neither
  does `No matches found` from `grep` or `No files found` from `glob`,
  which is what a search that finished and found nothing answers. An
  acknowledgement from `edit`, `write`, the `spreadsheet` tool or
  `todowrite` does not count either when the call succeeded, because a
  change made is not information re-fetched. A failed call never breaks
  a run of identical results: it extends the run when its result is the
  same and is otherwise passed over, so one failing edit between two
  identical searches no longer hides the loop. A run of identical
  failures counts on its own, however far into the turn it starts, and
  any successful call ends it. The two notices now end
  with how many calls each rule counted, for example `(4 by input, 2 by
  result)`; the text the model reads is unchanged.

## v0.36.0 - 2026-09-16

- Writing over an existing document (.xlsx, .xlsm, .xls, .ods, .docx or
  .pdf) no longer destroys it. The old file is first renamed to
  `<name>.previous.<ext>` in the same directory, replacing any older copy,
  and the result line says where it is. The `spreadsheet` tool does the
  same when it replaces a workbook. A symlink to an existing document is
  moved aside like any other file, and the new document is a regular file.
  `edit` on a .xlsx, .docx or .pdf now
  says temur cannot edit documents in place and points to `read` and
  `write`; on a file that is not UTF-8 it says so, and `File not found`
  now means the file is missing. The original survives the first
  overwrite; a second overwrite of the same document replaces that copy
  with the first output, since one generation is kept.

- temur now builds with rustc 1.96.1, pinned in `rust-toolchain.toml` for
  local builds and CI, and the release profile uses fat LTO with one
  codegen unit. The published i686 binary drops from 9,869,908 bytes
  (v0.35.0) to 8,290,516 bytes (v0.36.0); most of that is the profile
  change, measured on its own in ROADMAP. The C compiler that builds ring
  is not pinned, so a build on another machine can still differ by a few
  thousand bytes.

- The system prompt now carries today's date in UTC, so a model knows the
  current year. Set `TEMUR_TODAY=YYYY-MM-DD` to override it; any other
  value is ignored with a startup notice. `--mock` runs use 2026-01-01.
  The line costs 18 tokens in each prompt profile.

- A network error now names the server it could not reach. A refused
  connection reads `nothing is listening at 127.0.0.1:8080: is your model
  server running? (temur doctor checks reachability)`, and other network
  errors and timeouts end with `(endpoint host:port)`. The label never
  carries a username, password, path or query.

- When a local model was trained for a larger window than the server
  allocates, the compact-profile notice at startup says to start the
  server with `-c 20480` or more. temur reads the trained size from the
  server's `/models` listing and falls back to `/props` for the served
  size. To reach `temur init`'s local setup, which sets `context_window`
  to 8192, startup now makes one bounded 3 s keyless GET for a
  compact-window local session where before there was none, two in the
  fallback case. The `-c` advice appears at startup only; a `/model`
  switch keeps the earlier wording. `temur doctor` adds that a
  `context_window` below 20480 also means the compact profile and the 8k
  tool-output cap.

- For openai-compat profiles the startup banner, `/status` and the TUI
  header say whether the endpoint is local (loopback, a private or
  link-local address, `localhost` or a `.local` name) or hosted, and
  `temur doctor` notes that a hosted profile costs money per request.

- A `grep` hit in a PDF or Word document whose extracted line stops
  mid-sentence now includes the next extracted line, once, so a wrapped
  sentence reaches the model whole or nearly whole. The reported line
  number is unchanged, and spreadsheets are excluded.

- An edit that has already been applied is refused instead of applied a
  second time. Resending an edit whose new text extends the old text in
  place used to append the addition twice. With `replaceAll`, a file where
  some matches are already edited is refused outright, and the message
  says how many.

- A read that repeats the previous read of an unchanged file now starts
  with `[unchanged: identical to your previous read of this file]` and
  still returns the content. A repeated identical read now returns a
  marked result, so the futile-call guard fires one call later on
  repeated reads. An edit whose new text equals the old text now says
  there is nothing to change and to continue with the task.

## v0.35.0 - 2026-09-13

- **A fresh Gemini profile now knows its own context window.** `temur
  init` and `init --add gemini` write `"context_window": 1000000`, the
  published window of the `gemini-3.6-flash` id the template already
  defaults to. Without it the context usage advisory, auto-compaction and
  the context-scaled tool-output ceiling were all off until you added the
  line by hand, and a profile does not inherit a global `context_window`
  the way it inherits `max_tokens`, so `init --add gemini` left you with
  no window at all. The OpenAI and xAI renders are unchanged, byte for
  byte. Prices are still opt-in for every hosted non-Anthropic provider,
  because they change more often than windows do; `docs/USAGE.md` shows
  where they go and names the date its example was read.

- **`grep` now searches a document instead of skipping it in silence.**
  `grep` reads raw bytes and skips any file with a NUL byte in its first
  4 KB, which is every real PDF, spreadsheet and Word file, and it said
  only "No matches found" afterwards. A model cannot tell that from
  having searched the file and found nothing, so it concludes the text is
  absent and stops. Measured on a 4B model against an unchanged build:
  asked for a named section of a 13-page PDF, the unchanged build failed
  both runs, reformulating the pattern three times in one of them and
  receiving the same empty answer each time. A file whose extension
  `grep` can turn into text is now searched as that text, and a match
  reports the line number `read`'s `offset` accepts, so the number is one
  the model can act on. The same measurement passed both runs. A document
  that cannot be read as text is still skipped, and `grep` now says how
  many and suggests reading one to see the error. Searching a file that
  is not a document is unchanged, and so is the prompt: 0 tokens in both
  profiles.

- **A workbook with one cell in a far corner could abort temur, and now
  reads within a bound.** A spreadsheet is laid out in memory between the
  cells it really holds, so a sheet with a value in A1 and another in the
  last row and column asked for 512 GiB, and an allocation that large
  does not fail politely: it ends the process, losing the session. The
  file that does it can be under two kilobytes. `.xlsx` and `.xlsm` are
  now read one cell at a time and never laid out, and a read stops at the
  window it was asked for rather than rendering the whole sheet first. An
  `.ods` is measured before it is opened, since that format is laid out
  during the open, and one whose content spans more than two million
  cells is refused with a sentence saying what to ask for instead. The
  64 MiB decompression cap, which applied only to `.docx` before, now
  applies to workbooks. The text of a spreadsheet read is unchanged, byte
  for byte; a read that stops at its window says so instead of quoting a
  total, as a PDF read already does.

- **An unattended run that stops to ask or to declare victory is told to
  finish and prove it.** When nobody is reading a session, a turn that
  ends with no tool call ends the work: the question waits for an answer
  that never comes, and the completion claim goes unchecked. Such a turn
  now gets one more user message saying nobody is reading, to decide for
  itself if the task is unfinished and to run whatever proves the result
  if it is finished. It applies to `-p` and to the plain REPL with piped
  stdin, fires at most once per session, and requires that the turn ran
  a mutating tool or ended on a question mark, so a read-only turn is
  left alone. On a 16-task Terminal-Bench subset against the previous
  commit it did not cost passes (2/16 and 1/16 against 1/16 and 0/16,
  inside a one-task noise floor) and cost 17.5% wall clock. What the extra
  turn buys depends on the model: counted per nudged cell, a tool call
  followed it in 4 of 24 on the nine-task eval and 6 of 18 on the subset
  with a 4B, where the rest wrote another paragraph, against 15 of 16 on
  the same subset with a Qwen3-8B, which cost 44.6% wall clock on that
  model. Prompt size is unchanged, 0 tokens in both profiles, because the
  message is sent only when the shape occurs.

- **Markdown written to a `.docx` or `.pdf` path becomes the document.**
  The `write` tool already turned CSV at an `.xlsx` path into a
  workbook; it now turns Markdown at a `.docx` or `.pdf` path into a
  Word document or a PDF, with nothing installed on the machine and no
  new crate in the binary. Headings 1 to 3, paragraphs, bold, italic,
  inline code, fenced code blocks and bullet and numbered lists are
  rendered; tables, images and links are not (a link becomes its text)
  and nested lists flatten. List items carry a literal `- ` or `1. `
  rather than Word numbering. The PDF is Helvetica and Courier on US
  Letter with WinAnsi text; a character WinAnsi cannot hold becomes `?`
  and the result line says how many were replaced. On the eval's
  memo-docx task a small local model went from 0 of 3 to 5 of 5.

- The `write` tool's description no longer says it can never create
  binary formats, which stopped being true when `.xlsx` routing
  shipped. It now says what a `.xlsx`, `.docx` or `.pdf` path writes and
  sends any other binary format to a script under bash. 5 prompt tokens
  in either profile.

- **A missing converter, or text redirected into a `.pdf` name, now
  points at the `write` tool.** Asked for a PDF, a small local model
  wrote its text to a `.txt` and then reached for pdftk, pandoc, pip or
  a shell redirect, none of which exist offline, and never sent the
  `.pdf` path to `write`. A bash result now ends with one line naming
  the tool when a command that names a `.pdf` or `.docx` and fails
  with 127 or is a failed `pip` or `apt` install, or when a command
  succeeds but leaves plain text under a document name. The
  `spreadsheet` tool refuses a path that does not end in `.xlsx`
  instead of writing a workbook to it. On the eval's summary-pdf task:
  0 of 5 before, 3 of 5 after.

- **A `glob` pattern that lists file names with commas now finds them.**
  Asked which of alpha.txt, beta.txt and gamma.txt holds a string, a
  small local model's first call was `glob` with the pattern
  `alpha.txt,beta.txt,gamma.txt`. The glob library reads that as one
  filename with two commas in it, so the tool answered "No files found"
  and the model told the user the files did not exist. On the previous
  binary that happened in 7 of 10 runs of the eval task and 6 of those
  7 failed. A comma outside braces now splits the pattern into
  alternatives: a file matching the whole pattern or any piece is
  listed, and the output ends with
  `(comma-separated pattern read as 3 alternatives)` so the transcript
  shows what was done. Brace patterns such as `*.{txt,md}` and
  comma-free patterns are unchanged. On the fixed binary the same task
  passed 10 of 10, with the comma shape sent 4 times.

- The `glob` and `grep` tool descriptions no longer end by sending an
  open-ended search to "the Task tool", which temur does not have. The
  two lines cost 54 prompt tokens in either profile.

## v0.34.0 - 2026-09-10

- **A model that says it cannot read your file is now sent to read it.**
  Asked "can you read my resume and give me feedback?" in a directory
  holding one PDF, a small local model answered "I can't directly read
  or process files like a resume. However, if you'd like to share the
  content of your resume ... just paste the text here!" and made no tool
  call. It can read that PDF; nothing stopped it. Now the same request
  gets one nudge saying files are readable here, naming `glob` and the
  working directory as the ways to find one, and the model finds the
  file, reads it, and answers with feedback that quotes the document.
  Two existing prompt sentences did not cover this, because both address
  a model that ASKS for a file, and this one asked for nothing, it
  declared an inability. The phrases it matches are the wordings models
  were observed to use, so a refusal worded some other way still gets
  through; it counts against the same per-turn nudge cap as the other
  recovery paths, and a turn that used any tool is never touched.

- The `read` tool's description no longer claims it returns images and
  PDFs "as file attachments", which was never true of temur, and never
  said anything about Word or spreadsheet files, which it has read since
  v0.33.0. It now names the office formats and says they come back as
  extracted text. The line costs 21 prompt tokens in either profile.

- A local model whose chat template prints the element type of an array
  parameter can now use temur's tools. Every turn that sent tools to
  gpt-oss-20b died before a token was generated, with the server
  returning HTTP 500 and a Jinja render error naming
  `param_spec['items']`. No configuration helped, because the cause was
  in temur: of all the array parameters in its tool definitions, one did
  not say what its elements were, the rows of the `spreadsheet` tool.
  Templates that ask an array what it contains resolved that absent key
  to the dictionary's own `.items` method and refused it. The element
  type is now declared, and gpt-oss-20b goes from 0/9 to 9/9 on the
  nine-task local eval, twice, with nothing else changed. It costs 25
  prompt tokens per turn in either profile. `temur doctor` already
  reported this failure in the server's own words, and a test now walks
  every tool schema in both prompt profiles so no array can ship without
  an element type.

- **A model id your key cannot use is now caught by `temur doctor`,
  instead of by your first message.** Setting the active model to an id
  the provider will not serve you used to pass every check temur had:
  `init` accepted it (that is deliberate, you may know about a model the
  listing does not show), `doctor` reported all-clear with a line saying
  the model check "would need an authenticated request", and the first
  thing you sent came back as the provider's own 404 with nothing
  connecting it to the two commands that fix it. Doctor now checks keyed
  selections too, with one authenticated listing request per endpoint,
  sent only to the endpoint your config already gives the key to on every
  turn and skipped entirely under `--no-network`. If the key file is
  missing or empty, doctor sends nothing at all and says so on the line.
  Being absent from a listing is a warning, never a failure, and an id
  that a listed dated id extends (`claude-haiku-4-5` against
  `claude-haiku-4-5-20251001`) counts as present, because hosted
  providers leave live aliases out of their own listings and proxies
  alias freely. If a turn does 404 anyway, the error now ends by naming
  the active model, `/models`, and `/model`; and `/models` says when the
  id you are running is not in the listing it just printed. No key byte
  appears in any of it.

- **An OpenAI `gpt-5` or o-series model no longer fails every turn over
  the token-cap parameter name.** Switching to `gpt-5-mini` in a running
  session used to kill every turn with the provider's own 400:
  "Unsupported parameter: 'max_tokens' is not supported with this model.
  Use 'max_completion_tokens' instead." The field that fixes it already
  existed, but nothing connected the server's advice to it, so there was
  no way to know the knob was there. temur now reads the rejection and
  retries the same request once with the name the server asked for,
  keeps that name for the rest of the session, and prints one line
  saying it did. The learned name is never written to your config, and
  it resets when the selection changes. On `api.openai.com` the right
  name is picked up front instead, for `gpt-5`-or-later and o-series
  ids, including one you switch to mid-session; everywhere else the
  classic name is still what goes out first, because a proxy serving a
  `gpt-5` id need not behave like OpenAI. Only that exact rejection
  triggers a retry, every other 400 reaches you unchanged, and if both
  names are refused temur stops after two attempts and names the knob.

- **temur reads PDFs and office files, and writes spreadsheets.** A PDF
  resume sitting in the working directory used to be refused as binary,
  `pdftotext` was not installed, and the model asked you to paste the
  text; asked for a spreadsheet with a chart, the model wrote a good CSV,
  shelled out to LibreOffice, got "not installed", and dead-ended. Both
  now work with nothing installed on the machine, because the parsers are
  pure Rust compiled into the binary. Reading needs no new tool and no
  new argument: `read` takes `.pdf`, `.xlsx`, `.xlsm`, `.xls`, `.ods` and
  `.docx` the way it takes any other file, and the extracted text pages
  through the same `offset`/`limit` pipeline, so a 300-page PDF behaves
  like a long log. Spreadsheets come back as one block per sheet with
  rows as CSV lines, showing CACHED VALUES rather than formulas, which is
  what a person looking at the sheet sees. Writing a plain spreadsheet
  needs no new tool either: write CSV content to a path ending in `.xlsx`
  and you get a one-sheet workbook. Nothing is ever written as a formula,
  so a field beginning `=`, `+`, `-` or `@` that is not simply a number
  lands as text and CSV content cannot inject one.
  Charts and multiple sheets are the one thing CSV cannot express, so
  they are the one thing that got a new tool, `spreadsheet`. Documents
  are treated as hostile: extraction runs inside a panic boundary, a
  malformed or encrypted file or a scan with no text layer each get one
  sentence saying what happened and what to do about it, and an input is
  capped at 32 MiB (64 MiB decompressed for zip-based formats) because
  this is a 32-bit binary. temur still cannot see images, and does not
  write `.docx`, `.pptx` or PDF. The binary grows by 3.06 MiB on the shipped i686-musl static build (6,245,100 to
  9,453,740 bytes stripped; 3.54 MiB on i686-gnu) and
  the dependency tree goes from 112 crates to 177, all permissive and
  now enumerated in `docs/THIRD-PARTY-LICENSES.md`. The chart tool is the only
  part of this that costs anything on every turn: 461 prompt tokens, in
  both prompt profiles.

- **A project can tell temur how to behave.** Put a `TEMUR.md` in your
  repository (or an `AGENTS.md`, the cross-tool convention other agents
  already read) and its text joins the system prompt at startup: build
  commands, conventions, what not to touch. Both the repository root and
  the working directory are read, root first, so a monorepo's shared
  rules and a subdirectory's own rules both arrive; when both names sit
  in one directory, `TEMUR.md` wins there. The file is read ONCE per
  session, so editing it mid-session changes nothing until you restart,
  and a startup line names what was loaded and how big it was, with
  `/status` repeating it and `temur doctor` reporting what it would load
  here. Long files are capped, and the line says "truncated" rather than
  quietly shortening them. A repository you have not read yet is text
  the model will follow, so `--no-project-instructions` (or
  `"project_instructions": false`) refuses it. A 929-byte file measured
  239 tokens.

- **Esc now stops a file search, and a search over a huge tree stops
  itself.** `glob` and `grep` walked the whole tree under their root and
  read the interrupt only BETWEEN tools, so a search that started was a
  search you waited out: on a Windows drive mounted into WSL that meant
  about five minutes with "interrupting..." on screen and no way to stop
  it short of force-quitting. Both now check for an interrupt on every
  entry they visit and return immediately when one lands, in the same
  shape an interrupted `bash` command already returned. They are also
  bounded independently of you: a walk gives up after 200,000 entries or
  ten seconds, whichever comes first, and returns what it found plus one
  line saying it stopped and to narrow the path or pattern. Nothing that
  a search could not already see becomes visible: protected files are
  still filtered out entry by entry, cut short or not.

- **The model looks in your folder before asking you for a file.** Given
  a resume sitting in the working directory, "look at my resume" used to
  answer "Please upload your resume file", then "I haven't received the
  file yet"; only asking "what can you see?" made it search, and it
  found the file at once. Both prompt profiles now say that your files
  are usually already in the working directory, to look for them before
  asking, and that there is no upload. That costs 29 tokens.

- **`temur init` can be answered wrong and recovered from, and says a
  quarter less while doing it.** Paste the wrong key and the wizard used
  to answer "Key file ... already exists; left untouched." with no way
  forward, because `--force` only ever governed the config: it now asks
  once whether to replace the key, defaulting to No, and an explicit yes
  reaches the same hidden prompt first entry uses. `--force` still never
  touches a key file. Answer the key path with a bare name like `mykey`
  and init used to fail with "No such file or directory" naming nothing,
  having already written a config pointing at the unusable path: that
  name now means the working directory, an unusable path is named with
  the reason before anything is written, and a key step that fails
  afterwards takes the config back with it. The closing advice matches
  what the wizard just saw, so a run that listed a live server's models
  no longer tells you to go start that server. The hosted templates say
  that model ids other than the default work and that `/models` lists
  them. Everything the wizard says is shorter: the same five runs print
  a quarter fewer words, with the explanation of the hidden key prompt
  moved to the hidden key prompt.

- **A dead endpoint can no longer hang a turn, and Esc lands within the
  timeout.** Both chat transports were built with no timeouts at all, so
  a proxy, local server, or middlebox that accepted the connection and
  then went quiet held the turn forever, with Esc showing
  "interrupting..." that never arrived. Connecting is now bounded at 10
  seconds and the wait for a response is bounded at 60. Streaming is
  bounded differently and on purpose: the limit is 120 seconds of
  SILENCE, which resets on every chunk, so a long answer from a slow
  local model is never cut off no matter how long it runs in total. A
  timeout ends the turn as an ordinary network error with the session
  intact, and is not retried, because re-sending the same request at an
  endpoint that just ignored it for a minute only buys another minute of
  silence.
- **`temur --help` now points at `/help`.** temur has two help surfaces,
  and the command-line one never mentioned that a session understands its
  own commands.
- **A turn can no longer start out uninterruptible.** The agent thread
  announces that it is waiting for input and only then blocks, so on a
  fast enough machine a prompt submitted in that instant could be
  overtaken by its own announcement: the session then ran the turn while
  believing it was idle, which showed the wrong chrome and, worse, turned
  Esc into a no-op for the whole turn. The idle announcement now carries
  the point in the conversation it was true for, and one a submission has
  already overtaken is ignored. Esc interrupts every turn again. The same
  defect wedged a test run for six hours twice on 2026-09-05, which is
  how it was found.
- **Seam tests that hang now fail in thirty seconds instead of running to
  the six-hour ceiling**, naming the call that never returned.
- **Math the default model writes now renders.** That model pads its
  delimiters (`$ x^2 + y^3 $`), and the guard that keeps "costs $5 and
  $10" from being read as math required tight delimiters, so nearly every
  formula it produced stayed literal. Padding on both sides now reads as
  math when the span contains a caret. Money is untouched: the widening
  is caret-only precisely because `basic_tier` in a padded sentence about
  dollars is not a formula.
- **The out-of-scope refusal nudge catches more of the refusals it is
  for.** The phrase it keys on was widened to the wording every observed
  refusal shares, and the window it searches was re-measured from the
  full transcript archive rather than extrapolated from three samples.
- **`temur --help` prints usage.** It used to answer "invalid option",
  and `temur help` answered "unknown command", so the only usage-shaped
  text in the binary was the first-run quickstart, which a user with a
  working config never sees. `--help`, `-h`, and `help` now print a usage
  page to stdout and exit 0, answered before any config is loaded so it
  works on a machine that has never run temur. Every flag the parser
  accepts and every subcommand it dispatches is listed, the diagnostic
  ones included, in their own group.
- **Tables in a reply render as tables.** A model asked to compare two
  things emits a markdown table, and until now the TUI parsed with
  strikethrough as its only extension, so every one of them arrived as a
  single run-together line of pipes. Each row now gets its own line with
  its cells joined by a dim ` | ` and the header row in bold. There is no
  column alignment and no box drawing: vertical structure alone is what
  makes a table readable in a terminal. Code spans, emphasis and the math
  substitution all work inside cells.
- **Scrolling up over the TUI no longer fills the input with an old
  prompt.** temur leaves the mouse to the terminal so that selecting and
  copying text keeps working, and the price is that the terminal delivers
  a wheel or touchpad scroll-up as Up-arrow presses, which is history
  recall. A scroll-up over an idle session could therefore leave the
  session's first submitted line sitting in the input box, and a stray
  touchpad brush was enough to do it. A burst of ten or more Up presses
  arriving together is now read as scroll and discarded. Holding Up to
  walk back through history is unaffected: a held key's presses arrive far
  enough apart to be told from a scroll, measured rather than assumed. A
  very short flick can still slip through, which leaves the older
  behaviour rather than anything worse.
- **temur asks before a tool changes anything.** `write`, `edit` and
  `bash` now prompt in an interactive session: the tool, what it is about
  to do on one line, and `y` to allow this call, `a` to allow that tool
  for the rest of the session, or anything else to decline. `read`,
  `glob`, `grep` and `skill` never ask, having nothing to change. A
  declined call goes back to the model as an ordinary tool error asking
  it not to retry unchanged, so the turn continues; against qwen3-4b, 8
  of 8 declined calls ended with the model adjusting or finishing rather
  than resending. A short list of destructive shapes (recursive `rm`,
  `mkfs`, `dd` to a device, `git reset --hard`, `git clean -f`, `shred`)
  adds a warning line to the prompt, which is emphasis rather than a
  separate gate: the base rule already asks about every mutation.
  `"approve_mutations": "allow"` in `config.json`, or `--allow-mutations`
  on the command line, restores the previous behaviour.
- **One-shot `-p` declines mutating calls instead of asking.** A run with
  nobody to ask denies rather than assumes: the first `write`, `edit` or
  mutating `bash` fails with an error naming `--allow-mutations` and the
  config key, in the same shape as the existing bash key-sandbox
  refusal. Read-only `-p` runs are unaffected. **This breaks any script
  that drives `temur -p` and expects it to write files, until the flag or
  the config value is added.** Every script in this repository has it.
  Two things outside this repository need it before their next run: the
  tb-bridge experiment adapter and the capture-env `drive.py`.
- **Math in assistant replies renders as math, not as its own source.**
  A solved integral used to come back as `Solve $ \int 2x \cos(x^2)\,dx $`,
  every delimiter and backslash intact, because math is not CommonMark and
  the parser never tagged it. The TUI now recognizes `$...$`, `$$...$$`,
  `\(...\)` and `\[...\]`, drops the delimiters, maps the common commands to
  Unicode and lifts whole `^`/`_` runs, so that reply renders as
  `Solve ∫ 2x cos(x²) dx`. Structural LaTeX it cannot place in one
  dimension (`\frac`, `\lim`) stays verbatim rather than being faked, a
  super/subscript run falls back whole rather than half-lifting, and code
  spans and code blocks are untouched. Prices are safe: "costs $5 and $10"
  needs a LaTeX signal between the dollars to be read as math, and has
  none.
- **A model that refuses a general question as "outside the scope of
  available tools" gets asked once to just answer it.** Dogfooded on
  qwen3-4b: "can you explain implicit differentiation to me" was refused
  as out of tool scope, while the same question reworded was answered in
  the same session, so the model had the knowledge and the phrasing alone
  lost it. When a turn ends on that refusal shape having called no tool at
  all, temur now says once that a general question needs no tool and asks
  for the answer directly. One nudge, capped like every other, and a turn
  that used a tool or that names the scope and then answers is left alone.
  When it fires it works: in live replays the model went straight from the
  refusal to a full, correct explanation. It fires on the common phrasings
  and not on every one, because the model paraphrases its refusal freely;
  the measured rate is recorded in the ROADMAP entry.

- The Phi-4-mini chat-template defect recorded in docs/OFFLINE.md is
  no longer an unfiled draft: the report was filed with the model
  publisher on 2026-09-03 as
  https://huggingface.co/microsoft/Phi-4-mini-instruct/discussions/47,
  and the bullet now links it. The defect itself was still present in
  the published `tokenizer_config.json` at the 2026-09-02 re-check. No
  measurement, claim, or recorded number changed.
- The LAN topology diagram in docs/OFFLINE.md says the static binary
  is ~6 MB rather than ~5 MB, matching the published v0.33.0 assets
  for the constrained side of that diagram (i686 6.20 MB, aarch64
  6.26 MB, armv7 5.55 MB). No measurement, claim, or recorded number
  changed.

## v0.33.0 - 2026-09-02

- **A compaction that frees nothing no longer counts as recovering from
  a rejected request.** When the server rejects a request as too large,
  temur folds the conversation and retries. If a compaction has already
  run in the same turn there may be only one round-trip left to fold,
  and folding it can free nothing at all while what actually filled the
  window sits in the round-trips kept verbatim, where a fold cannot
  reach it. A fold that frees less than a sixteenth of the conversation
  now says so and cuts the largest tool result as well, in the same
  single recovery, before the same single retry. Measured live first:
  across 32 cells of a local-model run the fold-and-retry arm fired
  three times, freed at most 95 bytes each time, and survived none of
  them, while the arm it was preempting survived both times it ran.
- **"compacting automatically" now prints only when a compaction really
  is about to run.** The line used to print as soon as the context
  crossing was found, and the compaction itself runs at the next safe
  point between round-trips; a turn that ended in between left the
  announcement on screen with nothing behind it. Nothing was lost when
  that happened, but it made the counts wrong. The line now prints
  immediately before the fold, and a turn that ends holding a crossing
  says nothing rather than something false.
- Navigation pass on the front-door docs: the README opens with a
  five-bullet summary and gains a documentation map, and
  docs/COMPARISON.md gains a results-at-a-glance table linking each
  headline number to its full section. No measurement, claim, or
  recorded number changed.
- docs/COMPARISON.md states its two evidence classes up front: the
  nine-task eval is temur's own suite and biased by authorship, the
  Terminal-Bench 2 sections are externally authored. The bias warning
  is now scoped to the two own-suite sections, and the stale line
  saying a neutral third-party suite did not exist yet is replaced by
  links to the two Terminal-Bench sections that now carry it. No
  measurement, claim, or recorded number changed.
- Staleness pass over the docs: claims overtaken by T42, T43 and the
  two desktop experiments are retired. TUI.md now says the force-quit
  arm expires on a 2 s window rather than on any key, and points at
  USAGE for paste behavior; OFFLINE.md scopes "advisory, not
  enforcement" to the usage warning itself and points at the
  auto-compaction and overflow-recovery paths where temur does act on
  its own, names the startup `/props` probe as a third source of the
  context window, and no longer calls the estimate blind between
  round-trips; COMPARISON.md points at the experiment-5 section that
  has since run rather than calling it queued, and dates the
  auto-compaction blind spot to v0.29.1; ROADMAP.md marks the executed
  T40 item and says which of its sections are the 2026-07-18 plan kept
  verbatim; the README binary figure is ~6 MB, matching the published
  v0.32.0 i686 asset. No measurement, claim, or recorded number
  changed.

## v0.32.0 - 2026-09-01

- **The TUI understands pasting.** Bracketed paste is enabled, so a
  paste arrives as one event instead of as one key per character.
  Pasting a multi-line block now puts the whole block in the input
  line, newlines and all, and sends it as a SINGLE prompt when you
  press Enter. Previously each pasted newline was an Enter, so a
  pasted block was chopped into one turn per line and submitted
  serially as each turn ended, with no way to stop it. A paste never
  submits by itself, whatever it contains; only Enter submits. Enter
  end-trims only, so pasted indentation survives, and a multi-line
  paste opening with `/` is treated as a prompt rather than a command.
  Pasted newlines are drawn as a dim return glyph on the input line;
  the input line is still a single-line editor, not a multi-line one.
- **A long paste no longer makes the TUI deaf.** The render loop drains
  every terminal event that is already queued and draws ONCE for the
  batch, instead of drawing a full frame per event, so redraw cost is
  bounded by the frame rate rather than by the length of the paste.
- **Esc and Ctrl+C are honored ahead of whatever is queued behind
  them.** While a turn is running, a batch of input containing Esc or
  Ctrl+C collapses to that one key and the rest is discarded, so
  interrupting is immediate no matter how much input is still
  draining. The discarded input does not land in the input line and
  does not start a new turn. Interrupting while a paste was still
  arriving used to look like it had done nothing, because the queued
  text started the next turn the instant the interrupted one ended.
- **Double Ctrl+C force-quits within a two-second window.** The latch
  used to be cleared by any other key, so characters arriving between
  the two presses defeated it, which during a paste was guaranteed.
  Only the window expiring disarms it now.

## v0.31.0 - 2026-08-31

- **A context-size rejection is no longer fatal.** When a request comes
  back from the server as too large for the window, temur now recovers
  once and retries once instead of ending the turn. Either it compacts,
  when auto-compaction is on and the turn has enough round-trips to
  fold, or it cuts the largest tool result in the conversation to half
  its size in place, keeping head and tail with a marker in the middle
  so the model can see what happened and re-read a narrower range. Only
  tool results are ever cut; the task prompt and the model's own
  messages are untouched, and a result already under about a thousand
  characters is left alone. At most one recovery per request, counted
  against the same three-per-turn limit as auto-compaction, and a retry
  rejected again propagates rather than looping. Both arms announce
  themselves. This is the class desktop experiment 5 measured as the
  dominant remaining context death: three of five, including both
  `gcode-to-text` cells, which died on round-trip ONE where nothing was
  foldable and one capped 12,433-character read filled about 85% of a
  12,288-token window on its own.

- **The context check now looks at the request about to be sent, not
  only the one already answered.** The estimate comes from the previous
  response's reported usage, so a large tool result appended since was
  invisible to it. A second check runs immediately before each request,
  adding a four-characters-per-token estimate of everything appended
  since. Same thresholds, same latch, so one crossing still produces
  exactly one line. Honest about its limits: four characters per token
  is an average, dense content defeats it (about 1.2 on G-code), and
  the divisor is deliberately not tuned to that worst case. The
  recovery above is the backstop for what this misses.

- **Auto-compaction's summary call no longer carries the tail it is
  about to keep.** It summarized the full history, including the last
  round-trips that survive verbatim in the result, which meant the one
  call that could relieve the window was itself subject to it. In
  desktop experiment 5 the `adaptive-rejection-sampler` run saw the
  crossing at 94% of the window and its summary request was rejected at
  13,518 tokens against 12,288. `/compact` is unchanged and must be: it
  is fail-closed and discards everything but the summary.

- **Startup asks a local server how big its context window is.** A
  keyless `openai-compat` selection with no `context_window` configured
  used to run the whole session blind: no advisory, no auto-compaction,
  and the unscaled tool-output cap. Startup now makes the same
  unauthenticated `/props` GET that `init` and `doctor` already make,
  and uses the answer for the rest of the run, including recomputing an
  `"auto"` prompt profile. Nothing is written to disk, a configured
  window is never probed over, `--mock` skips it, and a server that is
  down or is not llama.cpp is silent.

- Added: `temur doctor` warns when `max_tokens` is larger than
  `context_window`, naming both numbers and the fix. That configuration
  makes the context advisory's second arm true from the first response
  of every session, so temur recommends `/compact` about a window that
  is barely touched, and underneath it every request reserves more
  completion than the server can hold. Seen live in the v0.30.1 smoke
  (step 3e) with the anthropic default `max_tokens` of 32000 riding
  along on an `openai-compat` profile against a 12,288-token window.
  WARN, never FAIL.

- Fixed: `temur doctor` announced that it was measuring the prompt floor
  against the server and then, if the server never answered, rejected
  the request or reported no usage, printed the offline estimate with
  nothing said about the attempt. The estimate read as the measurement
  the line above had promised, and the silent case was the slow one the
  announcement itself warns about. Doctor now names the outcome before
  the figure: `NOTE: prompt floor measurement inconclusive: <why>; the
  figure below is the estimate`. A successful measurement is unchanged.

## v0.30.1 - 2026-08-30

- **The `"auto"` prompt-profile threshold moved from 16384 to 20480.**
  v0.30.0 shipped a threshold below temur's own full-profile floor, so
  the two halves of that release contradicted each other: a
  `context_window` of 16384 got `full` from the auto rule and then a
  `doctor` WARN saying the floor is 42% of the window and the profile
  should be `compact`. 16384 is exactly what `temur init` writes from a
  16k llama.cpp server, so a fresh `init` plus `doctor` told you to undo
  the choice temur had just made for you. 20480 is the smallest round
  window at which the full floor stays under doctor's 40% line (34%
  measured, 35% estimated), and the tie between the two constants is now
  pinned by a test. **If your config sets a `context_window` from 16384
  to 20479 and no `prompt_profile`, this release moves you from the full
  descriptions to the compact ones**; add `"prompt_profile": "full"` to
  keep the full ones. Compact is the better trade at those windows
  anyway: at 16384 it leaves 13.6k tokens for the task where full leaves
  9.4k.

- `temur doctor` announces the prompt-floor measurement before making
  it. That request carries the system prompt and every tool definition,
  which makes it the largest prefill a doctor run asks for, and it runs
  before the tools-drop probe that already announced itself; on a
  CPU-only local server v0.30.0 could sit silent for minutes with
  nothing said about why. The definitions the two probes share are also
  built once per run now instead of twice.

- Fixed: a `/model <claude-id>` hop whose model override then failed
  swallowed the line explaining the prompt profile it left you on. The
  hop activates the anthropic profile first and that activation STANDS
  when the override fails, prompt profile included, so a user could
  land on the compact tool descriptions and the compact system prompt
  with only a failure notice to go on. The notice now rides that path
  too, as it already did on both success paths.

## v0.30.0 - 2026-08-30

- **BEHAVIOR CHANGE: `prompt_profile` now defaults to `"auto"`, and auto
  picks the compact profile on small context windows.** The field
  accepts `"auto"` | `"full"` | `"compact"`, and an absent field means
  `"auto"`. Auto resolves to `compact` when a `context_window` is
  configured and is below 16384, and to `full` otherwise, including
  when no window is configured. An explicit `"full"` or `"compact"` is
  never second-guessed at any window, so a config that names one
  behaves exactly as before. **If your config sets a `context_window`
  below 16384 and no `prompt_profile`, you now get the compact tool
  descriptions and the compact default system prompt where you used to
  get the full ones**; add `"prompt_profile": "full"` to keep the old
  behavior. This includes configs written by `temur init` for a local
  server, which bake the server's own context allocation.

  Why: temur's request floor on the full profile is 6,991 prompt
  tokens, which is 57% of a 12288-token window before the task is read
  (the "known limit, measured not fixed" from v0.29.0). Through 0.29.x
  the profile was explicit-only and temur never inferred one from
  `context_window`; that is what changed. When auto picks compact,
  startup says so in one line naming the window, the threshold, and the
  override, and `/status` distinguishes `prompt: compact (auto)` from a
  configured `prompt: compact`.

- `temur doctor` reports the prompt floor for the active selection: how
  much of the context window is spent before your first word. An
  offline estimate always runs, `--no-network` included; on a keyless
  openai-compat endpoint with network checks enabled, doctor also asks
  the server that will serve the session and reports a measured token
  count instead. PASS below 40% of the window, WARN at or above it,
  never a FAIL. A WARN on a selection that is already compact points at
  `context_window` rather than at a knob that is already turned.

- The default system prompts moved from the binary into the library
  (`src/prompt.rs`), byte-identically, so the floor check can weigh the
  real prompt rather than a copy of it. No behavior change.

## v0.29.1 - 2026-08-29

- Fixed: a second auto-compaction within one turn dropped the turn
  prompt and left an orphan `tool_result` when the turn did not start
  at the top of the history (any resumed or multi-turn session with
  auto-compaction on); the first compaction was correct.

- Fixed: with auto-compaction on, a turn that crossed the context
  threshold but never had enough round-trips to fold said nothing at
  all. In one-shot `-p`, where auto-compaction defaults on and there is
  no later turn to carry the crossing, that meant no warning was ever
  printed before the run died on the next request. The ordinary
  advisory now prints at the end of such a turn, without consuming the
  once-per-session latch, which is what `docs/USAGE.md` described
  throughout.

- Fixed: the notice that says the session file was trimmed to its byte
  cap is latched once per process, like the save-failure notice beside
  it. Since mid-turn persistence writes twice per round-trip, an
  over-cap session repeated that identical line up to a hundred times
  in a single long turn.

- `scripts/release.sh` decided whether a tag carries a message from
  `%(contents:subject)` alone, which for a lightweight tag reports the
  COMMIT subject instead: the release title would have been the
  close-out commit's subject, and the guard against a non-annotated tag
  would never have fired. It now checks the tag's object type as well.

- Removed a stray zero-byte `oom` file from the repository root, added
  by accident during the v0.29.0 rider.

## v0.29.0 - 2026-08-27

- `docs/COMPARISON.md` gains a GPU desktop row: the same pre-registered
  16-task Terminal-Bench 2 subset, same model, build and pins, run on a
  second machine with a GTX 1070 Ti. Pass rate does not separate the
  three harnesses there either (temur 2/16 and 1/16, opencode 1/16 and
  2/16, codex 1/16 and 0/16); wall clock does, and no cause is
  attributed to it. The earlier run on that box is disclosed as
  archive-only, because its codex column was a build failure rather
  than a measurement.

- **Known limit, measured not fixed:** temur's own request floor is
  6,991 prompt tokens on the default (full) prompt profile and 2,763 on
  the compact profile, being the system prompt plus eight tool
  definitions. On a 12288-token window the default leaves ~5.3k for the
  task, and a `context_window` below about 8k is unusable on the full
  profile because the floor exceeds it. Set `"prompt_profile":
  "compact"` on small windows.

- **An unattended run can now survive filling its own context.** temur
  watched the window fill, printed advice to run `/compact`, and then
  died on the next request with an HTTP 400. In one-shot `-p` there is
  nobody to read that advice. With `auto_compact` on, the session
  compacts itself at the next safe point and carries on with the turn.
  The default follows the invocation, because the question is whether
  anyone is there to act: on in one-shot `-p`, off in the plain REPL
  and the TUI, and an explicit `true`/`false` wins in every mode.

  Auto-compaction keeps its own history shape, distinct from
  `/compact`, which is untouched. `/compact`'s verbatim tail reaches
  back to the last plain user message, which mid-turn is the task
  prompt, so the whole turn would be tail and the compaction would free
  nothing. Auto-compaction cuts inside the turn instead: the task
  prompt verbatim, a summary of the work so far, then the last two
  round-trips. The prompt survives byte-identical because in a one-shot
  run it is the only statement of the task. The cut always lands on a
  `tool_use`/`tool_result` boundary, a turn too short to fold is left
  alone, and the whole thing is bounded at three compactions per turn,
  after which the ordinary advisory prints and the request goes out as
  it would have.

- Auto-compaction also fires at the resume seam. A `--continue -p` over
  a session that is already past the threshold used to advise at load,
  which set the advisory latch before the turn began and left the run
  unable to compact at all: the one invocation the feature exists for.
  The seam now compacts too, using the ordinary `/compact` rule, since
  before a turn begins the whole restored history is what should fold.

- A turn too short to fold yet says nothing and keeps its once-per-
  session context latch, rather than spending it on a crossing nobody
  can act on. Spending it there locked auto-compaction out of the whole
  session: a run whose very first round-trip crossed the threshold
  would advise once and then never compact, which is the opposite of
  what the feature is for. The check now repeats each round-trip and
  compacts at the first one with enough history to fold.

- The auto path reports what it did in round-trips and bytes
  (`compacted: 4 round-trip(s) summarized, 2 kept, ~2847 -> ~1132
  bytes`) instead of borrowing `/compact`'s message counts, which could
  read "7 message(s) summarized into 7" for a fold that had in fact
  replaced several round-trips of tool output. The figures are
  measured: a small fold can grow the history, and the line says so.
  `/compact`'s own outcome line is unchanged.

- **A killed run no longer loses its whole session.** The session file
  was written once, after the turn returned, so a hard kill during a
  long agentic turn left nothing: no transcript, nothing for
  `--continue`, nothing to inspect. In T39, 4 of 32 Terminal-Bench
  cells had no session file and all four were the cells whose budget
  expired, so the runs most worth reading were the ones that left no
  trace. temur now writes after every round-trip, both when the
  assistant message is appended (before its tools run) and before the
  following request, so a `SIGKILL` costs at most the request in
  flight. A `SIGTERM` handler would not have sufficed, since `SIGKILL`
  cannot be trapped. Behaviour at turn end is unchanged, and the
  save-failure notice stays once per process rather than once per
  round-trip. Replay runs still write nothing.

## v0.28.0 - 2026-08-26

- **temur now has a row on a suite it did not write.** Every
  comparison table before this one used tasks from temur's own eval,
  which the page discloses. `docs/COMPARISON.md` gains a
  Terminal-Bench 2 section: Harbor 0.22.0, a 16-task subset
  pre-registered by a mechanical rule before any score was seen, the
  same local Qwen3-4B and pinned llama.cpp server as the other tables,
  two runs each for temur, codex and opencode. The headline is that
  pass rate does not separate the three harnesses at this model, 1/16
  against 1/16 against 0-to-1/16 with exactly one task solved and all
  three solving it. Timeouts and wall clock do separate them, and no
  cause is attributed to the wall clock.

- **The first temur matrix on that suite was invalid and is disclosed
  on the page rather than quietly replaced.** The adapter written for
  Terminal-Bench piped each instruction into `temur --plain`, the line
  REPL, which reads one line per turn; 12 of the 16 instructions are
  multi-line, so temur received only the first line as its task while
  the competitors received the whole thing. temur's 32 cells were
  re-run with one-shot `-p`; the competitors' were not, because their
  delivery was never broken. A product finding derived from the
  invalid cells was withdrawn, and the ROADMAP entry built on it was
  removed with a dated correction.

- **The futile-call loop guard has now fired against a live model.**
  Open since v0.25.0. It fired once on Terminal-Bench
  `prove-plus-comm`, the notice arm rather than the stop arm, and the
  cell finished normally afterwards. One firing is not a rate, but the
  guard is no longer unexercised.

- **Two harness properties of the competitors, from reading Harbor's
  own adapters.** Harbor installs codex and opencode with `@latest`,
  so an unpinned comparison measures whatever npm served that day;
  both are pinned here. And agent install runs outside the measured
  task budget, which is worth knowing when reading the wall clock:
  4.2s for temur, which copies one static binary, against 119.8s and
  182.1s for harnesses that install Node and npm first.

- Three findings queued from the run rather than built: an unattended
  agent has no way to compact and dies at the context wall it warned
  about; a killed run loses its whole session file; and temur can end
  a turn asking a user who is not there. See ROADMAP.

- `scripts/harness_compare/run.sh` gains a comment recording why
  `--plain` is safe for that driver, whose nine prompts are all single
  line, and dangerous for any suite whose prompts are not.

## v0.27.0 - 2026-08-25

- **The claim that temur's small-model score rests on prose-call
  recovery is now measured, not inferred.** `docs/COMPARISON.md` said
  that without the feature temur would score what OpenCode and Codex
  score. A control run says so directly: the same 0.25.0 binary with
  `"prose_tool_calls": false` scores 0/9 twice on Qwen2.5-Coder-3B,
  beside 8/9 and 9/9 with the feature on, and 0/9 twice for each
  competitor. Detection and the corrective nudge stay on in the
  control, so exactly one thing is removed. Two things the control
  adds that the inference could not: the nudge alone converts nothing
  on this model, zero native tool calls across 36 nudges; and the 0/9
  is not a crash or a timeout, since the control cells are the fastest
  in the table. On Qwen3-4B, where the model calls tools natively, the
  control scores 9/9 twice and the feature is simply inert.
- The comparison driver gains a `temur-noprose` harness and a
  `HARNESSES` list. The default is the same three harnesses in the
  same order, so existing runs are unchanged. No product code changed:
  the `prose_tool_calls` config field has existed since v0.8.0.

## v0.26.0 - 2026-08-25

- **A measured comparison against OpenCode and Codex CLI**, in
  `docs/COMPARISON.md`: the same nine tasks, byte-identical, driving
  the same local model on the same machine, plus a footprint table.
  Headline, on Qwen2.5-Coder-3B: the model emits NO native tool calls
  at all against this server build, in any transcript, under any of the
  three harnesses. It writes the call as prose. temur scores 8/9 and
  9/9 because it executes a tool call written as text; OpenCode and
  Codex score 0/9 twice each. Same model, sha, server and prompts, so
  the harness is the whole difference. On Qwen3-4B, where the model
  does call tools natively, the spread is narrower: temur 9/9 twice,
  Codex 8/9 twice, OpenCode 7/9 and 6/9.
  The page leads with the home-turf disclosure, pins every version and
  sha, and states what it did not establish, including the cause of the
  wall-clock differences.

## v0.25.0 - 2026-08-23

- **A rotating repertoire of tool calls no longer runs unbounded.**
  temur's three loop guards are each narrow by construction: the
  doom-loop guard needs three identical calls IN A ROW, the
  alternating-pair guard needs a strict A,B,A,B,A,B, and the prose
  repeat guard only looks at the last prose call. A model that cycles
  through half a dozen different calls satisfies none of them. One did
  exactly that for 77 calls in a single archived task, burning 440,983
  input tokens before the context window ended it.

  The new guard counts FUTILE calls rather than repeated ones, because
  a model editing ten files legitimately rotates through the same few
  tools. A call is futile when it repeats an earlier call from the same
  turn AND gets back a byte-identical result: nothing changed, so
  nothing was learned. Rereading a file you just edited is not futile,
  because the result differs; nor is any call whose arguments differ.
  At six futile calls temur tells the model once that the results it is
  re-fetching are already in front of it, and at eighteen it stops the
  turn:

  ```
  [!] stopped: 18 tool calls this turn repeated earlier calls with unchanged results
  ```

  Errors count the same as successes, since a repeated identical error
  message teaches the model just as little. The one honest false
  positive is a model deliberately polling for something outside temur
  to change, which is why the first response is a notice and not a
  stop. Re-run against the archived task, the notice lands at call 13
  and the stop at call 28.

## v0.24.0 - 2026-08-23

- **The baked Claude Sonnet 5 list price is corrected to $2/$10 per
  million tokens.** temur baked $3/$15, which was right when it was
  recorded (2026-08-07): the $2/$10 launch pricing was introductory
  through 2026-08-31 and an increase to $3/$15 was scheduled for
  2026-09-01, so the higher pair was the standard rate to estimate at.
  Anthropic has since recorded $2/$10 as the standard price and
  cancelled that increase, so the baked pair was overstating every
  sonnet cost estimate by half. The other three tiers, all four context
  windows, and the cache multipliers were re-checked against the same
  page and are unchanged.

- **`scripts/metadata_drift.sh` cross-checks the baked model metadata
  against models.dev.** Report-only and not part of any gate: it reads
  the baked windows and prices out of `src/init.rs`, compares them to
  the community feed, and prints one PASS, DRIFT or MISSING line per
  model. models.dev is a cross-check rather than an oracle, so a drift
  is a prompt for a human to go read Anthropic's pricing page and
  decide, and the RUNBOOK ship procedure records the outcome either
  way. It exists because nothing in the repo would otherwise have
  noticed the stale sonnet price above.

- **A turn that promises work and then makes no tool call gets one
  nudge.** A model ending its turn with "Please wait while I analyze
  it" and zero tool calls has stopped without starting, and nothing
  runs between turns, so the promise never resolves. temur now says so
  and asks it to call the tool or give the final answer. Narrow by
  construction: zero tool calls anywhere in the turn, plus one of seven
  fixed phrases in the message TAIL, so "I will now summarize:"
  followed by a summary does not fire. Capped like every other nudge.

- Three RUNBOOK acceptance headings that read "(stage 1 only, NOT
  released)" now read "(recorded at stage 1, before its release)": each
  of those versions has long since shipped, so the headings asserted a
  state that stopped being true. The records under them are untouched.

## v0.23.0 - 2026-08-18

- **The `skill` tool's `section` argument is declared as a string
  instead of a two-type union, which some chat templates could not
  render at all.** JSON Schema allows `"type": ["string", "number"]`,
  but a whole class of shipped chat templates stringifies a schema by
  looking its type up in a table, and a list is not a valid key there.
  llama.cpp re-renders the template on every request when it has no
  specialized handler for the model, so one union type in one
  always-registered tool meant HTTP 400 on every turn against those
  servers, before the model saw anything. Confirmed against a
  Hermes-2-Pro template on 2026-08-17 and fixed: that same server now
  renders temur's tools normally. Nothing about what temur ACCEPTS
  changed, `{"section": 2}` still selects section 2, and a new
  registry-wide test walks every tool's schema at every depth so no
  union type can come back.
- **`temur doctor`'s tools-drop probe now sends the tool definitions the
  session would really send.** It used to send one small synthetic tool,
  which meant it could report PASS against a server that then rejected
  every real request: a template can render a toy schema and throw on
  temur's own. That happened, and it is now the probe's third answer, a
  WARN quoting the server's own message and saying plainly that every
  turn sending tools will fail the same way. Still never a FAIL. One
  cost to expect on a CPU-only local server: the second request makes it
  prefill about 24KB of tool definitions, measured at 106 seconds the
  first time, so doctor announces the probe before going quiet for it.
  That is the same prefill the first real turn pays, and it warms the
  server's prompt cache for it.
- **`scripts/serve.sh` and `scripts/weak_model_eval.sh` take an optional
  `CHAT_TEMPLATE_FILE`,** serving a model with a substitute chat
  template instead of its bundled one. It exists because that is how a
  model whose own template hides its tools can be measured at all:
  Phi-4-mini goes from 0/9 to 4/9 this way, SmolLM2-1.7B from 0/9 to
  2/9. It is a diagnostic, not a fix, and both scripts say so loudly
  whenever it is set, because the same substitute template left
  gemma-3-4b at 0/9 while it spent minutes per task inventing tool
  results that never happened. Unset, both scripts behave exactly as
  before. `scripts/offline_demo.sh` deliberately has no such knob.
- **OFFLINE.md stops saying that three models cannot call tools.** The
  verified position is narrower and more useful: the tools never
  REACHED two of the three. Phi-4-mini's own bundled template reads a
  per-message `tools` key and never the top-level variable every
  standard pipeline passes, so it renders identically with and without
  tools and llama.cpp drops the array (publisher report drafted, not
  yet filed); SmolLM2's template has no tool branch at all; gemma-3-4b
  stayed at 0/9 even under a working substitute template and remains
  unexplained.
  The substitute-template scores are published in their own subsection,
  captioned as NOT comparable to the main matrix.

## v0.22.0 - 2026-08-16

- **A tool argument sent as a string where a number or a boolean was
  asked for is now accepted rather than rejected.** Small local models
  sometimes emit an otherwise perfect tool call carrying
  `"replaceAll": "false"` or `"timeout": "600000"` in quotes; temur
  answered `invalid type: string "false", expected a boolean`, and a
  model with no other idea resent the identical call until the repeat
  guard stopped the turn. The four non-string scalar arguments in the
  tool schemas (`edit` `replaceAll`, `read` `offset` and `limit`, `bash`
  `timeout`) now accept `"true"`/`"false"` for a boolean, a string of
  digits for a count, and `"null"` for an omitted value. Nothing else:
  `"maybe"`, `"12.5"`, `"-3"`, `"True"` and a padded `" true"` all still
  fail, now with a message that names the forms that would have worked.
  The tolerance is per-field and applies only to those four arguments,
  so text stays text, and an edit whose search string is literally
  `false` is untouched. The published schemas are byte-identical: this
  is what temur ACCEPTS, not what it asks for.
- **The eval harness's per-task timeout now actually stops a task.**
  `EVAL_TASK_TIMEOUT` documented itself as "seconds allowed per task"
  and enforced nothing: the signal went to the podman client, which
  neither stopped nor stopped waiting, and one measured task ran 994s
  against a 300s cap. The bound is now enforced on the container, a
  task that hits it is recorded as a failure with a `TIMEOUT@<n>s` note
  rather than silently overrunning, and no container outlives its task.
  The default rises to 1200s, chosen above the slowest legitimate task
  ever observed so that it bounds hangs rather than truncating work;
  `0` disables it. No published score changes.

## v0.21.0 - 2026-08-16

- **The local-model table is re-measured, and every model now shows two
  scores instead of one.** Ten models ran the nine-task eval twice each
  against the shipped v0.20.0 binary on llama.cpp `server-b10438`, and
  the two rows whose runs disagreed by 2 or more tasks ran a third
  time. Showing every run is the point: two models changed score
  between consecutive runs under identical conditions, two more held
  their score while the tasks underneath them moved, and one returned a
  third distinct score when asked again, so a one-task difference
  between two rows was never a real difference. The
  new numbers are a fresh baseline and are NOT comparable to the
  2026-08-12 table, because the server build, the completion budget and
  two task wordings all changed between passes. Qwen3-4B-Instruct-2507
  remains the primary recommendation as the only model to sweep 9/9
  twice; Qwen3-4B-Thinking-2507 joins the table at the same ceiling and
  roughly twelve times the wall clock.
- **The eval harness repeats, keeps evidence, and stops handing models
  the answer.** `EVAL_RUNS` repeats the nine tasks with the server and
  pod built once; every FAILED task's work dir, state dir and results
  are archived before teardown, so a failure can be read after the fact
  instead of guessed at; `EVAL_MAX_TOKENS` (new default 3072) replaces a
  hardcoded 2048 that was a binding limit on some tasks rather than
  headroom; and the two tasks that printed a literal placeholder for the
  model to copy now name their target indirectly, so they measure the
  capability they are named for. Operator-run harness only, not part of
  `check.sh`, and no product behavior changes.
- **The tools-drop defect now cites its upstream issue.** `temur doctor`
  and the offline docs point at ggml-org/llama.cpp#27129 instead of a
  bare date. The probe itself was confirmed live for the first time
  across ten served models, reproducing the three hand-measured token
  counts exactly on a different server build.

## v0.20.0 - 2026-08-14

- **A tool call written as plain text is executed once, not once per
  resend.** Prose-call recovery executes a call the model wrote as text.
  A model can write the same call again, and again: one wrote a single
  fenced `write` about sixty consecutive times, each resend a fresh
  successful execution, until the context window overflowed. There was
  no bound, because the nudge cap counts nudges and FAILED executions
  only. A resend byte-identical to the call just dispatched is now
  answered rather than run, telling the model the call was already made
  and its result is above; any change of tool name or argument resets
  the guard, and the answers are capped like every other nudge, so a
  model that will not move on ends its turn. Structured tool calls keep
  their existing doom-loop guard and are unaffected.
- **A call to a tool that does not exist gets named instead of
  ignored.** A fenced `{"name": "delete", ...}` matched nothing, because
  both the executor and the nudge require a REGISTERED tool name, so the
  turn ended in total silence three seconds in with 31 output tokens.
  temur now names the tool that does not exist and lists the ones that
  do, from the live registry. It never executes, it is capped like the
  other nudges, and it requires both a fence and an arguments key, so a
  `{"name": ...}` package.json fragment in a code block stays silent.
- **`temur doctor` detects a server that silently drops your tool
  definitions.** llama.cpp `--jinja` drops the tools array when the
  model's chat template has no tool support: HTTP 200, nothing logged,
  nothing in the response, and an agent whose tools never fire, which
  reads as a model that cannot follow instructions. Doctor sends the
  same one-token completion twice, bare and with one probe tool, and
  compares the reported prompt tokens; identical counts WARN naming
  both numbers, differing counts PASS, no usable counts is a NOTE and
  never a FAIL. Active selection only, keyless local endpoints only,
  skipped under `--no-network`. Confirmed on `b10423-a94d563ed` and
  reported upstream 2026-08-14.
- **An empty `workdir` no longer breaks the bash tool.** A model that
  filled the optional field in with `""` got `failed to spawn shell: No
  such file or directory (os error 2)` and then parroted that error text
  into its next call's arguments. Empty or whitespace now means "not
  specified" and falls back to the working directory. A workdir naming a
  real but missing path still fails.
- **Binary read refusals name the right tool for the file.**
  `pdftotext` for a PDF, `unzip -l` for an archive, `zcat` for a gzip,
  `tar -tf` for a tarball, and "ask the user to describe it" for an
  image, since temur cannot see images. The refusal itself is unchanged
  and unknown binary types keep the general `file`/`strings` hint.
- **The default system prompt says the filesystem is reachable.** Asked
  conversationally ("can you find it in the folder?"), qwen3-4b denied
  having file access while holding file tools; the same request phrased
  as an instruction used them at once. Both prompt profiles now say to
  list or read a path before claiming it cannot be accessed.
- **`scripts/serve.sh start <model>` no longer says OK while serving a
  different one.** With a server already up, a request for another model
  printed `OK: already running` and kept serving the old one, which
  silently poisoned a measurement. It now fails, naming both models and
  the stop-then-restart sequence. With no model requested, the previous
  behavior stands.

## v0.19.0 - 2026-08-13

- **A model that narrates before it calls no longer ends its turn in
  silence.** A tool call written as plain text is executed only when the
  whole message IS the call, which is deliberate and unchanged. The
  detect-and-nudge fallback happened to share that same gate, so one
  sentence of preamble followed by a fenced call got no execution, no
  retry prompt, and no notice at all. Detection now also looks for a
  fenced block anywhere in the message and applies the same checks it
  always applied: real JSON, a registered tool name, an arguments key.
  Nothing new EXECUTES; what was silence is now a retry. Qwen2.5-Coder-
  1.5B lost eval tasks this way, including one whose call would have
  passed. A bare JSON object mid-prose without a fence stays silent on
  purpose, since prose that quotes a call shape while discussing a plan
  is common.
- **A skill only names its base directory when it has assets to name it
  for.** `Base directory for this skill: <path>` opened every skill
  result. Watched against an over-cap skill, two of three local models
  were pulled off the section index by it: one went to grep the
  directory instead of asking for a section and gave up, the other
  answered correctly from section 5 and then wrote its answer into the
  skill directory instead of the working directory. The line now appears
  only when the skill's directory holds something besides its SKILL.md,
  which is when it points at anything (a `playbooks/` directory, a
  template, a script). Skills that ship assets see byte-identical output.
- **A write that destroys content says how much.** Overwriting a
  non-empty file now reports `Overwrote <path> (8 bytes, replaced 30
  bytes of prior content)`. Always, with no smallness threshold, and
  never for a new or previously empty file. The read-first guard is
  unchanged and was never the problem: the model that replaced a 30-byte
  file holding the answer with an 8-byte one, and then reported success,
  had read that file a moment earlier and was allowed through correctly.
  What was missing was any trace in the result.
- **`temur init`'s local template now defaults to
  Qwen3-4B-Instruct-2507, not Qwen3-1.7B.** The measurements of
  2026-08-12 put the 4B at 9/9 and the 1.7B at 6/9, with the 4B also
  several times faster per task, so the shipped default and the
  "(primary)" label in the offline guide had stopped matching the
  evidence. The 1.7B is now presented as the low-RAM choice, still
  recommended and still measured, at 1.3 GB less resident. The fallback
  shortlist, printed when no server answers the model picker, leads with
  the 4B.

## v0.18.0 - 2026-08-12

- **The recommended-models table is now nine models measured on one
  day, instead of two seven-task records and two lines of hearsay.**
  Every row ran the same nine-task eval under identical conditions on
  2026-08-12, so the scores are comparable to each other: Qwen3-4B-
  Instruct-2507 9/9, Qwen2.5-Coder-3B-Instruct 8/9, Qwen2.5-Coder-1.5B-
  Instruct 7/9, Qwen3-1.7B 6/9, Qwen3-0.6B 4/9, Llama-3.2-3B-Instruct
  1/9, and Gemma-3-4B-it, Phi-4-mini-instruct and SmolLM2-1.7B-Instruct
  0/9. The two "reported (pre-T11)" rows became measurements, and the
  caveat that the table mixed seven-task and nine-task scores is gone
  because there are no seven-task rows left.
- **Three families score zero because llama.cpp never gives them the
  tools, not because they cannot use them.** Sending one request three
  ways and comparing prompt tokens (system plus a tool schema, system
  alone, neither) shows `--jinja` silently dropping the tools array for
  gemma-3, Phi-4-mini and SmolLM2, whose bundled chat templates have no
  tool-call support: those three count identical tokens with and
  without the schema, against a Qwen3-1.7B control that gains 177. The
  server answers HTTP 200 and warns about nothing, so the models invent
  calls like `{"tool": "file_delete", "path": "obsolete.tmp"}` for
  tools they were never shown. Llama-3.2-3B does receive them and fails
  for its own reason, llama.cpp's tool-call grammar rejecting its
  output server-side.
- **Qwen2.5-Coder-3B went from 0/7 to 8/9 without changing.** temur
  changed. The row had recorded a model that picked the right tool
  every time and wrote every call as plain text; T19's prose-call
  recovery now executes exactly that shape, and the transcripts carry
  the notice each time. Its 1.5B sibling writes the same JSON behind a
  sentence of preamble, which the recovery does not accept, which is
  why it still loses calls.
- The docs also now say what a score does not mean: one run carries
  about a task of noise (Qwen3-1.7B scored 6/9 twice while failing
  different tasks), and two of the nine tasks partly measure whether a
  model copies a placeholder such as `SOMEVALUE` literally, which three
  of them did.

## v0.17.0 - 2026-08-12

- **A skill too large for one tool result comes back as a section
  index instead of being cut in half.** Loading one used to middle-
  elide it like any other oversized output and then advise the model
  to "narrow the command, e.g. grep or head/tail", which is advice
  about a shell pipeline given to a model that asked for a document by
  name. Now the tool returns `<skill_index>`: the skill's opening text
  verbatim, then every heading numbered with its level and size, plus
  a sentence saying how big the skill is, that it exceeds this
  session's limit, and that nothing is summarized or omitted. A
  48,427-character skill produces an 846-character index, 1.7% of the
  file. The new optional `section` argument then fetches any part in
  full, by number or by heading text; matching ignores case,
  whitespace, and a leading `#` run, because the model is copying a
  title out of a listing it was just shown. Section extents are
  hierarchical, so asking for a chapter brings its subsections and
  never ends mid-thought, and when two sections share a heading the
  first is returned along with the numbers that reach the others.
  Errors carry their own fix: an unmatched section re-lists the
  sections, and asking for a section of a heading-less skill says so
  and spells the call that loads it whole (T28 P1, P2).
- **Nothing about this is cached, so an index cannot go stale.** It is
  a pure function of the file's bytes, recomputed per call: edit a
  SKILL.md and the next call describes the edited file, because
  nothing from the previous one was kept. No new config keys, no
  session state, no persisted index, and no invalidation rule that
  could disagree with the file (T28 P1).
- **This is aimed at small-context models, and engages by
  configuration alone.** The threshold is the same context-scaled
  tool-output cap the rest of the tools respect, so a skill that fits
  whole for a 200k model is indexed for one with an 8k window, with no
  separate code path for either. Skill loading also now drops a
  frontmatter block holding only `name:` and `description:`, which the
  model already has from `<available_skills>`, and trims trailing
  whitespace and blank runs outside fenced code, which is copied byte
  for byte. Honest about scale: that minification saves 0.0% on tidy
  markdown and 2.2% on a sloppy one. The index is what does the work
  (T28 P2, P3).
- Both skill prompts, including the compact one, now tell the model
  not to reload a skill or re-fetch a section it already has in the
  conversation (T28 P2).

## v0.16.0 - 2026-08-12

- **Turn footers no longer relabel themselves after a `/model`
  switch.** Each `▣ temur · <model> · ...` line records the model the
  turn actually ran on, captured when the turn ends. Before, the whole
  scrollback was drawn from whichever model was active now, so
  switching models rewrote the history of the session in place, which
  is exactly backwards for the one thing that backscroll is for
  (T27 P2).
- **A refused turn no longer leaves a tool spinner running forever.**
  When the model refuses after it has already streamed a tool call,
  that call's cell is closed as an error before the refusal notice.
  The call itself never ran and never will: unlike an interrupt,
  nothing is written into history, because the refused response is
  discarded whole (T27 P2).
- **`--tui` against a pipe says so instead of spinning.** It needed a
  terminal on stdin and stdout all along; without one it drew a prompt
  it could never read and burned roughly 1.6 KB/s of redraw output and
  7% CPU indefinitely. It is now a usage error naming both ways to
  work without a terminal, `-p "..."` for piped one-shot input and
  `--plain` for the line REPL. Automatic mode selection already
  required both terminals, so nothing that worked before changes
  (T27 P2).
- **`/models` can finally judge a profile on a bare model alias.** The
  Anthropic API lists dated ids (`claude-haiku-4-5-20251001`) and not
  the aliases people configure (`claude-haiku-4-5`), so a haiku
  profile got no context-window check at all. The alias is now matched
  against dated entries of itself, and the notice names the dated id it
  matched, so you can see the inference rather than wonder where the
  number came from. It is made only when unambiguous: one such entry,
  or several agreeing on one window. Disagreement stays silent, because
  a guess about a context limit is worse than no answer (T27 P3).
- **`/models` now says something when your `context_window` is smaller
  than the API reports.** Under-configuring is safe, which is why it
  was silent, but it makes the context advisory fire earlier than it
  needs to and there was no way to notice. The hint names both numbers
  and the value to raise it to. Equal stays silent (T27 P3).
- **`temur doctor` checks whether the `temur` on your PATH is the one
  that is running.** After a rebuild it is easy to keep running a
  months-old copy from `~/.local/bin` and see bugs that were already
  fixed. Same file or byte-identical copy: PASS. A different build:
  WARN naming both paths, when each was last modified, and which is
  newer, so you know whether to reinstall or rebuild. Never a FAIL,
  since a second copy is a legitimate setup, and offline like the
  other local checks. Nothing found on PATH is ever executed: the
  comparison is bytes only, and doctor never asks the other copy for
  its version (T27 P4).
- **`Session::switch_provider` takes the resolved profile.** Internal:
  six positional parameters become three, and the rule that a switch
  replaces the whole selection is now structural instead of
  conventional. Behavior is byte-identical (T27 P1).
- Not fixed, and honestly so: the report that `/models` renders two ids
  on one line in some widths could not be reproduced. Rendering was
  probed at every width from 4 to 200 columns with ids built so that
  even a fragment of one landing beside another would be caught, and
  no row ever mixed two; the plain REPL prints one line per id and
  cannot merge either. The probe is kept as a regression pin rather
  than a fix applied blind (T27 P3).

## v0.15.0 - 2026-08-11

- **The session says what it has cost, without being asked.** Every $5
  of estimated spend it crosses, temur prints
  `cost: this session has crossed $5.00 (estimate: ~$6.12 at configured
  list rates); set cost_advisory_step_usd to change the step or 0 to
  disable`. The check runs after every response inside a turn, not once
  per prompt, because a single agentic turn can be hundreds of
  round-trips: that is exactly the shape of the run this was written
  for, which reached roughly $26 before anyone looked. A jump that
  clears several steps at once advises once, at the highest crossed.
  The new global `cost_advisory_step_usd` sets the step, `0` disables
  it, and a negative or non-finite value is a startup error naming the
  field. It rides the `/status` estimate's own gate, so it appears
  exactly where that line appears and nowhere else: keyless, unpriced,
  and local selections never see it. Money already spent never fires,
  including across `--continue` / `--resume`, `/clear`, and a `/model`
  switch onto different rates. In `temur -p` it is stderr chrome like
  every other notice, and stdout stays exactly the answer.

## v0.14.0 - 2026-08-10

- **gpt-5 era OpenAI model ids are reachable.** They reject
  `max_tokens` and require `max_completion_tokens`. Set
  `"max_tokens_parameter": "max_completion_tokens"` on an
  openai-compat profile and temur sends that name, carrying the same
  value. The field takes exactly one of the two names, anything else
  is a startup error naming both, and setting it on an anthropic
  profile is an error too, since that wire uses `max_tokens` natively.
  Leaving it out sends byte-identical requests to every config written
  before it existed, and no template bakes it: the OpenAI template
  defaults to `gpt-4o`, which wants the classic name.
- **Thinking tokens are counted where a server reports a total.**
  Gemini bills thinking tokens and includes them in `total_tokens`
  while naming them in no usage field, so a turn reporting 48 prompt
  and 19 completion against a total of 103 was leaving 36 tokens of
  real spend invisible to `/status` and to the cost estimate. That
  difference now folds into the output count, where the spend belongs
  and how it is priced. Servers whose total already equals the sum of
  its parts, OpenAI and llama.cpp among them, are unaffected. The
  understatement caveat narrows to wires that report no usage at all,
  which nothing can recover.

## v0.13.0 - 2026-08-07

- **`/status` estimates what the session has cost** when the active
  profile is keyed and priced. Give a profile
  `price_input_per_mtok` / `price_output_per_mtok` (per million tokens,
  in the key's billing currency) and `/status` adds
  `cost: ~$0.42 this session (estimate, configured list rates)`,
  computed locally from the token counts the provider already reported.
  It is an estimate for awareness, never a bill: nothing calls a
  billing API, and no provider offers one to call. The line is absent
  entirely, with no nag, for an unpriced profile, a keyless local
  server, or a session that has not reported usage yet. The Anthropic
  template bakes per-model list rates; no other template bakes any,
  because a wrong price is worse than none. Both error directions are
  documented: the estimate understates where a provider omits thinking
  tokens from its usage (Gemini), and overstates a cache-heavy
  OpenAI-compatible session, since only Anthropic reports cache tokens
  as separate counts and only its cache multipliers are modeled.

## v0.12.0 - 2026-08-07

Hosted-provider verification (T13): the openai-compat provider run
against the real OpenAI and Gemini endpoints for the first time, with
every fix below found by that run rather than by review.

- **Tool calls now dispatch on assembled calls, whatever
  `finish_reason` says.** Gemini's streaming responses report "stop"
  while attaching real tool calls (its non-streaming responses report
  "tool_calls" for the identical request). temur streams, believed the
  wire, and silently discarded well-formed calls: no tool ran, nothing
  printed, and the saved session was left holding a `tool_use` with no
  `tool_result`. Assembled calls now mean tool use regardless, with
  one exception: a completion the provider filtered still refuses
  rather than dispatching. `finish_reason` "length" continues to
  report truncation, now even when calls were assembled too.
- **Gemini's thought signatures round-trip.** Its tool calls carry
  opaque state that must come back on the next request, or the request
  is rejected, which broke the agent loop on its first round trip
  while single-shot calls worked. Tool calls now carry optional opaque
  provider state through the neutral types, saved sessions, and back
  onto the wire it came from. Absent for every other provider, and
  absent means absent: request bodies and session files are unchanged
  wherever it does not apply.
- **Error bodies wrapped in a JSON array are unwrapped.** Google sends
  one, so a 404 printed `api error (HTTP 404) api_error:` with no
  message at all, hiding the sentence that explained the failure.
- **Hosted template defaults repaired from live evidence.** The OpenAI
  template defaults to `gpt-4o` and bakes its 16384 completion cap,
  because the previous default was absent from a real account listing
  and because a fresh profile inheriting the global 32000 was rejected
  on every call. The Gemini template defaults to `gemini-3.6-flash`;
  the previous default is retired for new accounts.
- **Per-model context windows in the Anthropic template**, read off
  the authenticated models API rather than assumed: haiku serves 200k
  where the other three serve 1M, so one shared constant was wrong for
  whichever tier it did not match.
- `temur init` now says the key file path question out loud, so the
  key cannot be pasted where the path belongs.

## v0.11.0 - 2026-08-01

Launch-readiness documentation pass (T23; prose and layout only, no
code or behavior change):

- README rebuilt for a first-time reader: badge row, a short pitch,
  the nine-task weak-model eval as a table near the top
  (Qwen3-4B-Instruct-2507 Q4_K_M, 9/9, RUNBOOK pointer), Install and
  Quickstart within the first two screens, a minimal Configure, a
  short Untrusted hosts, and a "How this was built" section naming
  the AI-directed, gate-everything workflow plainly. The tag-pinned
  install lines are byte-identical. Deep reference material (full
  command list, session model, context lifecycle, configuration
  recipes, key isolation, untrusted-host practice) merged into
  docs/USAGE.md, deduplicated against what was already there.
- Root tidy: the machine-setup and v1-plan documents moved from the
  root into docs/ (now docs/SETUP.md and docs/IMPLEMENTATION_PLAN.md)
  with every live reference updated; the root now holds README,
  CHANGELOG, ROADMAP, LICENSE, CLAUDE.md, and the cargo manifests.
- Milestone codes moved out of user-facing lead lines: earlier
  release sections in this changelog now lead with the feature and
  keep the code parenthetical, and README and Cargo.toml prose drop
  bare codes; RUNBOOK record titles stay verbatim.
- New scripts/bump_version.sh: a stage-1 helper that rewrites the
  four-file version map (Cargo.toml, Cargo.lock, scripts/install.sh
  VERSION, the README tag pins) on a clean tree, prints the
  resulting diff, and never commits. release.sh gate 3 remains the
  authority on version skew.

## v0.10.0 - 2026-07-31

Context-window detection and discoverability (T22):

- `temur doctor` now checks `context_window` per profile. On keyless
  openai-compat profiles with network allowed it reads the server's
  real context allocation from llama.cpp's `/props` endpoint
  (`default_generation_settings.n_ctx`, the server's `-c` flag): a
  matching configured value PASSes; a mismatch WARNs naming both
  values and the consequence direction (configured larger than the
  allocation means the context advisory fires too late and requests
  can fail at the real limit; smaller is safe but early); a missing
  value WARNs with the exact config line to add. Non-llama.cpp servers
  answer nothing useful there and stay silent. Independently, any
  profile without a `context_window` gets a one-line NOTE that the
  context advisory and the context-scaled tool-output caps are off for
  it. Keyed profiles and `--no-network` are never probed; the probe
  takes only a base URL, so it is unauthenticated by construction, the
  second and last request under the keyless-GET amendment (RUNBOOK
  record).
- `temur init` (local template, fresh and `--add`): with the server
  up, the wizard now writes the detected allocation as
  `context_window` instead of the baked 8192, with a notice naming the
  value and its source; server down or not llama.cpp keeps the baked
  value, byte-identical to before. The anthropic template's four
  profiles now carry `"context_window": 200000` (knowledge-based, not
  detected; the `/models` enrichment below reads the real value off
  the wire). Existing configs are never rewritten.
- `/models` on an anthropic profile now uses the per-model
  `max_input_tokens` the listing response already carries: a
  configured `context_window` larger than the reported value draws a
  warning naming both, a missing one draws a hint naming the exact
  config line to add, equal or smaller stays silent. No new network
  calls, and the cached listing keeps the reported windows (still
  cleared on a provider change).

## v0.9.0 - 2026-07-30

Bash approval mode and untrusted-host riders (T21):

- With key files configured and no working bash key sandbox (kernels
  that deny unprivileged user namespaces), an interactive session (TUI,
  or plain REPL on a real terminal) now asks per-command approval
  instead of refusing bash outright: the prompt shows the exact
  command, `y` runs that one command unsandboxed, anything else denies
  it, and nothing is remembered between commands. A denial goes back to
  the model as an ordinary tool error, so the turn continues. A working
  sandbox is never preempted, keyless configs never ask, one-shot `-p`
  and piped runs never ask (they still refuse), and
  `allow_bash_without_key_sandbox` still runs plain and now silences
  the ask entirely. The refusal wording leads with the interactive ask
  and keeps the config override as the non-interactive answer.
- `temur init` now catches a key-shaped answer at the key file PATH
  question (no `/`, 20+ chars, all in `[A-Za-z0-9_-]`): the value is
  dropped, never used or stored, with a warning that keys are only
  accepted at the hidden prompt and that the pasted value reached the
  terminal and should be rotated. Interactive runs re-ask; piped runs
  fail closed.
- `temur doctor`'s sandbox-unavailable line now names all three
  outcomes (interactive ask, non-interactive refusal, config override)
  and points at the new README "Untrusted hosts" section, which covers
  spend-capped throwaway keys and the LiteLLM-style relay pattern over
  the existing per-profile `base_url`.
- Test-harness only: the headless TUI key pump is now readiness-gated
  (a scripted line starts only once the app is idle), fixing a
  pre-existing flake where a zero-delay Enter could race the deliberate
  busy-Enter drop; `App` key semantics are unchanged. New one-way test
  seam `TEMUR_TEST_SANDBOX_UNAVAILABLE` forces the sandbox probe to
  FAIL (never to succeed) so the approval arms are testable on hosts
  whose kernel supports the sandbox.

## v0.8.0 - 2026-07-30

Context lifecycle: living with small context windows (T20):

- New `/compact` command: one model call (tools omitted, the session's
  own model and system prompt) summarizes the conversation under
  structured headings, then the history becomes that summary plus a
  verbatim tail, the last user-initiated exchange, merged
  alternation-safe (the summary rides inside the tail's first user
  message as a leading text block). Fail-closed: any provider error,
  interrupt, or empty summary leaves history untouched. On success the
  context estimate resets, the advisory re-arms, session usage totals
  keep accumulating (including the summary call itself), todos stay,
  and the compacted state is persisted immediately, like `/clear`. The
  notice is honest that the next request rebuilds the provider's
  cached prefix once.
- The once-per-session context warning is now a unified advisory with
  two arms: it fires at 80% of `context_window` OR when the remaining
  window is smaller than `max_tokens`, whichever comes first, and its
  wording names both remedies (`/compact`, new session). A second
  trigger fires it immediately at `--continue`/`--resume`/`/resume`
  when the restored estimate already crosses the threshold, because
  resume is the zero-waste moment to compact.
- Prefix-stability invariant tests on both providers pin that requests
  are append-only (growing the history never rewrites earlier bytes,
  modulo the one moving Anthropic cache breakpoint), the property that
  makes provider prompt caching and llama.cpp `--cache-reuse` prefix
  KV reuse effective.

Model floor: raising the harness floor for weak local models (T19):

- Tool-output truncation now scales to the model's context window
  and keeps both ends: the per-result cap is `context_window`
  clamped to 4,000..30,000 chars (no configured window keeps the
  30,000 cap exactly as before), and truncation keeps the true head
  and true tail around a one-line marker that says how to narrow
  the command, so build errors at the end of long output survive.
  Key redaction still runs before truncation.
- `write` now enforces its prompt's read-first promise: overwriting
  an existing file this session has not seen (via read, edit, or a
  previous successful write) fails with a pointer to read or edit.
  New files are unaffected. `--continue`/`--resume` start with an
  empty read set deliberately: the file may have changed on disk.
- Binary-format nudge: the write prompt steers models to produce
  binary formats (xlsx, zip, png, gz, ...) with a small script run
  via bash instead of raw-writing corrupt bytes, and read's binary
  denial now names bash inspection tools (file, unzip -l, strings).
- Prose tool-call execution, a recorded narrow amendment of T4's
  "prose is never executed" policy: an end-of-turn message with no
  structured tool calls that IS one unambiguous tool call (exactly
  one candidate in a known shape, losslessly parsed JSON, registered
  tool, object arguments) executes through the same guarded registry
  path as a structured call; the result returns as plain user text
  and a notice announces it. Failed prose executions count toward
  the per-turn nudge cap. New config `prose_tool_calls` (default
  true); false restores detect+nudge exactly.
- `scripts/weak_model_eval.sh` grows task 8 (gzip binary nudge:
  gunzip validity proves the file was scripted, not raw-written)
  and task 9 (a needle on the LAST line of over-cap output, the
  live proof of the head+tail keep). The score line is now /9.

## v0.7.0 - 2026-07-29

Key isolation: guaranteeing tools cannot reach configured keys (T18):

- File guard for read/write/edit/glob/grep: every configured
  `api_key_file` (active selection and all named profiles) plus the
  `APP_SECRET_FILE` path is denied to tools, by canonical path
  (symlinks, unborn write targets), by parent-directory prefix
  (sibling keys in a secrets dir), and by device+inode identity
  (hardlinks, renames). grep never reads a protected file, glob never
  lists one, writes and creates under a secrets dir are refused.
  Denials are ordinary tool errors naming the policy, never key
  material.
- bash sandbox: with keys configured, bash runs in an unprivileged
  user namespace + private mount namespace with every existing key
  file bind-masked by /dev/null (reads empty, writes discarded, host
  file untouched). Kernels without unprivileged user namespaces make
  bash refuse instead, naming the new
  `allow_bash_without_key_sandbox` config override (default false;
  it never disables a working sandbox). Keyless configs spawn bash
  byte-identically to before: no namespace, no probe.
- Redaction: the active provider's key (the one credential actually
  read) is scrubbed from every tool result, successes and errors,
  before output truncation so a key cannot leak split across the
  30k cut; re-registered on `/model` switches, cleared on a switch
  to keyless. Keys shorter than 8 chars are never matched.
- `temur doctor` adds two offline lines: the key-isolation guard
  count (or a keyless note) and bash sandbox availability, WARNing
  when keys exist but no sandbox is possible (naming the refusal or
  the override), never affecting the exit code.

Provider onboarding (T17):

- `temur init --add <template>` merges a template into an EXISTING
  config as named profiles instead of overwriting it: `anthropic` adds
  the curated four-profile set (fable/haiku/opus/sonnet) sharing one
  key file, `openai`/`gemini`/`xai` add one profile named after the
  template, `local` adds a keyless `local` profile reusing the
  base-URL question and model picker. Surgical config edit: key order
  and unknown fields survive, the startup `profile` key is never
  touched, and ANY profile-name collision aborts the whole merge with
  the file untouched (every collision named). The cross-provider hop
  hint now names the command (`temur init --add anthropic sets one
  up`).
- New `xai` starter template: xAI Grok API over its OpenAI-compatible
  endpoint (`https://api.x.ai/v1`, default model `grok-4`), in both
  the fresh wizard and `--add`. Spec-written; live verification stays
  parked with T13 until keys exist.
- The init wizard (fresh and `--add`) can now take the API key at a
  hidden prompt right after creating, or finding, an EMPTY key file:
  input is never echoed (termios echo off behind an RAII restore,
  SIGINT held off for the read), Enter or EOF skips, and a pasted key
  lands only in the key file (mode 600) with a best-effort wipe of the
  in-memory buffer. This is a deliberate NARROW amendment of the T14
  "init never accepts key material" rule, recorded in the RUNBOOK T17
  amendment record; a non-empty key file is never touched, no other
  surface accepts key material, and there is no --key flag, env, or
  argv path.
- `temur doctor` adds a key-rotation reminder: a present, non-empty
  key file whose mtime is at least `key_rotate_warn_days` days old
  (new optional config field; default 90, 0 disables) gets a WARN
  suggesting a rotation and naming `temur init --add` as the
  re-prompt path. Metadata only, advisory only, never affects the
  exit code.

## v0.6.0 - 2026-07-28

Model-access footgun fixes (T16):

- Cross-provider hop: `/model <claude-* id>` on a non-anthropic
  provider with an anthropic profile configured now switches to that
  profile (the exact-model match, else the first anthropic profile by
  name) instead of setting an anthropic id on the wrong provider; when
  the id is not the profile's own model it is applied on top, and the
  notice names the mechanism and the profile. Escape hatches: an id
  the active provider itself listed in `/models` always switches
  literally, and with no anthropic profile the raw switch happens as
  before plus a hint that an anthropic profile enables the hop. The
  hop makes no network request. `--save` composes: the save site is
  the hop profile's `model`, and the persist notice now names the site
  profile whenever one is active.
- `temur init`, Anthropic template: writes a curated four-profile set
  (fable, haiku, opus, sonnet over the current Anthropic model tiers),
  every profile sharing the one key file the wizard asks for; the
  model question becomes a startup-profile question (number or name,
  default sonnet, anything else re-asks). The effective default model
  stays claude-sonnet-5.
- `/model` with no argument appends two hint lines after the profile
  list (what a non-profile argument does, where `/models` fits, that
  `--save` persists). A raw-id switch whose id is absent from the last
  `/models` listing gets an advisory notice; the switch stands. Cached
  listing ids are dropped when a switch changes the provider, so one
  provider's listing never completes or judges another's ids.
- init local template writes `max_tokens` 4096 (1024 truncated first
  real tasks); README and OFFLINE recipes updated in lockstep. The
  plain truncation notice now names the limit and its source
  (`max_tokens (4096, from profile "local")`, or `from config`) and
  says the fix. init's closing text and the first-run quickstart note
  that conversations are saved automatically per working directory and
  `temur --continue` resumes the last one.

Model-selection onboarding polish (T15):

- `temur init`, local template: a Base URL question (default
  `http://127.0.0.1:8080/v1`) now precedes the model question, and when
  the server answers, its own model listing prints as a numbered picker
  (capped at 20 shown; a number or a free-text id both work; default is
  the template default when listed, else the first listed id). With no
  server reachable: a one-line note, the old free-text question, and a
  short baked shortlist of known-good small models pointing at
  docs/OFFLINE.md "Recommended small models" (which stays canonical).
  Keyed templates are unchanged. A non-default base URL is written into
  the config; the default render stays byte-identical.
- `/model <model-id> --save` persists a raw-id switch to config.json
  after the switch succeeded; `/model --save` persists the currently
  active model. The write is a surgical serde_json::Value edit (never a
  round trip through the config struct): unknown fields and the user's
  key order survive, the file is written atomically (temp + rename),
  and the site is the active profile's `model`, `openai_compat.model`,
  or the top-level `model` key as appropriate. `--save` with a profile
  name is a clean error (the startup profile stays the hand-edited
  `profile` key). Persistence failure after a successful switch keeps
  the switch and says why the save failed. Replay-guarded like the
  other mutators.
- `temur doctor` now checks each keyless openai-compat selection's
  configured model against the server's listing: PASS when listed, WARN
  naming the model and up to 10 served ids when not (advisory, never a
  FAIL, since servers alias ids), a plain NOTE when the listing itself
  fails, and a SKIP line for keyed selections (that check would need an
  authenticated request). `--no-network` skips model checks like the
  probes.
- The single network capability all of this rides on is one new
  provider fn, `list_models_keyless(base_url, timeout)`: an
  unauthenticated GET of `{base}/models` with a 3s timeout that cannot
  attach auth headers or touch key files by construction. init and
  doctor call only this, never the authenticated listing path.
- First-run quickstart gains a pointer line to docs/OFFLINE.md
  "Recommended small models".
- Internal: serde_json's preserve_order feature is enabled so saves
  keep config key order; request bodies now serialize through a
  sorted-key step pinning the wire byte-identical to every release
  since T1 (the request_golden suite enforces it).

## v0.5.0 - 2026-07-28

Onboarding + one-shot mode (T14; built before T13, which awaits keys):

- First-run quickstart: running with no config file, no `--mock`, and no
  usable credential now prints guidance (the config path looked for,
  `temur init` / `temur doctor` pointers, a README pointer) and exits
  FAILURE, instead of the raw "secret: APP_SECRET_FILE is not set"
  error. Any existing config, `--mock` run, or launcher-style
  `APP_SECRET_FILE` run behaves byte-identically to before.
- One-shot mode: `-p <text>` / `--prompt <text>` runs exactly one full
  agentic turn (all tool rounds) on the plain path with no banner;
  assistant prose to stdout, tool/status chrome (and `--continue`/
  `--resume` backscroll) to stderr; exit SUCCESS on a completed turn,
  FAILURE on a provider or startup error. Composes with `--continue`,
  `--resume`, and `--mock` (persistence stays off there); mutually
  exclusive with `--tui`. Live one-shots save the session, so
  `temur -p` chains with `temur --continue -p`.
- `temur init`: line-based wizard (pipeable answers) with four
  templates: local llama.cpp/Ollama/LM Studio (keyless), Anthropic,
  OpenAI, Gemini (hosted pair via their OpenAI-compat endpoints);
  per-template model defaults; keyed templates get a key file path
  (default `~/.secrets/temur-<provider>-key`) created EMPTY, mode 600
  (parent dir 700 if created), paste-with-your-editor instruction.
  Refuses to overwrite an existing config unless `--force`; an existing
  key file is never touched. No key material ever passes through temur.
- `temur doctor`: read-only diagnosis, one PASS/WARN/FAIL line per
  check, exit SUCCESS iff no FAIL: config parse + the same eager
  validation as startup, active selection, key files by metadata only
  (missing/empty FAIL for the active selection, WARN for inactive
  profiles; group/other mode bits WARN), sessions dir writability, and
  one TCP-connect(+TLS-handshake for https) probe per distinct
  base_url, never an HTTP request. `--no-network` skips probes. With no
  config, FAILs with the quickstart pointer.
- tests/cli.rs: new black-box suite spawning the real binary with
  isolated XDG dirs (exit codes, stdout/stderr split, wizard piping,
  key-file metadata); check.sh mounts the bin dir so the suite also
  runs in both containers.
- One-shot exit codes completed: an interrupted one-shot (Ctrl+C)
  now exits 130 (128+SIGINT, the shell convention), and interruption
  wins over a raced error. The full contract: 0 completed turn, 1
  provider or startup error, 130 interrupted; verified end-to-end by
  an event-driven SIGINT test in tests/cli.rs.
- Usage docs: new docs/USAGE.md (a worked interactive session,
  one-shot scripting recipes with the exit-code contract, the skills
  contract with a minimal working example; all transcripts from real
  local-model runs), an audience note atop SETUP.md separating the
  dev-machine recipe from installing/using temur, and README links to
  USAGE.md and TUI.md.

CI (T12):

- Two-tier GitHub Actions CI (first-party actions only). Tier 1 on
  every push to main: a hermetic test job (cargo build + full suite +
  forbidden-dep scan) and a release-gate job running the real
  release.sh (generic leak scan over files and full history, skew
  gate, 4-target static build with per-target asserts, SHA256SUMS)
  with staged artifacts uploaded for 7 days. Tier 2 on manual
  dispatch: the full check.sh under rootless podman, verified green
  in a live run.
- check.sh: target dir and TUI smoke log dir are now env-overridable
  (`TEMUR_TARGET_DIR`, `TEMUR_CHECK_TMP`); defaults are
  behavior-identical, no other script changes.
- SETUP.md: recorded the T7-era cross-toolchain additions (ARM cross
  compilers, qemu-user-static, the three extra rustup targets) that
  the original stages predated.

## v0.4.0 - 2026-07-27

Multi-model ergonomics (T11):

- `scripts/serve.sh start [model]` selects a `.gguf` from `MODELS_DIR`
  by name: exact basename beats unique substring, case-insensitive;
  zero or several matches fail and list every candidate with its size.
  The no-argument lone-gguf auto-default stays; its failure now lists
  candidates too. `MODEL_GGUF` remains an explicit override and
  conflicts with a name argument.
- serve.sh RAM fit warning (advisory only): model file size plus a
  generous context allowance (128 KiB per context token) checked
  against `MemAvailable` before start; a single WARN line, then the
  start proceeds. `MEMINFO` knob makes the check testable.
- Compact bash prompt gained one sentence steering models to bash for
  file operations no dedicated tool covers (delete, move, copy, chmod):
  closes the observed qwen3-1.7b gap where "delete the file" was
  refused for lack of a delete tool.
- weak_model_eval.sh task 7, indirect-delete: "delete the file" naming
  no tool; PASS requires the file gone AND a bash rm call in the
  transcript. SCORE is now N/7.
- docs: expanded Ollama recipe (profile example, /models note), new
  LM Studio recipe including WSL2-to-Windows-host networking, serve.sh
  selection and RAM warn docs, and the small-model shortlist table
  (file size, est. RAM at 8k ctx, tool calls, indirect selection,
  verification status).

## v0.3.0 - 2026-07-26

Command ergonomics (T9):

- Per-profile prompt profiles: a profile's `prompt_profile` overrides the
  global one (own > global > full), validated at startup; `/model`
  switches swap the system prompt and tool descriptions atomically;
  `/status` gained the `prompt: full|compact` field.
- `/models` lists model ids from the active provider (live GET, both
  wire families); `/model <model-id>` switches to a raw id WITHIN the
  active provider (profile names win on collision; endpoint,
  credentials, limits, and prompt profile stay).
- TUI command styling and completion: `/`-input renders in the cyan
  accent, the status row live-hints the command being typed from the
  COMMANDS table, and Tab/BackTab cycle completions in place.
- `scripts/serve.sh start` defaults `MODEL_GGUF` when `MODELS_DIR`
  (default `$HOME/models`) holds exactly one `.gguf`; zero or several
  files fail with the searched dir and count.

Session management (T10):

- Named multi-session per project: the default session keeps the exact
  pre-T10 filename; `/new <name>` creates named sibling sessions
  (names keep `[A-Za-z0-9._-]`, cap 32; the file appears on the first
  turn's save).
- `/sessions` lists every saved session across projects (name, recorded
  cwd, message count, file name, derived title, active marker, newest
  first); `/resume <key>` switches by session name or file-name prefix
  with load-first atomicity (a failed resume changes nothing) and a
  cross-project advisory; `--resume <key>` does the same at startup.
- Resuming renders the saved history into the transcript as backscroll
  (prompts, replies, tool names) in both UIs; `--continue` now shows
  the same backscroll.
- Session format unchanged: FORMAT_VERSION stays 1, filenames and the
  FNV digest are untouched, compatibility holds in both directions
  (pre-T10 files load as the default session; default-session files
  stay byte-identical to the pre-T10 shape).

## v0.2.0 - 2026-07-26

Daily-driver UX (T8):

- Slash commands (`/help`, `/status`, `/model`, `/clear`, `/thinking`)
  and named config profiles with atomic in-session `/model` switching.
- Markdown rendering for assistant prose in the TUI (pulldown-cmark,
  terminal renderer) plus the formalized monochrome style contract
  (DIM/BOLD/ITALIC/UNDERLINED and exactly three accents).
- `scripts/serve.sh start|stop|status`: background llama.cpp server
  launcher, loopback-only publish, pinned image, never auto-pulls.
- check.sh hygiene: host-side invocations run with isolated XDG dirs;
  `tests/sigint.rs` joined the container suites on both paths.

## v0.1.1 - 2026-07-23

Ten review fixes from the post-v0.1.0 code review:

- Edit correctness: block-anchor matching now requires the expected
  offset or a similarity floor (silent mis-splice fixed), and fuzzy
  splices keep the FILE's indentation, not the model's.
- Portable installer verify: the GNU-only `sha256sum` flags that broke
  busybox/Alpine replaced with a portable check; `install_test.sh`
  matrix added.
- Interruption correctness: plain-REPL SIGINT bridges into the cancel
  token (first Ctrl+C interrupts, second force-quits), bash kills its
  whole process group, real provider errors are no longer swallowed by
  an interrupt race, thinking-only landings persist nothing, and the
  cancel token clears at submission (not at turn entry).
- Cleanups: matcher precompute, one Session constructor, one builder
  for the synthesized interrupt marker.

## v0.1.0 - 2026-07-23

Initial release:

- Agent loop with seven tools plus the skill tool, doom-loop and
  weak-model guards, session persistence with `--continue`, turn
  interruption (Esc / Ctrl+C).
- Providers: Anthropic and OpenAI-compatible (keyless local servers
  first-class), provider-neutral history, pure-Rust TLS (rustls/ring).
- UIs: ratatui TUI and plain line REPL.
- Packaging: static musl release builds for i686, x86_64, aarch64, and
  armv7 (hard-float), with checksum-verified installer.
