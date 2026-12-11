//! v044 X gate: designs A and B change nothing in a session that never
//! overflows. Two scripted sessions (a one-shot shape with auto-compaction
//! on, which folds three times and then advises, and a REPL shape with it
//! off) are driven to the end, and every request the agent builds is
//! rendered to the exact wire body of both providers (OpenAI-compatible,
//! the llama.cpp path, and Anthropic). The bodies are compared byte for
//! byte with a reference recorded from a v0.42.0 build (main 6451532). The
//! reference holds, per request, its index, byte length and FNV-1a 64 hash,
//! not the body, so a later prompt or schema change does not mean a large
//! re-record.
//!
//! Re-recorded once, deliberately: the reference is main 6451532 plus v046
//! B3 (the bash workdir text in prompts/bash.txt; the commit "prompts: bash
//! workdir advice points at the project directory, not / or home" on branch
//! v046, sha in the v046 report). 40 of 46 requests changed, each by +225
//! bytes (the text delta); the 6 tool-less summary requests did not. B3 was
//! recorded with X_BYTE_REF_REGEN=1 on the v046 commit itself, not on main.
//!
//! Re-recorded a second time, deliberately, for v047 option (iii): one
//! sentence steering an existing .xlsx to edit, in prompts/write.txt and
//! prompts/spreadsheet.txt. 40 of 46 requests changed, each by +217 bytes;
//! the 6 tool-less summary requests did not. Recorded with
//! X_BYTE_REF_REGEN=1 on the v047 commit itself.
//!
//! Re-recorded a third time, deliberately, for overwrite-p1 (option a): the
//! write and spreadsheet prompts now say an existing document is left as it
//! is and the new one saved beside it. 40 of 46 requests changed, each by
//! +156 bytes (write.txt +123, spreadsheet.txt +33); the 6 tool-less summary
//! requests did not. Recorded with X_BYTE_REF_REGEN=1 on the overwrite-p1
//! commit itself.
//!
//! Re-recorded a fourth time, deliberately, for v0.46.3: prompts/write.txt
//! now says only a document temur did not write this session is left
//! unchanged. 40 of 46 requests changed, each by +29 bytes (the write.txt
//! delta); the 6 tool-less summary requests did not. Recorded with
//! X_BYTE_REF_REGEN=1 on the v0.46.3 text commit itself.
//!
//! Re-recorded a fifth time, deliberately, for v0.46.4: prompts/write.txt
//! and prompts/spreadsheet.txt now say a workbook written this session is
//! replaced. 40 of 46 requests changed, each by +82 bytes (write.txt +41,
//! spreadsheet.txt +41); the 6 tool-less summary requests did not. Recorded
//! with X_BYTE_REF_REGEN=1 on the v0.46.4 text commit itself.
//!
//! The original reference was produced on main, never on a later branch:
//!   git archive 6451532 | tar -x -C <dir>; copy this file into <dir>/tests;
//!   X_BYTE_REF_REGEN=1 cargo test --test x_byte_identity   (in <dir>)
//! then copy <dir>/tests/fixtures/x_byte_identity/*.fnv here. With
//! X_BYTE_FULL_DIR=<path> set as well, the full bodies are written there
//! (outside the repo). This file uses only APIs that exist on 6451532, so it
//! compiles there unchanged.

use temur::agent::{Session, SessionConfig};
use temur::provider::anthropic::AnthropicProvider;
use temur::provider::openai_compat::OpenAiCompatProvider;
use temur::provider::transport::{Transport, TransportError};
use temur::provider::*;
use temur::tools::Registry;
use std::cell::RefCell;
use std::io::Read;
use std::rc::Rc;

struct Recording(Rc<RefCell<Vec<String>>>);

impl Transport for Recording {
    fn post_stream(&self, _url: &str, _key: &str, body: &str) -> Result<Box<dyn Read>, TransportError> {
        self.0.borrow_mut().push(body.to_string());
        // The response is never read for anything: an empty stream.
        Ok(Box::new(std::io::empty()))
    }
}

/// Answers from the script, and renders each request it is given to both
/// wire bodies on the way.
struct WireProvider {
    responses: RefCell<Vec<ResponseMessage>>,
    openai: OpenAiCompatProvider,
    anthropic: AnthropicProvider,
}

impl Provider for WireProvider {
    fn stream(
        &self,
        req: &ChatRequest,
        _on_event: &mut dyn FnMut(StreamEvent),
        cancel: &CancelToken,
    ) -> Result<ResponseMessage, ProviderError> {
        let _ = self.openai.stream(req, &mut |_| {}, cancel);
        let _ = self.anthropic.stream(req, &mut |_| {}, cancel);
        Ok(self.responses.borrow_mut().remove(0))
    }
}

fn response(content: Vec<ContentBlock>, stop: StopReason, used: u64) -> ResponseMessage {
    let value = serde_json::json!({
        "id": "msg_test",
        "model": "local-test",
        "role": "assistant",
        "content": [],
        "usage": {"input_tokens": used, "output_tokens": 0}
    });
    let mut m: ResponseMessage = serde_json::from_value(value).unwrap();
    m.content = content;
    m.stop_reason = Some(stop);
    m
}

fn bash(n: u32, command: &str, used: u64) -> ResponseMessage {
    response(
        vec![ContentBlock::ToolUse {
            id: format!("call_{n}"),
            name: "bash".into(),
            input: serde_json::json!({"command": command}),
            input_raw: None,
            provider_state: None,
        }],
        StopReason::ToolUse,
        used,
    )
}

fn say(t: &str, used: u64) -> ResponseMessage {
    response(vec![ContentBlock::Text { text: t.into() }], StopReason::EndTurn, used)
}

/// Runs the turns, returns (openai bodies, anthropic bodies), with the temp
/// dir's path replaced by `<DIR>` so the bytes do not depend on it.
fn drive(auto_compact: bool, script: Vec<ResponseMessage>, turns: &[&str]) -> (String, String, Vec<String>) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("notes.txt"), "line of notes\n".repeat(120)).unwrap();
    std::fs::write(dir.path().join("data.csv"), "id,value\n1,10\n2,20\n3,30\n").unwrap();
    let openai_bodies = Rc::new(RefCell::new(vec![]));
    let anthropic_bodies = Rc::new(RefCell::new(vec![]));
    let provider = WireProvider {
        responses: RefCell::new(script),
        openai: OpenAiCompatProvider::new(
            "http://local.test/v1",
            None,
            MaxTokensParam::default(),
            Box::new(Recording(openai_bodies.clone())),
        ),
        anthropic: AnthropicProvider::new(
            "https://api.example.test",
            String::new(),
            Box::new(Recording(anthropic_bodies.clone())),
        ),
    };
    let cfg = SessionConfig {
        model: "local-test".into(),
        max_tokens: 4096,
        system: None,
        thinking: false,
        cwd: dir.path().to_path_buf(),
        max_iterations: 50,
        temperature: None,
        top_p: None,
        context_window: Some(8192),
        max_tokens_source: None,
        prose_tool_calls: true,
        cost_rates: None,
        cost_advisory_step_usd: temur::config::DEFAULT_COST_ADVISORY_STEP_USD,
        auto_compact,
        unattended: false,
        unattended_nudge: true,
    };
    let mut session = Session::new(Box::new(provider), Registry::standard(), cfg);
    let mut notices = vec![];
    for t in turns {
        session
            .turn(t, &mut |e| {
                if let temur::agent::events::AgentEvent::Notice(n) = e {
                    notices.push(n);
                }
            })
            .unwrap();
    }
    let raw = dir.path().to_str().unwrap().to_string();
    let canon = dir.path().canonicalize().unwrap().to_str().unwrap().to_string();
    let render = |bodies: &Rc<RefCell<Vec<String>>>| {
        bodies
            .borrow()
            .iter()
            .enumerate()
            .map(|(i, b)| format!("=== request {i}\n{}\n", b.replace(&canon, "<DIR>").replace(&raw, "<DIR>")))
            .collect::<String>()
    };
    (render(&openai_bodies), render(&anthropic_bodies), notices)
}

fn count(notices: &[String], pat: &str) -> usize {
    notices.iter().filter(|n| n.contains(pat)).count()
}

/// FNV-1a, 64-bit. Hand-rolled so the gate needs no new dependency.
fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// Splits a rendering into its request bodies (without the "=== request i"
/// header line and the one trailing newline the rendering adds).
fn bodies(rendered: &str) -> Vec<&str> {
    rendered
        .split("=== request ")
        .skip(1)
        .map(|chunk| {
            let body = &chunk[chunk.find('\n').unwrap() + 1..];
            &body[..body.len() - 1]
        })
        .collect()
}

/// One line per request: "<index> <byte length> <fnv1a64 hex>".
fn digest(rendered: &str) -> String {
    bodies(rendered)
        .iter()
        .enumerate()
        .map(|(i, b)| format!("{i} {} {:016x}\n", b.len(), fnv1a64(b.as_bytes())))
        .collect()
}

fn check(name: &str, got: &str) {
    let dir = format!("{}/tests/fixtures/x_byte_identity", env!("CARGO_MANIFEST_DIR"));
    let path = format!("{dir}/{name}.fnv");
    let got_digest = digest(got);
    if std::env::var_os("X_BYTE_REF_REGEN").is_some() {
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&path, &got_digest).unwrap();
        if let Some(full) = std::env::var_os("X_BYTE_FULL_DIR") {
            std::fs::create_dir_all(&full).unwrap();
            std::fs::write(std::path::Path::new(&full).join(format!("{name}.txt")), got).unwrap();
        }
    }
    let want = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    if want == got_digest {
        return;
    }
    // Name the first request that differs and keep its body for a diff.
    let want_lines: Vec<&str> = want.lines().collect();
    let got_lines: Vec<&str> = got_digest.lines().collect();
    let i = (0..want_lines.len().max(got_lines.len()))
        .find(|&i| want_lines.get(i) != got_lines.get(i))
        .unwrap();
    let body = bodies(got).get(i).copied().unwrap_or("(no such request in this run)");
    let out = std::env::temp_dir().join(format!("x_byte_identity-{name}-request-{i}.txt"));
    std::fs::write(&out, body).unwrap();
    panic!(
        "{name}: request bytes differ from the v0.42.0 reference at request {i} \
         (want {:?}, got {:?}, {} vs {} requests); this run's body is in {}",
        want_lines.get(i),
        got_lines.get(i),
        want_lines.len(),
        got_lines.len(),
        out.display()
    );
}

/// One-shot shape, auto-compaction on, window 8192, max_tokens 4096 (the H
/// config): three proactive folds, the fourth crossing advises (the code A
/// changed), the turn runs on past it at a full window, and a second turn
/// follows (the advisory latch holds, so it neither folds nor advises).
/// Nothing ever overflows.
#[test]
fn a_session_that_never_overflows_sends_v0420_bytes_auto_compact_on() {
    let script = vec![
        bash(1, "cat notes.txt", 3500),
        bash(2, "cat data.csv", 4500),
        bash(3, "echo three", 6200), // crossing 1
        say("SUMMARY ONE: read notes and data.", 3000),
        bash(4, "echo four", 6250), // too soon after the fold
        bash(5, "echo five", 6300), // crossing 2
        say("SUMMARY TWO: still working.", 3000),
        bash(6, "echo six", 6300),
        bash(7, "echo seven", 6350), // crossing 3
        say("SUMMARY THREE: nearly there.", 3000),
        bash(8, "echo eight", 6350),
        bash(9, "echo nine", 6400), // crossing 4: the bound, advisory
        bash(10, "wc -l notes.txt", 6450),
        say("first turn done", 6500),
        // A later turn, still near the window.
        bash(11, "cat notes.txt", 6600),
        bash(12, "echo twelve", 6900),
        say("second turn done", 7000),
    ];
    let (openai, anthropic, n) = drive(true, script, &["the task", "a follow-up"]);
    assert_eq!(openai.matches("=== request").count(), 17, "every scripted response used");
    assert_eq!(count(&n, "compacting automatically"), 3, "{n:?}");
    assert_eq!(count(&n, "compacted: "), 3, "{n:?}");
    assert_eq!(count(&n, "/compact frees the window"), 1, "{n:?}");
    assert_eq!(count(&n, "context overflow"), 0, "{n:?}");
    check("auto_compact_on.openai", &openai);
    check("auto_compact_on.anthropic", &anthropic);
}

/// REPL shape, auto-compaction off: the advisory path only.
#[test]
fn a_session_that_never_overflows_sends_v0420_bytes_auto_compact_off() {
    let script = vec![
        bash(1, "cat notes.txt", 3500),
        bash(2, "cat data.csv", 6200), // crossing: advisory
        bash(3, "echo three", 6800),
        say("done", 7000),
        bash(4, "cat notes.txt", 7300),
        say("done again", 7600),
    ];
    let (openai, anthropic, n) = drive(false, script, &["the task", "a follow-up"]);
    assert_eq!(openai.matches("=== request").count(), 6, "every scripted response used");
    assert_eq!(count(&n, "/compact frees the window"), 1, "{n:?}");
    assert_eq!(count(&n, "compact"), 1, "the advisory only: {n:?}");
    check("auto_compact_off.openai", &openai);
    check("auto_compact_off.anthropic", &anthropic);
}
