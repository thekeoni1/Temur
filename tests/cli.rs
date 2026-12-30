//! Black-box CLI tests (T14): spawn the REAL binary with isolated XDG dirs
//! and assert on exit codes and the stdout/stderr split, the things the
//! in-process suites cannot see. Every child gets its own tempdir config,
//! state, and HOME, and APP_SECRET_FILE is scrubbed, so no test can read the
//! operator's real config or leak state between cases.
//!
//! In the container gate these run against the same mounted binary the
//! smokes use (check.sh mounts the target bin dir at its build path, which
//! is what CARGO_BIN_EXE bakes in).

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_temur");

fn fixture(name: &str) -> String {
    format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))
}

/// T61 (Ruling 1): a one-shot `-p` script that MUTATES something, or whose
/// last message ends on a question, earns the continue-nudge and one more
/// round trip, so its replay list needs one more response. `last` is the
/// answer the model gives after the nudge, on the same wire as the rest of
/// the list. Read-only one-shots are NOT wrapped: they get no nudge, and
/// their one-answer stdout pins are what prove it.
fn nudged_mock(list: &str, last: &str) -> String {
    format!("{list},{}", fixture(last))
}

struct Sandbox {
    /// Owns the tempdir for the sandbox's lifetime.
    _tmp: tempfile::TempDir,
    config_home: PathBuf,
    state_home: PathBuf,
    home: PathBuf,
}

fn sandbox() -> Sandbox {
    let tmp = tempfile::tempdir().unwrap();
    let config_home = tmp.path().join("config");
    let state_home = tmp.path().join("state");
    let home = tmp.path().join("home");
    for d in [&config_home, &state_home, &home] {
        std::fs::create_dir_all(d).unwrap();
    }
    Sandbox {
        _tmp: tmp,
        config_home,
        state_home,
        home,
    }
}

impl Sandbox {
    fn config_path(&self) -> PathBuf {
        self.config_home.join("temur").join("config.json")
    }

    fn write_config(&self, json: &str) {
        let dir = self.config_home.join("temur");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("config.json"), json).unwrap();
    }

    fn cmd(&self) -> Command {
        let mut c = Command::new(BIN);
        c.env("XDG_CONFIG_HOME", &self.config_home)
            .env("XDG_STATE_HOME", &self.state_home)
            .env("HOME", &self.home)
            .env_remove("APP_SECRET_FILE")
            .env_remove("TEMUR_SKILLS_DIR")
            .env_remove("OPENCODE_SKILLS_DIR")
            .current_dir(&self.home);
        c
    }
}

/// Run to completion with `stdin` piped in; returns (exit code, stdout, stderr).
fn run(mut cmd: Command, stdin: &str) -> (i32, String, String) {
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().expect("spawn temur");
    // Best-effort: a child that exits before reading stdin (usage errors,
    // overwrite refusal) closes the pipe, and that EPIPE is not a failure.
    let _ = child.stdin.take().unwrap().write_all(stdin.as_bytes());
    let out = child.wait_with_output().unwrap();
    (
        out.status.code().expect("no exit code (signal?)"),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

// ------------------------------------------------- P1: first-run quickstart

#[test]
fn no_config_live_run_prints_quickstart_and_fails() {
    let sb = sandbox();
    let (code, stdout, stderr) = run(sb.cmd(), "");
    assert_eq!(code, 1, "stdout: {stdout}\nstderr: {stderr}");
    // The three quickstart ingredients: the exact path looked for, the init
    // pointer, and the docs pointer.
    assert!(stderr.contains("no config file found"), "stderr: {stderr}");
    assert!(
        stderr.contains(&sb.config_path().display().to_string()),
        "stderr names the config path: {stderr}"
    );
    assert!(stderr.contains("temur init"), "stderr: {stderr}");
    assert!(stderr.contains("temur doctor"), "stderr: {stderr}");
    assert!(stderr.contains("README.md"), "stderr: {stderr}");
    // T15: the model-shortlist pointer rides the quickstart too.
    assert!(
        stderr.contains("docs/OFFLINE.md") && stderr.contains("Recommended small models"),
        "stderr: {stderr}"
    );
    // T16: sessions discoverability rides it too.
    assert!(
        stderr.contains("saved automatically per working directory")
            && stderr.contains("temur --continue resumes the last one"),
        "stderr: {stderr}"
    );
    // The raw credential error must be gone, and nothing may reach stdout.
    assert!(
        !stderr.contains("APP_SECRET_FILE"),
        "raw secret error replaced: {stderr}"
    );
    assert!(stdout.is_empty(), "stdout: {stdout}");
}

#[test]
fn no_config_mock_run_is_unchanged() {
    // --mock needs no credentials, so the quickstart must not fire.
    let sb = sandbox();
    let mut c = sb.cmd();
    c.args(["--mock", &fixture("text_simple.sse")]);
    let (code, stdout, stderr) = run(c, "hi\n");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("[MOCK replay: 1 response(s)]"), "{stdout}");
    assert!(stdout.contains("Hello, world!"), "{stdout}");
    assert!(!stderr.contains("no config file found"), "{stderr}");
}

#[test]
fn no_config_with_app_secret_file_is_unchanged() {
    // The appsvc launcher path: no config file, credential via
    // APP_SECRET_FILE. Startup must proceed exactly as before (banner, then
    // EOF quits; no turn is run, so nothing touches the network).
    let sb = sandbox();
    let keyfile = sb.home.join("dummy-credential");
    std::fs::write(&keyfile, "dummy-value-for-startup-only\n").unwrap();
    let mut c = sb.cmd();
    c.env("APP_SECRET_FILE", &keyfile);
    let (code, stdout, stderr) = run(c, "");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("temur "), "banner printed: {stdout}");
    assert!(stdout.contains("bye"), "{stdout}");
    assert!(!stderr.contains("no config file found"), "{stderr}");
}

#[test]
fn existing_config_startup_is_unchanged() {
    // The config deliberately names no base_url: it is the old shape, so
    // startup uses the default 127.0.0.1:8080 and reaches whatever listens
    // there. Measured (test-flakes-p1): about 8 s with a silent listener
    // on :8080, and 3 requests to a server that answers: GET /v1/models,
    // then two tools-drop probe POSTs (llama.cpp-shaped stub) or GET
    // /props and one probe POST (plain-HTTP stub); it passes either way.
    let sb = sandbox();
    sb.write_config(
        r#"{"provider":"openai-compat","openai_compat":{"model":"qwen3-1.7b"}}"#,
    );
    let (code, stdout, stderr) = run(sb.cmd(), "");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        stdout.contains("(model=qwen3-1.7b, thinking=false)"),
        "banner: {stdout}"
    );
    assert!(stdout.contains("bye"), "{stdout}");
    assert!(!stderr.contains("no config file found"), "{stderr}");
}

// ------------------------------------------------------ P2: one-shot (-p)

#[test]
fn oneshot_prose_turn_stdout_is_exactly_the_answer() {
    let sb = sandbox();
    let mut c = sb.cmd();
    c.args(["--mock", &fixture("text_simple.sse"), "-p", "hi"]);
    let (code, stdout, stderr) = run(c, "");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    // No banner, no prompt, no "bye": stdout is the prose, newline-terminated.
    assert_eq!(stdout, "Hello, world!\n", "stdout: {stdout:?}");
    // Stats are chrome and land on stderr.
    assert!(stderr.contains("(turn:"), "stderr: {stderr}");
}

#[test]
fn oneshot_tool_turn_splits_streams_anthropic_wire() {
    let sb = sandbox();
    let mut c = sb.cmd();
    let fixtures = nudged_mock(
        &format!(
            "{},{}",
            fixture("tool_use_parallel.sse"),
            fixture("text_simple.sse")
        ),
        "text_verified.sse",
    );
    c.args(["--mock", &fixtures, "--prompt", "do the smoke task"]);
    let (code, stdout, stderr) = run(c, "");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    // Both prose segments on stdout, in order; zero chrome there.
    assert!(
        stdout.contains("read the file and list the directory"),
        "{stdout}"
    );
    assert!(stdout.contains("Hello, world!"), "{stdout}");
    assert!(
        !stdout.contains('→') && !stdout.contains("(turn:"),
        "chrome leaked to stdout: {stdout}"
    );
    // Tool chrome on stderr: starts and ends for both parallel calls.
    assert!(stderr.contains("→ read") && stderr.contains("→ bash"), "{stderr}");
    assert!(stderr.contains("(turn:"), "{stderr}");
}

#[test]
fn oneshot_tool_turn_splits_streams_openai_wire() {
    let sb = sandbox();
    sb.write_config(
        r#"{"provider":"openai-compat","openai_compat":{"model":"mock-local"}}"#,
    );
    let mut c = sb.cmd();
    let fixtures = nudged_mock(
        &format!(
            "{},{}",
            fixture("openai/tool_parallel.sse"),
            fixture("openai/text_simple.sse")
        ),
        "openai/text_verified.sse",
    );
    // T46: this test is about the openai wire, not approval, so it says
    // out loud that mutations are allowed rather than measuring a refusal.
    c.args(["--mock", &fixtures, "--allow-mutations", "-p", "do the smoke task"]);
    let (code, stdout, stderr) = run(c, "");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    // OpenAI chunk streams only assemble through the compat provider, so
    // prose on stdout proves the selection path worked in one-shot mode.
    assert!(stdout.contains("Hello, world!"), "{stdout}");
    assert!(!stdout.contains('→'), "chrome leaked to stdout: {stdout}");
    assert!(stderr.contains("→ bash"), "{stderr}");
}

// ------------------------------------------------- T19 P2: read-first e2e

#[test]
fn write_unread_existing_file_denied_through_the_binary() {
    let sb = sandbox();
    // The fixture writes to the RELATIVE path existing.txt, which resolves
    // against the binary's cwd (the sandbox home).
    std::fs::write(sb.home.join("existing.txt"), "original").unwrap();
    let mut c = sb.cmd();
    let fixtures = nudged_mock(
        &format!(
            "{},{}",
            fixture("write_unread.sse"),
            fixture("text_simple.sse")
        ),
        "text_verified.sse",
    );
    // T46: allowed, so the refusal under test is still T19's read-first
    // rule and not the new mutation refusal (which would otherwise pass
    // this assertion vacuously).
    c.args(["--mock", &fixtures, "--allow-mutations", "-p", "overwrite the file"]);
    let (code, stdout, stderr) = run(c, "");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert_eq!(
        std::fs::read_to_string(sb.home.join("existing.txt")).unwrap(),
        "original",
        "a blind overwrite must be refused"
    );
}

#[test]
fn write_after_read_succeeds_through_the_binary() {
    let sb = sandbox();
    std::fs::write(sb.home.join("existing.txt"), "original").unwrap();
    let mut c = sb.cmd();
    let fixtures = nudged_mock(
        &format!(
            "{},{}",
            fixture("read_then_write.sse"),
            fixture("text_simple.sse")
        ),
        "text_verified.sse",
    );
    c.args(["--mock", &fixtures, "--allow-mutations", "-p", "update the file"]);
    let (code, stdout, stderr) = run(c, "");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert_eq!(
        std::fs::read_to_string(sb.home.join("existing.txt")).unwrap(),
        "updated",
        "read-then-write in the same batch must pass"
    );
}

#[test]
fn oneshot_provider_error_exits_failure() {
    // One fixture, but the tool round needs a second response: the replay
    // transport runs dry, which surfaces as a provider error. One-shot must
    // exit FAILURE with the error on stderr, prose so far on stdout.
    let sb = sandbox();
    let mut c = sb.cmd();
    c.args(["--mock", &fixture("tool_use_parallel.sse"), "--allow-mutations", "-p", "go"]);
    let (code, stdout, stderr) = run(c, "");
    assert_eq!(code, 1, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stderr.contains("provider error"), "{stderr}");
    assert!(!stdout.contains("provider error"), "{stdout}");
}

#[test]
fn oneshot_interrupted_by_sigint_exits_130() {
    // Event-driven, deliberately sleep-free: the fixture's turn runs a
    // `bash sleep 987` tool call, so we block on stderr until the ToolStart
    // line proves the turn is mid-flight (SIGINT handler long installed),
    // send SIGINT, and let the product's own cooperative cancel land the
    // turn. Nothing here depends on scheduling speed.
    use std::io::{BufRead, BufReader, Read};
    let sb = sandbox();
    let mut c = sb.cmd();
    c.args(["--mock", &fixture("interrupt_sleep.sse"), "--allow-mutations", "-p", "go"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = c.spawn().expect("spawn temur");
    let mut err = BufReader::new(child.stderr.take().unwrap());
    let mut line = String::new();
    loop {
        line.clear();
        if err.read_line(&mut line).unwrap() == 0 {
            panic!("stderr closed before the bash tool started");
        }
        if line.contains("→ bash") {
            break;
        }
    }
    unsafe { libc::kill(child.id() as i32, libc::SIGINT) };
    let mut rest = String::new();
    err.read_to_string(&mut rest).unwrap();
    let status = child.wait().unwrap();
    let mut out = String::new();
    child.stdout.take().unwrap().read_to_string(&mut out).unwrap();
    assert_eq!(
        status.code(),
        Some(130),
        "stdout: {out}\nstderr tail: {rest}"
    );
    assert!(rest.contains("turn interrupted"), "{rest}");
    // The pre-interrupt prose still belongs to stdout.
    assert!(out.contains("Sleeping now."), "{out}");
}

/// T13 F13(a): --tui against a pipe used to render a prompt it could never
/// read and busy-loop on redraws. It refuses instead, pointing at both ways
/// to run without a terminal. The suite always pipes, so reaching this at
/// all is the point.
#[test]
fn tui_refuses_a_non_terminal_with_both_escape_hatches() {
    let sb = sandbox();
    let mut c = sb.cmd();
    c.args(["--tui", "--mock", &fixture("text_simple.sse")]);
    let (code, _stdout, stderr) = run(c, "hi\n");
    assert_eq!(code, 1, "stderr: {stderr}");
    assert!(
        stderr.contains("usage:")
            && stderr.contains("the TUI needs a terminal on stdin and stdout")
            && stderr.contains("-p")
            && stderr.contains("--plain"),
        "{stderr}"
    );
}

#[test]
fn oneshot_flag_conflicts_are_usage_errors() {
    let sb = sandbox();
    let mut c = sb.cmd();
    c.args(["--tui", "-p", "hi"]);
    let (code, _stdout, stderr) = run(c, "");
    assert_eq!(code, 1);
    assert!(
        stderr.contains("usage:") && stderr.contains("mutually exclusive"),
        "{stderr}"
    );

    let mut c = sb.cmd();
    c.args(["-p", "hi", "tls-probe"]);
    let (code, _stdout, stderr) = run(c, "");
    assert_eq!(code, 1);
    assert!(
        stderr.contains("usage:") && stderr.contains("subcommand"),
        "{stderr}"
    );
}

#[test]
fn oneshot_without_config_gets_the_quickstart() {
    // -p is a live path like the REPL: with no config and no credential it
    // must fail with the quickstart, not a raw secret error.
    let sb = sandbox();
    let mut c = sb.cmd();
    c.args(["-p", "hi"]);
    let (code, stdout, stderr) = run(c, "");
    assert_eq!(code, 1, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stderr.contains("temur init"), "{stderr}");
    assert!(stdout.is_empty(), "{stdout}");
}

// -------------------------------------------------------- P3: temur init

use std::os::unix::fs::PermissionsExt;

fn mode_of(p: &std::path::Path) -> u32 {
    std::fs::metadata(p).unwrap().permissions().mode() & 0o7777
}

/// A 127.0.0.1 base URL whose port was just bound and released, so a
/// connect there fails fast — the hermetic "server down" answer for the
/// local template's base URL question (T15). Never the default base URL:
/// a real server may be listening on the operator's 8080.
fn refused_base_url() -> String {
    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    format!("http://127.0.0.1:{port}/v1")
}

#[test]
fn init_local_template_writes_exact_config_and_no_key_file() {
    let sb = sandbox();
    let mut c = sb.cmd();
    c.arg("init");
    // Answers: template 1 (default via empty), base URL (dead port, so the
    // listing fails and the wizard falls back), model default via empty.
    let base = refused_base_url();
    let (code, stdout, stderr) = run(c, &format!("\n{base}\n\n"));
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    let written = std::fs::read_to_string(sb.config_path()).unwrap();
    assert_eq!(
        written,
        format!(
            "{{\n  \"provider\": \"openai-compat\",\n  \"max_tokens\": 4096,\n  \"openai_compat\": {{ \"base_url\": \"{base}\",\n                     \"model\": \"qwen3.5-4b\", \"context_window\": 8192 }}\n}}\n"
        )
    );
    assert!(stdout.contains("could not list models from"), "{stdout}");
    assert!(stdout.contains("Wrote "), "{stdout}");
    assert!(!sb.home.join(".secrets").exists(), "keyless template made a key dir");
}

#[test]
fn init_local_picker_lists_server_models_and_number_selects() {
    // Hermetic one-shot HTTP server: one canned listing, then closed. The
    // request head is captured so the no-auth rule is asserted end-to-end
    // through the real binary.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://127.0.0.1:{}/v1", listener.local_addr().unwrap().port());
    let body = r#"{"object":"list","data":[{"id":"served-a"},{"id":"served-b"}]}"#;
    let server = std::thread::spawn(move || {
        use std::io::Read;
        let (mut stream, _) = listener.accept().unwrap();
        let mut req = Vec::new();
        let mut buf = [0u8; 1024];
        loop {
            let n = stream.read(&mut buf).unwrap();
            req.extend_from_slice(&buf[..n]);
            if n == 0 || req.windows(4).any(|w| w == b"\r\n\r\n") {
                break;
            }
        }
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(response.as_bytes()).unwrap();
        String::from_utf8_lossy(&req).into_owned()
    });
    let sb = sandbox();
    let mut c = sb.cmd();
    c.arg("init");
    // Template default, the server's base URL, model number 2.
    let (code, stdout, stderr) = run(c, &format!("\n{base}\n2\n"));
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("1) served-a") && stdout.contains("2) served-b"), "{stdout}");
    let written = std::fs::read_to_string(sb.config_path()).unwrap();
    assert!(written.contains("\"model\": \"served-b\""), "{written}");
    let request = server.join().unwrap().to_ascii_lowercase();
    assert!(request.starts_with("get /v1/models "), "{request}");
    assert!(
        !request.contains("authorization") && !request.contains("x-api-key"),
        "init sent a credential header: {request}"
    );
}

#[test]
fn init_anthropic_template_exact_config_and_empty_600_key_file() {
    let sb = sandbox();
    let mut c = sb.cmd();
    c.arg("init");
    // Template 2, default startup profile (sonnet), default key path.
    let (code, stdout, stderr) = run(c, "2\n\n\n");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    let key = sb.home.join(".secrets").join("temur-anthropic-key");
    let written = std::fs::read_to_string(sb.config_path()).unwrap();
    // T16: the template writes the curated 4-profile set, every profile
    // sharing the one key file; startup profile defaults to sonnet.
    let k = key.display();
    assert_eq!(
        written,
        format!(
            "{{\n  \"profiles\": {{\n    \"fable\":  {{ \"provider\": \"anthropic\", \"model\": \"claude-fable-5\",\n                \"api_key_file\": \"{k}\",\n                \"context_window\": 1000000,\n                \"price_input_per_mtok\": 10.0, \"price_output_per_mtok\": 50.0 }},\n    \"haiku\":  {{ \"provider\": \"anthropic\", \"model\": \"claude-haiku-4-5\",\n                \"api_key_file\": \"{k}\",\n                \"context_window\": 200000,\n                \"price_input_per_mtok\": 1.0, \"price_output_per_mtok\": 5.0 }},\n    \"opus\":   {{ \"provider\": \"anthropic\", \"model\": \"claude-opus-5\",\n                \"api_key_file\": \"{k}\",\n                \"context_window\": 1000000,\n                \"price_input_per_mtok\": 5.0, \"price_output_per_mtok\": 25.0 }},\n    \"sonnet\": {{ \"provider\": \"anthropic\", \"model\": \"claude-sonnet-5\",\n                \"api_key_file\": \"{k}\",\n                \"context_window\": 1000000,\n                \"price_input_per_mtok\": 2.0, \"price_output_per_mtok\": 10.0 }}\n  }},\n  \"profile\": \"sonnet\"\n}}\n"
        )
    );
    assert!(stdout.contains("Startup profile (number or name) [sonnet]"), "{stdout}");
    // Key file: EMPTY (metadata only, contents never read), mode 600, in a
    // 700 dir the wizard created.
    assert_eq!(std::fs::metadata(&key).unwrap().len(), 0);
    assert_eq!(mode_of(&key), 0o600);
    assert_eq!(mode_of(&sb.home.join(".secrets")), 0o700);
    assert!(stdout.contains("Add it later: put your key in"), "{stdout}");
    // T51: "your API key" reaches the user before "key file" ever does.
    assert!(stdout.contains("Where to save your API key ["), "{stdout}");
    assert!(!stdout.contains("key file"), "{stdout}");
    // T16: the closing sessions-discoverability line.
    assert!(
        stdout.contains("Sessions save per directory") && stdout.contains("temur --continue"),
        "{stdout}"
    );
}

/// T51/D18, live: a bare relative answer like "cow" made
/// `key_path.parent()` `Some("")`, the directory create failed with
/// "No such file or directory (os error 2)" naming nothing, and the
/// config had already been written pointing at the unusable path. A path
/// with no directory part means the working directory.
#[test]
fn init_bare_relative_key_path_lands_in_the_working_directory() {
    let sb = sandbox();
    let mut c = sb.cmd();
    c.arg("init");
    // openai, default model, a key path with no directory part at all.
    let (code, stdout, stderr) = run(c, "3\n\ncow\n");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    // sb.cmd() runs with the sandbox home as the working directory.
    let key = sb.home.join("cow");
    assert!(key.is_file(), "stdout: {stdout}\nstderr: {stderr}");
    assert_eq!(std::fs::metadata(&key).unwrap().len(), 0);
    assert_eq!(mode_of(&key), 0o600);
    let written = std::fs::read_to_string(sb.config_path()).unwrap();
    assert!(written.contains("cow"), "{written}");
}

#[test]
fn init_hosted_compat_templates_exact_configs() {
    // The fifth field is the baked "max_tokens" line, present only where the
    // provider's completion cap is below temur's global default: gpt-4o
    // rejects anything above 16384 (T13, live 2026-08-05), Gemini accepted
    // the global 32000 on the same run, xAI is unverified and bakes nothing.
    //
    // The sixth is the baked "context_window" line (T62 item 6), which only
    // gemini carries: gemini-3.6-flash publishes one figure for its served
    // window, and without the line the advisory, auto-compaction and the
    // scaled tool-output ceiling are off for the profile. openai and xai are
    // expected byte-identical to before that change.
    for (answer, name, base, model, limit, window) in [
        (
            "3",
            "openai",
            "https://api.openai.com/v1",
            "gpt-4o",
            "  \"max_tokens\": 16384,\n",
            "",
        ),
        (
            "4",
            "gemini",
            "https://generativelanguage.googleapis.com/v1beta/openai",
            "gemini-3.6-flash",
            "",
            "                     \"context_window\": 1000000,\n",
        ),
        ("5", "xai", "https://api.x.ai/v1", "grok-4", "", ""),
    ] {
        let sb = sandbox();
        let mut c = sb.cmd();
        c.arg("init");
        let (code, stdout, stderr) = run(c, &format!("{answer}\n\n\n"));
        assert_eq!(code, 0, "{name}: stdout: {stdout}\nstderr: {stderr}");
        let key = sb.home.join(".secrets").join(format!("temur-{name}-key"));
        let written = std::fs::read_to_string(sb.config_path()).unwrap();
        assert_eq!(
            written,
            format!(
                "{{\n  \"provider\": \"openai-compat\",\n{limit}  \"openai_compat\": {{ \"base_url\": \"{base}\",\n                     \"model\": \"{model}\",\n{window}                     \"api_key_file\": \"{}\" }}\n}}\n",
                key.display()
            ),
            "template {name}"
        );
        assert_eq!(std::fs::metadata(&key).unwrap().len(), 0, "{name}");
        assert_eq!(mode_of(&key), 0o600, "{name}");
    }
}

#[test]
fn init_custom_model_and_key_path_survive() {
    let sb = sandbox();
    let keydir = sb.home.join("alt-keys");
    let keypath = keydir.join("k");
    let mut c = sb.cmd();
    c.arg("init");
    let (code, stdout, stderr) = run(c, &format!("openai\nmy-model\n{}\n", keypath.display()));
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    let written = std::fs::read_to_string(sb.config_path()).unwrap();
    assert!(written.contains("\"my-model\""), "{written}");
    assert!(written.contains(&keypath.display().to_string()), "{written}");
    assert_eq!(std::fs::metadata(&keypath).unwrap().len(), 0);
    assert_eq!(mode_of(&keypath), 0o600);
    assert_eq!(mode_of(&keydir), 0o700, "created parent gets 700");
}

#[test]
fn init_refuses_to_overwrite_without_force() {
    let sb = sandbox();
    sb.write_config(r#"{"model":"keep-me"}"#);
    let mut c = sb.cmd();
    c.arg("init");
    let (code, _stdout, stderr) = run(c, "\n\n");
    assert_eq!(code, 1);
    assert!(
        stderr.contains(&sb.config_path().display().to_string())
            && stderr.contains("already exists")
            && stderr.contains("--force"),
        "{stderr}"
    );
    assert_eq!(
        std::fs::read_to_string(sb.config_path()).unwrap(),
        r#"{"model":"keep-me"}"#,
        "refusal must not touch the file"
    );
}

#[test]
fn init_force_overwrites_and_force_is_init_only() {
    let sb = sandbox();
    sb.write_config(r#"{"model":"old"}"#);
    let mut c = sb.cmd();
    c.args(["init", "--force"]);
    let (code, stdout, stderr) = run(c, &format!("\n{}\n\n", refused_base_url()));
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        std::fs::read_to_string(sb.config_path()).unwrap().contains("openai-compat")
    );

    // --force anywhere else is a usage error, not a silent no-op.
    let mut c = sb.cmd();
    c.arg("--force");
    let (code, _stdout, stderr) = run(c, "");
    assert_eq!(code, 1);
    assert!(stderr.contains("--force is only valid"), "{stderr}");
}

#[test]
fn init_leaves_an_existing_key_file_untouched() {
    let sb = sandbox();
    let keypath = sb.home.join("existing-key");
    std::fs::write(&keypath, "REAL-KEY-MATERIAL\n").unwrap();
    let mut c = sb.cmd();
    c.arg("init");
    let (code, stdout, stderr) = run(c, &format!("2\n\n{}\n", keypath.display()));
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert_eq!(
        std::fs::read_to_string(&keypath).unwrap(),
        "REAL-KEY-MATERIAL\n",
        "an existing key file must never be truncated or rewritten"
    );
    assert!(stdout.contains("as it is"), "{stdout}");
    // T51/D17: off a TTY there is no replace question, so the message
    // itself has to carry the way out.
    assert!(stdout.contains("rerun init"), "{stdout}");
    // And the key material must never appear in any output stream.
    assert!(!stdout.contains("REAL-KEY-MATERIAL"), "{stdout}");
    assert!(!stderr.contains("REAL-KEY-MATERIAL"), "{stderr}");
}

#[test]
fn init_rejects_unknown_template() {
    let sb = sandbox();
    let mut c = sb.cmd();
    c.arg("init");
    let (code, _stdout, stderr) = run(c, "7\n");
    assert_eq!(code, 1);
    assert!(stderr.contains("unknown template"), "{stderr}");
    assert!(!sb.config_path().exists(), "no config on a failed wizard");
}

// ------------------------------------------------- T17: temur init --add

/// The local starter config in the exact pretty form `init --add` re-emits,
/// so the merge assertions below are byte-predictable.
const LOCAL_PRETTY: &str = "{\n  \"provider\": \"openai-compat\",\n  \"max_tokens\": 4096,\n  \"openai_compat\": {\n    \"model\": \"qwen3-1.7b\",\n    \"context_window\": 8192\n  }\n}\n";

#[test]
fn init_add_anthropic_merges_profiles_and_leaves_the_rest_alone() {
    let sb = sandbox();
    sb.write_config(LOCAL_PRETTY);
    let mut c = sb.cmd();
    c.args(["init", "--add", "anthropic"]);
    // One answer: the key path (default under HOME).
    let (code, stdout, stderr) = run(c, "\n");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    let key = sb.home.join(".secrets").join("temur-anthropic-key");
    let written = std::fs::read_to_string(sb.config_path()).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&written).unwrap();
    let profiles = parsed["profiles"].as_object().unwrap();
    assert_eq!(
        profiles.keys().collect::<Vec<_>>(),
        vec!["fable", "haiku", "opus", "sonnet"],
        "{written}"
    );
    for (name, p) in profiles {
        assert_eq!(p["api_key_file"], key.display().to_string(), "{written}");
        // T13 P2.5: per-model windows, live-read 2026-08-04. Haiku serves a
        // fifth of what the other three do, so one blanket number is wrong.
        let want = if name == "haiku" { 200000 } else { 1000000 };
        assert_eq!(
            p["context_window"], want,
            "T13 P2.5 baked window for {name}: {written}"
        );
    }
    // The base selection survives byte-relevant: same fields, and NO
    // startup "profile" key was invented.
    assert_eq!(parsed["openai_compat"]["model"], "qwen3-1.7b", "{written}");
    assert_eq!(parsed["max_tokens"], 4096, "{written}");
    assert!(parsed.get("profile").is_none(), "{written}");
    // Key file exactly as the fresh wizard makes it: empty, 600.
    assert_eq!(std::fs::metadata(&key).unwrap().len(), 0);
    assert_eq!(mode_of(&key), 0o600);
    assert!(stdout.contains("Added profiles \"fable\", \"haiku\", \"opus\", \"sonnet\""), "{stdout}");
    assert!(stdout.contains("/model <name> switches to one"), "{stdout}");
}

#[test]
fn init_add_each_single_profile_template_through_the_binary() {
    // Hosted templates: model default + key default. local: dead-port base
    // URL (listing fails, free-text fallback) + model default, keyless.
    for template in ["openai", "gemini", "xai"] {
        let sb = sandbox();
        sb.write_config(LOCAL_PRETTY);
        let mut c = sb.cmd();
        c.args(["init", "--add", template]);
        let (code, stdout, stderr) = run(c, "\n\n");
        assert_eq!(code, 0, "{template}: stdout: {stdout}\nstderr: {stderr}");
        let written = std::fs::read_to_string(sb.config_path()).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&written).unwrap();
        assert!(parsed["profiles"][template].is_object(), "{template}: {written}");
        let key = sb.home.join(".secrets").join(format!("temur-{template}-key"));
        assert_eq!(std::fs::metadata(&key).unwrap().len(), 0, "{template}");
        assert_eq!(mode_of(&key), 0o600, "{template}");
    }
    let sb = sandbox();
    sb.write_config(LOCAL_PRETTY);
    let mut c = sb.cmd();
    c.args(["init", "--add", "local"]);
    let (code, stdout, stderr) = run(c, &format!("{}\n\n", refused_base_url()));
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    let written = std::fs::read_to_string(sb.config_path()).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&written).unwrap();
    assert_eq!(parsed["profiles"]["local"]["model"], "qwen3.5-4b", "{written}");
    assert!(!sb.home.join(".secrets").exists(), "keyless template made a key dir");
}

#[test]
fn init_add_collision_and_missing_config_fail_closed() {
    // Collision: a profile named "openai" already exists.
    let sb = sandbox();
    let before = "{\n  \"profiles\": {\n    \"openai\": {\n      \"provider\": \"openai-compat\",\n      \"model\": \"mine\"\n    }\n  }\n}\n";
    sb.write_config(before);
    let mut c = sb.cmd();
    c.args(["init", "--add", "openai"]);
    let (code, _stdout, stderr) = run(c, "\n\n");
    assert_eq!(code, 1);
    assert!(stderr.contains("\"openai\" already in"), "{stderr}");
    assert_eq!(
        std::fs::read_to_string(sb.config_path()).unwrap(),
        before,
        "collision must not touch the file"
    );

    // No config: --add points at the plain wizard instead of inventing one.
    let sb = sandbox();
    let mut c = sb.cmd();
    c.args(["init", "--add", "anthropic"]);
    let (code, _stdout, stderr) = run(c, "\n");
    assert_eq!(code, 1);
    assert!(stderr.contains("no config at"), "{stderr}");
    assert!(stderr.contains("temur init"), "{stderr}");
    assert!(!sb.config_path().exists());
}

#[test]
fn init_key_entry_piped_placeholder_lands_in_the_key_file_only() {
    // T17 P3, piped path: the placeholder reaches the key file and nothing
    // else; the pty-level "nothing echoed" check is the P5 live smoke.
    let sb = sandbox();
    sb.write_config(LOCAL_PRETTY);
    let mut c = sb.cmd();
    c.args(["init", "--add", "openai"]);
    // Answers: model default, key path default, then the placeholder.
    let (code, stdout, stderr) = run(c, "\n\nplaceholder-not-a-real-key\n");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    let key = sb.home.join(".secrets").join("temur-openai-key");
    assert_eq!(
        std::fs::read_to_string(&key).unwrap(),
        "placeholder-not-a-real-key\n"
    );
    assert_eq!(mode_of(&key), 0o600);
    assert!(stdout.contains("Saved to"), "{stdout}");
    assert!(!stdout.contains("placeholder-not-a-real-key"), "{stdout}");
    assert!(!stderr.contains("placeholder-not-a-real-key"), "{stderr}");
}

#[test]
fn init_add_flag_rules() {
    // --add without init is a usage error.
    let sb = sandbox();
    let mut c = sb.cmd();
    c.args(["--add", "openai"]);
    let (code, _stdout, stderr) = run(c, "");
    assert_eq!(code, 1);
    assert!(stderr.contains("--add is only valid with the init subcommand"), "{stderr}");

    // --add plus --force is contradictory and rejected.
    let mut c = sb.cmd();
    c.args(["init", "--add", "openai", "--force"]);
    let (code, _stdout, stderr) = run(c, "");
    assert_eq!(code, 1);
    assert!(stderr.contains("--force does not combine with --add"), "{stderr}");
}

// ----------------------------------------------- T15: /model ... --save

#[test]
fn model_save_persists_across_restart() {
    // Live keyless run, no turn. Startup still asks the server for its
    // model listing and sends the tools-drop probe, so the config names
    // a base_url nothing can answer (see `windowed_config`): those
    // connects are refused at once and nothing reaches a server. Without
    // it they went to the default 127.0.0.1:8080, and the test took about
    // 18 s with a silent listener there (test-flakes-p1). First run
    // switches and saves; the second proves the file now selects the
    // saved model at startup.
    let sb = sandbox();
    sb.write_config(&format!(
        r#"{{"provider":"openai-compat","openai_compat":{{"base_url":"{UNANSWERED_BASE_URL}","model":"first-model"}}}}"#
    ));
    let (code, stdout, stderr) = run(sb.cmd(), "/model second-model --save\n");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("switched model to second-model"), "{stdout}");
    assert!(
        stdout.contains(&format!(
            "saved model second-model to {}",
            sb.config_path().display()
        )),
        "{stdout}"
    );

    let (code, stdout, stderr) = run(sb.cmd(), "/status\n");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        stdout.contains("(model=second-model"),
        "restart banner shows the saved model: {stdout}"
    );
    assert!(
        stdout.contains("provider: openai-compat · model: second-model"),
        "{stdout}"
    );
}

#[test]
fn model_save_without_config_file_reports_and_keeps_the_switch() {
    // A config-less start only works with a credential path; openai-compat
    // needs a config, so drive the anthropic default via APP_SECRET_FILE
    // with a dummy value that is never sent anywhere (no turn runs).
    let sb = sandbox();
    let keyfile = sb.home.join("dummy-credential");
    std::fs::write(&keyfile, "dummy-value-for-startup-only\n").unwrap();
    let mut c = sb.cmd();
    c.env("APP_SECRET_FILE", &keyfile);
    let (code, stdout, stderr) = run(c, "/model other-model --save\n");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("switched model to other-model"), "{stdout}");
    assert!(
        stdout.contains("NOT saved") && stdout.contains("no config file"),
        "{stdout}"
    );
    assert!(!sb.config_path().exists(), "no file invented");
}

// ------------------------------------------------------ P4: temur doctor

fn doctor(sb: &Sandbox) -> (i32, String, String) {
    let mut c = sb.cmd();
    c.args(["doctor", "--no-network"]);
    run(c, "")
}

fn write_key(sb: &Sandbox, name: &str, contents: &str, mode: u32) -> std::path::PathBuf {
    let p = sb.home.join(name);
    std::fs::write(&p, contents).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).unwrap();
    p
}

fn keyed_config(sb: &Sandbox, key_path: &std::path::Path) {
    sb.write_config(&format!(
        r#"{{"provider":"openai-compat","openai_compat":{{"model":"m","api_key_file":"{}"}}}}"#,
        key_path.display()
    ));
}

#[test]
fn doctor_without_config_fails_with_the_quickstart_pointer() {
    let sb = sandbox();
    let (code, stdout, stderr) = doctor(&sb);
    assert_eq!(code, 1, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("FAIL: no config file at"), "{stdout}");
    assert!(stdout.contains("temur init"), "{stdout}");
    assert!(stdout.contains("doctor: "), "summary line present: {stdout}");
}

#[test]
fn doctor_healthy_keyless_config_passes() {
    let sb = sandbox();
    sb.write_config(
        r#"{"provider":"openai-compat","openai_compat":{"model":"qwen3-1.7b"}}"#,
    );
    let (code, stdout, stderr) = doctor(&sb);
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("PASS: config parsed"), "{stdout}");
    assert!(stdout.contains("PASS: active selection"), "{stdout}");
    assert!(stdout.contains("keyless"), "{stdout}");
    assert!(stdout.contains("sessions dir"), "{stdout}");
    assert!(stdout.contains("SKIP: reachability probes (--no-network)"), "{stdout}");
    // T41: the floor estimate is offline, so it is present even here. No
    // window is configured on this config, so it is a NOTE with no verdict.
    assert!(stdout.contains("prompt floor (estimate): ~"), "{stdout}");
    assert!(stdout.contains("SKIP: prompt floor measurement (--no-network)"), "{stdout}");
    assert!(stdout.contains("0 fail"), "{stdout}");
    assert!(!stdout.contains("FAIL"), "{stdout}");

    // Valid approve_mutations and cost_advisory_step_usd values stay healthy.
    for fields in [
        r#""approve_mutations":"ask","cost_advisory_step_usd":2.5"#,
        r#""approve_mutations":"allow","cost_advisory_step_usd":0"#,
    ] {
        sb.write_config(&keyless_config_with(fields));
        let (code, stdout, stderr) = doctor(&sb);
        assert_eq!(code, 0, "{fields}: stdout: {stdout}\nstderr: {stderr}");
        assert!(!stdout.contains("FAIL"), "{fields}: {stdout}");
    }
}

#[test]
fn doctor_healthy_keyed_config_never_reads_the_key() {
    let sb = sandbox();
    let key = write_key(&sb, "k", "SUPER-SECRET-VALUE\n", 0o600);
    keyed_config(&sb, &key);
    let (code, stdout, stderr) = doctor(&sb);
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        stdout.contains("non-empty (by size), mode 600"),
        "{stdout}"
    );
    assert!(
        !stdout.contains("SUPER-SECRET-VALUE") && !stderr.contains("SUPER-SECRET-VALUE"),
        "key material must never surface"
    );
}

#[test]
fn doctor_bad_prompt_profile_fails_naming_it() {
    let sb = sandbox();
    sb.write_config(r#"{"prompt_profile":"tiny"}"#);
    let (code, stdout, _stderr) = doctor(&sb);
    assert_eq!(code, 1, "{stdout}");
    assert!(stdout.contains("FAIL") && stdout.contains("tiny"), "{stdout}");
}

/// A healthy keyless config with extra top-level fields.
fn keyless_config_with(fields: &str) -> String {
    format!(r#"{{"provider":"openai-compat",{fields},"openai_compat":{{"model":"m"}}}}"#)
}

/// Doctor must FAIL once on a keyless config with the bad `fields`, go on to
/// the later checks, and print the error a startup run exits with.
fn assert_doctor_fails_as_startup_does(fields: &str, expected: &str) {
    let sb = sandbox();
    sb.write_config(&keyless_config_with(fields));
    let (code, stdout, stderr) = doctor(&sb);
    assert_eq!(code, 1, "stdout: {stdout}\nstderr: {stderr}");
    let fails: Vec<&str> = stdout.lines().filter_map(|l| l.strip_prefix("FAIL: ")).collect();
    assert_eq!(fails.len(), 1, "{stdout}");
    assert!(fails[0].contains(expected), "{stdout}");
    assert!(stdout.contains("PASS: active selection"), "doctor keeps going: {stdout}");

    let mut c = sb.cmd();
    c.args(["--mock", &fixture("text_simple.sse"), "-p", "hi"]);
    let (code, stdout, stderr) = run(c, "");
    assert_eq!(code, 1, "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        stderr.lines().any(|l| l.ends_with(fails[0])),
        "doctor said {:?}, startup said: {stderr}",
        fails[0]
    );
}

#[test]
fn doctor_bad_approve_mutations_fails_as_startup_does() {
    assert_doctor_fails_as_startup_does(
        r#""approve_mutations":"alow""#,
        r#"approve_mutations: unknown value "alow""#,
    );
}

#[test]
fn doctor_bad_cost_advisory_step_fails_as_startup_does() {
    assert_doctor_fails_as_startup_does(
        r#""cost_advisory_step_usd":-1"#,
        "cost_advisory_step_usd must be a finite non-negative number",
    );
}

#[test]
fn doctor_missing_key_file_fails() {
    let sb = sandbox();
    keyed_config(&sb, &sb.home.join("nope-key"));
    let (code, stdout, _stderr) = doctor(&sb);
    assert_eq!(code, 1, "{stdout}");
    assert!(
        stdout.contains("FAIL") && stdout.contains("missing"),
        "{stdout}"
    );
}

#[test]
fn doctor_world_readable_key_warns_but_passes() {
    let sb = sandbox();
    let key = write_key(&sb, "k", "value\n", 0o644);
    keyed_config(&sb, &key);
    let (code, stdout, _stderr) = doctor(&sb);
    assert_eq!(code, 0, "a loose mode is advisory: {stdout}");
    assert!(
        stdout.contains("WARN") && stdout.contains("mode 644") && stdout.contains("chmod 600"),
        "{stdout}"
    );
}

#[test]
fn doctor_empty_key_file_fails() {
    let sb = sandbox();
    let key = write_key(&sb, "k", "", 0o600);
    keyed_config(&sb, &key);
    let (code, stdout, _stderr) = doctor(&sb);
    assert_eq!(code, 1, "{stdout}");
    assert!(
        stdout.contains("FAIL") && stdout.contains("empty (by size)"),
        "{stdout}"
    );
}

#[test]
fn doctor_anthropic_without_any_key_path_fails() {
    let sb = sandbox();
    sb.write_config(r#"{"provider":"anthropic"}"#);
    let (code, stdout, _stderr) = doctor(&sb);
    assert_eq!(code, 1, "{stdout}");
    assert!(stdout.contains("APP_SECRET_FILE is not set"), "{stdout}");
}

#[test]
fn doctor_inactive_profile_key_problem_is_warn_only() {
    let sb = sandbox();
    sb.write_config(&format!(
        r#"{{"provider":"openai-compat",
            "openai_compat":{{"model":"m"}},
            "profiles":{{"hosted":{{"provider":"anthropic","model":"x",
                          "api_key_file":"{}"}}}}}}"#,
        sb.home.join("absent-key").display()
    ));
    let (code, stdout, _stderr) = doctor(&sb);
    assert_eq!(code, 0, "inactive profile problems must not FAIL: {stdout}");
    assert!(
        stdout.contains("WARN") && stdout.contains("profile \"hosted\""),
        "{stdout}"
    );
}

#[test]
fn doctor_sessions_dir_that_is_a_file_fails() {
    let sb = sandbox();
    let bogus = sb.home.join("sessions-blocker");
    std::fs::write(&bogus, "x").unwrap();
    sb.write_config(&format!(
        r#"{{"provider":"openai-compat","openai_compat":{{"model":"m"}},"sessions_dir":"{}"}}"#,
        bogus.display()
    ));
    let (code, stdout, _stderr) = doctor(&sb);
    assert_eq!(code, 1, "{stdout}");
    assert!(stdout.contains("not a directory"), "{stdout}");
}

#[test]
fn no_network_outside_doctor_is_a_usage_error() {
    let sb = sandbox();
    let mut c = sb.cmd();
    c.arg("--no-network");
    let (code, _stdout, stderr) = run(c, "");
    assert_eq!(code, 1);
    assert!(stderr.contains("--no-network is only valid"), "{stderr}");
}

#[test]
fn existing_broken_config_error_is_unchanged() {
    let sb = sandbox();
    sb.write_config(r#"{"provider":"bedrock"}"#);
    let (code, stdout, stderr) = run(sb.cmd(), "");
    assert_eq!(code, 1, "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        stderr.contains("unknown provider \"bedrock\""),
        "old error kept: {stderr}"
    );
    assert!(!stderr.contains("no config file found"), "{stderr}");
}

#[test]
fn half_a_price_pair_is_a_startup_error_naming_both_fields() {
    // T24: a profile that looks priced but silently shows no estimate is
    // worse than one that refuses to start, so the pair is validated
    // eagerly like every other profile field.
    let sb = sandbox();
    sb.write_config(
        r#"{"profiles":{"p":{"provider":"openai-compat","model":"m",
            "price_input_per_mtok":3.0}},"profile":"p"}"#,
    );
    let (code, stdout, stderr) = run(sb.cmd(), "");
    assert_eq!(code, 1, "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        stderr.contains("profile \"p\": price_input_per_mtok and price_output_per_mtok must be set together"),
        "{stderr}"
    );
}

#[test]
fn unknown_max_tokens_parameter_is_a_startup_error_naming_both_values() {
    // T25 F7: only the two wire keys the compat universe actually accepts,
    // rejected eagerly like every other profile field rather than sent and
    // refused by the server a turn later.
    let sb = sandbox();
    sb.write_config(
        r#"{"profiles":{"p":{"provider":"openai-compat","model":"m",
            "max_tokens_parameter":"maxTokens"}},"profile":"p"}"#,
    );
    let (code, stdout, stderr) = run(sb.cmd(), "");
    assert_eq!(code, 1, "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        stderr.contains("profile \"p\": unknown max_tokens_parameter \"maxTokens\""),
        "{stderr}"
    );
    assert!(stderr.contains("\"max_tokens\""), "names the default: {stderr}");
    assert!(
        stderr.contains("\"max_completion_tokens\""),
        "names the alternate: {stderr}"
    );
}

#[test]
fn max_tokens_parameter_on_an_anthropic_profile_is_a_startup_error() {
    // The field names an openai-compat wire key. Anthropic's wire uses
    // max_tokens natively, so accepting and ignoring it here would read as
    // a setting that silently does nothing.
    let sb = sandbox();
    sb.write_config(
        r#"{"profiles":{"p":{"provider":"anthropic","model":"claude-sonnet-5",
            "max_tokens_parameter":"max_completion_tokens"}},"profile":"p"}"#,
    );
    let (code, stdout, stderr) = run(sb.cmd(), "");
    assert_eq!(code, 1, "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        stderr.contains("profile \"p\": max_tokens_parameter is openai-compat only"),
        "{stderr}"
    );
}

#[test]
fn absent_max_tokens_parameter_starts_exactly_as_before() {
    // The default is byte-identical behavior: a config written before the
    // field existed must not change in any way.
    //
    // So the config deliberately names no base_url either: startup uses
    // the default 127.0.0.1:8080 and reaches whatever listens there.
    // Measured (test-flakes-p1): about 8 s with a silent listener on
    // :8080, and 3 requests to a server that answers: GET /v1/models,
    // then two tools-drop probe POSTs (llama.cpp-shaped stub) or GET
    // /props and one probe POST (plain-HTTP stub); it passes either way.
    let sb = sandbox();
    sb.write_config(
        r#"{"profiles":{"p":{"provider":"openai-compat","model":"m"}},"profile":"p"}"#,
    );
    let (code, stdout, stderr) = run(sb.cmd(), "/exit\n");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(!stderr.contains("max_tokens_parameter"), "{stderr}");
}

// ------------------------------------------------- T21: bash approval (e2e)
//
// The Ask arm needs a probe-FAIL, forced deterministically via the one-way
// TEMUR_TEST_SANDBOX_UNAVAILABLE seam (set on the CHILD only, so nothing
// in this process is touched), and an interactive terminal, provided by a
// pty from script(1). Placeholder key material only, as everywhere.

/// Config with one keyed anthropic profile whose key file is a placeholder
/// inside the sandbox home; returns the key path.
fn guarded_mock_config(sb: &Sandbox) -> PathBuf {
    let key = sb.home.join("api.key");
    std::fs::write(&key, "placeholder-not-a-real-key\n").unwrap();
    sb.write_config(&format!(
        r#"{{"profiles":{{"a":{{"provider":"anthropic","model":"claude-sonnet-5","api_key_file":"{}"}}}},"profile":"a"}}"#,
        key.display()
    ));
    key
}

fn approval_fixtures() -> String {
    format!("{},{}", fixture("bash_approval.sse"), fixture("text_simple.sse"))
}

/// Run the binary under a pty (script(1)) so stdin/stdout ARE a terminal,
/// with `stdin` relayed in. Returns (exit code of script, pty output).
fn run_pty(sb: &Sandbox, args: &str, stdin: &str, force_probe_fail: bool) -> (i32, String) {
    let mut c = Command::new("script");
    c.args(["-qec", &format!("{BIN} {args}"), "/dev/null"])
        .env("XDG_CONFIG_HOME", &sb.config_home)
        .env("XDG_STATE_HOME", &sb.state_home)
        .env("HOME", &sb.home)
        .env_remove("APP_SECRET_FILE")
        .env_remove("TEMUR_SKILLS_DIR")
        .env_remove("OPENCODE_SKILLS_DIR")
        .current_dir(&sb.home);
    if force_probe_fail {
        c.env("TEMUR_TEST_SANDBOX_UNAVAILABLE", "1");
    } else {
        c.env_remove("TEMUR_TEST_SANDBOX_UNAVAILABLE");
    }
    c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = c.spawn().expect("spawn script(1) pty wrapper");
    let _ = child.stdin.take().unwrap().write_all(stdin.as_bytes());
    let out = child.wait_with_output().unwrap();
    (
        out.status.code().expect("no exit code (signal?)"),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    )
}

#[test]
fn approval_pty_yes_prompts_with_the_exact_command_and_runs_it() {
    let sb = sandbox();
    guarded_mock_config(&sb);
    let (code, out) = run_pty(
        &sb,
        &format!("--plain --mock {}", approval_fixtures()),
        "do it\ny\nexit\n",
        true,
    );
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("bash approval needed"), "{out}");
    assert!(out.contains("echo approval-ran > approval-marker.txt"), "exact command shown: {out}");
    assert!(out.contains("run it? [y/N]"), "{out}");
    assert!(out.contains("✓ bash"), "approved bash succeeds: {out}");
    assert!(out.contains("Hello, world!"), "second round: {out}");
    assert_eq!(
        std::fs::read_to_string(sb.home.join("approval-marker.txt")).unwrap(),
        "approval-ran\n",
        "the approved command must actually run"
    );
}

#[test]
fn approval_pty_no_denies_and_the_session_continues() {
    let sb = sandbox();
    guarded_mock_config(&sb);
    let (code, out) = run_pty(
        &sb,
        &format!("--plain --mock {}", approval_fixtures()),
        "do it\nn\nexit\n",
        true,
    );
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("run it? [y/N]"), "{out}");
    assert!(out.contains("✗ bash"), "denied bash is an error result: {out}");
    assert!(out.contains("Hello, world!"), "the session continues: {out}");
    assert!(
        !sb.home.join("approval-marker.txt").exists(),
        "a denied command must not run: {out}"
    );
}

#[test]
fn approval_piped_noninteractive_still_refuses() {
    // T65 P0: T21's refusal speaks first here and keeps its precedence, so this test is unchanged.
    let sb = sandbox();
    guarded_mock_config(&sb);
    let mut c = sb.cmd();
    c.env("TEMUR_TEST_SANDBOX_UNAVAILABLE", "1")
        .args(["--plain", "--mock", &approval_fixtures()]);
    let (code, stdout, stderr) = run(c, "do it\nexit\n");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(!stdout.contains("[y/N]"), "piped stdin must never prompt: {stdout}");
    assert!(stdout.contains("✗ bash"), "refusal is an error result: {stdout}");
    assert!(stdout.contains("Hello, world!"), "the session continues: {stdout}");
    assert!(
        !sb.home.join("approval-marker.txt").exists(),
        "a refused command must not run"
    );
}

#[test]
fn approval_keyless_pty_asks_the_mutation_question_not_the_sandbox_one() {
    // T21's point here was that a KEYLESS config never asks the key-isolation
    // question. T46 adds a second, independent question, so this now pins the
    // DISTINCTION: the prompt that appears is the mutation one, the composed
    // T21 wording is absent, and answering it runs the command plain.
    let sb = sandbox();
    sb.write_config("{}");
    let (code, out) = run_pty(
        &sb,
        &format!("--plain --mock {}", approval_fixtures()),
        "do it\ny\nexit\n",
        true,
    );
    assert_eq!(code, 0, "{out}");
    assert!(
        !out.contains("NO key isolation"),
        "keyless must never ask the sandbox question: {out}"
    );
    assert!(
        out.contains("bash approval needed:") && out.contains("[y/a/N]"),
        "the mutation question, with its session answer offered: {out}"
    );
    assert!(out.contains("✓ bash"), "{out}");
    assert_eq!(
        std::fs::read_to_string(sb.home.join("approval-marker.txt")).unwrap(),
        "approval-ran\n"
    );
}

#[test]
fn approval_allow_config_restores_pre_t46_silence() {
    // "approve_mutations": "allow" is the documented way back to pre-T46
    // behavior: no prompt of either kind, the command just runs.
    let sb = sandbox();
    sb.write_config(r#"{"approve_mutations": "allow"}"#);
    let (code, out) = run_pty(
        &sb,
        &format!("--plain --mock {}", approval_fixtures()),
        "do it\nexit\n",
        true,
    );
    assert_eq!(code, 0, "{out}");
    assert!(!out.contains("approval needed"), "no prompt at all: {out}");
    assert!(out.contains("✓ bash"), "{out}");
    assert_eq!(
        std::fs::read_to_string(sb.home.join("approval-marker.txt")).unwrap(),
        "approval-ran\n"
    );
}

/// True (after saying so) when this host cannot run the key sandbox, so a
/// test of the keyed, sandboxed route has nothing to exercise.
fn skip_without_sandbox() -> bool {
    if temur::tools::sandbox_available() {
        return false;
    }
    eprintln!("skip: no unprivileged user namespaces in this environment");
    true
}

#[test]
fn approval_working_sandbox_pty_asks_the_mutation_question_only() {
    // A working sandbox answers T21's key-isolation question, not T46's
    // mutation one: the prompt appears, in its mutation form, and the
    // approved command runs sandboxed.
    if skip_without_sandbox() {
        return;
    }
    let sb = sandbox();
    guarded_mock_config(&sb);
    let (code, out) = run_pty(
        &sb,
        &format!("--plain --mock {}", approval_fixtures()),
        "do it\ny\nexit\n",
        false,
    );
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("bash approval needed:") && out.contains("[y/a/N]"),
        "the mutation question, with its session answer offered: {out}"
    );
    assert!(
        !out.contains("NO key isolation") && !out.contains("[y/N]"),
        "a working sandbox never asks the sandbox question: {out}"
    );
    assert!(out.contains("✓ bash"), "{out}");
    assert_eq!(
        std::fs::read_to_string(sb.home.join("approval-marker.txt")).unwrap(),
        "approval-ran\n",
        "sandboxed bash still writes ordinary files"
    );
}

#[test]
fn approval_working_sandbox_pty_no_denies() {
    if skip_without_sandbox() {
        return;
    }
    let sb = sandbox();
    guarded_mock_config(&sb);
    let (code, out) = run_pty(
        &sb,
        &format!("--plain --mock {}", approval_fixtures()),
        "do it\nn\nexit\n",
        false,
    );
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("[y/a/N]"), "{out}");
    assert!(out.contains("✗ bash"), "denied bash is an error result: {out}");
    assert!(out.contains("Hello, world!"), "the session continues: {out}");
    assert!(
        !sb.home.join("approval-marker.txt").exists(),
        "a denied command must not run: {out}"
    );
}

#[test]
fn approval_working_sandbox_pty_session_allow_asks_once() {
    if skip_without_sandbox() {
        return;
    }
    let sb = sandbox();
    guarded_mock_config(&sb);
    let (code, out) = run_pty(
        &sb,
        &format!("--plain --mock {},{}", fixture("bash_approval.sse"), approval_fixtures()),
        "do it\na\nexit\n",
        false,
    );
    assert_eq!(code, 0, "{out}");
    assert_eq!(out.matches("✓ bash").count(), 2, "both calls ran: {out}");
    assert_eq!(
        out.matches("bash approval needed").count(),
        1,
        "the session allow covers the second call: {out}"
    );
    assert!(out.contains("Hello, world!"), "{out}");
}

#[test]
fn oneshot_keyed_sandboxed_bash_without_the_flag_is_refused() {
    // A local server instead of --mock: the refusal's text goes to the
    // model, so the request that carries it is where it can be read.
    if skip_without_sandbox() {
        return;
    }
    let sb = sandbox();
    let key = sb.home.join("api.key");
    std::fs::write(&key, "placeholder-not-a-real-key\n").unwrap();
    let (base, rx) = scripted_server(vec![
        (
            "text/event-stream",
            sse_tool_call(
                "call_bash",
                "bash",
                &serde_json::json!({"command": "echo approval-ran > approval-marker.txt"}),
            ),
        ),
        ("text/event-stream", sse_text("Done.")),
    ]);
    sb.write_config(&format!(
        r#"{{"profiles":{{"k":{{"provider":"openai-compat","base_url":"{base}","model":"local-gguf","context_window":32768,"api_key_file":"{}"}}}},"profile":"k","unattended_nudge":false}}"#,
        key.display()
    ));
    let mut c = sb.cmd();
    c.env_remove("TEMUR_TEST_SANDBOX_UNAVAILABLE")
        .args(["-p", "run the command"]);
    let (code, stdout, stderr) = run(c, "");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(!stdout.contains("approval needed"), "-p never prompts: {stdout}");
    assert!(stderr.contains("✗ bash"), "the call failed: {stderr}");
    assert!(
        !sb.home.join("approval-marker.txt").exists(),
        "a refused command must not run: {stderr}"
    );
    let results: Vec<String> = rx
        .try_iter()
        .filter_map(|req| {
            let at = req.find("\r\n\r\n")?;
            serde_json::from_str::<serde_json::Value>(&req[at + 4..]).ok()
        })
        .flat_map(|body| body["messages"].as_array().cloned().unwrap_or_default())
        .filter(|m| m["role"] == "tool" && m["tool_call_id"] == "call_bash")
        .map(|m| m["content"].as_str().unwrap_or_default().to_string())
        .collect();
    assert_eq!(
        results,
        [temur::tools::mutation_refusal_text("bash")],
        "the T46 refusal, not the sandbox one"
    );
}

#[test]
fn oneshot_keyed_sandboxed_bash_with_the_flag_runs_the_command() {
    if skip_without_sandbox() {
        return;
    }
    let sb = sandbox();
    guarded_mock_config(&sb);
    let mut c = sb.cmd();
    let fixtures = nudged_mock(&approval_fixtures(), "text_verified.sse");
    c.env_remove("TEMUR_TEST_SANDBOX_UNAVAILABLE")
        .args(["--mock", &fixtures, "--allow-mutations", "-p", "run the command"]);
    let (code, stdout, stderr) = run(c, "");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stderr.contains("✓ bash"), "{stderr}");
    assert_eq!(
        std::fs::read_to_string(sb.home.join("approval-marker.txt")).unwrap(),
        "approval-ran\n"
    );
}

#[test]
fn piped_plain_repl_keyed_sandboxed_bash_without_the_flag_is_refused() {
    if skip_without_sandbox() {
        return;
    }
    let sb = sandbox();
    guarded_mock_config(&sb);
    let mut c = sb.cmd();
    let fixtures = nudged_mock(&approval_fixtures(), "text_verified.sse");
    c.env_remove("TEMUR_TEST_SANDBOX_UNAVAILABLE")
        .args(["--plain", "--mock", &fixtures]);
    let (code, stdout, stderr) = run(c, "run the command\nexit\n");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        !stdout.contains("approval needed"),
        "a piped REPL must never prompt: {stdout}"
    );
    assert!(stdout.contains("✗ bash"), "the call failed: {stdout}");
    assert!(stdout.contains("Hello, world!"), "the session continues: {stdout}");
    assert!(
        !sb.home.join("approval-marker.txt").exists(),
        "a refused command must not run: {stdout}"
    );
}

#[test]
fn oneshot_cost_advisory_is_stderr_chrome_never_stdout_prose() {
    // T26: the $26-turn scenario is a one-shot -p run, so the advisory has
    // to reach the operator there. Absurd list rates make the fixture's 45
    // tokens cost $45, which crosses the $5 step.
    let sb = sandbox();
    sb.write_config(
        r#"{"profile":"priced","cost_advisory_step_usd":5,
            "profiles":{"priced":{"provider":"anthropic","model":"claude-sonnet-5",
            "price_input_per_mtok":1000000,"price_output_per_mtok":1000000}}}"#,
    );
    let mut c = sb.cmd();
    c.args(["--mock", &fixture("text_simple.sse"), "-p", "hi"]);
    let (code, stdout, stderr) = run(c, "");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    // Stdout stays exactly the answer: an advisory must never contaminate
    // the prose a script is piping.
    assert_eq!(stdout, "Hello, world!\n", "stdout: {stdout:?}");
    // Stderr carries it as ordinary notice chrome, once, at the highest
    // multiple crossed.
    let advisories: Vec<&str> = stderr
        .lines()
        .filter(|l| l.contains("cost: this session has crossed"))
        .collect();
    assert_eq!(advisories.len(), 1, "stderr: {stderr}");
    assert_eq!(
        advisories[0],
        "  [!] cost: this session has crossed $45.00 (estimate: ~$45.00 at configured list rates); set cost_advisory_step_usd to change the step or 0 to disable"
    );
}

#[test]
fn oneshot_cost_advisory_is_silent_when_the_step_is_zero() {
    // Same run, advisory disabled: byte-identical to a run without prices.
    let sb = sandbox();
    sb.write_config(
        r#"{"profile":"priced","cost_advisory_step_usd":0,
            "profiles":{"priced":{"provider":"anthropic","model":"claude-sonnet-5",
            "price_input_per_mtok":1000000,"price_output_per_mtok":1000000}}}"#,
    );
    let mut c = sb.cmd();
    c.args(["--mock", &fixture("text_simple.sse"), "-p", "hi"]);
    let (code, stdout, stderr) = run(c, "");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert_eq!(stdout, "Hello, world!\n", "stdout: {stdout:?}");
    assert!(!stderr.contains("cost:"), "stderr: {stderr}");
}

#[test]
fn a_bad_cost_advisory_step_is_a_startup_error_naming_the_field() {
    let sb = sandbox();
    sb.write_config(r#"{"cost_advisory_step_usd":-1}"#);
    let mut c = sb.cmd();
    c.args(["--mock", &fixture("text_simple.sse"), "-p", "hi"]);
    let (code, stdout, stderr) = run(c, "");
    assert_eq!(code, 1, "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        stderr.contains("cost_advisory_step_usd must be a finite non-negative number"),
        "stderr: {stderr}"
    );
}

// ------------------------------------------ T41: the auto prompt profile

/// A keyless openai-compat config with a window, and an optional explicit
/// prompt_profile. Startup on such a config needs no credential, so these
/// runs reach the notice and quit on EOF. A window below 20480 on the auto
/// profile still makes startup ask the server for the model's trained
/// size, and that answer changes the notice's wording. So the base_url is
/// one nothing can answer: port 0. No socket can listen on TCP port 0
/// (binding port 0 asks the kernel for any free port), so a connect there
/// is refused at once. Without a base_url the probe went to the default
/// 127.0.0.1:8080, and a server running there failed the notice test.
fn windowed_config(window: u64, prompt_profile: Option<&str>) -> String {
    let pp = prompt_profile
        .map(|p| format!(r#""prompt_profile":"{p}","#))
        .unwrap_or_default();
    format!(
        r#"{{"provider":"openai-compat",{pp}"openai_compat":{{"base_url":"{UNANSWERED_BASE_URL}","model":"m","context_window":{window}}}}}"#
    )
}

/// A base URL nothing can answer; see [`windowed_config`].
const UNANSWERED_BASE_URL: &str = "http://127.0.0.1:0/v1";

const AUTO_COMPACT_LINE: &str =
    "prompt profile: compact (context_window 12288 is below 20480; \
     set prompt_profile to \"full\" to override)";

#[test]
fn a_small_window_prints_the_auto_compact_notice_at_startup() {
    let sb = sandbox();
    sb.write_config(&windowed_config(12288, None));
    let (code, stdout, stderr) = run(sb.cmd(), "");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains(AUTO_COMPACT_LINE), "{stdout}");
}

#[test]
fn a_large_window_auto_selects_full_and_says_nothing() {
    let sb = sandbox();
    sb.write_config(&windowed_config(32768, None));
    let (code, stdout, stderr) = run(sb.cmd(), "");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(!stdout.contains("prompt profile:"), "{stdout}");
}

#[test]
fn an_explicit_full_at_a_small_window_is_never_second_guessed() {
    let sb = sandbox();
    sb.write_config(&windowed_config(12288, Some("full")));
    let (code, stdout, stderr) = run(sb.cmd(), "/status\n");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(!stdout.contains("prompt profile:"), "no notice: {stdout}");
    assert!(stdout.contains("prompt: full"), "{stdout}");
    assert!(!stdout.contains("prompt: full (auto)"), "{stdout}");
}

/// The `/status` word carries the source, so a user can tell what they
/// configured from what the rule picked.
#[test]
fn status_marks_an_auto_chosen_profile_as_auto() {
    let sb = sandbox();
    sb.write_config(&windowed_config(12288, None));
    let (code, stdout, stderr) = run(sb.cmd(), "/status\n");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("prompt: compact (auto)"), "{stdout}");

    let sb = sandbox();
    sb.write_config(&windowed_config(32768, None));
    let (_code, stdout, _stderr) = run(sb.cmd(), "/status\n");
    assert!(stdout.contains("prompt: full (auto)"), "{stdout}");

    let sb = sandbox();
    sb.write_config(&windowed_config(2048, Some("compact")));
    let (_code, stdout, _stderr) = run(sb.cmd(), "/status\n");
    assert!(stdout.contains("prompt: compact"), "{stdout}");
    assert!(!stdout.contains("(auto)"), "explicit is not auto: {stdout}");
}

// ---- T42 P4, widened by T63 P4: the startup context probe ----

/// A canned llama.cpp answering sequential connections in order. Each
/// request head is handed back as it arrives, so a test pins the ORDER of
/// what temur asked, and a missing request fails the test instead of
/// leaving it waiting on `accept`.
fn sequential_server(
    responses: Vec<(&'static str, String)>,
) -> (String, std::sync::mpsc::Receiver<String>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://127.0.0.1:{}/v1", listener.local_addr().unwrap().port());
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for (ctype, body) in responses {
            use std::io::Read;
            let Ok((mut stream, _)) = listener.accept() else { return };
            let mut req = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                let n = stream.read(&mut buf).unwrap_or(0);
                req.extend_from_slice(&buf[..n]);
                if n == 0 || req.windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
            let _ = tx.send(String::from_utf8_lossy(&req).into_owned());
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });
    (base, rx)
}

/// The request heads the server saw, in order, lowercased. Waits a bounded
/// time for each expected one; the process has already exited by the time
/// this runs, so a short bound is enough.
fn heads_seen(rx: &std::sync::mpsc::Receiver<String>, expected: usize) -> Vec<String> {
    let mut heads = Vec::new();
    while heads.len() < expected {
        match rx.recv_timeout(std::time::Duration::from_secs(20)) {
            Ok(h) => heads.push(h.to_ascii_lowercase()),
            Err(_) => break,
        }
    }
    heads
}

fn assert_no_credential_header(head: &str) {
    assert!(
        !head.contains("authorization") && !head.contains("x-api-key"),
        "a startup probe sent a credential header: {head}"
    );
}

/// No window configured, and a listing with no `meta` (an older llama.cpp,
/// or another server): served falls back to `/props` (T63 P4, Ruling
/// T63-7). The probe still happens before the session exists.
#[test]
fn startup_probes_props_for_a_missing_context_window() {
    let sse = std::fs::read_to_string(fixture("text_simple.sse")).unwrap();
    let (base, rx) = sequential_server(vec![
        ("application/json", r#"{"object":"list","data":[{"id":"local-gguf"}]}"#.into()),
        ("application/json", r#"{"default_generation_settings":{"n_ctx":12288}}"#.into()),
        // T69 1d: the session-start tools-drop probe. A render request
        // answered with no prompt means no such endpoint, and a bare
        // completion with no usage block ends the probe there, silently.
        ("application/json", "{}".into()),
        ("application/json", "{}".into()),
        ("text/event-stream", sse),
    ]);
    let sb = sandbox();
    // Keyless openai-compat with NO context_window and the default (auto)
    // prompt profile: exactly the shape that ran blind before T42.
    sb.write_config(&format!(
        r#"{{"provider":"openai-compat","openai_compat":{{"base_url":"{base}","model":"local-gguf"}}}}"#
    ));
    let mut c = sb.cmd();
    c.args(["-p", "hi"]);
    let (code, stdout, stderr) = run(c, "");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stderr.contains("context window 12288 detected from the server (/props)"), "{stderr}");
    // No trained size on this path, so T41's own words are unchanged.
    assert!(stderr.contains("prompt profile: compact (context_window 12288 is below"), "{stderr}");

    let heads = heads_seen(&rx, 5);
    assert_eq!(heads.len(), 5, "listing, /props fallback, tools-drop probe (render, bare), completion: {heads:?}");
    assert!(heads[2].starts_with("post /apply-template "), "{}", heads[2]);
    assert_no_credential_header(&heads[2]);
    assert!(heads[3].starts_with("post /v1/chat/completions "), "{}", heads[3]);
    assert_no_credential_header(&heads[3]);
    assert!(heads[4].starts_with("post /v1/chat/completions "), "{}", heads[4]);
    assert!(heads[0].starts_with("get /v1/models "), "{}", heads[0]);
    assert!(heads[1].starts_with("get /props "), "{}", heads[1]);
    assert_no_credential_header(&heads[0]);
    assert_no_credential_header(&heads[1]);
}

/// No window configured, and a llama.cpp listing whose `meta` carries both
/// sizes: ONE probe request, and the compact notice names the -c flag
/// because the model was trained for more (T63 P4, case 1).
#[test]
fn startup_reads_served_and_trained_from_the_listing_meta() {
    let sse = std::fs::read_to_string(fixture("text_simple.sse")).unwrap();
    let (base, rx) = sequential_server(vec![
        (
            "application/json",
            r#"{"object":"list","data":[{"id":"local-gguf","meta":{"n_ctx":12288,"n_ctx_train":262144}}]}"#.into(),
        ),
        // T69 1d: the session-start tools-drop probe. A render request
        // answered with no prompt means no such endpoint, and a bare
        // completion with no usage block ends the probe there, silently.
        ("application/json", "{}".into()),
        ("application/json", "{}".into()),
        ("text/event-stream", sse),
    ]);
    let sb = sandbox();
    sb.write_config(&format!(
        r#"{{"provider":"openai-compat","openai_compat":{{"base_url":"{base}","model":"local-gguf"}}}}"#
    ));
    let mut c = sb.cmd();
    c.args(["-p", "hi"]);
    let (code, stdout, stderr) = run(c, "");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stderr.contains("context window 12288 detected from the server (/v1/models)"), "{stderr}");
    assert!(
        stderr.contains(
            "prompt profile: compact (the server allocates 12288; this model supports 262144; start the server with -c 20480 or more to select the full profile, or set prompt_profile to \"full\")"
        ),
        "{stderr}"
    );
    let heads = heads_seen(&rx, 4);
    assert_eq!(heads.len(), 4, "one context probe, the tools-drop probe (render, bare), one completion: {heads:?}");
    assert!(heads[3].starts_with("post /v1/chat/completions "), "{}", heads[3]);
    assert!(heads[0].starts_with("get /v1/models "), "{}", heads[0]);
    assert_no_credential_header(&heads[0]);
    assert!(heads[1].starts_with("post /apply-template "), "{}", heads[1]);
    assert!(heads[2].starts_with("post /v1/chat/completions "), "{}", heads[2]);
}

/// A configured window below the auto threshold on the default (auto)
/// profile, `temur init`'s local template: startup probes for the TRAINED
/// size only. The configured window is authoritative, so it is never
/// replaced (no "detected" line), and the notice says to raise it too
/// (T63 P4, Ruling T63-8, case 2).
#[test]
fn a_configured_compact_window_is_never_replaced_but_learns_the_trained_size() {
    let sse = std::fs::read_to_string(fixture("text_simple.sse")).unwrap();
    let (base, rx) = sequential_server(vec![
        (
            "application/json",
            r#"{"object":"list","data":[{"id":"local-gguf","meta":{"n_ctx":12288,"n_ctx_train":262144}}]}"#.into(),
        ),
        // T69 1d: the session-start tools-drop probe. A render request
        // answered with no prompt means no such endpoint, and a bare
        // completion with no usage block ends the probe there, silently.
        ("application/json", "{}".into()),
        ("application/json", "{}".into()),
        ("text/event-stream", sse),
    ]);
    let sb = sandbox();
    sb.write_config(&format!(
        r#"{{"provider":"openai-compat","openai_compat":{{"base_url":"{base}","model":"local-gguf","context_window":8192}}}}"#
    ));
    let mut c = sb.cmd();
    c.args(["-p", "hi"]);
    let (code, stdout, stderr) = run(c, "");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(!stderr.contains("detected from the server"), "the window was replaced: {stderr}");
    assert!(
        stderr.contains(
            "prompt profile: compact (context_window 8192 is below 20480; this model supports 262144; start the server with -c 20480 or more and raise context_window to match to select the full profile, or set prompt_profile to \"full\")"
        ),
        "{stderr}"
    );
    let heads = heads_seen(&rx, 4);
    assert_eq!(heads.len(), 4, "one context probe, the tools-drop probe (render, bare), one completion: {heads:?}");
    assert!(heads[3].starts_with("post /v1/chat/completions "), "{}", heads[3]);
    assert!(heads[0].starts_with("get /v1/models "), "{}", heads[0]);
    assert_no_credential_header(&heads[0]);
    assert!(heads[1].starts_with("post /apply-template "), "{}", heads[1]);
    assert!(heads[2].starts_with("post /v1/chat/completions "), "{}", heads[2]);
}

/// T65 P3 (review finding 8): case 2 already has its window and wants only
/// the trained size, so it asks the listing once and never falls to /props,
/// which can supply nothing it would keep. The listing here carries no meta,
/// which is exactly where the parent made its second request.
#[test]
fn a_configured_window_asks_the_listing_once_and_never_props() {
    let sse = std::fs::read_to_string(fixture("text_simple.sse")).unwrap();
    let (base, rx) = sequential_server(vec![
        ("application/json", r#"{"object":"list","data":[{"id":"local-gguf"}]}"#.into()),
        // T69 1d: the session-start tools-drop probe. A render request
        // answered with no prompt means no such endpoint, and a bare
        // completion with no usage block ends the probe there, silently.
        ("application/json", "{}".into()),
        ("application/json", "{}".into()),
        ("text/event-stream", sse),
    ]);
    let sb = sandbox();
    sb.write_config(&format!(
        r#"{{"provider":"openai-compat","openai_compat":{{"base_url":"{base}","model":"local-gguf","context_window":8192}}}}"#
    ));
    let mut c = sb.cmd();
    c.args(["-p", "hi"]);
    let (code, stdout, stderr) = run(c, "");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(!stderr.contains("detected from the server"), "the window was replaced: {stderr}");
    // No trained size was learned, so the notice takes its trained-less words.
    assert!(stderr.contains("context_window 8192 is below"), "{stderr}");

    let heads = heads_seen(&rx, 4);
    assert_eq!(heads.len(), 4, "one listing, the tools-drop probe (render, bare), one completion, no /props: {heads:?}");
    assert!(heads[3].starts_with("post /v1/chat/completions "), "{}", heads[3]);
    assert!(heads[0].starts_with("get /v1/models "), "{}", heads[0]);
    assert_no_credential_header(&heads[0]);
    assert!(heads[1].starts_with("post /apply-template "), "{}", heads[1]);
    assert!(heads[2].starts_with("post /v1/chat/completions "), "{}", heads[2]);
}

/// An explicit prompt_profile with a configured window is never probed:
/// nothing the context probe could learn would change what is printed
/// (T63-8). The server sees no GET at all: its first request is the T69 1d
/// tools-drop probe, which is a different question, and the completion
/// follows.
#[test]
fn a_configured_context_window_with_an_explicit_profile_is_never_probed() {
    let sse = std::fs::read_to_string(fixture("text_simple.sse")).unwrap();
    let (base, rx) = sequential_server(vec![
        // T69 1d: the tools-drop probe's render request, answered with no
        // prompt (so no such endpoint), and its bare completion, answered
        // with no usage block, which ends that probe silently.
        ("application/json", "{}".into()),
        ("application/json", "{}".into()),
        ("text/event-stream", sse),
    ]);
    let sb = sandbox();
    sb.write_config(&format!(
        r#"{{"provider":"openai-compat","prompt_profile":"compact","openai_compat":{{"base_url":"{base}","model":"local-gguf","context_window":8192}}}}"#
    ));
    let mut c = sb.cmd();
    c.args(["-p", "hi"]);
    let (code, stdout, stderr) = run(c, "");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(!stderr.contains("detected from the server"), "no probe was made: {stderr}");
    let heads = heads_seen(&rx, 3);
    assert_eq!(heads.len(), 3, "the tools-drop probe (render, bare) and the completion: {heads:?}");
    assert!(heads[0].starts_with("post /apply-template "), "{}", heads[0]);
    assert!(heads[1].starts_with("post /v1/chat/completions "), "{}", heads[1]);
    assert!(heads[2].starts_with("post /v1/chat/completions "), "{}", heads[2]);
}

// ------------------------------- T46 P2: one-shot -p refuses mutations
//
// The layering split is the risk these pin. bash asks its own question
// (inside bash.rs, composed with T21's), write and edit are asked about at
// the registry; the -p refusal has to arrive identically down BOTH routes,
// and bash's is the one that could quietly diverge.

#[test]
fn oneshot_bash_without_the_flag_refuses_loud_and_names_the_flag() {
    let sb = sandbox();
    // Keyless: nothing about the key sandbox is in play, so the refusal on
    // display can only be T46's own.
    sb.write_config("{}");
    let mut c = sb.cmd();
    let fixtures = nudged_mock(&approval_fixtures(), "text_verified.sse");
    c.args(["--mock", &fixtures, "-p", "run the command"]);
    let (code, stdout, stderr) = run(c, "");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(!stdout.contains("[y/N]"), "-p never prompts: {stdout}");
    assert!(stderr.contains("✗ bash"), "the call failed: {stderr}");
    assert!(
        !sb.home.join("approval-marker.txt").exists(),
        "a refused command must not run: {stderr}"
    );
    // The wording itself is pinned byte-for-byte in tests/approval.rs
    // against `mutation_refusal_text`. It is asserted THERE and not here
    // because the refusal is a SANDBOX_REFUSAL sibling in surfacing too:
    // the loop renders every tool error as "name: name", so the message
    // naming the flag reaches the MODEL, exactly as SANDBOX_REFUSAL's has
    // since T18. What this test owns is the ROUTE, which is where bash
    // (asked inside bash.rs) could diverge from write (asked at the
    // registry).
}

#[test]
fn oneshot_bash_with_the_flag_runs_the_command() {
    let sb = sandbox();
    sb.write_config("{}");
    let mut c = sb.cmd();
    let fixtures = nudged_mock(&approval_fixtures(), "text_verified.sse");
    c.args([
        "--mock",
        &fixtures,
        "--allow-mutations",
        "-p",
        "run the command",
    ]);
    let (code, stdout, stderr) = run(c, "");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(!stderr.contains("✗ bash"), "no refusal: {stderr}");
    assert_eq!(
        std::fs::read_to_string(sb.home.join("approval-marker.txt")).unwrap(),
        "approval-ran\n",
        "the allowed command runs exactly as it did before T46"
    );
}

#[test]
fn oneshot_bash_with_the_allow_config_runs_the_command_too() {
    // The precedence, stated as a test: either signal permits, and the
    // config one is honored in -p as well as interactively.
    let sb = sandbox();
    sb.write_config(r#"{"approve_mutations": "allow"}"#);
    let mut c = sb.cmd();
    let fixtures = nudged_mock(&approval_fixtures(), "text_verified.sse");
    c.args(["--mock", &fixtures, "-p", "run the command"]);
    let (code, stdout, stderr) = run(c, "");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert_eq!(
        std::fs::read_to_string(sb.home.join("approval-marker.txt")).unwrap(),
        "approval-ran\n"
    );
}

#[test]
fn oneshot_write_without_the_flag_is_refused_at_the_other_site() {
    // The other route. What the model reads must not depend on which side of
    // the layering split the tool sits on, and the read in the same fixture
    // proves read-only work is untouched by the refusal.
    let sb = sandbox();
    sb.write_config("{}");
    let mut c = sb.cmd();
    let fixtures = nudged_mock(
        &format!(
            "{},{}",
            fixture("read_then_write.sse"),
            fixture("text_simple.sse")
        ),
        "text_verified.sse",
    );
    std::fs::write(sb.home.join("existing.txt"), "original").unwrap();
    c.args(["--mock", &fixtures, "-p", "update the file without the flag"]);
    let (code, stdout, stderr) = run(c, "");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stderr.contains("✓ read"), "the read is untouched: {stderr}");
    assert!(stderr.contains("✗ write"), "the write is refused: {stderr}");
    assert_eq!(
        std::fs::read_to_string(sb.home.join("existing.txt")).unwrap(),
        "original",
        "a refused write must not touch the disk"
    );
}

// ------------------------- T65 P0: a piped plain REPL refuses like -p
//
// The same pair of routes as the -p trio above, driven through the PLAIN
// REPL with its three streams piped (`run()`), which is the shape that
// until v0.36.0 could not ask and did not refuse: mutating tools ran as
// if --allow-mutations had been given. `--plain` is belt and braces here,
// since piped stdout already selects the plain REPL; it states which UI
// the test means. The pty tests above are the control on the other side:
// a real terminal still asks.

#[test]
fn piped_plain_repl_bash_without_the_flag_refuses_like_oneshot() {
    let sb = sandbox();
    // Keyless, for the same reason the -p test is: with no key files there
    // is no T21 sandbox question to speak first, so the refusal on display
    // can only be T46's own, reached by T65 P0's route. The wording stays
    // pinned in tests/approval.rs; the ROUTE is what this test owns.
    sb.write_config("{}");
    let mut c = sb.cmd();
    let fixtures = nudged_mock(&approval_fixtures(), "text_verified.sse");
    c.args(["--plain", "--mock", &fixtures]);
    let (code, stdout, stderr) = run(c, "run the command\nexit\n");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        !stdout.contains("[y/N]"),
        "a piped REPL must never prompt: {stdout}"
    );
    assert!(stdout.contains("✗ bash"), "the call failed: {stdout}");
    assert!(
        !sb.home.join("approval-marker.txt").exists(),
        "a refused command must not run: {stdout}"
    );
    assert!(
        stdout.contains("Hello, world!"),
        "the session continues after the refusal: {stdout}"
    );
}

#[test]
fn piped_plain_repl_bash_with_the_flag_runs_the_command() {
    let sb = sandbox();
    sb.write_config("{}");
    let mut c = sb.cmd();
    let fixtures = nudged_mock(&approval_fixtures(), "text_verified.sse");
    c.args(["--plain", "--allow-mutations", "--mock", &fixtures]);
    let (code, stdout, stderr) = run(c, "run the command\nexit\n");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(!stdout.contains("✗ bash"), "no refusal: {stdout}");
    assert_eq!(
        std::fs::read_to_string(sb.home.join("approval-marker.txt")).unwrap(),
        "approval-ran\n",
        "the allowed command runs exactly as it did before T65"
    );
}

#[test]
fn piped_plain_repl_bash_with_the_allow_config_runs_the_command_too() {
    // The precedence again: either signal permits, and the config one is
    // honored down this route as well as in -p and interactively.
    let sb = sandbox();
    sb.write_config(r#"{"approve_mutations": "allow"}"#);
    let mut c = sb.cmd();
    let fixtures = nudged_mock(&approval_fixtures(), "text_verified.sse");
    c.args(["--plain", "--mock", &fixtures]);
    let (code, stdout, stderr) = run(c, "run the command\nexit\n");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert_eq!(
        std::fs::read_to_string(sb.home.join("approval-marker.txt")).unwrap(),
        "approval-ran\n"
    );
}

#[test]
fn piped_plain_repl_write_without_the_flag_is_refused_at_the_other_site() {
    // The registry-sited route, where write and edit are asked about. What
    // the model reads must not depend on which side of the layering split
    // the tool sits on, and the read in the same fixture proves read-only
    // work is untouched by the refusal.
    let sb = sandbox();
    sb.write_config("{}");
    let mut c = sb.cmd();
    let fixtures = nudged_mock(
        &format!(
            "{},{}",
            fixture("read_then_write.sse"),
            fixture("text_simple.sse")
        ),
        "text_verified.sse",
    );
    std::fs::write(sb.home.join("existing.txt"), "original").unwrap();
    c.args(["--plain", "--mock", &fixtures]);
    let (code, stdout, stderr) = run(c, "update the file without the flag\nexit\n");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("✓ read"), "the read is untouched: {stdout}");
    assert!(stdout.contains("✗ write"), "the write is refused: {stdout}");
    assert_eq!(
        std::fs::read_to_string(sb.home.join("existing.txt")).unwrap(),
        "original",
        "a refused write must not touch the disk"
    );
}

#[test]
fn the_allow_mutations_flag_is_rejected_on_a_subcommand() {
    let sb = sandbox();
    let mut c = sb.cmd();
    c.args(["--allow-mutations", "doctor"]);
    let (code, stdout, stderr) = run(c, "");
    assert_eq!(code, 1, "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        stderr.contains("--allow-mutations is only valid for a session"),
        "{stderr}"
    );
}

// ------------------------------------------------------------ T49: --help

/// The one line every help pin anchors on. Short enough to survive wording
/// changes below it, specific enough that no other output produces it.
const HELP_ANCHOR: &str = "Usage: temur [options]";

#[test]
fn help_prints_usage_to_stdout_and_exits_zero() {
    let sb = sandbox();
    sb.write_config("{}");
    let mut c = sb.cmd();
    c.arg("--help");
    let (code, stdout, stderr) = run(c, "");
    assert_eq!(code, 0, "help is a requested output, not an error: {stderr}");
    assert!(stdout.contains(HELP_ANCHOR), "stdout: {stdout}");
    assert!(stderr.is_empty(), "help belongs on stdout alone: {stderr}");
    // The trust story: every flag the parser accepts and every subcommand
    // main dispatches is named here, so the first screen is the whole
    // surface. A flag added without a help line fails this.
    for flag in [
        "-h, --help",
        "-V, --version",
        "-p, --prompt",
        "--continue",
        "--resume",
        "--allow-mutations",
        "--tui",
        "--plain",
        "--force",
        "--add",
        "--no-network",
        "--mock",
        "--capture-sse",
    ] {
        assert!(stdout.contains(flag), "help omits {flag}: {stdout}");
    }
    for cmd in ["init", "doctor", "help", "tls-probe", "tui-probe"] {
        assert!(stdout.contains(cmd), "help omits {cmd}: {stdout}");
    }
    // T50: the page names the OTHER help surface. temur has two, and a
    // reader of the CLI usage would otherwise never learn the in-session
    // command table exists.
    assert!(
        stdout.contains("/help"),
        "the page must point at the in-session /help: {stdout}"
    );
    // Plain text at a width any terminal can show, and no chrome.
    assert!(
        stdout.lines().all(|l| l.len() <= 79),
        "a line exceeds 79 columns: {stdout}"
    );
    assert!(!stdout.contains('\x1b'), "no escape sequences: {stdout:?}");
}

#[test]
fn the_short_h_and_the_help_command_print_the_same_text() {
    let sb = sandbox();
    sb.write_config("{}");
    let long = {
        let mut c = sb.cmd();
        c.arg("--help");
        run(c, "").1
    };
    for form in ["-h", "help"] {
        let mut c = sb.cmd();
        c.arg(form);
        let (code, stdout, stderr) = run(c, "");
        assert_eq!(code, 0, "{form}: {stderr}");
        assert_eq!(stdout, long, "{form} must print the same text");
    }
}

#[test]
fn help_works_with_no_config_file_present() {
    // The case that matters at launch: a machine that has never run temur.
    // Help is answered inside the parser loop, before config load, so the
    // first-run quickstart must not fire and nothing may reach stderr.
    let sb = sandbox();
    assert!(!sb.config_path().exists());
    for form in ["--help", "-h", "help"] {
        let mut c = sb.cmd();
        c.arg(form);
        let (code, stdout, stderr) = run(c, "");
        assert_eq!(code, 0, "{form}: {stderr}");
        assert!(stdout.contains(HELP_ANCHOR), "{form}: {stdout}");
        assert!(!stdout.contains("no config file found"), "{form}: {stdout}");
        assert!(stderr.is_empty(), "{form}: {stderr}");
    }
}

#[test]
fn an_unknown_command_is_still_unknown() {
    // `help` became a known command; nothing else did.
    let sb = sandbox();
    sb.write_config("{}");
    let mut c = sb.cmd();
    c.arg("halp");
    let (code, stdout, stderr) = run(c, "");
    assert_eq!(code, 1, "stdout: {stdout}");
    assert!(stderr.contains("unknown command: halp"), "{stderr}");
    assert!(!stdout.contains(HELP_ANCHOR), "{stdout}");
}

// ------------------------------------------- T55: project instructions

impl Sandbox {
    /// A working directory with a `.git` marker, so the repository-root
    /// lookup has something to find, plus the named project files.
    fn project(&self, files: &[(&str, &str)]) -> PathBuf {
        let root = self.home.join("proj");
        std::fs::create_dir_all(root.join(".git")).unwrap();
        for (rel, body) in files {
            let p = root.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, body).unwrap();
        }
        root
    }
}

#[test]
fn project_instructions_load_and_announce_themselves() {
    let sb = sandbox();
    let root = sb.project(&[("TEMUR.md", "Build with cargo build.")]);
    let mut c = sb.cmd();
    c.current_dir(&root)
        .args(["--mock", &fixture("text_simple.sse"), "-p", "hi"]);
    let (code, stdout, stderr) = run(c, "");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    // One line, on the chrome stream, naming the file and its size.
    assert!(
        stderr.contains("project instructions: TEMUR.md (23 bytes)"),
        "stderr: {stderr}"
    );
    // The answer itself is untouched.
    assert_eq!(stdout, "Hello, world!\n", "stdout: {stdout:?}");
}

#[test]
fn absence_says_nothing_at_all() {
    let sb = sandbox();
    let mut c = sb.cmd();
    c.args(["--mock", &fixture("text_simple.sse"), "-p", "hi"]);
    let (code, stdout, stderr) = run(c, "");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        !stderr.contains("project instructions"),
        "absence must be silent: {stderr}"
    );
    assert!(!stdout.contains("project instructions"), "stdout: {stdout}");
}

#[test]
fn the_flag_refuses_the_file_and_beats_a_config_that_allows_it() {
    let sb = sandbox();
    // Config explicitly ON, so this proves the flag wins rather than
    // merely agreeing with a default.
    sb.write_config(r#"{"provider":"anthropic","project_instructions":true}"#);
    let root = sb.project(&[("TEMUR.md", "Build with cargo build.")]);
    let mut c = sb.cmd();
    c.current_dir(&root).args([
        "--mock",
        &fixture("text_simple.sse"),
        "--no-project-instructions",
        "-p",
        "hi",
    ]);
    let (code, stdout, stderr) = run(c, "");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        !stderr.contains("project instructions:"),
        "the flag must suppress the load: {stderr}"
    );
}

#[test]
fn the_config_key_alone_refuses_the_file() {
    let sb = sandbox();
    sb.write_config(r#"{"provider":"anthropic","project_instructions":false}"#);
    let root = sb.project(&[("TEMUR.md", "Build with cargo build.")]);
    let mut c = sb.cmd();
    c.current_dir(&root)
        .args(["--mock", &fixture("text_simple.sse"), "-p", "hi"]);
    let (code, stdout, stderr) = run(c, "");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        !stderr.contains("project instructions:"),
        "the config key must suppress the load: {stderr}"
    );
}

#[test]
fn the_flag_is_a_session_flag_not_a_subcommand_one() {
    let sb = sandbox();
    let mut c = sb.cmd();
    c.args(["--no-project-instructions", "doctor"]);
    let (code, stdout, stderr) = run(c, "");
    assert_eq!(code, 1, "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        stderr.contains("only valid for a session"),
        "stderr: {stderr}"
    );
}

#[test]
fn both_locations_are_announced_with_their_places() {
    let sb = sandbox();
    let root = sb.project(&[("AGENTS.md", "root rules"), ("sub/TEMUR.md", "cwd rules")]);
    let mut c = sb.cmd();
    c.current_dir(root.join("sub"))
        .args(["--mock", &fixture("text_simple.sse"), "-p", "hi"]);
    let (code, stdout, stderr) = run(c, "");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        stderr.contains("AGENTS.md (root) + TEMUR.md (cwd), 19 bytes"),
        "stderr: {stderr}"
    );
}

#[test]
fn an_over_cap_file_says_truncated_on_the_banner() {
    let sb = sandbox();
    // The cap floors at 4,000 chars, so 5,000 exceeds it at any window.
    let big = "x".repeat(5_000);
    sb.write_config(
        r#"{"provider":"openai-compat","openai_compat":{"model":"m","context_window":4096}}"#,
    );
    let root = sb.project(&[("TEMUR.md", &big)]);
    let mut c = sb.cmd();
    c.current_dir(&root)
        .args(["--mock", &fixture("text_simple.sse"), "-p", "hi"]);
    let (code, stdout, stderr) = run(c, "");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stderr.contains(", truncated"), "stderr: {stderr}");
}

#[test]
fn doctor_lists_what_it_would_load_here() {
    let sb = sandbox();
    sb.write_config(r#"{"provider":"anthropic"}"#);
    let root = sb.project(&[("TEMUR.md", "Build with cargo build.")]);
    let mut c = sb.cmd();
    c.current_dir(&root).args(["doctor", "--no-network"]);
    let (_code, stdout, _stderr) = run(c, "");
    assert!(
        stdout.contains("project instructions: TEMUR.md (23 bytes)"),
        "stdout: {stdout}"
    );
}

#[test]
fn doctor_says_none_out_loud_when_there_is_nothing() {
    let sb = sandbox();
    sb.write_config(r#"{"provider":"anthropic"}"#);
    let mut c = sb.cmd();
    c.args(["doctor", "--no-network"]);
    let (_code, stdout, _stderr) = run(c, "");
    assert!(
        stdout.contains("project instructions: none here"),
        "stdout: {stdout}"
    );
}

#[test]
fn status_repeats_the_line_mid_session() {
    let sb = sandbox();
    let root = sb.project(&[("TEMUR.md", "Build with cargo build.")]);
    let mut c = sb.cmd();
    c.current_dir(&root)
        .args(["--mock", &fixture("text_simple.sse"), "--plain"]);
    let (code, stdout, stderr) = run(c, "/status\n");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    let all = format!("{stdout}{stderr}");
    assert!(
        all.matches("project instructions: TEMUR.md (23 bytes)").count() >= 2,
        "startup line plus /status line expected:\n{all}"
    );
}

// ------------------------------------ T66 P0b: a plain start archives first

/// A canned openai-compat server that answers by METHOD for the life of the
/// test process: every GET is a one-model listing (the startup probe, which
/// may also ask /props; the listing body answers that harmlessly), every
/// POST is the same reply, the `sse` fixture. The session tests below care
/// about the files a run leaves, not about the order of the probe requests.
fn routed_server(sse: &str) -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://127.0.0.1:{}/v1", listener.local_addr().unwrap().port());
    let sse = std::fs::read_to_string(fixture(sse)).unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            use std::io::Read;
            let Ok(mut stream) = stream else { return };
            let mut req = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                let n = stream.read(&mut buf).unwrap_or(0);
                req.extend_from_slice(&buf[..n]);
                if n == 0 || req.windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
            let (ctype, body) = if req.starts_with(b"POST") {
                ("text/event-stream", sse.clone())
            } else {
                ("application/json", r#"{"object":"list","data":[{"id":"local-gguf"}]}"#.to_string())
            };
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });
    base
}

/// A sandbox configured for keyless openai-compat against `routed_server`,
/// with a window set so the run is the plain local shape.
fn session_sandbox() -> Sandbox {
    session_sandbox_serving("openai/text_simple.sse")
}

/// The same, with the server answering every POST with `sse` (T66 P1).
fn session_sandbox_serving(sse: &str) -> Sandbox {
    let base = routed_server(sse);
    let sb = sandbox();
    sb.write_config(&format!(
        r#"{{"provider":"openai-compat","openai_compat":{{"base_url":"{base}","model":"local-gguf","context_window":32768}}}}"#
    ));
    sb
}

impl Sandbox {
    fn sessions_dir(&self) -> PathBuf {
        self.state_home.join("temur").join("sessions")
    }

    /// The directory's DEFAULT session file (the sandbox runs in `home`).
    fn default_session(&self) -> PathBuf {
        self.sessions_dir()
            .join(temur::session_store::session_file_name(&self.home))
    }

    /// Every session file, loaded, keyed by file name, sorted.
    fn sessions(&self) -> Vec<(String, temur::session_store::SessionFile)> {
        let mut v: Vec<_> = std::fs::read_dir(self.sessions_dir())
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|x| x.to_str()) == Some("json"))
            .map(|p| {
                (
                    p.file_name().unwrap().to_string_lossy().into_owned(),
                    temur::session_store::load(&p).unwrap(),
                )
            })
            .collect();
        v.sort_by(|a, b| a.0.cmp(&b.0));
        v
    }

    /// One plain-REPL turn: the prompt on stdin, then EOF.
    fn plain_turn(&self, extra: &[&str], prompt: &str) -> (i32, String, String) {
        let mut c = self.cmd();
        c.arg("--plain").args(extra);
        run(c, &format!("{prompt}\n"))
    }
}

/// The first user prompt a saved history carries.
fn first_prompt(f: &temur::session_store::SessionFile) -> String {
    serde_json::to_string(&f.history[0]).unwrap()
}

/// T66 P0b (g): the second plain start archives the first run's session
/// before its own first turn saves over the default file.
#[test]
fn plain_start_archives_the_previous_default_session() {
    let sb = session_sandbox();
    let (code, out, err) = sb.plain_turn(&[], "first question");
    assert_eq!(code, 0, "stdout: {out}\nstderr: {err}");
    assert_eq!(sb.sessions().len(), 1, "one run, one default file");

    let (code, out, err) = sb.plain_turn(&[], "second question");
    assert_eq!(code, 0, "stdout: {out}\nstderr: {err}");
    assert!(
        out.contains("previous session archived as ") && out.contains("; starting fresh"),
        "the archive notice: {out}"
    );

    let files = sb.sessions();
    assert_eq!(files.len(), 2, "the archive and the default: {:?}", files.iter().map(|f| &f.0).collect::<Vec<_>>());
    let default_name = sb.default_session().file_name().unwrap().to_string_lossy().into_owned();
    let (_, default) = files.iter().find(|f| f.0 == default_name).expect("the default file");
    let (_, archive) = files.iter().find(|f| f.0 != default_name).expect("the archive");
    assert_eq!(default.history.len(), 2, "only the second turn");
    assert!(first_prompt(default).contains("second question"));
    assert_eq!(archive.history.len(), 2, "the first run's turn");
    assert!(first_prompt(archive).contains("first question"));
    let key = archive.name.clone().expect("an archive records its key");
    assert!(
        out.contains(&format!(
            "previous session archived as {key} (/resume {key} brings it back); starting fresh"
        )),
        "the exact notice (Ruling T66-2): {out}"
    );
    assert!(!out.contains("temur --continue"), "no --continue promise: {out}");
}

/// T66 P0b (h), a control: --continue resumes the default file, so there is
/// nothing to archive and one file carries both turns.
#[test]
fn continue_does_not_archive() {
    let sb = session_sandbox();
    let (code, out, err) = sb.plain_turn(&[], "first question");
    assert_eq!(code, 0, "stdout: {out}\nstderr: {err}");
    let (code, out, err) = sb.plain_turn(&["--continue"], "second question");
    assert_eq!(code, 0, "stdout: {out}\nstderr: {err}");
    assert!(!out.contains("archived"), "{out}");
    let files = sb.sessions();
    assert_eq!(files.len(), 1, "no archive");
    assert_eq!(files[0].1.history.len(), 4, "both turns in the one file");
}

/// T66 P0b (i), a control and the documented exception: one-shot -p is
/// scripted, so it overwrites the default file as it always has.
#[test]
fn oneshot_p_does_not_archive() {
    let sb = session_sandbox();
    let (code, out, err) = sb.plain_turn(&[], "first question");
    assert_eq!(code, 0, "stdout: {out}\nstderr: {err}");
    let mut c = sb.cmd();
    c.args(["-p", "second question"]);
    let (code, out, err) = run(c, "");
    assert_eq!(code, 0, "stdout: {out}\nstderr: {err}");
    assert!(!err.contains("archived") && !out.contains("archived"), "{out}\n{err}");
    let files = sb.sessions();
    assert_eq!(files.len(), 1, "no archive");
    assert_eq!(files[0].1.history.len(), 2, "overwritten by the -p turn");
    assert!(first_prompt(&files[0].1).contains("second question"));
}

/// T66 P0b (j): a default file that has bytes but does not load is left
/// byte-for-byte alone, the run says why, and it goes unsaved.
#[test]
fn unreadable_nonempty_default_is_not_overwritten() {
    let sb = session_sandbox();
    let path = sb.default_session();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let junk = b"{\"version\":1, this is not a session file";
    std::fs::write(&path, junk).unwrap();

    let (code, out, err) = sb.plain_turn(&[], "a question");
    assert_eq!(code, 0, "stdout: {out}\nstderr: {err}");
    assert!(
        out.contains("could not archive the previous session: ")
            && out.contains("this run is not saved, so that file is left as it is"),
        "the notice: {out}"
    );
    assert_eq!(std::fs::read(&path).unwrap(), junk, "byte-identical afterwards");
    let names: Vec<String> = std::fs::read_dir(sb.sessions_dir())
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names.len(), 1, "nothing else written: {names:?}");
}

/// T66 P0b (l): after the (j) failure the run is unsaved, and `/status`
/// gives that reason rather than blaming `--mock`.
#[test]
fn status_after_a_failed_archive_names_the_reason() {
    let sb = session_sandbox();
    let path = sb.default_session();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, b"{\"version\":1, this is not a session file").unwrap();

    let mut c = sb.cmd();
    c.arg("--plain");
    let (code, out, err) = run(c, "/status\n");
    assert_eq!(code, 0, "stdout: {out}\nstderr: {err}");
    assert!(
        out.contains(
            "session file: persistence disabled (the previous session file could not be \
             archived; see the startup notice)"
        ),
        "the reason line: {out}"
    );
    assert!(!out.contains("(--mock)"), "{out}");
}

/// T66 P0b (l), the control: under `--mock` `/status` still says `--mock`.
#[test]
fn status_under_mock_still_says_mock() {
    let sb = sandbox();
    let mut c = sb.cmd();
    c.args(["--mock", &fixture("text_simple.sse"), "--plain"]);
    let (code, out, err) = run(c, "/status\n");
    assert_eq!(code, 0, "stdout: {out}\nstderr: {err}");
    assert!(out.contains("session file: persistence disabled (--mock)"), "{out}");
    assert!(!out.contains("could not be archived"), "{out}");
}

// ------------------------------------ T66 P1: reasoning_content on the wire

/// T66 P1 (d): a one-shot answer from a thinking model. stdout is the
/// answer alone; the reasoning reaches neither stream as text (stderr gets
/// the passive "." indicator, as for any thinking delta).
#[test]
fn oneshot_prints_the_answer_and_not_the_reasoning() {
    let sb = sandbox();
    sb.write_config(r#"{"provider":"openai-compat","openai_compat":{"model":"mock-local"}}"#);
    let mut c = sb.cmd();
    c.args(["--mock", &fixture("openai/reasoning_then_text.sse"), "-p", "say hello"]);
    let (code, stdout, stderr) = run(c, "");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert_eq!(stdout, "Hi there, friend!\n", "stdout: {stdout:?}");
    for reasoning in ["The user", "wants a greeting", "Keep it short"] {
        assert!(!stderr.contains(reasoning), "{reasoning} on stderr: {stderr}");
    }
}

/// T66 P1 (e): the saved session keeps the reasoning, as a Thinking block
/// ahead of the answer in the assistant message.
#[test]
fn saved_session_keeps_the_reasoning_as_a_thinking_block() {
    let sb = session_sandbox_serving("openai/reasoning_then_text.sse");
    let (code, out, err) = sb.plain_turn(&[], "say hello");
    assert_eq!(code, 0, "stdout: {out}\nstderr: {err}");
    let files = sb.sessions();
    assert_eq!(files.len(), 1, "one default session file");
    let history = &files[0].1.history;
    let assistant = history
        .iter()
        .find(|m| m.role == temur::provider::Role::Assistant)
        .expect("an assistant message");
    assert_eq!(
        assistant.content,
        vec![
            temur::provider::ContentBlock::Thinking {
                thinking: "The user wants a greeting. Keep it short.".into(),
                signature: None,
            },
            temur::provider::ContentBlock::Text { text: "Hi there, friend!".into() },
        ]
    );
}

// ----------------------------------- T66 P4: the plain REPL says it compacts

/// (f) A piped plain REPL prints the COMPACTING label on its own line before
/// `/compact` makes its provider call, on stdout with the notices, so it
/// comes before the outcome.
#[test]
fn plain_repl_prints_compacting_before_the_compacted_notice() {
    let sb = session_sandbox();
    let mut c = sb.cmd();
    c.arg("--plain");
    let (code, stdout, stderr) = run(c, "hello\n/compact\n");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    let working = stdout
        .find("  compacting\u{2026}\n")
        .unwrap_or_else(|| panic!("no compacting line on stdout:\n{stdout}\nstderr: {stderr}"));
    let done = stdout
        .find("compacted:")
        .unwrap_or_else(|| panic!("no compacted notice on stdout:\n{stdout}\nstderr: {stderr}"));
    assert!(working < done, "compacting comes first:\n{stdout}");
    assert_eq!(stdout.matches("compacting\u{2026}").count(), 1, "{stdout}");
}

// ------------------------------- T66 P5b: a start that runs no turn archives once

impl Sandbox {
    /// A plain start that runs no turn: stdin is empty, so the REPL reads
    /// EOF and quits.
    fn turnless_start(&self) -> (i32, String, String) {
        let mut c = self.cmd();
        c.arg("--plain");
        run(c, "")
    }
}

/// (m) The startup archive empties the file it copied, so a second start
/// that runs no turn finds nothing to archive: one archive, not two.
#[test]
fn two_turnless_starts_leave_one_archive() {
    let sb = session_sandbox();
    let (code, out, err) = sb.plain_turn(&[], "first question");
    assert_eq!(code, 0, "stdout: {out}\nstderr: {err}");

    let (code, out, err) = sb.turnless_start();
    assert_eq!(code, 0, "stdout: {out}\nstderr: {err}");
    assert!(out.contains("previous session archived as "), "the first start archives: {out}");
    let (code, out, err) = sb.turnless_start();
    assert_eq!(code, 0, "stdout: {out}\nstderr: {err}");
    assert!(!out.contains("archived"), "the second finds nothing to archive: {out}");

    let files = sb.sessions();
    let names: Vec<&String> = files.iter().map(|f| &f.0).collect();
    assert_eq!(files.len(), 2, "one archive and the default: {names:?}");
    let default_name = sb.default_session().file_name().unwrap().to_string_lossy().into_owned();
    let (_, default) = files.iter().find(|f| f.0 == default_name).expect("the default file");
    let (_, archive) = files.iter().find(|f| f.0 != default_name).expect("the archive");
    assert!(default.history.is_empty(), "the default was emptied");
    assert_eq!(archive.history.len(), 2, "the archive holds the first run's turn");
    assert!(first_prompt(archive).contains("first question"));
}

/// (n) --continue after a start that ran no turn resumes the emptied
/// default, not the conversation that start archived.
#[test]
fn continue_after_a_turnless_start_is_empty() {
    let sb = session_sandbox();
    let (code, out, err) = sb.plain_turn(&[], "first question");
    assert_eq!(code, 0, "stdout: {out}\nstderr: {err}");
    let (code, out, err) = sb.turnless_start();
    assert_eq!(code, 0, "stdout: {out}\nstderr: {err}");

    let (code, out, err) = sb.plain_turn(&["--continue"], "second question");
    assert_eq!(code, 0, "stdout: {out}\nstderr: {err}");
    let (_, default) = sb
        .sessions()
        .into_iter()
        .find(|f| f.0 == sb.default_session().file_name().unwrap().to_string_lossy())
        .expect("the default file");
    assert_eq!(default.history.len(), 2, "only the second turn: the first was archived");
    assert!(first_prompt(&default).contains("second question"));
}

// ------------------------- T69 1d: the session-start tools-drop warning

/// A canned llama.cpp for the session-start probe, alive for the test
/// process. Every GET is a one-model listing. A POST with `"stream":true`
/// is the chat request and gets the `text_simple` SSE. A POST to
/// `/apply-template` gets a 404, at once: this is a server without that
/// endpoint, so the probe falls back to its completion pair. Any other
/// POST is that pair and gets a usage block, `bare` prompt tokens without
/// a tools array and `with_tools` with one. Each POST is recorded whole,
/// head and body, in arrival order.
fn tools_probe_server(
    bare: u64,
    with_tools: u64,
) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
    tools_probe_server_delayed(bare, with_tools, 0)
}

/// [`tools_probe_server`] answering each probe COMPLETION `delay_ms` late, so
/// a test can have the probe outlast the 2 s an interactive start waits,
/// or the 5 s deadline of the probe as a whole.
fn tools_probe_server_delayed(
    bare: u64,
    with_tools: u64,
    delay_ms: u64,
) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
    let (base, posts, _) = tools_probe_server_timed(bare, with_tools, delay_ms);
    (base, posts)
}

/// When each POST arrived, in the order of the posts list beside it.
type Arrivals = std::sync::Arc<std::sync::Mutex<Vec<std::time::Instant>>>;

/// [`tools_probe_server_delayed`] that also records when each POST was
/// read in full, before any delay: entry `i` is the arrival of post `i`.
/// The times are the server's, so a test can time the requests without
/// counting the process start-up its own clock would include.
fn tools_probe_server_timed(
    bare: u64,
    with_tools: u64,
    delay_ms: u64,
) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>, Arrivals) {
    tools_probe_server_rendering(None, bare, with_tools, delay_ms)
}

/// [`tools_probe_server_timed`] that can have the `/apply-template`
/// endpoint: `render` is the prompt it answers without a tools array and
/// the one with, and `None` is the 404.
fn tools_probe_server_rendering(
    render: Option<(&'static str, &'static str)>,
    bare: u64,
    with_tools: u64,
    delay_ms: u64,
) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>, Arrivals) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://127.0.0.1:{}/v1", listener.local_addr().unwrap().port());
    let sse = std::fs::read_to_string(fixture("openai/text_simple.sse")).unwrap();
    let posts = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let arrivals: Arrivals = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = std::sync::Arc::clone(&posts);
    let times = std::sync::Arc::clone(&arrivals);
    std::thread::spawn(move || {
        // One thread per connection: a probe request held back by
        // `delay_ms` must not keep the chat request from being accepted.
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let (sse, seen, times) =
                (sse.clone(), std::sync::Arc::clone(&seen), std::sync::Arc::clone(&times));
            std::thread::spawn(move || {
            use std::io::Read;
            let mut req = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                match stream.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        req.extend_from_slice(&buf[..n]);
                        let Some(h) = req.windows(4).position(|w| w == b"\r\n\r\n") else {
                            continue;
                        };
                        let head = String::from_utf8_lossy(&req[..h]).to_ascii_lowercase();
                        let len: usize = head
                            .split("content-length:")
                            .nth(1)
                            .and_then(|s| s.split(['\r', '\n']).next())
                            .and_then(|s| s.trim().parse().ok())
                            .unwrap_or(0);
                        if req.len() >= h + 4 + len {
                            break;
                        }
                    }
                }
            }
            let text = String::from_utf8_lossy(&req).into_owned();
            let mut status = "200 OK";
            let (ctype, body) = if text.starts_with("POST") {
                {
                    // One lock for both lists, so entry i of each is one POST.
                    let mut seen = seen.lock().unwrap();
                    times.lock().unwrap().push(std::time::Instant::now());
                    seen.push(text.clone());
                }
                if text.contains("\"stream\":true") {
                    ("text/event-stream", sse.clone())
                } else if text.starts_with("POST /apply-template ") {
                    match render {
                        Some((bare, with_tools)) => {
                            let p = if text.contains("\"tools\"") { with_tools } else { bare };
                            ("application/json", serde_json::json!({ "prompt": p }).to_string())
                        }
                        None => {
                            status = "404 Not Found";
                            ("application/json", r#"{"error":{"code":404}}"#.to_string())
                        }
                    }
                } else {
                    std::thread::sleep(std::time::Duration::from_millis(delay_ms));
                    let n = if text.contains("\"tools\"") { with_tools } else { bare };
                    ("application/json", format!(r#"{{"usage":{{"prompt_tokens":{n}}}}}"#))
                }
            } else {
                ("application/json", r#"{"object":"list","data":[{"id":"local-gguf"}]}"#.to_string())
            };
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
            });
        }
    });
    (base, posts, arrivals)
}

fn keyless_local_config(base: &str) -> String {
    format!(
        r#"{{"provider":"openai-compat","openai_compat":{{"base_url":"{base}","model":"local-gguf","context_window":32768}}}}"#
    )
}

fn tools_drop_line(base: &str) -> String {
    format!(
        "  [!] the server at {base} appears to drop tool definitions for \"local-gguf\" (prompt_tokens 10 with and without a tool definition): the chat template has no tool support, so the model cannot call tools in this session; `temur doctor` has the full report"
    )
}

/// The line for a server that renders the same prompt either way.
fn tools_drop_render_line(base: &str) -> String {
    format!(
        "  [!] the server at {base} appears to drop tool definitions for \"local-gguf\" (it renders the same prompt with and without a tool definition): the chat template has no tool support, so the model cannot call tools in this session; `temur doctor` has the full report"
    )
}

/// Whether a recorded POST is the probe's render request.
fn is_render(post: &str) -> bool {
    post.starts_with("POST /apply-template ")
}

/// The body of a recorded POST.
fn post_body(post: &str) -> &str {
    post.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("")
}

/// A server that can render the prompt is asked for nothing else before
/// the chat request: no probe completion, so no server slot. Identical
/// prompts draw the line, once, though the completion counts would not.
/// The two requests carry the one fixed tool and no credential.
#[test]
fn one_shot_warns_when_the_rendered_prompts_match() {
    let (base, posts, _) =
        tools_probe_server_rendering(Some(("user: hi", "user: hi")), 10, 31, 0);
    let sb = sandbox();
    sb.write_config(&keyless_local_config(&base));
    let mut c = sb.cmd();
    c.args(["-p", "hi"]);
    let (code, stdout, stderr) = run(c, "");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    let line = tools_drop_render_line(&base);
    assert_eq!(stderr.matches(&line).count(), 1, "said once on stderr: {stderr}");
    assert!(!stdout.contains("drop tool definitions"), "stdout is the answer only: {stdout}");

    let posts = posts.lock().unwrap();
    assert_eq!(posts.len(), 3, "bare render, render with the tool, the chat request");
    assert!(is_render(&posts[0]) && !posts[0].contains("\"tools\""), "{}", posts[0]);
    assert!(is_render(&posts[1]), "{}", posts[1]);
    let sent: serde_json::Value = serde_json::from_str(post_body(&posts[1])).unwrap();
    let sent = sent["tools"].as_array().expect("a tools array");
    assert_eq!(sent.len(), 1, "{}", posts[1]);
    assert_eq!(sent[0]["function"]["name"], "echo_text", "{}", posts[1]);
    assert!(posts[2].contains("\"stream\":true"), "the chat request comes last: {}", posts[2]);
    for p in posts.iter() {
        assert_no_credential_header(&p.to_ascii_lowercase());
    }

    let files = sb.sessions();
    assert_eq!(files.len(), 1);
    let errors = &files[0].1.errors;
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(format!("  [!] {}", errors[0].message), line);
}

/// Different rendered prompts: nothing is said and no completion is sent,
/// though the completion counts would warn.
#[test]
fn session_start_is_silent_when_the_rendered_prompts_differ() {
    let (base, posts, _) =
        tools_probe_server_rendering(Some(("user: hi", "tools: echo_text user: hi")), 10, 10, 0);
    let sb = sandbox();
    sb.write_config(&keyless_local_config(&base));
    let (code, out, err) = sb.plain_turn(&[], "hi");
    assert_eq!(code, 0, "stdout: {out}\nstderr: {err}");
    assert!(!out.contains("tool definitions") && !err.contains("tool definitions"), "{out}{err}");
    let posts = posts.lock().unwrap();
    assert_eq!(posts.len(), 3, "the two renders, then the chat request");
    assert!(is_render(&posts[0]) && is_render(&posts[1]));
    assert!(posts[2].contains("\"stream\":true"), "{}", posts[2]);
}

/// One-shot on a server without `/apply-template`: the warning is on
/// stderr before the answer, the probe's requests go out first and carry
/// no credential, and the line is in the session file's errors list.
#[test]
fn one_shot_warns_on_stderr_when_the_server_drops_the_tools() {
    let (base, posts) = tools_probe_server(10, 10);
    let sb = sandbox();
    sb.write_config(&keyless_local_config(&base));
    let mut c = sb.cmd();
    c.args(["-p", "hi"]);
    let (code, stdout, stderr) = run(c, "");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    let line = tools_drop_line(&base);
    assert_eq!(stderr.matches(&line).count(), 1, "said once on stderr: {stderr}");
    assert!(!stdout.contains("drop tool definitions"), "stdout is the answer only: {stdout}");

    let posts = posts.lock().unwrap();
    assert_eq!(posts.len(), 4, "render (404), bare probe, probe with tools, the chat request");
    assert!(is_render(&posts[0]), "{}", posts[0]);
    assert!(!posts[1].contains("\"stream\":true") && !posts[1].contains("\"tools\""), "{}", posts[1]);
    assert!(!posts[2].contains("\"stream\":true") && posts[2].contains("\"tools\""), "{}", posts[2]);
    assert!(posts[3].contains("\"stream\":true"), "the chat request comes last: {}", posts[3]);
    // v0.41.0: the probe's tools are ONE fixed definition, not the
    // session's list; the chat request still carries the whole list.
    let probe_tools: serde_json::Value = serde_json::from_str(post_body(&posts[2])).unwrap();
    let probe_tools = probe_tools["tools"].as_array().expect("a tools array");
    assert_eq!(probe_tools.len(), 1, "{}", posts[2]);
    assert_eq!(probe_tools[0]["function"]["name"], "echo_text", "{}", posts[2]);
    assert_eq!(post_body(&posts[2]).matches("\"name\":").count(), 1, "{}", posts[2]);
    assert!(posts[3].contains("\"name\":\"bash\""), "the turn sends temur's tools: {}", posts[3]);
    for p in posts.iter() {
        assert_no_credential_header(&p.to_ascii_lowercase());
    }

    let files = sb.sessions();
    assert_eq!(files.len(), 1);
    let errors = &files[0].1.errors;
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(format!("  [!] {}", errors[0].message), line);
    assert_eq!(errors[0].history_len, 0, "recorded before the first turn");
    assert_eq!(errors[0].model, "local-gguf");
}

/// The plain REPL shows the same line on stdout, with its notices.
#[test]
fn plain_repl_warns_when_the_server_drops_the_tools() {
    let (base, posts) = tools_probe_server(10, 10);
    let sb = sandbox();
    sb.write_config(&keyless_local_config(&base));
    let (code, out, err) = sb.plain_turn(&[], "hi");
    assert_eq!(code, 0, "stdout: {out}\nstderr: {err}");
    assert_eq!(out.matches(&tools_drop_line(&base)).count(), 1, "{out}");
    let posts = posts.lock().unwrap();
    assert_eq!(posts.len(), 4, "render (404), the probe pair, then the chat request");
    assert!(posts[3].contains("\"stream\":true"), "{}", posts[3]);
}

/// Differing counts: the probe ran and the session says nothing about it.
#[test]
fn session_start_is_silent_when_the_server_renders_the_tools() {
    let (base, posts) = tools_probe_server(10, 31);
    let sb = sandbox();
    sb.write_config(&keyless_local_config(&base));
    let mut c = sb.cmd();
    c.args(["-p", "hi"]);
    let (code, stdout, stderr) = run(c, "");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    let (code, out, err) = sb.plain_turn(&[], "hi");
    assert_eq!(code, 0, "stdout: {out}\nstderr: {err}");
    for text in [&stdout, &stderr, &out, &err] {
        assert!(!text.contains("tool definitions"), "{text}");
        assert!(!text.contains("temur doctor"), "{text}");
    }
    assert_eq!(posts.lock().unwrap().len(), 8, "two runs, each a render (404), the probe pair and one chat request");
    for (_, f) in sb.sessions() {
        assert!(f.errors.is_empty(), "{:?}", f.errors);
    }
}

/// Nothing listening: the probe says nothing and holds nothing up, and
/// the chat request reports its own error in the words it had before.
#[test]
fn session_start_probe_is_silent_on_a_dead_endpoint() {
    let base = refused_base_url();
    let sb = sandbox();
    sb.write_config(&keyless_local_config(&base));
    let mut c = sb.cmd();
    c.args(["-p", "hi"]);
    let started = std::time::Instant::now();
    let (code, stdout, stderr) = run(c, "");
    assert_ne!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(!stderr.contains("tool definitions"), "{stderr}");
    assert!(stderr.contains("provider error: network: nothing is listening at "), "{stderr}");
    // The chat request's own retries (2s + 4s of backoff) are the wait.
    assert!(started.elapsed() < std::time::Duration::from_secs(30), "{:?}", started.elapsed());
}

/// A selection with a key file is never probed: one POST, the chat
/// request, and it is the one carrying the credential.
#[test]
fn session_start_probe_is_never_sent_with_a_key() {
    let (base, posts) = tools_probe_server(10, 10);
    let sb = sandbox();
    let key = write_key(&sb, "probe-test.key", "not-a-real-key\n", 0o600);
    sb.write_config(&format!(
        r#"{{"provider":"openai-compat","openai_compat":{{"base_url":"{base}","model":"local-gguf","context_window":32768,"api_key_file":"{}"}}}}"#,
        key.display()
    ));
    let mut c = sb.cmd();
    c.args(["-p", "hi"]);
    let (code, stdout, stderr) = run(c, "");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(!stderr.contains("tool definitions"), "{stderr}");
    let posts = posts.lock().unwrap();
    assert_eq!(posts.len(), 1, "the chat request and nothing else: {posts:?}");
    assert!(posts[0].contains("\"stream\":true"), "{}", posts[0]);
    assert!(posts[0].to_ascii_lowercase().contains("authorization: bearer "), "{}", posts[0]);
}

/// The chat request body is the same bytes whether the probe ran before
/// it or not. The same sandbox runs twice against one server: keyless
/// (probed), then with a key file (not probed). The key rides in a
/// header, so the two bodies must be equal.
#[test]
fn chat_request_body_is_identical_with_and_without_the_probe() {
    let (base, posts) = tools_probe_server(10, 10);
    let sb = sandbox();
    sb.write_config(&keyless_local_config(&base));
    let mut c = sb.cmd();
    c.args(["-p", "hi"]).env("TEMUR_TODAY", "2026-11-17");
    let (code, stdout, stderr) = run(c, "");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");

    let key = write_key(&sb, "probe-test.key", "not-a-real-key\n", 0o600);
    sb.write_config(&format!(
        r#"{{"provider":"openai-compat","openai_compat":{{"base_url":"{base}","model":"local-gguf","context_window":32768,"api_key_file":"{}"}}}}"#,
        key.display()
    ));
    let mut c = sb.cmd();
    c.args(["-p", "hi"]).env("TEMUR_TODAY", "2026-11-17");
    let (code, stdout, stderr) = run(c, "");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");

    let posts = posts.lock().unwrap();
    let chats: Vec<&String> = posts.iter().filter(|p| p.contains("\"stream\":true")).collect();
    assert_eq!(posts.len(), 5, "render (404) + probe pair + chat, then chat alone");
    assert_eq!(chats.len(), 2);
    assert!(!post_body(chats[0]).is_empty());
    assert_eq!(post_body(chats[0]), post_body(chats[1]));
}

/// A `/model` switch is a new selection and is probed again: a session
/// that starts on a server rendering the tools and switches to one that
/// drops them is told so, about the second server, before the next turn.
#[test]
fn a_model_switch_probes_the_new_selection() {
    let (good, good_posts) = tools_probe_server(10, 31);
    let (bad, bad_posts) = tools_probe_server(10, 10);
    let sb = sandbox();
    sb.write_config(&format!(
        r#"{{"profile":"good","profiles":{{
            "good":{{"provider":"openai-compat","base_url":"{good}","model":"local-gguf","context_window":32768}},
            "bad":{{"provider":"openai-compat","base_url":"{bad}","model":"local-gguf","context_window":32768}}}}}}"#
    ));
    let mut c = sb.cmd();
    c.arg("--plain");
    let (code, out, err) = run(c, "/model bad\nhi\n");
    assert_eq!(code, 0, "stdout: {out}\nstderr: {err}");
    assert_eq!(out.matches(&tools_drop_line(&bad)).count(), 1, "{out}");
    assert!(!out.contains(&format!("the server at {good} appears")), "{out}");
    let switched = out.find("switched to bad").expect("the switch line");
    let warned = out.find(&tools_drop_line(&bad)).unwrap();
    assert!(switched < warned, "the warning follows the switch: {out}");
    assert_eq!(good_posts.lock().unwrap().len(), 3, "the start's render (404) and probe pair, no chat");
    let bad_posts = bad_posts.lock().unwrap();
    assert_eq!(bad_posts.len(), 4, "the switch's render (404) and probe pair, then the chat request");
    assert!(bad_posts[3].contains("\"stream\":true"), "{}", bad_posts[3]);
}

/// A `--mock` run replays fixtures and must send nothing, the probe
/// included, even with a keyless openai-compat config pointing at a
/// server that would answer.
#[test]
fn mock_run_sends_no_probe() {
    let (base, posts) = tools_probe_server(10, 10);
    let sb = sandbox();
    sb.write_config(&keyless_local_config(&base));
    let mut c = sb.cmd();
    c.args(["--mock", &fixture("openai/text_simple.sse"), "-p", "hi"]);
    let (code, stdout, stderr) = run(c, "");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(!stderr.contains("tool definitions"), "{stderr}");
    assert!(posts.lock().unwrap().is_empty(), "a replay run reached the network");
}

/// A probe slower than the 2 s an interactive start waits is collected
/// before the first turn's chat request: each answer takes 1.25 s here,
/// so the pair lands at 2.5 s, after the start's wait has run out and
/// inside the probe's 5 s deadline.
#[test]
fn a_slow_probe_is_collected_before_the_first_turn() {
    let (base, posts) = tools_probe_server_delayed(10, 10, 1250);
    let sb = sandbox();
    sb.write_config(&keyless_local_config(&base));
    let (code, out, err) = sb.plain_turn(&[], "hi");
    assert_eq!(code, 0, "stdout: {out}\nstderr: {err}");
    assert_eq!(out.matches(&tools_drop_line(&base)).count(), 1, "{out}");
    let posts = posts.lock().unwrap();
    assert_eq!(posts.len(), 4, "{posts:?}");
    assert!(posts[2].contains("\"tools\""), "{}", posts[2]);
    assert!(posts[3].contains("\"stream\":true"), "the chat request waited: {}", posts[3]);
}

/// `/compact` sends a chat request of its own (the summary), so a probe
/// still running is collected before it too. A first run leaves a
/// session; the second resumes it against a slow probe and compacts
/// before any turn.
#[test]
fn a_slow_probe_is_collected_before_a_compact_command() {
    // The session is built against a server that renders the tools and
    // answers at once; only the run under test meets the slow probe.
    let (quick, _) = tools_probe_server(10, 31);
    let sb = sandbox();
    sb.write_config(&keyless_local_config(&quick));
    for q in ["first question", "second question", "third question"] {
        let (code, out, err) = sb.plain_turn(&["--continue"][..usize::from(q != "first question")], q);
        assert_eq!(code, 0, "stdout: {out}\nstderr: {err}");
    }
    let (base, posts) = tools_probe_server_delayed(10, 10, 1250);
    sb.write_config(&keyless_local_config(&base));
    let mut c = sb.cmd();
    c.args(["--plain", "--continue"]);
    let (code, out, err) = run(c, "/compact\n");
    assert_eq!(code, 0, "stdout: {out}\nstderr: {err}");
    let posts = posts.lock().unwrap();
    let new = &posts[..];
    assert_eq!(new.len(), 4, "render (404), the probe pair, then the summary request: {out}");
    assert!(!new[..3].iter().any(|p| p.contains("\"stream\":true")));
    assert!(new[3].contains("\"stream\":true"), "{}", new[3]);
    let warned = out.find(&tools_drop_line(&base)).expect("the warning");
    let compacting = out.find(temur::commands::COMPACTING).expect("the compacting line");
    assert!(warned < compacting, "the warning comes first: {out}");
}

/// Three turns against a quick server that renders the tools, leaving a
/// default session with enough history for a fold. Returns the sandbox.
fn sandbox_with_a_three_turn_session() -> Sandbox {
    let (quick, _) = tools_probe_server(10, 31);
    let sb = sandbox();
    sb.write_config(&keyless_local_config(&quick));
    for q in ["first question", "second question", "third question"] {
        let (code, out, err) = sb.plain_turn(&["--continue"][..usize::from(q != "first question")], q);
        assert_eq!(code, 0, "stdout: {out}\nstderr: {err}");
    }
    sb
}

/// Rewrite a session file so its restored context estimate crosses the
/// threshold of the 32768 window the test configs use.
fn mark_session_as_nearly_full(path: &std::path::Path) {
    let mut v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    v["last_context_used"] = serde_json::json!(30000);
    std::fs::write(path, serde_json::to_string(&v).unwrap()).unwrap();
}

/// A resumed one-shot whose restored estimate crosses the threshold
/// compacts at the resume seam, which sends a summary request before the
/// turn. A probe still running is collected before that request.
#[test]
fn a_slow_probe_is_collected_before_the_resume_seam_compacts() {
    let sb = sandbox_with_a_three_turn_session();
    mark_session_as_nearly_full(&sb.default_session());
    let (base, posts) = tools_probe_server_delayed(10, 10, 1250);
    sb.write_config(&keyless_local_config(&base));
    let mut c = sb.cmd();
    c.args(["--continue", "-p", "fourth question"]);
    let (code, stdout, stderr) = run(c, "");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    let warned = stderr.find(&tools_drop_line(&base)).expect("the warning");
    let compacting = stderr.find("compacting automatically").expect("the seam compacted");
    assert!(warned < compacting, "the warning comes first: {stderr}");
    let posts = posts.lock().unwrap();
    assert!(posts.len() >= 5, "render (404), probe pair, summary, turn: {}", posts.len());
    assert!(!posts[..3].iter().any(|p| p.contains("\"stream\":true")));
    assert!(posts[3].contains("\"stream\":true"), "{}", posts[3]);
}

/// The same seam runs inside a session on `/resume`. With auto-compaction
/// on in the config, a probe still running is collected before it.
#[test]
fn a_slow_probe_is_collected_before_a_resume_command_compacts() {
    let sb = sandbox_with_a_three_turn_session();
    // A start that runs no turn archives the session under a key.
    let (code, out, err) = sb.turnless_start();
    assert_eq!(code, 0, "stdout: {out}\nstderr: {err}");
    let default_name = sb.default_session().file_name().unwrap().to_string_lossy().into_owned();
    let (file, archive) = sb
        .sessions()
        .into_iter()
        .find(|f| f.0 != default_name)
        .expect("the archive");
    let key = archive.name.expect("an archive records its key");
    mark_session_as_nearly_full(&sb.sessions_dir().join(file));

    let (base, posts) = tools_probe_server_delayed(10, 10, 1250);
    sb.write_config(&format!(
        r#"{{"provider":"openai-compat","auto_compact":true,"openai_compat":{{"base_url":"{base}","model":"local-gguf","context_window":32768}}}}"#
    ));
    let mut c = sb.cmd();
    c.arg("--plain");
    let (code, out, err) = run(c, &format!("/resume {key}\n"));
    assert_eq!(code, 0, "stdout: {out}\nstderr: {err}");
    let warned = out.find(&tools_drop_line(&base)).expect("the warning");
    let compacting = out.find("compacting automatically").expect("the seam compacted");
    assert!(warned < compacting, "the warning comes first: {out}");
    let posts = posts.lock().unwrap();
    assert_eq!(posts.len(), 4, "render (404), the probe pair, then the summary request: {out}");
    assert!(posts[3].contains("\"stream\":true"), "{}", posts[3]);
}

/// A probe that would answer after its 5 s deadline is dropped: nothing
/// is shown, and the chat request leaves at the deadline, not when the
/// server finally answers. Each probe answer takes 3 s here, so the bare
/// one lands at 3 s and the one with the tools would land at 6 s. With a
/// bound per request in place of one deadline it would land, and warn.
///
/// The chat request is timed by the server, from the arrival of the
/// probe's first request, the render the server answers with a 404 at
/// once, to its own, so the process start-up before the probe is not counted
/// (test-flakes-p1: CI 50661909382 attempt 1 measured 11.77 s around the
/// whole run, on a runner whose in-process lib suite ran 3 to 5 times
/// slower than usual in the same job).
#[test]
fn a_probe_past_its_deadline_is_dropped_and_the_turn_goes_on() {
    let (base, posts, arrivals) = tools_probe_server_timed(10, 10, 3000);
    let sb = sandbox();
    sb.write_config(&keyless_local_config(&base));
    let mut c = sb.cmd();
    c.args(["-p", "hi"]);
    let started = std::time::Instant::now();
    let (code, stdout, stderr) = run(c, "");
    let elapsed = started.elapsed();
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(!stderr.contains("tool definitions"), "{stderr}");
    assert!(stdout.contains("Hello"), "the turn ran: {stdout}");
    // A hang guard only; the timing that matters is the server's, below.
    assert!(elapsed < std::time::Duration::from_secs(30), "{elapsed:?}");
    let posts = posts.lock().unwrap();
    assert_eq!(posts.len(), 4, "render, bare probe, probe with tools, chat: {}", posts.len());
    // 5 s of deadline from just before the render request left, up to a
    // quarter second of hand-over. A bound per request would send the
    // chat request at 6 s, when the probe with the tools answers.
    let arrivals = arrivals.lock().unwrap();
    let chat_after = arrivals[3].duration_since(arrivals[0]);
    assert!(chat_after >= std::time::Duration::from_millis(4900), "{chat_after:?}");
    assert!(chat_after < std::time::Duration::from_millis(5900), "{chat_after:?}");
    assert!(is_render(&posts[0]), "{}", posts[0]);
    assert!(!posts[1].contains("\"stream\":true") && !posts[1].contains("\"tools\""));
    assert!(!posts[2].contains("\"stream\":true") && posts[2].contains("\"tools\""));
    assert!(posts[3].contains("\"stream\":true"), "{}", posts[3]);
    for (_, f) in sb.sessions() {
        assert!(f.errors.is_empty(), "nothing recorded: {:?}", f.errors);
    }
}

// ------------------- redirect-wipe-p1: B22 and t13 A4 through the binary

/// A one-page PDF of `lines` (Helvetica, one Tj per line), padded with
/// spaces inside its content stream to exactly `size` bytes, so a replay
/// can use a document the size of the eval's fixture without committing
/// the eval's bytes. Offsets in the xref are computed, so the read tool's
/// parser opens it as it opens a real one.
fn sized_pdf(lines: &[&str], size: u64) -> Vec<u8> {
    let mut text = String::from("BT\n/F1 12 Tf\n72 720 Td\n");
    for l in lines {
        let esc = l.replace('\\', "\\\\").replace('(', "\\(").replace(')', "\\)");
        text.push_str(&format!("({esc}) Tj\n0 -16 Td\n"));
    }
    text.push_str("ET\n");
    let build = |pad: usize| -> Vec<u8> {
        let stream = format!("{text}{}\n", " ".repeat(pad));
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>".to_string(),
            format!("<< /Length {} >>\nstream\n{stream}endstream", stream.len()),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string(),
        ];
        let mut out = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        for (i, body) in objects.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", i + 1).as_bytes());
        }
        let xref = out.len();
        out.extend_from_slice(b"xref\n0 6\n0000000000 65535 f \n");
        for o in offsets {
            out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(format!("trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes());
        out
    };
    // The Length's digit count moves with the pad, so settle it in a loop.
    let mut pad = 0i64;
    for _ in 0..8 {
        let len = build(pad as usize).len() as i64;
        if len == size as i64 {
            return build(pad as usize);
        }
        pad += size as i64 - len;
        assert!(pad >= 0, "the text alone is over {size} bytes");
    }
    panic!("no padding gives exactly {size} bytes");
}

/// An OpenAI chat stream that makes one tool call.
fn sse_tool_call(id: &str, name: &str, args: &serde_json::Value) -> String {
    let chunk = |delta: serde_json::Value, finish: serde_json::Value| {
        format!(
            "data: {}\n\n",
            serde_json::json!({"id":"chatcmpl-replay","object":"chat.completion.chunk","created":1,"model":"local-gguf",
                "choices":[{"index":0,"delta":delta,"finish_reason":finish}]})
        )
    };
    let mut s = chunk(serde_json::json!({"role":"assistant","content":""}), serde_json::Value::Null);
    s.push_str(&chunk(
        serde_json::json!({"tool_calls":[{"index":0,"id":id,"type":"function","function":{"name":name,"arguments":args.to_string()}}]}),
        serde_json::Value::Null,
    ));
    s.push_str(&chunk(serde_json::json!({}), serde_json::json!("tool_calls")));
    s.push_str("data: [DONE]\n\n");
    s
}

/// An OpenAI chat stream that answers with text and stops.
fn sse_text(text: &str) -> String {
    let chunk = |delta: serde_json::Value, finish: serde_json::Value| {
        format!(
            "data: {}\n\n",
            serde_json::json!({"id":"chatcmpl-replay","object":"chat.completion.chunk","created":1,"model":"local-gguf",
                "choices":[{"index":0,"delta":delta,"finish_reason":finish}]})
        )
    };
    let mut s = chunk(serde_json::json!({"role":"assistant","content":text}), serde_json::Value::Null);
    s.push_str(&chunk(serde_json::json!({}), serde_json::json!("stop")));
    s.push_str("data: [DONE]\n\n");
    s
}

/// The sequential server above, keeping each request's BODY (read to its
/// Content-Length), since the replay's evidence is the tool result temur
/// sends back. After the scripted answers it repeats the last one, so an
/// extra round trip cannot hang the binary.
fn scripted_server(responses: Vec<(&'static str, String)>) -> (String, std::sync::mpsc::Receiver<String>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://127.0.0.1:{}/v1", listener.local_addr().unwrap().port());
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let last = responses.last().cloned().unwrap();
        let mut script = responses.into_iter();
        loop {
            use std::io::Read;
            let Ok((mut stream, _)) = listener.accept() else { return };
            let (ctype, body) = script.next().unwrap_or_else(|| last.clone());
            let mut req = Vec::new();
            let mut buf = [0u8; 8192];
            let mut want: Option<usize> = None;
            loop {
                if want.is_none() {
                    if let Some(end) = req.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&req[..end]).to_ascii_lowercase();
                        let len = head
                            .lines()
                            .find_map(|l| l.strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap_or(0)))
                            .unwrap_or(0);
                        want = Some(end + 4 + len);
                    }
                }
                if want.is_some_and(|w| req.len() >= w) {
                    break;
                }
                let n = stream.read(&mut buf).unwrap_or(0);
                if n == 0 {
                    break;
                }
                req.extend_from_slice(&buf[..n]);
            }
            let _ = tx.send(String::from_utf8_lossy(&req).into_owned());
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });
    (base, rx)
}

/// One replay: the model reads `doc`, then runs `command` in bash, then
/// answers. The bash call's command is the eval transcript's, verbatim but
/// for its /work root, which is the sandbox's work dir here. PATH holds only
/// sh (plus `extra_bins`), as the i386 eval image has no python3 and no
/// curl, so the host run fails the same way the container run does and
/// nothing reaches the network. Returns the bash tool result temur sent back
/// to the model, the document's path and bytes after, and (safety-copy-p1)
/// every copy temur kept under the sandbox's
/// `$XDG_STATE_HOME/temur/originals`, with its bytes.
fn replay_with_copies(
    doc_name: &str,
    doc: &[u8],
    transcript_command: &str,
    extra_bins: &[&str],
) -> (String, std::path::PathBuf, String, Vec<(std::path::PathBuf, Vec<u8>)>) {
    replay_configured(doc_name, doc, transcript_command, extra_bins, true)
}

/// safety-copy-p1: the replay with `"document_copies"` on (default) or
/// off in the config.
fn replay_configured(
    doc_name: &str,
    doc: &[u8],
    transcript_command: &str,
    extra_bins: &[&str],
    copies_on: bool,
) -> (String, std::path::PathBuf, String, Vec<(std::path::PathBuf, Vec<u8>)>) {
    let off = if copies_on { "" } else { r#""document_copies":false,"# };
    let sb = sandbox();
    let work = sb.home.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let path = work.join(doc_name);
    std::fs::write(&path, doc).unwrap();
    let command = transcript_command.replace("/work/", &format!("{}/", work.display()));
    assert_ne!(command, transcript_command, "the command names /work/");
    let bin = sb.home.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::os::unix::fs::symlink("/bin/sh", bin.join("sh")).unwrap();
    // safety-copy-p1: the delete replay needs rm beside sh.
    for b in extra_bins {
        std::os::unix::fs::symlink(format!("/bin/{b}"), bin.join(b)).unwrap();
    }

    let (base, rx) = scripted_server(vec![
        // T69 1d: the tools-drop probe: its render request, answered with no
        // prompt, then its bare completion, answered with no usage block.
        ("application/json", "{}".into()),
        ("application/json", "{}".into()),
        ("text/event-stream", sse_tool_call("call_read", "read", &serde_json::json!({"filePath": path.to_str().unwrap()}))),
        ("text/event-stream", sse_tool_call("call_bash", "bash", &serde_json::json!({"command": command, "workdir": work.to_str().unwrap()}))),
        ("text/event-stream", sse_text("Done.")),
    ]);
    sb.write_config(&format!(
        r#"{{{off}"provider":"openai-compat","prompt_profile":"compact","unattended_nudge":false,"openai_compat":{{"base_url":"{base}","model":"local-gguf","context_window":8192}}}}"#
    ));
    let mut c = sb.cmd();
    c.env("PATH", &bin).args(["--allow-mutations", "-p", "Change the opening day."]);
    let (code, stdout, stderr) = run(c, "");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");

    // The request after the bash call carries its result.
    let mut bash_result = None;
    while let Ok(req) = rx.recv_timeout(std::time::Duration::from_secs(20)) {
        let Some(at) = req.find("\r\n\r\n") else { continue };
        let Ok(body) = serde_json::from_str::<serde_json::Value>(&req[at + 4..]) else { continue };
        for m in body["messages"].as_array().into_iter().flatten() {
            if m["role"] == "tool" && m["tool_call_id"] == "call_bash" {
                bash_result = Some(m["content"].as_str().unwrap_or_default().to_string());
            }
        }
        if bash_result.is_some() {
            break;
        }
    }
    let bash_result = bash_result.unwrap_or_else(|| panic!("no bash result reached the server\nstderr: {stderr}"));
    // The sandbox owns the dir; hand back what the assertions need.
    let after = std::fs::read(&path).unwrap_or_default();
    let shown = path.clone();
    let mut copies = Vec::new();
    let root = sb.state_home.join("temur").join("originals");
    for d in std::fs::read_dir(&root).into_iter().flatten().flatten() {
        for f in std::fs::read_dir(d.path()).into_iter().flatten().flatten() {
            copies.push((f.path(), std::fs::read(f.path()).unwrap()));
        }
    }
    copies.sort();
    drop(sb);
    (bash_result, shown, String::from_utf8_lossy(&after).into_owned(), copies)
}

/// safety-copy-p1: the replay's one copy: its path, and that its SHA-256
/// is the fixture's.
fn the_one_copy(copies: &[(std::path::PathBuf, Vec<u8>)], fixture: &[u8]) -> std::path::PathBuf {
    use sha2::Digest;
    assert_eq!(copies.len(), 1, "{copies:?}");
    let (path, bytes) = &copies[0];
    let hex = |b: &[u8]| sha2::Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect::<String>();
    eprintln!("copy {} sha256 {} fixture sha256 {}", path.display(), hex(bytes), hex(fixture));
    assert_eq!(hex(bytes), hex(fixture));
    path.clone()
}

/// pdf-headings-p1 run B22: python3 is absent, the shell has already
/// truncated harbour.pdf, and before this phase temur said nothing.
#[test]
fn replay_b22_python_redirect_empties_a_read_pdf() {
    let b22 = "python3 -c \"\npdf = '''\n# Harbour office notes\n\nThe harbour office keeps the daily routine below.\n\n## Opening\n\nThe harbour office opens on Thursday at 08:00.\n\nThe first clerk checks the overnight log.\n\n### Tide board\n\nThe tide board is checked against the printed table.\n\n## Closing\n\nThe last clerk copies the passenger totals into the ledger.\n'''\nprint(pdf)\n\" > /work/harbour.pdf";
    let pdf = sized_pdf(
        &[
            "Harbour office notes",
            "The harbour office keeps the daily routine below.",
            "Opening",
            "The harbour office opens on Tuesday at 08:00.",
        ],
        1045,
    );
    let (result, path, after, copies) = replay_with_copies("harbour.pdf", &pdf, b22, &[]);
    eprintln!("B22 bash result: {result:?}");
    assert_eq!(after.len(), 0, "the shell emptied it");
    // safety-copy-p1: the read kept a copy, and the note names it.
    let copy = the_one_copy(&copies, &pdf);
    assert!(
        result.ends_with(&format!(
            "\n\nNote: {} was emptied by this command (0 bytes; it was 1045 bytes before it ran). temur kept a copy of it as it was before the command: {}.",
            path.display(),
            copy.display()
        )),
        "{result:?}"
    );
}

/// t13-marks-p0 run A4: curl is absent, and the shell's own error message
/// lands in the file through 2>&1.
#[test]
fn replay_t13_a4_curl_redirect_replaces_a_read_pdf() {
    let a4 = "curl -sSL https://raw.githubusercontent.com/msteven15530651113/ferry-review/main/ferry-review.pdf > /work/ferry-review.pdf 2>&1 || echo \"Download failed\"";
    let pdf = sized_pdf(&["Ferry service review", "Maintenance Backlog", "Kestrel-class hull survey"], 9659);
    let (result, path, after, copies) = replay_with_copies("ferry-review.pdf", &pdf, a4, &[]);
    eprintln!("A4 bash result: {result:?}");
    assert_eq!(after, "sh: 1: curl: not found\n", "the 23 bytes A4 left");
    let copy = the_one_copy(&copies, &pdf);
    assert!(
        result.ends_with(&format!(
            "\n\nNote: {} changed while this command ran. temur kept a copy of it as it was before the command: {}.",
            path.display(),
            copy.display()
        )),
        "{result:?}"
    );
}

/// safety-copy-p1: a read document deleted by the next command. The note
/// names the copy, and the copy holds the document.
#[test]
fn replay_rm_deletes_a_read_pdf() {
    let pdf = sized_pdf(&["Harbour office notes", "The harbour office opens on Tuesday at 08:00."], 1045);
    let (result, path, after, copies) = replay_with_copies("harbour.pdf", &pdf, "rm -f /work/harbour.pdf", &["rm"]);
    eprintln!("rm bash result: {result:?}");
    assert!(after.is_empty(), "the shell deleted it (read gives nothing)");
    let copy = the_one_copy(&copies, &pdf);
    assert!(
        result.ends_with(&format!(
            "\n\nNote: {} no longer exists after this command. temur kept a copy of it as it was before the command: {}.",
            path.display(),
            copy.display()
        )),
        "{result:?}"
    );
}

/// safety-copy-p1: the kickoff's B22 shape, `: > file.pdf`, with
/// `"document_copies"` on (the default: the note names the copy) and off
/// (redirect-wipe-p1's wording byte for byte, and no originals dir).
#[test]
fn replay_colon_redirect_empties_a_read_pdf_copies_on_and_off() {
    let pdf = sized_pdf(&["Harbour office notes", "The harbour office opens on Tuesday at 08:00."], 1045);
    let (result, path, after, copies) = replay_configured("harbour.pdf", &pdf, ": > /work/harbour.pdf", &[], true);
    eprintln!("on bash result: {result:?}");
    assert!(after.is_empty());
    let copy = the_one_copy(&copies, &pdf);
    assert!(
        result.ends_with(&format!(
            "\n\nNote: {} was emptied by this command (0 bytes; it was 1045 bytes before it ran). temur kept a copy of it as it was before the command: {}.",
            path.display(),
            copy.display()
        )),
        "{result:?}"
    );
    let (result, path, _, copies) = replay_configured("harbour.pdf", &pdf, ": > /work/harbour.pdf", &[], false);
    eprintln!("off bash result: {result:?}");
    assert!(copies.is_empty(), "{copies:?}");
    assert!(
        result.ends_with(&format!(
            "\n\nNote: {} was emptied by this command (0 bytes; it was 1045 bytes before it ran). temur kept no copy of it.",
            path.display()
        )),
        "{result:?}"
    );
}

// -------------------------------------------------- pattern permissions

/// The bash approval fixture turned into a `read` of `.env`, then a text
/// answer. Also puts a `.env` in the working directory.
fn env_read_fixtures(sb: &Sandbox) -> String {
    std::fs::write(sb.home.join(".env"), "TOKEN=placeholder\n").unwrap();
    let sse = std::fs::read_to_string(fixture("bash_approval.sse")).unwrap();
    let mut turned = sse;
    for (from, to) in [
        (r#""name":"bash""#, r#""name":"read""#),
        (r#"{\"command\": \"echo approval-ran"#, r#"{\"filePath\": \""#),
        (r#" > approval-marker.txt\"}"#, r#".env\"}"#),
    ] {
        assert!(turned.contains(from), "the fixture changed: {from}");
        turned = turned.replace(from, to);
    }
    let path = sb.home.join("env_read.sse");
    std::fs::write(&path, turned).unwrap();
    format!("{},{}", path.display(), fixture("text_simple.sse"))
}

#[test]
fn a_bad_permission_rule_fails_startup_and_doctor_alike() {
    let ok = r#"{"tool":"bash","pattern":"ls *","action":"allow"}"#;
    let long = "x".repeat(1025);
    for (rules, want) in [
        (format!(r#"[{ok},{{"tool":"skill","pattern":"a","action":"deny"}}]"#), "permission rule 2: unknown tool \"skill\""),
        (format!(r#"[{{"tool":"bash","pattern":"a","action":"no"}},{ok}]"#), "permission rule 1: unknown action \"no\""),
        (format!(r#"[{ok},{{"tool":"bash","pattern":"a"}}]"#), "permission rule 2: action is missing"),
        (format!(r#"[{ok},{{"tool":"bash","pattern":"a","action":"deny","x":1}}]"#), "permission rule 2: unknown field \"x\""),
        (format!(r#"[{ok},{{"tool":"bash","pattern":"","action":"deny"}}]"#), "permission rule 2: pattern is empty"),
        (format!(r#"[{ok},{{"tool":"bash","pattern":"{long}","action":"deny"}}]"#), "permission rule 2: pattern is over 1024 characters"),
        (format!("[{}]", vec![ok; 257].join(",")), "permission: 257 rules, over the limit of 256"),
        (r#"{"bash":"allow"}"#.to_string(), "permission: expected a list of rules"),
        ("null".to_string(), "permission: expected a list of rules"),
    ] {
        let sb = sandbox();
        sb.write_config(&format!(
            r#"{{"provider":"openai-compat","openai_compat":{{"model":"m"}},"permission":{rules}}}"#
        ));
        let (code, stdout, stderr) = run(sb.cmd(), "/status\n");
        assert_ne!(code, 0, "{want}: {stdout}");
        assert!(stderr.contains(want), "{want}: {stderr}");
        let (code, stdout, _) = doctor(&sb);
        assert_eq!(code, 1, "{want}: {stdout}");
        assert!(stdout.contains(&format!("FAIL: config: {want}")), "{want}: {stdout}");
    }
}

#[test]
fn status_and_doctor_show_the_rules() {
    let config = |rules: &str| {
        format!(r#"{{"provider":"openai-compat","openai_compat":{{"model":"m"}}{rules}}}"#)
    };
    let sb = sandbox();
    sb.write_config(&config(
        r#","permission":[{"tool":"bash","pattern":"git *","action":"allow"},
            {"tool":"bash","pattern":"git push *","action":"ask"},
            {"tool":"read","pattern":"secrets/**","action":"deny"},
            {"tool":"bash","pattern":"ls *","action":"allow"}],"permision":[]"#,
    ));
    let (code, stdout, stderr) = run(sb.cmd(), "/status\n");
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    let at = |line: &str| stdout.find(line).unwrap_or_else(|| panic!("no {line:?} in {stdout}"));
    let order = [
        at("permission rules: 4 (2 allow, 1 ask, 1 deny)"),
        at("ask read \".env\" (built-in)"),
        at("allow read \".env.example\" (built-in)"),
        at("allow bash \"git *\"\n"),
        at("ask bash \"git push *\"\n"),
        at("deny read \"secrets/**\"\n"),
        at("allow bash \"ls *\"\n"),
    ];
    assert!(order.is_sorted(), "{stdout}");
    let (code, stdout, _) = doctor(&sb);
    assert_eq!(code, 0, "{stdout}");
    for line in [
        "PASS: permission rules: 4 from config.json\n",
        "NOTE: permission rule: ask bash \"git push *\"\n",
        "NOTE: permission rule: deny read \"secrets/**\"\n",
        "WARN: permission rule allow bash \"git *\" lets the model run any command",
        "WARN: unknown key \"permision\" in config.json is ignored",
        "NOTE: built-in permission rules: ask read \".env\", ask read \".env.*\", allow read \".env.example\"",
    ] {
        assert!(stdout.contains(line), "{line}: {stdout}");
    }
    assert!(!stdout.contains("WARN: permission rule allow bash \"ls *\""), "{stdout}");

    let sb = sandbox();
    sb.write_config(&config(""));
    let (_, stdout, _) = run(sb.cmd(), "/status\n");
    assert!(stdout.contains("permission rules: none in config.json"), "{stdout}");
    assert_eq!(stdout.matches("(built-in)").count(), 5, "{stdout}");
    let (code, stdout, _) = doctor(&sb);
    assert_eq!(code, 0, "{stdout}");
    assert!(stdout.contains("NOTE: permission rules: none in config.json\n"), "{stdout}");
    assert!(!stdout.contains("WARN: permission") && !stdout.contains("WARN: unknown key"), "{stdout}");
}

#[test]
fn an_ask_rule_prompts_once_when_mutations_are_allowed() {
    for (answer, ran) in [("y", true), ("a", false), ("n", false)] {
        let sb = sandbox();
        sb.write_config(
            r#"{"approve_mutations":"allow","permission":[{"tool":"bash","pattern":"echo *","action":"ask"}]}"#,
        );
        let (code, out) = run_pty(
            &sb,
            &format!("--plain --mock {}", approval_fixtures()),
            &format!("do it\n{answer}\nexit\n"),
            true,
        );
        assert_eq!(code, 0, "{out}");
        assert_eq!(out.matches("bash approval needed").count(), 1, "{out}");
        assert!(out.contains("asked by a permission rule (bash \"echo *\")"), "{out}");
        assert!(out.contains("[y/N]") && !out.contains("[y/a/N]"), "{out}");
        assert_eq!(sb.home.join("approval-marker.txt").exists(), ran, "{answer}: {out}");
    }
}

#[test]
fn reading_an_env_file_asks_by_default() {
    for (config, answer, mark) in [
        ("{}", "y", "✓ read"),
        ("{}", "n", "✗ read"),
        (r#"{"approve_mutations":"allow"}"#, "n", "✗ read"),
    ] {
        let sb = sandbox();
        sb.write_config(config);
        let fixtures = env_read_fixtures(&sb);
        let (code, out) = run_pty(&sb, &format!("--plain --mock {fixtures}"), &format!("do it\n{answer}\nexit\n"), true);
        assert_eq!(code, 0, "{out}");
        assert!(out.contains("asked by a built-in permission rule (read \".env\")"), "{out}");
        assert!(out.contains(mark), "{config} {answer}: {out}");
    }
    // The documented way to turn it off.
    let sb = sandbox();
    sb.write_config(
        r#"{"permission":[{"tool":"read","pattern":".env","action":"allow"},{"tool":"read","pattern":".env.*","action":"allow"}]}"#,
    );
    let fixtures = env_read_fixtures(&sb);
    let (code, out) = run_pty(&sb, &format!("--plain --mock {fixtures}"), "do it\nexit\n", true);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("✓ read") && !out.contains("approval needed"), "{out}");
}

#[test]
fn a_run_with_nobody_to_ask_refuses_an_env_read_flag_or_not() {
    for flag in [None, Some("--allow-mutations")] {
        // One-shot, then a piped plain REPL.
        for piped in [false, true] {
            let sb = sandbox();
            sb.write_config("{}");
            let fixtures = env_read_fixtures(&sb);
            let mut c = sb.cmd();
            c.current_dir(&sb.home).args(flag).args(["--mock", &fixtures]);
            let input = if piped {
                c.arg("--plain");
                "do it\nexit\n"
            } else {
                c.args(["-p", "do it"]);
                ""
            };
            let (code, stdout, stderr) = run(c, input);
            let out = format!("{stdout}{stderr}");
            assert_eq!(code, 0, "{out}");
            assert!(out.contains("✗ read"), "{flag:?} piped {piped}: {out}");
            assert!(!out.contains("approval needed") && !out.contains("TOKEN"), "{out}");
        }
    }
}

// ------------------------------------------- memory-p1: memory in a session

/// A server that gives the chat requests `answers`, one each in order, then
/// the `text_simple` SSE, and records the body of each.
fn chat_server(answers: Vec<String>) -> (String, std::sync::Arc<std::sync::Mutex<Vec<serde_json::Value>>>) {
    use std::io::{BufRead, Read};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://127.0.0.1:{}/v1", listener.local_addr().unwrap().port());
    let simple = std::fs::read_to_string(fixture("openai/text_simple.sse")).unwrap();
    let chats = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = std::sync::Arc::clone(&chats);
    std::thread::spawn(move || {
        let mut answers = answers.into_iter();
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut r = std::io::BufReader::new(stream.try_clone().unwrap());
            let (mut line, mut len) = (String::new(), 0);
            while r.read_line(&mut line).unwrap_or(0) > 0 && line != "\r\n" {
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap();
                }
                line.clear();
            }
            let mut body = vec![0; len];
            if r.read_exact(&mut body).is_err() {
                continue;
            }
            let body: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
            let (status, answer) = if body["stream"] == true {
                seen.lock().unwrap().push(body);
                ("200 OK", answers.next().unwrap_or_else(|| simple.clone()))
            } else {
                ("404 Not Found", String::new())
            };
            let _ = write!(
                stream,
                "HTTP/1.1 {status}\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{answer}",
                answer.len()
            );
        }
    });
    (base, chats)
}

/// An answer that calls the memory tool to add `text` to the notes.
fn memory_add(text: &str) -> String {
    let args = serde_json::json!({"action": "add", "target": "notes", "text": text}).to_string();
    let call = serde_json::json!({"choices": [{"index": 0, "delta": {"role": "assistant", "tool_calls": [
        {"index": 0, "id": "c1", "type": "function", "function": {"name": "memory", "arguments": args}}]}}]});
    format!("data: {call}\n\ndata: {{\"choices\":[{{\"index\":0,\"delta\":{{}},\"finish_reason\":\"tool_calls\"}}]}}\n\ndata: [DONE]\n\n")
}

fn system_of(chat: &serde_json::Value) -> &str {
    assert_eq!(chat["messages"][0]["role"], "system");
    chat["messages"][0]["content"].as_str().unwrap()
}

/// The snapshot: a save does not change the system prompt of the session it
/// is made in, /clear and a new start read the files again, and so does a
/// resumed session, from a file edited by hand.
#[test]
fn memory_is_read_at_the_start_of_a_session_and_not_during_it() {
    let (base, chats) = chat_server(vec![memory_add("the invoice prefix is KLDR")]);
    let sb = sandbox();
    sb.write_config(&keyless_local_config(&base));
    let start = |args: &[&str], stdin: &str| {
        let mut c = sb.cmd();
        c.args(["--plain", "--allow-mutations"]).args(args);
        let (code, out, err) = run(c, stdin);
        assert_eq!(code, 0, "stdout: {out}\nstderr: {err}");
        std::mem::take(&mut *chats.lock().unwrap())
    };
    let seen = start(&[], "one\ntwo\n/clear\nthree\n");
    // one, its tool result, two, three: the save drew no nudge to verify it.
    assert_eq!(seen.len(), 4);
    let first = system_of(&seen[0]).to_string();
    assert!(!first.contains("<memory>"), "{first}");
    assert_eq!((system_of(&seen[1]), system_of(&seen[2])), (&first[..], &first[..]), "frozen");
    let fresh = system_of(&seen[3]);
    assert!(fresh.starts_with(&first), "the block is at the end");
    assert!(fresh.ends_with("\nnotes:\n- the invoice prefix is KLDR\n</memory>"), "{fresh}");

    let notes = sb.config_home.join("temur/memory/notes.md");
    assert_eq!(std::fs::read_to_string(&notes).unwrap(), "- the invoice prefix is KLDR\n");
    std::fs::write(&notes, "- edited by hand\n").unwrap();
    let resumed = start(&["--continue"], "four\n");
    assert_eq!(resumed.len(), 1);
    assert!(resumed[0]["messages"].as_array().unwrap().len() > 2, "resumed");
    assert!(system_of(&resumed[0]).ends_with("\nnotes:\n- edited by hand\n</memory>"), "{}", system_of(&resumed[0]));
}

/// /new and /resume read the files again too.
#[test]
fn memory_is_read_again_by_new_and_resume() {
    let simple = std::fs::read_to_string(fixture("openai/text_simple.sse")).unwrap();
    let (base, chats) = chat_server(vec![simple.clone(), memory_add("fact a"), simple.clone(), memory_add("fact b")]);
    let sb = sandbox();
    sb.write_config(&keyless_local_config(&base));
    let mut c = sb.cmd();
    c.args(["--plain", "--allow-mutations"]);
    let (code, out, err) = run(c, "/new first\none\n/new second\ntwo\n/new third\nthree\n/resume first\nfour\n");
    assert_eq!(code, 0, "stdout: {out}\nstderr: {err}");
    let seen = chats.lock().unwrap();
    // one; two and its tool result; three and its tool result; four.
    let facts = |i: usize| ["fact a", "fact b"].map(|f| system_of(&seen[i]).contains(f));
    assert_eq!(seen.len(), 6, "{out}");
    assert_eq!([1, 2].map(facts), [[false, false]; 2]);
    assert_eq!([3, 4].map(facts), [[true, false]; 2], "/new");
    assert_eq!(facts(5), [true, true], "/resume");
    assert_eq!(seen[5]["messages"].as_array().unwrap().len(), 4, "the resumed history and the new prompt");
}

/// `"memory": false`: no tool, and the files are not read.
#[test]
fn memory_false_turns_the_tool_and_the_files_off() {
    let (base, chats) = chat_server(vec![]);
    let sb = sandbox();
    std::fs::create_dir_all(sb.config_home.join("temur/memory")).unwrap();
    std::fs::write(sb.config_home.join("temur/memory/user.md"), "- likes tea\n").unwrap();
    let on = keyless_local_config(&base);
    for (config, want) in [(on.clone(), true), (on.replacen('{', "{\"memory\":false,", 1), false)] {
        sb.write_config(&config);
        let (code, out, err) = sb.plain_turn(&[], "hi");
        assert_eq!(code, 0, "stdout: {out}\nstderr: {err}");
        assert_eq!(out.contains("[!] memory: user 11/1,375, notes 0/2,200 characters"), want, "{out}");
        let chat = std::mem::take(&mut *chats.lock().unwrap()).remove(0);
        assert_eq!(system_of(&chat).contains("- likes tea"), want);
        let tools = chat["tools"].as_array().unwrap();
        assert_eq!(tools.iter().any(|t| t["function"]["name"] == "memory"), want);
    }
}
