//! fold-head-p1: the FULL prompt profile's tool definitions, byte for byte.
//!
//! fold-head-p1 changes only what the COMPACT profile offers (todowrite and
//! todoread dropped, compact texts for read, glob and grep). Everything a
//! full-profile session sends must stay as it was. These references were
//! recorded on main 37adaa2, before any fold-head-p1 change, with
//!   FULL_BYTES_REGEN=1 cargo test --test full_profile_bytes
//! and are compared byte for byte: the definitions as the registry serves
//! them, and the openai-compat wire body the doctor probe and a session
//! build from them (tools_drop_probe_body, the same mapping the provider
//! uses). Both the standard set and the set with the skill tool are pinned.
use temur::provider::{tools_drop_probe_body, ToolDef};
use temur::tools::{PromptProfile, Registry};

fn defs_json(defs: &[ToolDef]) -> String {
    let v: Vec<serde_json::Value> = defs
        .iter()
        .map(|d| {
            serde_json::json!({
                "name": d.name,
                "description": d.description,
                "input_schema": d.input_schema,
            })
        })
        .collect();
    serde_json::to_string_pretty(&v).unwrap() + "\n"
}

fn check(file: &str, actual: String) {
    let path = format!("{}/tests/fixtures/full_profile/{file}", env!("CARGO_MANIFEST_DIR"));
    if std::env::var_os("FULL_BYTES_REGEN").is_some() {
        std::fs::create_dir_all(std::path::Path::new(&path).parent().unwrap()).unwrap();
        std::fs::write(&path, &actual).unwrap();
        return;
    }
    let expected = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    assert!(
        expected == actual,
        "{file}: the full profile's bytes changed ({} bytes recorded, {} now)",
        expected.len(),
        actual.len()
    );
}

#[test]
fn full_profile_definitions_are_byte_identical_to_37adaa2() {
    let std_defs = Registry::standard().with_profile(PromptProfile::Full).definitions();
    check("standard.defs.json", defs_json(&std_defs));
    check("standard.wire.json", tools_drop_probe_body("m", Some(&std_defs), None) + "\n");
    let sk = Registry::standard_with_skills(vec![]).with_profile(PromptProfile::Full).definitions();
    check("with_skill.defs.json", defs_json(&sk));
    check("with_skill.wire.json", tools_drop_probe_body("m", Some(&sk), None) + "\n");
}
