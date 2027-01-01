use super::{Tool, ToolCtx, ToolError, ToolOutput};
use crate::memory::{Action, Change, Plan, Target};
use serde_json::Value;
use std::path::PathBuf;

/// The arguments, read by hand: a serde path of its own costs about 6 KB in
/// the i686 binary.
fn change(input: &Value) -> Result<Change, ToolError> {
    let get = |k: &str| input.get(k).and_then(Value::as_str).unwrap_or_default();
    let action = match get("action") {
        "add" => Action::Add,
        "replace" => Action::Replace,
        "remove" => Action::Remove,
        _ => return Err(ToolError::InvalidInput("action must be add, replace or remove".into())),
    };
    let target = match get("target") {
        "user" => Target::User,
        "notes" => Target::Notes,
        _ => return Err(ToolError::InvalidInput("target must be user or notes".into())),
    };
    Change::new(action, target, get("text"), get("old_text")).map_err(ToolError::Failed)
}

/// As text, parsed when asked for: built in code it is about 6 KB.
const SCHEMA: &str = r#"{"type":"object","properties":{"action":{"type":"string","enum":["add","replace","remove"]},"target":{"type":"string","enum":["user","notes"]},"text":{"type":"string","description":"add, replace: the new entry"},"old_text":{"type":"string","description":"replace, remove: a part of the old entry"}},"required":["action","target"]}"#;

/// Edits the memory files in one directory ([`crate::memory`]).
pub struct MemoryTool(pub PathBuf);

impl MemoryTool {
    fn plan(&self, input: &Value, ctx: &ToolCtx) -> Result<Plan, ToolError> {
        change(input)?.plan(&self.0, &ctx.guard).map_err(ToolError::Failed)
    }
}

impl Tool for MemoryTool {
    fn name(&self) -> &'static str {
        "memory"
    }
    fn description(&self) -> &'static str {
        include_str!("prompts/memory.txt")
    }
    fn description_compact(&self) -> &'static str {
        include_str!("prompts/compact/memory.txt")
    }
    fn approval_site(&self) -> super::ApprovalSite {
        super::ApprovalSite::Registry
    }
    fn input_schema(&self) -> Value {
        serde_json::from_str(SCHEMA).expect("the schema is JSON")
    }
    fn refusal_before_ask(&self, input: &Value, ctx: &mut ToolCtx) -> Option<ToolError> {
        self.plan(input, ctx).err()
    }
    fn question(&self, input: &Value, ctx: &mut ToolCtx) -> Option<String> {
        self.plan(input, ctx).ok().map(|p| p.question())
    }
    fn execute(&self, input: Value, ctx: &mut ToolCtx) -> Result<ToolOutput, ToolError> {
        let done = change(&input)?.apply(&self.0, &ctx.guard, ctx.call.asked.as_deref()).map_err(ToolError::Failed)?;
        ctx.memory_open = false;
        Ok(ToolOutput { title: done.what, output: done.result })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wrong_action_or_target_is_named_and_the_schema_parses() {
        let err = |v: Value| change(&v).err().unwrap().to_string();
        assert!(err(serde_json::json!({"action": "save", "target": "notes"})).contains("action must be add, replace or remove"));
        assert!(err(serde_json::json!({"action": "add", "target": "x", "text": "a"})).contains("target must be user or notes"));
        assert_eq!(MemoryTool(PathBuf::new()).input_schema()["required"], serde_json::json!(["action", "target"]));
    }

    /// The file changed between the first look and the question, so the user
    /// was asked without the change in words.
    #[test]
    fn a_question_without_the_change_saves_nothing() {
        struct Late(MemoryTool);
        impl Tool for Late {
            fn name(&self) -> &'static str {
                "memory"
            }
            fn description(&self) -> &'static str {
                ""
            }
            fn approval_site(&self) -> crate::tools::ApprovalSite {
                crate::tools::ApprovalSite::Registry
            }
            fn input_schema(&self) -> Value {
                Value::Null
            }
            fn execute(&self, input: Value, ctx: &mut ToolCtx) -> Result<ToolOutput, ToolError> {
                self.0.execute(input, ctx)
            }
        }
        let tmp = tempfile::tempdir().unwrap();
        let mut ctx = ToolCtx::new(tmp.path().to_path_buf());
        ctx.approver = Some(Box::new(|_: &crate::tools::ApprovalRequest| crate::tools::ApprovalAnswer::AllowOnce));
        let tool = Late(MemoryTool(tmp.path().join("memory")));
        let input = serde_json::json!({"action": "add", "target": "notes", "text": "x"});
        assert!(super::super::approve_or_deny(&tool, &input, &mut ctx).is_none());
        let err = tool.execute(input, &mut ctx).err().unwrap().to_string();
        assert!(err.contains("was changed by something else; nothing was changed. Try again."), "{err}");
        assert!(!tmp.path().join("memory/notes.md").exists());
    }
}
