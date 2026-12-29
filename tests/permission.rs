//! Pattern permissions at the registry: what a rule does to a real tool
//! call. Scripted approvers, no model. The matcher and the command readings
//! are unit tests in src/permission.rs; the cases that need the key sandbox
//! to be missing are in tests/permission_no_sandbox.rs.

use serde_json::{json, Value};
use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use temur::permission::{Action, PermissionSet, Rule};
use temur::tools::{approval_denied_text, mutation_refusal_text, ApprovalAnswer, ApprovalRequest, KeyGuard, Registry, ToolCtx};
use Action::{Allow, Ask, Deny};

type Asked = Rc<RefCell<Vec<(String, Option<String>)>>>;

/// A temp project and a context with these rules (and the built-in ones).
fn project(rules: &[(&str, &str, Action)]) -> (tempfile::TempDir, ToolCtx) {
    let dir = tempfile::tempdir().unwrap();
    let ctx = ctx_in(dir.path(), rules);
    (dir, ctx)
}

fn ctx_in(dir: &Path, rules: &[(&str, &str, Action)]) -> ToolCtx {
    let rules = rules
        .iter()
        .map(|(tool, pattern, action)| Rule {
            tool: tool.to_string(),
            pattern: pattern.to_string(),
            action: *action,
            builtin: false,
        })
        .collect();
    let mut ctx = ToolCtx::new(dir.to_path_buf());
    ctx.permissions = PermissionSet::new(rules, dir, None).unwrap();
    ctx
}

/// Install an approver that always gives `answer`, and record its prompts
/// as (summary, rule).
fn answering(ctx: &mut ToolCtx, answer: ApprovalAnswer) -> Asked {
    let asked: Asked = Rc::default();
    let record = Rc::clone(&asked);
    ctx.approver = Some(Box::new(move |req: &ApprovalRequest| {
        record.borrow_mut().push((req.summary.clone(), req.rule.clone()));
        answer
    }));
    asked
}

fn call(ctx: &mut ToolCtx, tool: &str, input: Value) -> Result<String, String> {
    Registry::standard()
        .execute(tool, input, ctx)
        .map(|o| o.output)
        .map_err(|e| e.to_string())
}

fn denied(tool: &str, label: &str) -> String {
    format!("this {tool} call was not run: a permission rule denies it ({label}); do not retry it unchanged - adjust the approach or finish the turn")
}

fn cannot_ask(tool: &str, owner: &str, label: &str) -> String {
    format!("this {tool} call was not run: {owner} needs the user's approval for it ({label}), and this session cannot ask; do not retry it unchanged - adjust the approach or finish the turn")
}

/// One mutating-or-reading call per tool a rule can name, on files `setup`
/// made in the project.
fn seven_calls(dir: &Path) -> Vec<(&'static str, Value)> {
    let p = |n: &str| dir.join(n).display().to_string();
    vec![
        ("bash", json!({"command": "echo x > made-by-bash"})),
        ("read", json!({"filePath": p("a.txt")})),
        ("write", json!({"filePath": p("new.txt"), "content": "x"})),
        ("edit", json!({"filePath": p("a.txt"), "oldString": "one", "newString": "two"})),
        ("spreadsheet", json!({"filePath": p("new.xlsx"), "sheets": [{"name": "S", "rows": [[1]]}]})),
        ("glob", json!({"pattern": "*"})),
        ("grep", json!({"pattern": "one", "path": dir.display().to_string()})),
    ]
}

fn listing(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut all: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .map(|p| (p.display().to_string(), std::fs::read(&p).unwrap_or_default()))
        .collect();
    all.sort();
    all
}

#[test]
fn a_deny_stops_each_tool_unasked_and_changes_nothing() {
    let (dir, mut ctx) = project(&[("*", "*", Deny)]);
    std::fs::write(dir.path().join("a.txt"), "one\n").unwrap();
    let before = listing(dir.path());
    let asked = answering(&mut ctx, ApprovalAnswer::AllowOnce);
    for (tool, input) in seven_calls(dir.path()) {
        assert_eq!(call(&mut ctx, tool, input).unwrap_err(), denied(tool, "* \"*\""));
    }
    assert_eq!(listing(dir.path()), before);
    assert!(asked.borrow().is_empty(), "{:?}", asked.borrow());
}

#[test]
fn a_deny_beats_a_session_allow_and_the_flag() {
    let (dir, mut ctx) = project(&[("bash", "echo *", Deny), ("write", "*.txt", Deny)]);
    ctx.session_allows.extend(["bash".to_string(), "write".to_string()]);
    let input = |t: &str| seven_calls(dir.path()).into_iter().find(|c| c.0 == t).unwrap().1;
    for preapproved in [false, true] {
        ctx.mutations_preapproved = preapproved;
        assert_eq!(call(&mut ctx, "bash", input("bash")).unwrap_err(), denied("bash", "bash \"echo *\""));
        assert_eq!(call(&mut ctx, "write", input("write")).unwrap_err(), denied("write", "write \"*.txt\""));
    }
    assert!(listing(dir.path()).is_empty());
}

#[test]
fn an_allow_answers_the_mutation_question_but_not_a_run_that_refuses() {
    let (dir, mut ctx) = project(&[("bash", "touch *", Allow), ("write", "*.txt", Allow)]);
    let asked = answering(&mut ctx, ApprovalAnswer::Deny);
    let write = |n: &str| json!({"filePath": dir.path().join(n).display().to_string(), "content": "x"});
    call(&mut ctx, "bash", json!({"command": "touch b"})).unwrap();
    call(&mut ctx, "write", write("w.txt")).unwrap();
    assert!(asked.borrow().is_empty(), "{:?}", asked.borrow());
    // Not covered: asked as before, with no rule to name.
    call(&mut ctx, "bash", json!({"command": "touch c && true"})).unwrap_err();
    call(&mut ctx, "write", write("w.md")).unwrap_err();
    assert_eq!(asked.borrow().len(), 2);
    assert!(asked.borrow().iter().all(|a| a.1.is_none()));

    ctx.approver = None;
    ctx.refuse_mutations = true;
    let err = call(&mut ctx, "bash", json!({"command": "touch d"})).unwrap_err();
    assert_eq!(err, mutation_refusal_text("bash"));
    assert_eq!(call(&mut ctx, "write", write("v.txt")).unwrap_err(), mutation_refusal_text("write"));
    let names: Vec<_> = listing(dir.path()).into_iter().map(|f| f.0).collect();
    assert_eq!(names, [dir.path().join("b"), dir.path().join("w.txt")].map(|p| p.display().to_string()));
}

#[test]
fn an_allow_does_not_open_a_key_file() {
    let (dir, mut ctx) = project(&[("*", "**", Allow), ("*", "/**", Allow)]);
    let key = dir.path().join("keys/api.key");
    std::fs::create_dir(key.parent().unwrap()).unwrap();
    std::fs::write(&key, "placeholder-not-a-real-key\n").unwrap();
    ctx.guard = KeyGuard::from_paths(vec![key.clone()]);
    let p = key.display().to_string();
    for (tool, input) in [
        ("read", json!({"filePath": p})),
        ("write", json!({"filePath": p, "content": "x"})),
        ("edit", json!({"filePath": p, "oldString": "placeholder", "newString": "x"})),
    ] {
        let err = call(&mut ctx, tool, input).unwrap_err();
        assert!(err.contains("key isolation"), "{tool}: {err}");
    }
    // And the walks stay silent about it, rules or no rules.
    let out = call(&mut ctx, "grep", json!({"pattern": "placeholder"})).unwrap();
    assert_eq!(out, temur::tools::GREP_NO_MATCHES);
}

#[test]
fn an_ask_prompts_every_time_and_records_nothing() {
    let (dir, mut ctx) = project(&[("bash", "touch *", Ask), ("write", "*.txt", Ask), ("read", "*.txt", Ask)]);
    ctx.session_allows.extend(["bash".to_string(), "write".to_string()]);
    let allows = ctx.session_allows.clone();
    // A UI that answers "allow for the session" anyway gets a one-time allow.
    let asked = answering(&mut ctx, ApprovalAnswer::AllowSession);
    let file = dir.path().join("w.txt").display().to_string();
    for _ in 0..2 {
        call(&mut ctx, "bash", json!({"command": "touch b"})).unwrap();
        call(&mut ctx, "write", json!({"filePath": file, "content": "x"})).unwrap();
        call(&mut ctx, "read", json!({"filePath": file})).unwrap();
    }
    let rules: Vec<_> = asked.borrow().iter().map(|a| a.1.clone().unwrap()).collect();
    assert_eq!(rules[..3], rules[3..]);
    assert_eq!(rules[0], "a permission rule (bash \"touch *\")");
    assert_eq!(asked.borrow()[2].0, format!("read {file}"));
    // Neither answer nor held allow was recorded or used up.
    assert_eq!(ctx.session_allows, allows);
    ctx.session_allows.clear();
    call(&mut ctx, "bash", json!({"command": "touch b"})).unwrap();
    assert!(ctx.session_allows.is_empty());

    // With mutations approved up front only the rule still asks.
    ctx.mutations_preapproved = true;
    asked.borrow_mut().clear();
    call(&mut ctx, "bash", json!({"command": "echo plain"})).unwrap();
    assert!(asked.borrow().is_empty());
    call(&mut ctx, "bash", json!({"command": "touch b"})).unwrap();
    assert_eq!(asked.borrow().len(), 1);
}

#[test]
fn a_no_to_an_ask_rule_is_the_ordinary_denial() {
    let (dir, mut ctx) = project(&[("bash", "touch *", Ask)]);
    std::fs::write(dir.path().join(".env"), "A=1\n").unwrap();
    answering(&mut ctx, ApprovalAnswer::Deny);
    let err = call(&mut ctx, "bash", json!({"command": "touch b"})).unwrap_err();
    assert_eq!(err, approval_denied_text("bash"));
    let err = call(&mut ctx, "read", json!({"filePath": ".env"})).unwrap_err();
    assert_eq!(err, approval_denied_text("read"));
    assert!(!dir.path().join("b").exists());
    // An interrupted turn opens no prompt.
    ctx.approver = Some(Box::new(|_: &ApprovalRequest| panic!("asked after an interrupt")));
    ctx.cancel.set();
    let err = call(&mut ctx, "read", json!({"filePath": ".env"})).unwrap_err();
    assert_eq!(err, approval_denied_text("read"));
}

#[test]
fn an_ask_with_nobody_to_ask_refuses_flag_or_not() {
    let (dir, mut ctx) = project(&[("bash", "touch *", Ask), ("write", "*.txt", Ask)]);
    std::fs::write(dir.path().join(".env"), "A=1\n").unwrap();
    let env = json!({"filePath": ".env"});
    let builtin = "a built-in permission rule";
    // --allow-mutations: no approver, mutations approved.
    ctx.mutations_preapproved = true;
    let err = call(&mut ctx, "bash", json!({"command": "touch b"})).unwrap_err();
    assert_eq!(err, cannot_ask("bash", "a permission rule", "bash \"touch *\""));
    let err = call(&mut ctx, "write", json!({"filePath": "w.txt", "content": "x"})).unwrap_err();
    assert_eq!(err, cannot_ask("write", "a permission rule", "write \"*.txt\""));
    assert_eq!(call(&mut ctx, "read", env.clone()).unwrap_err(), cannot_ask("read", builtin, "read \".env\""));
    let err = call(&mut ctx, "grep", json!({"pattern": "A", "path": ".env"})).unwrap_err();
    assert_eq!(err, cannot_ask("grep", builtin, "read \".env\""));
    // Without the flag a mutating call meets the -p refusal first, and a
    // read-only one the rule's.
    ctx.mutations_preapproved = false;
    ctx.refuse_mutations = true;
    let err = call(&mut ctx, "bash", json!({"command": "touch b"})).unwrap_err();
    assert_eq!(err, mutation_refusal_text("bash"));
    assert_eq!(call(&mut ctx, "read", env).unwrap_err(), cannot_ask("read", builtin, "read \".env\""));
    assert!(!dir.path().join("b").exists() && !dir.path().join("w.txt").exists());
}

#[test]
fn ask_and_deny_apply_when_the_key_sandbox_works() {
    if !temur::tools::sandbox_available() {
        eprintln!("skip: no unprivileged user namespaces in this environment");
        return;
    }
    let (dir, mut ctx) = project(&[("bash", "touch *", Ask), ("bash", "rm *", Deny), ("bash", "echo *", Allow)]);
    let key = dir.path().join("keys/api.key");
    std::fs::create_dir(key.parent().unwrap()).unwrap();
    std::fs::write(&key, "placeholder-not-a-real-key\n").unwrap();
    ctx.guard = KeyGuard::from_paths(vec![key]);
    ctx.session_allows.insert("bash".to_string());

    let err = call(&mut ctx, "bash", json!({"command": "touch b"})).unwrap_err();
    assert_eq!(err, cannot_ask("bash", "a permission rule", "bash \"touch *\""));
    let asked = answering(&mut ctx, ApprovalAnswer::Deny);
    let err = call(&mut ctx, "bash", json!({"command": "touch b"})).unwrap_err();
    assert_eq!(err, approval_denied_text("bash"));
    let err = call(&mut ctx, "bash", json!({"command": "rm -r keys"})).unwrap_err();
    assert_eq!(err, denied("bash", "bash \"rm *\""));
    assert!(!dir.path().join("b").exists());
    assert_eq!(asked.borrow().len(), 1, "only the ask rule asked");

    let asked = answering(&mut ctx, ApprovalAnswer::AllowOnce);
    call(&mut ctx, "bash", json!({"command": "touch b"})).unwrap();
    assert!(dir.path().join("b").exists());
    // An allow skips the question; the command still runs sandboxed.
    ctx.session_allows.clear();
    call(&mut ctx, "bash", json!({"command": "echo hi"})).unwrap();
    assert_eq!(asked.borrow().len(), 1);
}

/// A project where a walk reaches a `.env` (an ignore file re-includes it),
/// a denied directory and an ordinary file, all holding "needle".
fn walk_tree(rules: &[(&str, &str, Action)]) -> (tempfile::TempDir, ToolCtx) {
    let (dir, ctx) = project(rules);
    let root = dir.path();
    std::fs::create_dir(root.join("secrets")).unwrap();
    std::fs::write(root.join(".ignore"), "!.env\n").unwrap();
    for f in [".env", "secrets/s.txt", "plain.txt"] {
        std::fs::write(root.join(f), "needle\n").unwrap();
    }
    (dir, ctx)
}

#[test]
fn grep_and_glob_skip_what_the_rules_cover_and_say_how_many() {
    // The denied directory is named to `read`; grep obeys that list too,
    // and the built-in rule keeps it out of the `.env`.
    let (_dir, mut ctx) = walk_tree(&[("read", "secrets/**", Deny)]);
    let out = call(&mut ctx, "grep", json!({"pattern": "needle"})).unwrap();
    assert!(out.starts_with("Found 1 matches\n") && out.contains("plain.txt:1: needle"), "{out}");
    assert!(out.ends_with("\n(2 files skipped by a permission rule)"), "{out}");
    assert!(!out.contains("s.txt") && !out.contains(".env"), "{out}");
    // Nothing found over skipped files does not read as a clean miss.
    let out = call(&mut ctx, "grep", json!({"pattern": "needle", "include": "s.txt"})).unwrap();
    assert_eq!(out, "No matches found\n(1 file skipped by a permission rule)");
    // glob has its own list: read's rules leave it alone.
    let out = call(&mut ctx, "glob", json!({"pattern": "*"})).unwrap();
    assert!(out.contains("s.txt") && out.contains(".env") && !out.contains("skipped"), "{out}");

    let (_dir, mut ctx) = walk_tree(&[("glob", "secrets/**", Deny), ("glob", ".env", Ask)]);
    let out = call(&mut ctx, "glob", json!({"pattern": "*"})).unwrap();
    assert!(out.contains("plain.txt") && !out.contains("s.txt") && !out.contains(".env"), "{out}");
    assert!(out.ends_with("\n(2 files skipped by a permission rule)"), "{out}");
    // Only files the pattern would list are counted.
    let out = call(&mut ctx, "glob", json!({"pattern": "**/s.txt"})).unwrap();
    assert_eq!(out, "No files found\n(1 file skipped by a permission rule)");
}

#[test]
fn approving_a_named_root_covers_that_rule_and_no_other() {
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("o.txt"), "needle\n").unwrap();
    std::fs::write(outside.path().join("o.pem"), "needle\n").unwrap();
    let (dir, mut ctx) = walk_tree(&[("grep", "@outside", Ask), ("grep", "*.pem", Ask)]);
    let asked = answering(&mut ctx, ApprovalAnswer::AllowOnce);
    let root = outside.path().display().to_string();
    let out = call(&mut ctx, "grep", json!({"pattern": "needle", "path": root})).unwrap();
    assert!(out.contains("o.txt:1: needle") && !out.contains("o.pem"), "{out}");
    assert!(out.ends_with("\n(1 file skipped by a permission rule)"), "{out}");
    let want = (format!("grep {root}"), Some("a permission rule (grep \"@outside\")".to_string()));
    assert_eq!(asked.borrow().as_slice(), [want]);

    // The approval was for that call only: a walk of the project asks
    // nothing and still skips the `.env`.
    asked.borrow_mut().clear();
    let out = call(&mut ctx, "grep", json!({"pattern": "needle"})).unwrap();
    assert!(out.ends_with("\n(1 file skipped by a permission rule)"), "{out}");
    assert!(asked.borrow().is_empty());
    // A file named directly is searched once approved.
    let env = dir.path().join(".env").display().to_string();
    let out = call(&mut ctx, "grep", json!({"pattern": "needle", "path": env})).unwrap();
    assert!(out.contains(".env:1: needle") && !out.contains("skipped"), "{out}");
    assert_eq!(asked.borrow().len(), 1);
}

#[test]
fn a_default_search_root_has_a_verdict_and_a_name_in_the_prompt() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("repo/.git")).unwrap();
    std::fs::create_dir_all(dir.path().join("repo/private")).unwrap();
    let cwd = dir.path().join("repo/private");
    // The root is the repository, so the rule names a directory under it.
    let mut ctx = ctx_in(&cwd, &[("glob", "private/**", Ask)]);
    let asked = answering(&mut ctx, ApprovalAnswer::Deny);
    let err = call(&mut ctx, "glob", json!({"pattern": "*"})).unwrap_err();
    assert_eq!(err, approval_denied_text("glob"));
    assert_eq!(asked.borrow()[0].0, format!("glob {}", cwd.display()));
}

/// A save beside an existing document goes to a path the call did not name.
#[test]
fn a_save_beside_path_is_checked_too() {
    let run = |rules: &[(&str, &str, Action)], tool: &str| {
        let (dir, mut ctx) = project(rules);
        let doc = dir.path().join("report.xlsx");
        let sheets = json!([{"name": "S", "rows": [["a", 1]]}]);
        // The user's own document: written by another session.
        let mut other = ToolCtx::new(dir.path().to_path_buf());
        let input = json!({"filePath": doc.display().to_string(), "sheets": sheets});
        call(&mut other, "spreadsheet", input.clone()).unwrap();
        call(&mut ctx, "read", json!({"filePath": doc.display().to_string()})).unwrap();
        let input = match tool {
            "write" => json!({"filePath": doc.display().to_string(), "content": "a,2\n"}),
            _ => input,
        };
        let asked = answering(&mut ctx, ApprovalAnswer::AllowOnce);
        let out = call(&mut ctx, tool, input);
        let asks = asked.borrow().len();
        (out, asks, dir.path().join("report.edited.xlsx").exists())
    };
    for tool in ["write", "spreadsheet"] {
        // No rule: saved beside, as before.
        let (out, _, saved) = run(&[], tool);
        assert!(out.is_ok() && saved, "{tool}: {out:?}");
        let (out, _, saved) = run(&[(tool, "*.edited.xlsx", Deny)], tool);
        assert_eq!(out.unwrap_err(), denied(tool, &format!("{tool} \"*.edited.xlsx\"")));
        assert!(!saved);
        // The rule the user approved covers the new path as well.
        let (out, asks, saved) = run(&[(tool, "*.xlsx", Ask)], tool);
        assert!(out.is_ok() && saved && asks == 1, "{tool}: {out:?} {asks}");
        // Another rule's ask was not approved.
        let (out, _, saved) = run(&[(tool, "*.xlsx", Ask), (tool, "*.edited.xlsx", Ask)], tool);
        let label = format!("{tool} \"*.edited.xlsx\"");
        assert_eq!(out.unwrap_err(), cannot_ask(tool, "a permission rule", &label));
        assert!(!saved);
    }
}

#[test]
fn the_wrong_path_hint_does_not_name_a_file_the_rules_refuse() {
    let hint = |rules: &[(&str, &str, Action)]| {
        let (dir, mut ctx) = project(rules);
        std::fs::write(dir.path().join("app.log"), "x\n").unwrap();
        call(&mut ctx, "read", json!({"filePath": "/nowhere-at-all/app.log"})).unwrap_err()
    };
    assert!(hint(&[]).contains("The project directory has"));
    for action in [Deny, Ask] {
        assert_eq!(hint(&[("read", "./app.log", action)]), "File not found: /nowhere-at-all/app.log");
    }
}

#[test]
fn a_symlink_does_not_get_around_a_deny() {
    let (dir, mut ctx) = project(&[("read", "secrets/**", Deny), ("grep", "link/**", Allow)]);
    std::fs::create_dir(dir.path().join("secrets")).unwrap();
    std::fs::write(dir.path().join("secrets/s.txt"), "needle\n").unwrap();
    std::os::unix::fs::symlink(dir.path().join("secrets"), dir.path().join("link")).unwrap();
    let err = call(&mut ctx, "read", json!({"filePath": "link/s.txt"})).unwrap_err();
    assert_eq!(err, denied("read", "read \"secrets/**\""));
    let err = call(&mut ctx, "grep", json!({"pattern": "needle", "path": "link"})).unwrap_err();
    assert_eq!(err, denied("grep", "read \"secrets/**\""));
}

/// serde fills a struct from a JSON array by position, so an array would
/// reach the tool past rules that look arguments up by name.
#[test]
fn a_call_whose_arguments_are_not_an_object_is_refused() {
    let refused = "The tool was called with invalid arguments: expected a JSON object. Please rewrite the input so it satisfies the expected schema.";
    for rules in [&[("*", "*", Deny)][..], &[]] {
        let (dir, mut ctx) = project(rules);
        std::fs::write(dir.path().join(".env"), "A=1\n").unwrap();
        std::fs::write(dir.path().join("a.txt"), "one\n").unwrap();
        let before = listing(dir.path());
        let asked = answering(&mut ctx, ApprovalAnswer::AllowOnce);
        let new = dir.path().join("new.txt").display().to_string();
        for (tool, input) in [
            ("read", json!([".env"])),
            ("read", json!([".env", null, null])),
            ("read", json!(["a.txt", null, null])),
            ("write", json!([new, "x"])),
            ("edit", json!(["a.txt", "one", "two", null])),
            ("bash", json!(["echo x > made-by-bash", null, null])),
            ("glob", json!(["*", null])),
            ("grep", json!(["one", null, null])),
            ("todowrite", json!([[]])),
            ("read", json!(null)),
            ("read", json!("a.txt")),
        ] {
            let shown = input.to_string();
            assert_eq!(call(&mut ctx, tool, input).unwrap_err(), refused, "{tool} {shown}");
        }
        assert_eq!(listing(dir.path()), before);
        assert!(asked.borrow().is_empty(), "{:?}", asked.borrow());
    }
}

#[test]
fn a_separator_in_a_quoted_assignment_does_not_hide_the_command() {
    let (dir, mut ctx) = project(&[("bash", "touch *", Deny), ("bash", "rm *", Deny), ("bash", "git push *", Ask)]);
    std::fs::write(dir.path().join("x"), "keep").unwrap();
    let before = listing(dir.path());
    let asked = answering(&mut ctx, ApprovalAnswer::Deny);
    for (command, label) in [
        ("X='a b' touch t1", "bash \"touch *\""),
        ("X='a;b' touch t2", "bash \"touch *\""),
        ("X='a;b' rm x", "bash \"rm *\""),
    ] {
        assert_eq!(call(&mut ctx, "bash", json!({"command": command})).unwrap_err(), denied("bash", label), "{command}");
    }
    assert!(asked.borrow().is_empty(), "{:?}", asked.borrow());
    call(&mut ctx, "bash", json!({"command": "D=\"${Y} 10:00\" git push"})).unwrap_err();
    let rules: Vec<_> = asked.borrow().iter().map(|a| a.1.clone()).collect();
    assert_eq!(rules, [Some("a permission rule (bash \"git push *\")".to_string())]);
    assert_eq!(listing(dir.path()), before);
}

#[test]
fn a_substitution_in_an_assignment_does_not_hide_the_command() {
    let (dir, mut ctx) = project(&[("bash", "touch *", Deny)]);
    let asked = answering(&mut ctx, ApprovalAnswer::AllowOnce);
    let mut ran = Vec::new();
    for command in ["X=$(pwd)/a touch t1", "X=${HOME}/a touch t2"] {
        match call(&mut ctx, "bash", json!({"command": command})) {
            Err(e) => assert_eq!(e, denied("bash", "bash \"touch *\"")),
            Ok(_) => ran.push(command),
        }
    }
    assert!(ran.is_empty(), "{ran:?}");
    assert!(asked.borrow().is_empty() && listing(dir.path()).is_empty());
}

/// link-swap-p1: a document write asks the rules again about the file it
/// opened. With no link switched that changes no answer: a project reached
/// through a link is not `@outside`, an `allow` on a linked directory still
/// makes its exception, and an approved `ask` is not asked twice.
#[test]
fn the_rules_asked_again_after_the_open_change_no_answer() {
    let tmp = tempfile::tempdir().unwrap();
    let real = tmp.path().canonicalize().unwrap();
    for d in ["proj", "store"] {
        std::fs::create_dir(real.join(d)).unwrap();
    }
    let root = real.join("root");
    std::os::unix::fs::symlink("proj", &root).unwrap();
    std::os::unix::fs::symlink(real.join("store"), real.join("proj/out")).unwrap();
    let book = |p: &str| json!({"filePath": p, "sheets": [{"name": "S", "rows": [[1]]}]});
    let calls = |d: &str| {
        let mut all: Vec<(&str, Value)> = ["xlsx", "docx", "pdf"]
            .map(|e| ("write", json!({"filePath": format!("{d}w.{e}"), "content": "a"})))
            .into();
        all.push(("spreadsheet", book(&format!("{d}s.xlsx"))));
        all
    };

    let mut ctx = ctx_in(&root, &[("*", "@outside", Deny)]);
    for (tool, input) in calls("") {
        call(&mut ctx, tool, input).unwrap();
    }
    let mut ctx = ctx_in(&root, &[("*", "**/*", Deny), ("*", "out/**", Allow)]);
    for (tool, input) in calls("out/") {
        call(&mut ctx, tool, input).unwrap();
    }
    let mut ctx = ctx_in(&root, &[("*", "out/**", Ask)]);
    let asked = answering(&mut ctx, ApprovalAnswer::AllowOnce);
    for (tool, input) in calls("out/") {
        let name = input["filePath"].as_str().unwrap().replace("out/", "out/again-");
        let mut input = input;
        input["filePath"] = json!(name);
        call(&mut ctx, tool, input).unwrap();
    }
    assert_eq!(asked.borrow().len(), 4);
}
