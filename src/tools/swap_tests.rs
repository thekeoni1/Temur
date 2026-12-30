//! text-swap-p1: the file tools run whole while a link, a directory or a
//! file is switched at a named point, set by [`at`] and passed by
//! [`reach`]. Each point lies between a check and what relied on it. Only
//! built for tests.

use super::edit::EditTool;
use super::office::{self, SheetCell, SheetSpec};
use super::write::WriteTool;
use super::{KeyGuard, Tool, ToolCtx};
use crate::permission::{Action, PermissionSet, Rule};
use serde_json::json;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

type Step = (&'static str, Box<dyn FnOnce()>);
thread_local!(static STEPS: RefCell<VecDeque<Step>> = const { RefCell::new(VecDeque::new()) });

/// Runs `f` the next time this thread reaches `point`, after the steps set
/// before it.
fn at(point: &'static str, f: impl FnOnce() + 'static) {
    STEPS.with(|s| s.borrow_mut().push_back((point, Box::new(f))));
}

pub(super) fn reach(point: &str) {
    let next = STEPS.with(|s| {
        let mut s = s.borrow_mut();
        if s.front().is_some_and(|(p, _)| *p == point) { s.pop_front() } else { None }
    });
    if let Some((_, f)) = next {
        f();
    }
}

/// `cur` links to `a`. `a` and `z` each hold a file of the same name.
struct Tree {
    dir: tempfile::TempDir,
    root: PathBuf,
    name: String,
    ctx: ToolCtx,
}

const MINE: &str = "mine: alpha\n";
const OLDER: &str = "older: alpha\n";

impl Tree {
    fn new(ext: &str) -> Tree {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        for d in ["a", "z"] {
            std::fs::create_dir(root.join(d)).unwrap();
        }
        symlink("a", root.join("cur")).unwrap();
        let t = Tree { ctx: ToolCtx::new(root.clone()), dir, root, name: format!("r.{ext}") };
        for (d, text) in [("a", MINE), ("z", OLDER)] {
            if ext == "xlsx" {
                let sheets = [SheetSpec { name: "S".into(), rows: vec![vec![SheetCell::Text(text.trim().into())]] }];
                office::write_workbook(&mut || std::fs::File::create(t.at(d)), &sheets, &[]).unwrap();
            } else {
                std::fs::write(t.at(d), text).unwrap();
            }
        }
        t
    }

    fn empty(ext: &str) -> Tree {
        let t = Tree::new(ext);
        for d in ["a", "z"] {
            std::fs::remove_file(t.at(d)).unwrap();
        }
        t
    }

    fn at(&self, d: &str) -> PathBuf {
        self.root.join(d).join(&self.name)
    }

    fn read_both(&mut self) {
        for d in ["a", "z"] {
            let p = self.at(d);
            self.ctx.record_read(&p, id(&p));
        }
    }

    /// `z` is off limits, as a key file's directory or by a rule.
    fn close_z(&mut self, how: &str, tool: &'static str) {
        if how == "key" {
            self.ctx.guard = KeyGuard::from_paths([self.root.join("z/api.key"), self.at("z")]);
        } else {
            let rule = Rule { tool: tool.into(), pattern: "z/**".into(), action: Action::Deny, builtin: false };
            self.ctx.permissions = PermissionSet::new(vec![rule], self.dir.path(), None).unwrap();
        }
        self.ctx.call.tool = tool;
    }

    fn write(&mut self, content: &str) -> Result<String, String> {
        let input = json!({"filePath": self.at("cur"), "content": content});
        done(WriteTool.execute(input, &mut self.ctx))
    }

    fn edit(&mut self) -> Result<String, String> {
        let input = json!({"filePath": self.at("cur"), "oldString": "alpha", "newString": "beta"});
        done(EditTool.execute(input, &mut self.ctx))
    }
}

fn id(p: &Path) -> super::safe_write::FileId {
    super::safe_write::FileId::of(&std::fs::File::open(p).unwrap())
}

fn done(r: Result<super::ToolOutput, super::ToolError>) -> Result<String, String> {
    r.map(|o| o.output).map_err(|e| e.to_string())
}

/// Runs every case, says how each one went, and fails if any did or left a
/// step that was never reached.
fn cases<C: std::fmt::Debug>(all: impl IntoIterator<Item = C>, run: impl Fn(&C)) {
    let mut failed = 0;
    for c in all {
        let ok = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&c))).is_ok();
        let left: Vec<_> = STEPS.with(|s| s.borrow_mut().drain(..).map(|(p, _)| p).collect());
        println!("case {c:?}: {}, steps left {left:?}", if ok { "ok" } else { "FAILED" });
        failed += usize::from(!ok || !left.is_empty());
    }
    assert_eq!(failed, 0, "cases failed");
}

/// Points the link `cur` at `z`.
fn flip(root: &Path) {
    relink(root, "cur", "z");
}

fn relink(root: &Path, link: &str, to: &str) {
    symlink(to, root.join("new-link")).unwrap();
    std::fs::rename(root.join("new-link"), root.join(link)).unwrap();
}

/// Moves the real directory `a` to `moved` and puts a link to `z` there.
fn replace_dir(root: &Path) {
    std::fs::rename(root.join("a"), root.join("moved")).unwrap();
    symlink("z", root.join("a")).unwrap();
}

fn is_changed(e: &str, what: &str) {
    assert!(
        e.ends_with(&format!("was changed by something else while this {what} ran; nothing was written. Read it, then {what} again.")),
        "{e}"
    );
}

/// The refusal names the reason `z` is closed.
fn is_closed(e: &str, how: &str) {
    assert!(e.contains(if how == "key" { "is blocked" } else { "permission rule" }), "{e}");
}

/// How the path is switched, and the directory the first file is in then.
fn switch(how: &str) -> (fn(&Path), &'static str) {
    if how == "link" { (flip, "a") } else { (replace_dir, "moved") }
}

fn no_temps(root: &Path) {
    for d in std::fs::read_dir(root).unwrap().flatten() {
        for f in std::fs::read_dir(d.path()).unwrap().flatten() {
            assert!(!f.file_name().to_string_lossy().contains(".temur-"), "{f:?}");
        }
    }
}

/// `write` over a text file: switched after its checks, the other file, not
/// read this session, is refused.
#[test]
fn a_text_write_switched_after_its_checks_replaces_no_other_file() {
    cases(["link", "dir"], |how| {
        let (switch, mine) = switch(how);
        let mut t = Tree::new("txt");
        let (root, p) = (t.root.clone(), t.at("a"));
        t.ctx.record_read(&p, id(&p));
        at("checked", move || switch(&root));
        let r = t.write("new");
        assert_eq!(std::fs::read_to_string(t.at("z")).unwrap(), OLDER);
        assert_eq!(std::fs::read_to_string(t.at(mine)).unwrap(), MINE);
        is_changed(&r.unwrap_err(), "write");
    });
}

/// Another program saved its own version by a rename after `write`'s checks:
/// that version stays, and `write` says that it happened while it ran.
#[test]
fn a_file_replaced_while_write_runs_is_not_overwritten() {
    let mut t = Tree::new("txt");
    let p = t.at("a");
    t.ctx.record_read(&p, id(&p));
    at("checked", move || {
        std::fs::write(p.with_extension("save"), "theirs").unwrap();
        std::fs::rename(p.with_extension("save"), &p).unwrap();
    });
    let r = t.write("new");
    assert_eq!(std::fs::read_to_string(t.at("a")).unwrap(), "theirs");
    is_changed(&r.unwrap_err(), "write");
    no_temps(&t.root);
}

/// The same for a document written as text: read, but not temur's own.
#[test]
fn a_document_written_as_text_replaces_no_document_of_the_users() {
    cases(["ods"], |ext| {
        let mut t = Tree::new(ext);
        std::fs::remove_file(t.at("a")).unwrap();
        t.write("first").unwrap();
        t.read_both();
        let root = t.root.clone();
        at("checked", move || flip(&root));
        let r = t.write("second");
        assert_eq!(std::fs::read_to_string(t.at("z")).unwrap(), OLDER);
        assert_eq!(std::fs::read_to_string(t.at("a")).unwrap(), "first");
        is_changed(&r.unwrap_err(), "write");
    });
}

/// `write` and `edit` ask the key guard and the rules about the file they
/// hold, not only about where the path led before.
#[test]
fn a_file_switched_into_a_closed_directory_is_not_changed() {
    cases(
        [("key", "write", "txt"), ("rule", "write", "txt"), ("key", "edit", "txt"), ("rule", "edit", "txt"), ("rule", "edit", "xlsx")],
        |&(how, tool, ext)| {
            let mut t = Tree::new(ext);
            t.read_both();
            t.close_z(how, tool);
            let (root, was) = (t.root.clone(), std::fs::read(t.at("z")).unwrap());
            at("checked", move || flip(&root));
            let r = if tool == "write" { t.write("new") } else { t.edit() };
            assert!(std::fs::read(t.at("z")).unwrap() == was, "z was changed");
            is_closed(&r.unwrap_err(), how);
        },
    );
}

/// `edit`, switched after the file was read, and for a workbook also right
/// before it is written back: the file it read is the one changed.
#[test]
fn an_edit_switched_midway_changes_only_the_file_read() {
    let all = [("txt", "read"), ("xlsx", "read"), ("xlsx", "built")];
    cases(all.into_iter().flat_map(|c| [(c, "link"), (c, "dir")]), |&((ext, point), how)| {
        let (switch, mine) = switch(how);
        let mut t = Tree::new(ext);
        let (root, z) = (t.root.clone(), t.at("z"));
        let was = std::fs::read(&z).unwrap();
        at(point, move || switch(&root));
        let r = t.edit();
        assert!(std::fs::read(&z).unwrap() == was, "z was changed");
        r.unwrap();
        let mine = t.at(mine);
        let text = if ext == "xlsx" { office::extract(&mine, 0, 10).unwrap().0 } else { std::fs::read_to_string(mine).unwrap() };
        assert!(text.contains("mine: beta"), "{text}");
        no_temps(&t.root);
        assert!(!t.ctx.was_read(&z));
    });
}

/// Another program saved its own version, as editors do, by a rename while
/// `edit` ran: that version stays, and `edit` says so.
#[test]
fn a_file_replaced_while_edit_runs_is_not_overwritten() {
    cases([("txt", "read"), ("xlsx", "read"), ("xlsx", "built")], |&(ext, point)| {
        let mut t = Tree::new(ext);
        let p = t.at("a");
        at(point, move || {
            std::fs::write(p.with_extension("save"), "theirs").unwrap();
            std::fs::rename(p.with_extension("save"), &p).unwrap();
        });
        let r = t.edit();
        assert!(std::fs::read(t.at("a")).unwrap() == b"theirs", "their version is gone");
        is_changed(&r.unwrap_err(), "edit");
        no_temps(&t.root);
    });
}

/// A new file, text or document, created where the switched link leads:
/// refused by the key guard and the rules, and no file is left.
#[test]
fn a_new_file_switched_into_a_closed_directory_is_refused() {
    let exts = ["txt", "ods", "xlsx", "docx", "pdf"];
    cases(exts.into_iter().flat_map(|e| [("key", e), ("rule", e)]), |&(how, ext)| {
        let mut t = Tree::empty(ext);
        t.close_z(how, "write");
        let root = t.root.clone();
        at("checked", move || flip(&root));
        let r = t.write("new");
        assert!(!t.at("z").exists() && !t.at("a").exists(), "a file is left");
        is_closed(&r.unwrap_err(), how);
    });
}

/// Gap 4b-1: the file was created in `z`, which a rule denies; the link is
/// switched back while its real path is looked up, and that path is then
/// made to lead to `z` again. The rules would be asked about `a`, where the
/// file never was.
#[test]
fn switches_timed_around_the_lookup_do_not_choose_the_path_judged() {
    cases(["txt", "xlsx", "docx", "pdf"], |ext| {
        let mut t = Tree::empty(ext);
        t.close_z("rule", "write");
        let (r1, r2, r3, decoy) = (t.root.clone(), t.root.clone(), t.root.clone(), t.at("a"));
        at("checked", move || flip(&r1));
        at("created", move || {
            std::fs::write(decoy, "decoy").unwrap();
            relink(&r2, "cur", "a");
        });
        at("resolved", move || replace_dir(&r3));
        let r = t.write("new");
        assert!(!t.at("z").exists(), "a file is left in z");
        is_changed(&r.unwrap_err(), "write");
    });
}
