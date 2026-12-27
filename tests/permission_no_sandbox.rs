//! Pattern permissions where the key sandbox is unavailable. Its own file
//! for tests/approval.rs's reason: the sandbox probe is cached per process,
//! and here it is forced to fail.

use serde_json::json;
use temur::permission::{Action, PermissionSet, Rule};
use temur::tools::{ApprovalAnswer, ApprovalRequest, KeyGuard, Registry, ToolCtx, APPROVAL_DENIED, SANDBOX_REFUSAL};

/// A keyed context with one bash rule for `touch *`.
fn keyed(action: Action) -> (tempfile::TempDir, ToolCtx) {
    static INIT: std::sync::Once = std::sync::Once::new();
    INIT.call_once(|| std::env::set_var("TEMUR_TEST_SANDBOX_UNAVAILABLE", "1"));
    assert!(!temur::tools::sandbox_available());
    let dir = tempfile::tempdir().unwrap();
    let key = dir.path().join("keys/api.key");
    std::fs::create_dir(key.parent().unwrap()).unwrap();
    std::fs::write(&key, "placeholder-not-a-real-key\n").unwrap();
    let mut ctx = ToolCtx::new(dir.path().to_path_buf());
    ctx.guard = KeyGuard::from_paths(vec![key]);
    let rule = Rule { tool: "bash".into(), pattern: "touch *".into(), action, builtin: false };
    ctx.permissions = PermissionSet::new(vec![rule], dir.path(), None).unwrap();
    (dir, ctx)
}

fn touch(ctx: &mut ToolCtx) -> Result<(), String> {
    Registry::standard()
        .execute("bash", json!({"command": "touch b"}), ctx)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[test]
fn an_allow_does_not_answer_the_sandbox_question() {
    let (dir, mut ctx) = keyed(Action::Allow);
    // Nobody to ask: T21's refusal, unchanged, with or without the flag.
    assert_eq!(touch(&mut ctx).unwrap_err(), SANDBOX_REFUSAL);
    ctx.approver = Some(Box::new(|req: &ApprovalRequest| {
        assert!(req.no_key_sandbox && req.rule.is_none());
        ApprovalAnswer::Deny
    }));
    assert_eq!(touch(&mut ctx).unwrap_err(), APPROVAL_DENIED);
    assert!(!dir.path().join("b").exists());
}

#[test]
fn an_approver_kept_for_the_rules_does_not_open_the_sandbox_question() {
    // Mutations approved up front: main installs an approver only because
    // an ask rule exists, and bash must refuse as it did without one.
    for action in [Action::Ask, Action::Allow] {
        let (_dir, mut ctx) = keyed(action);
        ctx.mutations_preapproved = true;
        ctx.approver = Some(Box::new(|_: &ApprovalRequest| panic!("SANDBOX_REFUSAL became a prompt")));
        assert_eq!(touch(&mut ctx).unwrap_err(), SANDBOX_REFUSAL);
    }
}

#[test]
fn an_ask_rule_and_the_sandbox_question_share_one_prompt() {
    let (dir, mut ctx) = keyed(Action::Ask);
    ctx.session_allows.insert("bash".to_string());
    let asked = std::rc::Rc::new(std::cell::Cell::new(0));
    let n = std::rc::Rc::clone(&asked);
    ctx.approver = Some(Box::new(move |req: &ApprovalRequest| {
        assert!(req.no_key_sandbox);
        assert_eq!(req.rule.as_deref(), Some("a permission rule (bash \"touch *\")"));
        n.set(n.get() + 1);
        ApprovalAnswer::AllowOnce
    }));
    touch(&mut ctx).unwrap();
    assert_eq!(asked.get(), 1);
    assert!(dir.path().join("b").exists());
}
