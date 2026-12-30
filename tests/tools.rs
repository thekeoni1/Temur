//! M3 tool tests — temp dirs on native tmpfs/ext4, run as i686 binaries.

use temur::tools::{
    PromptProfile, Registry, ShownState, Tool, ToolCtx, ToolError, ToolOutput, WalkLimits,
};
use serde_json::json;

fn ctx_in(dir: &std::path::Path) -> ToolCtx {
    ToolCtx::new(dir.to_path_buf())
}

// --- T4 prompt profiles ----------------------------------------------------

/// MUST-HOLD: the default registry serves byte-identical definitions to an
/// explicit Full profile — the default path is provably unchanged by T4.
#[test]
fn default_definitions_byte_equal_explicit_full_profile() {
    let default_defs = Registry::standard().definitions();
    let full_defs = Registry::standard()
        .with_profile(PromptProfile::Full)
        .definitions();
    assert_eq!(default_defs.len(), full_defs.len());
    for (d, f) in default_defs.iter().zip(full_defs.iter()) {
        assert_eq!(d.name, f.name);
        assert_eq!(d.description, f.description, "description differs for {}", d.name);
        assert_eq!(d.input_schema, f.input_schema, "schema differs for {}", d.name);
    }
}

/// fold-head-p1 (operator ruling on fold-levers-p0 R1): the compact profile
/// trims descriptions AND drops todowrite and todoread (Part C, h2: read,
/// glob and grep serve their full text again). This replaced
/// T54's compact_profile_swaps_descriptions_only on purpose; it still pins
/// the order of the tools that remain, identical schemas, a size cap for
/// every compact text served, and the exact compact tool set.
#[test]
fn compact_profile_drops_the_todo_pair_and_trims_descriptions() {
    let full = Registry::standard().definitions();
    let compact = Registry::standard()
        .with_profile(PromptProfile::Compact)
        .definitions();
    // The exact sets, in registration order.
    let names = |d: &[temur::provider::ToolDef]| d.iter().map(|d| d.name.clone()).collect::<Vec<_>>();
    assert_eq!(
        names(&full),
        ["read", "write", "edit", "bash", "glob", "grep", "spreadsheet", "todowrite", "todoread"]
    );
    assert_eq!(names(&compact), ["read", "write", "edit", "bash", "glob", "grep", "spreadsheet"]);
    assert_eq!(temur::tools::COMPACT_PROFILE_DROPS, &["todowrite", "todoread"]);
    // The tools that remain keep their full-profile order and schemas.
    let kept: Vec<_> = full.iter().filter(|f| compact.iter().any(|c| c.name == f.name)).collect();
    assert_eq!(kept.len(), compact.len());
    for (f, c) in kept.iter().zip(compact.iter()) {
        assert_eq!(f.name, c.name, "order");
        assert_eq!(f.input_schema, c.input_schema, "schema differs for {}", f.name);
    }
    let get = |defs: &[temur::provider::ToolDef], name: &str| {
        defs.iter().find(|d| d.name == name).unwrap().description.clone()
    };
    // Hand-trimmed prompts differ and honor their size caps.
    for (name, cap) in [("bash", 1000), ("edit", 700)] {
        let c = get(&compact, name);
        assert_ne!(c, get(&full, name), "{name} compact prompt must differ");
        assert!(
            c.chars().count() <= cap,
            "{name} compact prompt exceeds {cap} chars ({})",
            c.chars().count()
        );
    }
    // Tools without an override serve the full text unchanged.
    for name in ["read", "write", "glob", "grep", "spreadsheet"] {
        assert_eq!(get(&compact, name), get(&full, name), "{name} must be unchanged");
    }
    // The point of the profile: total tool text within the small-context
    // budget (~24.4KB full today).
    let total: usize = compact.iter().map(|d| d.description.len()).sum();
    assert!(total <= 6 * 1024, "compact tool text is {total} bytes, budget 6KB");
}

/// fold-head-p1 Part C (h2): the compact read, glob and grep definitions are
/// byte for byte what 37adaa2 served, as the registry gives them and on the
/// openai-compat wire. The references were recorded by running this test in
/// an export of 37adaa2 with COMPACT_BYTES_REGEN=1, not derived from this
/// tree.
#[test]
fn compact_read_glob_grep_are_byte_identical_to_37adaa2() {
    let defs: Vec<_> = Registry::standard()
        .with_profile(PromptProfile::Compact)
        .definitions()
        .into_iter()
        .filter(|d| ["read", "glob", "grep"].contains(&d.name.as_str()))
        .collect();
    assert_eq!(defs.len(), 3);
    let plain: Vec<_> = defs
        .iter()
        .map(|d| json!({"name": d.name, "description": d.description, "input_schema": d.input_schema}))
        .collect();
    let dir = format!("{}/tests/fixtures/compact_profile", env!("CARGO_MANIFEST_DIR"));
    for (file, actual) in [
        ("read_glob_grep.defs.json", serde_json::to_string_pretty(&plain).unwrap() + "\n"),
        (
            "read_glob_grep.wire.json",
            temur::provider::tools_drop_probe_body("m", Some(&defs), None) + "\n",
        ),
    ] {
        let path = format!("{dir}/{file}");
        if std::env::var_os("COMPACT_BYTES_REGEN").is_some() {
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(&path, &actual).unwrap();
            continue;
        }
        let expected = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
        assert!(expected == actual, "{file}: compact read/glob/grep bytes differ from 37adaa2");
    }
}

/// fold-head-p1: a dropped tool is unknown under compact. A call to it gets
/// the registry's ordinary unknown-tool error and runs nothing; the same
/// registry switched back to full runs it again.
#[test]
fn a_dropped_tool_called_under_compact_is_an_unknown_tool() {
    let dir = tempfile::tempdir().unwrap();
    let mut reg = Registry::standard().with_profile(PromptProfile::Compact);
    let mut ctx = ctx_in(dir.path());
    let todos = json!({"todos": [{"id": "1", "content": "x", "status": "pending"}]});
    for (name, input) in [("todowrite", todos.clone()), ("todoread", json!({}))] {
        assert!(!reg.offers(name), "{name}");
        match reg.execute(name, input, &mut ctx) {
            Err(temur::tools::ToolError::InvalidInput(m)) => {
                assert_eq!(m, format!("unknown tool: {name}"))
            }
            other => panic!("{name}: {other:?}"),
        }
        assert!(!reg.acknowledges(name), "{name} acknowledges nothing when not offered");
        assert!(!reg.writes_file(name), "{name}");
    }
    assert!(ctx.todos.is_empty(), "nothing ran");
    reg.set_profile(PromptProfile::Full);
    assert!(reg.offers("todowrite") && reg.offers("todoread"));
    reg.execute("todowrite", todos, &mut ctx).expect("full runs it");
    assert_eq!(ctx.todos.len(), 1);
    assert!(reg.acknowledges("todowrite"));
}

/// T9: the in-place mutator serves byte-identical definitions to the
/// builder path, both directions — so a `/model` prompt swap is exactly the
/// startup profile selection, description-swap-only contract included.
#[test]
fn set_profile_matches_with_profile_both_directions() {
    for profile in [PromptProfile::Compact, PromptProfile::Full] {
        let mut mutated = Registry::standard();
        mutated.set_profile(profile);
        let built = Registry::standard().with_profile(profile).definitions();
        let mutated = mutated.definitions();
        assert_eq!(mutated.len(), built.len());
        for (m, b) in mutated.iter().zip(built.iter()) {
            assert_eq!(m.name, b.name);
            assert_eq!(m.description, b.description, "description differs for {}", m.name);
            assert_eq!(m.input_schema, b.input_schema, "schema differs for {}", m.name);
        }
    }
}

/// T34 interop pin: no tool schema anywhere in the registry may declare a
/// UNION type. JSON Schema allows `"type": ["string", "number"]`, but some
/// shipped chat templates stringify a schema by dict lookup on the "type"
/// value and cannot key on a list: llama.cpp re-renders the template on
/// every request when no specialized handler matches, so one union type in
/// one always-registered tool turns into HTTP 400 on every real turn. That
/// is exactly what the `skill` tool's "section" did until 2026-08-18
/// (archive: template-experiment-2026-08-17/E2/a1-hermes-root-cause.txt).
/// Tolerance for non-string spellings belongs at the argument boundary
/// (T33 coercion), never in the declared type.
///
/// Walks BOTH prompt profiles and every nested schema level, so a union
/// added to any tool, at any depth, fails here rather than in the field.
#[test]
fn no_tool_schema_declares_a_union_type() {
    fn walk(v: &serde_json::Value, tool: &str, path: &str) {
        match v {
            serde_json::Value::Object(map) => {
                if let Some(t) = map.get("type") {
                    assert!(
                        t.is_string(),
                        "{tool}: schema at {path}.type is {t}, not a plain string; \
                         a union type is unrenderable by templates that key on it"
                    );
                }
                for (k, child) in map {
                    walk(child, tool, &format!("{path}.{k}"));
                }
            }
            serde_json::Value::Array(items) => {
                for (i, child) in items.iter().enumerate() {
                    walk(child, tool, &format!("{path}[{i}]"));
                }
            }
            _ => {}
        }
    }
    // One skill installed: the `skill` tool is registered only then (D22).
    let skills = one_skill_dir();
    for profile in [PromptProfile::Full, PromptProfile::Compact] {
        let reg = session_registry(skills.path()).with_profile(profile);
        let defs = reg.definitions();
        // The tool this pin exists for must actually be in the set walked.
        assert!(defs.iter().any(|d| d.name == "skill"), "skill tool missing");
        for d in &defs {
            walk(&d.input_schema, &d.name, "");
        }
    }
}

/// The sibling pin, from the other end of the same failure: an array
/// schema that does not say what its elements are. JSON Schema permits a
/// bare `{"type": "array"}`, but shipped chat templates walk the schema to
/// print it, and several of them dereference the element type
/// unconditionally: gpt-oss-20b's bundled template renders
/// `{%- if param_spec['items'] -%}` for every array-typed parameter, so a
/// missing "items" is not a vaguer prompt but HTTP 500 on every turn that
/// sends tools, which is 0/9 on the nine-task eval (archive:
/// e1-2026-09-09/isolate2-gptoss20b.log, and T57 for the fix).
///
/// Walks BOTH prompt profiles and every nested schema level, so an array
/// without "items", in any tool, at any depth, fails here rather than in
/// the field. The element type is a product decision; having one is not.
#[test]
fn every_array_schema_declares_its_items() {
    fn is_array_type(t: &serde_json::Value) -> bool {
        match t {
            serde_json::Value::String(s) => s == "array",
            // A union type is already banned by the pin above; accept the
            // spelling here anyway so the two pins cannot disagree.
            serde_json::Value::Array(list) => {
                list.iter().any(|e| e.as_str() == Some("array"))
            }
            _ => false,
        }
    }
    fn walk(v: &serde_json::Value, tool: &str, path: &str) {
        match v {
            serde_json::Value::Object(map) => {
                if map.get("type").map(is_array_type).unwrap_or(false) {
                    assert!(
                        map.contains_key("items"),
                        "{tool}: array schema at {path} declares no \"items\"; \
                         templates that print the element type render it as a \
                         hard error, not as a looser parameter"
                    );
                }
                for (k, child) in map {
                    walk(child, tool, &format!("{path}.{k}"));
                }
            }
            serde_json::Value::Array(items) => {
                for (i, child) in items.iter().enumerate() {
                    walk(child, tool, &format!("{path}[{i}]"));
                }
            }
            _ => {}
        }
    }
    for profile in [PromptProfile::Full, PromptProfile::Compact] {
        let reg = Registry::standard_with_skills(vec![std::path::PathBuf::from("/nonexistent")])
            .with_profile(profile);
        let defs = reg.definitions();
        // The tool this pin exists for must actually be in the set walked.
        assert!(defs.iter().any(|d| d.name == "spreadsheet"), "spreadsheet tool missing");
        for d in &defs {
            walk(&d.input_schema, &d.name, "");
        }
    }
}

/// The other half of the same contract: the schema says "string", and a
/// JSON number still selects a section. Pinned here beside the schema pin
/// so the two can never drift apart. (The behavior itself is exercised
/// end to end in tests/skills.rs.)
#[test]
fn skill_section_schema_is_a_string_and_the_execute_path_still_takes_numbers() {
    let dir = tempfile::tempdir().unwrap();
    let skill_dir = dir.path().join("demo");
    std::fs::create_dir_all(&skill_dir).unwrap();
    std::fs::write(
        skill_dir.join("SKILL.md"),
        "---\nname: demo\ndescription: d\n---\n# Top\nintro\n## Setup\nsetup body\n",
    )
    .unwrap();
    let defs = session_registry(dir.path()).definitions();
    let skill = defs.iter().find(|d| d.name == "skill").unwrap();
    assert_eq!(skill.input_schema["properties"]["section"]["type"], "string");

    let reg = Registry::standard_with_skills(vec![dir.path().to_path_buf()]);
    let mut ctx = ctx_in(dir.path());
    let as_number = reg
        .execute("skill", json!({"name": "demo", "section": 2}), &mut ctx)
        .unwrap();
    let as_string = reg
        .execute("skill", json!({"name": "demo", "section": "2"}), &mut ctx)
        .unwrap();
    assert!(as_number.output.contains("setup body"), "{}", as_number.output);
    assert_eq!(as_number.output, as_string.output);
}

fn run(reg: &Registry, ctx: &mut ToolCtx, name: &str, input: serde_json::Value) -> Result<ToolOutput, ToolError> {
    reg.execute(name, input, ctx)
}

#[test]
fn read_numbered_lines_offset_limit() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("f.txt");
    std::fs::write(&f, "alpha\nbeta\ngamma\n").unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());

    let out = run(&reg, &mut ctx, "read", json!({"filePath": f.to_str().unwrap()})).unwrap();
    assert!(out.output.contains("1: alpha"));
    assert!(out.output.contains("3: gamma"));
    assert!(out.output.contains("(End of file - total 3 lines)"));

    let out = run(&reg, &mut ctx, "read", json!({"filePath": f.to_str().unwrap(), "offset": 2, "limit": 1})).unwrap();
    assert!(out.output.contains("2: beta"));
    assert!(!out.output.contains("1: alpha"));
    assert!(out.output.contains("Use offset=3 to continue"));
}

#[test]
fn read_byte_cap_pagination_hint_survives_registry_truncation() {
    // A file well past every cap: read must stop at its own 28 KB rendered
    // cap and emit its pagination footer, and the whole output must fit
    // under the registry's 30,000-char central truncation so the
    // "Use offset=N to continue" hint reaches the model intact.
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("big.csv");
    let line = "v".repeat(99); // 100 bytes rendered incl. newline, plus "N: "
    let content: String = (0..1200).map(|_| format!("{line}\n")).collect(); // ~120 KB
    std::fs::write(&f, &content).unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());

    let out = run(&reg, &mut ctx, "read", json!({"filePath": f.to_str().unwrap()})).unwrap();
    assert!(
        out.output.contains("(Output capped at 28 KB."),
        "read's own cap message present"
    );
    assert!(
        out.output.contains("Use offset=") && out.output.contains("to continue"),
        "pagination hint present"
    );
    assert!(
        !out.output.contains("(output truncated:"),
        "registry truncation must NOT fire"
    );
    assert!(
        out.output.chars().count() < 30_000,
        "whole rendered output stays under the central cap ({} chars)",
        out.output.chars().count()
    );
    assert!(out.output.ends_with("</content>"), "footer intact");
}

#[test]
fn read_missing_binary_and_directory() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());

    let err = run(&reg, &mut ctx, "read", json!({"filePath": dir.path().join("nope.txt").to_str().unwrap()})).unwrap_err();
    assert!(err.to_string().contains("File not found"));

    let bin = dir.path().join("blob.dat");
    std::fs::write(&bin, [0u8, 159, 146, 150]).unwrap();
    let err = run(&reg, &mut ctx, "read", json!({"filePath": bin.to_str().unwrap()})).unwrap_err();
    assert!(err.to_string().contains("binary"));

    std::fs::create_dir(dir.path().join("sub")).unwrap();
    std::fs::write(dir.path().join("sub/x.txt"), "x").unwrap();
    let out = run(&reg, &mut ctx, "read", json!({"filePath": dir.path().join("sub").to_str().unwrap()})).unwrap();
    assert!(out.output.contains("<type>directory</type>"));
    assert!(out.output.contains("x.txt"));
}

#[test]
fn write_creates_nested_paths() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let target = dir.path().join("a/b/c.txt");
    run(&reg, &mut ctx, "write", json!({"filePath": target.to_str().unwrap(), "content": "hello"})).unwrap();
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "hello");
}

/// T30 (T29 queue finding 6, measured 2026-08-12): an overwrite that
/// destroyed content says how much. The guard is untouched; this is the
/// missing trace, since the model that did it read the file first and was
/// allowed through correctly.
#[test]
fn write_over_existing_content_reports_the_bytes_it_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());

    // The eval-task-5 shape: a 30-byte needle file overwritten with 8.
    let needle = dir.path().join("beta.txt");
    std::fs::write(&needle, "the needle lives on line two\n\n").unwrap();
    assert_eq!(std::fs::metadata(&needle).unwrap().len(), 30);
    run(&reg, &mut ctx, "read", json!({"filePath": needle.to_str().unwrap()})).unwrap();
    let out = run(
        &reg,
        &mut ctx,
        "write",
        json!({"filePath": needle.to_str().unwrap(), "content": "beta.txt"}),
    )
    .unwrap();
    assert!(
        out.output.contains("(8 bytes, replaced 30 bytes of prior content)"),
        "{}",
        out.output
    );

    // A new file destroys nothing, and says nothing.
    let fresh = dir.path().join("fresh.txt");
    let out = run(
        &reg,
        &mut ctx,
        "write",
        json!({"filePath": fresh.to_str().unwrap(), "content": "hello"}),
    )
    .unwrap();
    assert!(out.output.starts_with("Created "), "{}", out.output);
    assert!(out.output.contains("(5 bytes)"), "{}", out.output);
    assert!(!out.output.contains("replaced"), "{}", out.output);

    // Neither does replacing an EMPTY file: there was no prior content.
    let empty = dir.path().join("empty.txt");
    std::fs::write(&empty, "").unwrap();
    run(&reg, &mut ctx, "read", json!({"filePath": empty.to_str().unwrap()})).unwrap();
    let out = run(
        &reg,
        &mut ctx,
        "write",
        json!({"filePath": empty.to_str().unwrap(), "content": "now it has content"}),
    )
    .unwrap();
    assert!(out.output.starts_with("Overwrote "), "{}", out.output);
    assert!(!out.output.contains("replaced"), "{}", out.output);
}

// --------------------------------------------------------- T19 (P2)
// write's read-first rule: the prompt has always promised "this tool will
// fail if you did not read the file first"; now it does.

#[test]
fn write_unread_existing_file_fails() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let target = dir.path().join("existing.txt");
    std::fs::write(&target, "original").unwrap();
    let err = run(
        &reg,
        &mut ctx,
        "write",
        json!({"filePath": target.to_str().unwrap(), "content": "clobbered"}),
    )
    .unwrap_err();
    assert!(
        err.to_string().contains("has not been read in this session"),
        "{err}"
    );
    assert!(
        err.to_string().contains("use edit for targeted changes"),
        "{err}"
    );
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "original");
}

#[test]
fn write_after_read_succeeds_and_new_files_are_unaffected() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let target = dir.path().join("existing.txt");
    std::fs::write(&target, "original").unwrap();
    // Read arms the check for this exact file.
    run(&reg, &mut ctx, "read", json!({"filePath": target.to_str().unwrap()})).unwrap();
    run(
        &reg,
        &mut ctx,
        "write",
        json!({"filePath": target.to_str().unwrap(), "content": "updated"}),
    )
    .unwrap();
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "updated");
    // A brand-new file needs no read.
    let fresh = dir.path().join("fresh.txt");
    run(
        &reg,
        &mut ctx,
        "write",
        json!({"filePath": fresh.to_str().unwrap(), "content": "new"}),
    )
    .unwrap();
    // And a successful write knows what it wrote: overwriting its own
    // output needs no re-read.
    run(
        &reg,
        &mut ctx,
        "write",
        json!({"filePath": fresh.to_str().unwrap(), "content": "new2"}),
    )
    .unwrap();
    assert_eq!(std::fs::read_to_string(&fresh).unwrap(), "new2");
}

#[test]
fn write_read_first_agrees_across_path_spellings() {
    // Read via absolute path, write via relative: canonicalization makes
    // the spellings agree.
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let target = dir.path().join("same.txt");
    std::fs::write(&target, "v1").unwrap();
    run(&reg, &mut ctx, "read", json!({"filePath": target.to_str().unwrap()})).unwrap();
    run(&reg, &mut ctx, "write", json!({"filePath": "same.txt", "content": "v2"})).unwrap();
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "v2");
}

#[test]
fn edit_arms_write_and_works_standalone_on_unread_files() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let target = dir.path().join("code.rs");
    std::fs::write(&target, "fn main() {}").unwrap();
    // edit needs no prior read (it reads the file itself)...
    run(
        &reg,
        &mut ctx,
        "edit",
        json!({"filePath": target.to_str().unwrap(), "oldString": "main", "newString": "start"}),
    )
    .unwrap();
    // ...and having read it, it arms write's check.
    run(
        &reg,
        &mut ctx,
        "write",
        json!({"filePath": target.to_str().unwrap(), "content": "fn start() {}\n"}),
    )
    .unwrap();
}

#[test]
fn read_binary_denial_names_bash_inspection() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let refuse = |ctx: &mut _, name: &str| {
        let target = dir.path().join(name);
        std::fs::write(&target, b"\x1f\x8b\x08\x00binary\x00stuff").unwrap();
        let err = run(&reg, ctx, "read", json!({"filePath": target.to_str().unwrap()}))
            .unwrap_err()
            .to_string();
        assert!(err.contains("Cannot read binary file"), "{err}");
        err
    };

    // An unknown binary type keeps the pre-T31 sentence, byte-identical.
    let err = refuse(&mut ctx, "blob.dat");
    assert!(
        err.ends_with("Inspect it with bash instead (e.g. file, unzip -l, strings)."),
        "{err}"
    );
    let err = refuse(&mut ctx, "noext");
    assert!(err.contains("Inspect it with bash instead"), "{err}");

    // T31 (D3): known types get a remedy they can actually run. The PDF
    // branch is GONE as of T54, deliberately: a PDF is no longer refused,
    // it is read, so there is no hint to give. Garbage with a .pdf name
    // now fails as an unreadable PDF rather than as a binary file, which
    // is the T54 P1 sentence and is asserted with the others there.
    let err = refuse(&mut ctx, "bundle.zip");
    assert!(err.contains("unzip -l"), "{err}");
    let err = refuse(&mut ctx, "blob.gz");
    assert!(err.contains("zcat"), "{err}");
    let err = refuse(&mut ctx, "shot.png");
    assert!(err.contains("cannot see images"), "{err}");
    assert!(!err.contains("strings"), "{err}");
}

#[test]
fn edit_unique_replace_all_and_errors() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("e.txt");
    std::fs::write(&f, "foo bar foo").unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let fp = f.to_str().unwrap();

    // ambiguous without replaceAll
    let err = run(&reg, &mut ctx, "edit", json!({"filePath": fp, "oldString": "foo", "newString": "baz"})).unwrap_err();
    assert!(err.to_string().contains("2 times"));

    // replaceAll
    run(&reg, &mut ctx, "edit", json!({"filePath": fp, "oldString": "foo", "newString": "baz", "replaceAll": true})).unwrap();
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "baz bar baz");

    // unique
    run(&reg, &mut ctx, "edit", json!({"filePath": fp, "oldString": "bar", "newString": "qux"})).unwrap();
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "baz qux baz");

    // not found
    let err = run(&reg, &mut ctx, "edit", json!({"filePath": fp, "oldString": "zzz", "newString": "y"})).unwrap_err();
    assert!(err.to_string().contains("not found"));
}

#[test]
fn bash_output_exit_code_and_timeout() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());

    let out = run(&reg, &mut ctx, "bash", json!({"command": "echo hi; echo err >&2"})).unwrap();
    assert!(out.output.contains("hi"));
    assert!(out.output.contains("err"));

    let out = run(&reg, &mut ctx, "bash", json!({"command": "exit 3"})).unwrap();
    assert!(out.output.contains("(exit code 3)"));

    let out = run(&reg, &mut ctx, "bash", json!({"command": "sleep 5", "timeout": 200})).unwrap();
    assert!(out.output.contains("timed out"));

    // workdir respected
    let out = run(&reg, &mut ctx, "bash", json!({"command": "pwd", "workdir": dir.path().to_str().unwrap()})).unwrap();
    assert!(out.output.contains(dir.path().file_name().unwrap().to_str().unwrap()));
}

/// v046 K: one line of 30 MB is read in bounded memory and shown cut at
/// 2000 chars with the usual marker (Phase R: a line over 1 GiB panicked
/// on i686). The file is generated in a temp dir, never in the tree.
#[test]
fn read_one_huge_line_is_cut_with_the_marker() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("one-line.txt");
    let mut body = vec![b'q'; 30_000_000];
    body.extend(b"\nsecond\n");
    std::fs::write(&f, &body).unwrap();
    drop(body);
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let out = run(&reg, &mut ctx, "read", json!({"filePath": f.to_str().unwrap()})).unwrap();
    let want = format!("1: {}... (line truncated to 2000 chars)\n2: second\n", "q".repeat(2000));
    assert!(out.output.contains(&want), "{}", &out.output[..100]);
    assert!(out.output.contains("(End of file - total 2 lines)"));
}

/// v046 K follow-up (independent check): a line cut at the 8,004-byte
/// keep whose kept bytes end in `\r` is still shown truncated, with the
/// marker, and is not recorded as shown whole.
#[test]
fn read_line_cut_at_a_run_of_cr_keeps_the_marker() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("cr.txt");
    for crs in 1..=4usize {
        // 2000 four-byte chars = 8000 bytes, then CRs across the 8,004 cut.
        let mut body = "\u{1f600}".repeat(2000).into_bytes();
        body.extend(b"\r".repeat(crs));
        body.extend(b"more text past the cut\nsecond\n");
        std::fs::write(&f, &body).unwrap();
        let meta = std::fs::metadata(&f).unwrap();
        let reg = Registry::standard();
        let mut ctx = ctx_in(dir.path());
        let out = run(&reg, &mut ctx, "read", json!({"filePath": f.to_str().unwrap()})).unwrap();
        let want = format!("1: {}... (line truncated to 2000 chars)\n2: second\n", "\u{1f600}".repeat(2000));
        assert!(out.output.contains(&want), "crs {crs}: {}", out.output.chars().take(80).collect::<String>());
        assert_eq!(
            ctx.shown_state(&f, 1, 1, meta.len(), meta.modified().ok()),
            ShownState::Withheld { line: 1 },
            "crs {crs}"
        );
    }
}

/// v046 K: a stream over the 8 MiB keep is drained to EOF and shown as its
/// head, one marker line and its tail; the exit-code line follows as
/// before. Before K, output past 1 GiB panicked on i686 (Phase R); this
/// stays small (20 MB) so it runs on every gate.
#[test]
fn bash_output_over_the_keep_shows_the_marker_and_the_exit_code() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let cmd = "head -c 20000000 /dev/zero | tr '\\0' x; echo err >&2; exit 3";
    let out = run(&reg, &mut ctx, "bash", json!({"command": cmd})).unwrap();
    assert!(out.output.contains("[... 19985000 bytes of output omitted ...]\n"), "{}", &out.output[..200]);
    assert!(out.output.ends_with("\nerr\n(exit code 3)"), "{}", &out.output[out.output.len() - 200..]);
    // Under the registry's cap: nothing more is cut, so the marker is seen.
    assert!(!out.output.contains("(output truncated"));
}

/// v046 K: a silent command that exits 0 over the keep still says what was
/// dropped (Phase R: before K the result was cut at 1 GiB without a word).
#[test]
fn bash_silent_exit_zero_over_the_keep_shows_the_marker() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let cmd = "head -c 9000000 /dev/zero | tr '\\0' x";
    let out = run(&reg, &mut ctx, "bash", json!({"command": cmd})).unwrap();
    let marker = "\n[... 8985000 bytes of output omitted ...]\n";
    assert_eq!(out.output, format!("{}{marker}{}", "x".repeat(7_500), "x".repeat(7_500)));
}

/// v046 K: with both streams over the keep and the registry cutting the
/// result, both marker lines survive the registry's head+tail cut.
#[test]
fn bash_both_streams_over_the_keep_keep_both_markers() {
    let dir = tempfile::tempdir().unwrap();
    let mut reg = Registry::standard();
    reg.set_context_window(Some(8_000)); // cap 8000: 2000 chars per side
    let mut ctx = ctx_in(dir.path());
    let cmd = "head -c 9000000 /dev/zero | tr '\\0' o; head -c 9000000 /dev/zero | tr '\\0' e >&2; exit 1";
    let out = run(&reg, &mut ctx, "bash", json!({"command": cmd})).unwrap();
    assert!(out.output.contains("[... 8996000 bytes of output omitted ...]"), "{}", out.output);
    assert!(out.output.contains("[... 8996000 bytes of error output omitted ...]"), "{}", out.output);
    assert!(out.output.ends_with("(exit code 1)"));
}

/// v046 K: the session key crossing the head cut is dropped with the
/// middle, not shown in part; the registry's redaction still runs on the
/// whole kept text after the cut.
#[test]
fn bash_cut_does_not_half_show_the_session_key() {
    let dir = tempfile::tempdir().unwrap();
    let key = "placeholder-not-a-real-key-1234";
    let mut reg = Registry::standard();
    reg.set_redaction_key(Some(key.into()));
    let mut ctx = ctx_in(dir.path());
    // Head cut at 7500 chars (cap 30000 / 4); the key starts 10 before it.
    let cmd = format!(
        "printf '%7490s' '' | tr ' ' a; printf '{key}'; head -c 9000000 /dev/zero | tr '\\0' b; printf '{key}'"
    );
    let out = run(&reg, &mut ctx, "bash", json!({"command": cmd})).unwrap();
    assert!(!out.output.contains("placeholder"), "{}", &out.output[7_400..7_600]);
    assert!(out.output.starts_with(&format!("{}\n[... ", "a".repeat(7_490))));
    // The tail's whole key is kept and redacted by the registry.
    assert!(out.output.ends_with("b[redacted]"), "{}", &out.output[out.output.len() - 100..]);
}

/// T31 (H2, operator dogfood 2026-08-14, eval task 6): the model filled the
/// optional workdir in with "", which reached the spawn verbatim and failed
/// with "No such file or directory (os error 2)"; it then parroted that
/// error into its next call's arguments. Empty means absent.
#[test]
fn bash_empty_workdir_falls_back_to_cwd() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let leaf = dir.path().file_name().unwrap().to_str().unwrap();

    for empty in ["", "   ", "\t\n"] {
        let out = run(
            &reg,
            &mut ctx,
            "bash",
            json!({"command": "pwd", "workdir": empty}),
        )
        .unwrap_or_else(|e| panic!("workdir {empty:?} must not fail the spawn: {e}"));
        assert!(
            !out.output.contains("failed to spawn shell"),
            "workdir {empty:?}: {}",
            out.output
        );
        assert!(out.output.contains(leaf), "workdir {empty:?}: {}", out.output);
    }

    // A real workdir is still honored, and a bogus one still fails loudly
    // rather than being silently swallowed by the new fallback.
    let sub = dir.path().join("sub");
    std::fs::create_dir(&sub).unwrap();
    let out = run(
        &reg,
        &mut ctx,
        "bash",
        json!({"command": "pwd", "workdir": sub.to_str().unwrap()}),
    )
    .unwrap();
    assert!(out.output.contains("sub"), "{}", out.output);
    let bogus = run(
        &reg,
        &mut ctx,
        "bash",
        json!({"command": "pwd", "workdir": "/no/such/dir/anywhere"}),
    );
    assert!(bogus.is_err(), "a named but missing workdir must still error");
}

// --- v044 W: bash workdir outside the project (design (c)) -----------------

fn canon(p: &std::path::Path) -> String {
    p.canonicalize().unwrap().to_str().unwrap().to_string()
}

/// "/" and ".." run in cwd; the result starts with the note line, and the
/// command's own output follows unchanged.
#[test]
fn bash_workdir_root_or_ancestor_runs_in_cwd_with_note() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let cwd = dir.path().display().to_string();
    for given in ["/", ".."] {
        let out = run(&reg, &mut ctx, "bash", json!({"command": "pwd", "workdir": given})).unwrap();
        assert_eq!(
            out.output,
            format!(
                "(workdir \"{given}\" is outside the project directory {cwd}; the command ran in {cwd} instead)\n{}\n",
                canon(dir.path())
            )
        );
    }
}

/// An absolute workdir inside cwd (Llama-3.1-8B's usual call) gives the
/// same bytes as v0.42.0: the command's output and nothing else.
#[test]
fn bash_workdir_absolute_inside_is_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let sub = dir.path().join("sub");
    std::fs::create_dir(&sub).unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let out = run(
        &reg,
        &mut ctx,
        "bash",
        json!({"command": "pwd; echo hi >&2; exit 2", "workdir": sub.to_str().unwrap()}),
    )
    .unwrap();
    assert_eq!(out.output, format!("{}\nhi\n(exit code 2)", canon(&sub)));
}

/// An existing directory outside the project that is not an ancestor (a
/// deliberate /tmp-style workdir) gives the same bytes as v0.42.0. The
/// test's own cwd sits under /tmp, which makes /tmp itself an ancestor
/// here, so a sibling temp dir stands in for it.
#[test]
fn bash_workdir_other_outside_dir_is_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let out = run(
        &reg,
        &mut ctx,
        "bash",
        json!({"command": "pwd", "workdir": elsewhere.path().to_str().unwrap()}),
    )
    .unwrap();
    assert_eq!(out.output, format!("{}\n", canon(elsewhere.path())));
}

/// A missing workdir is refused before the approval prompt and the spawn,
/// and before the -p mutation refusal, with a message naming it.
#[test]
fn bash_workdir_missing_is_refused_before_prompt_and_spawn() {
    use temur::tools::{ApprovalAnswer, ApprovalRequest};
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let asked = std::rc::Rc::new(std::cell::Cell::new(0u32));
    let count = std::rc::Rc::clone(&asked);
    ctx.approver = Some(Box::new(move |_: &ApprovalRequest| {
        count.set(count.get() + 1);
        ApprovalAnswer::AllowOnce
    }));
    // v046 B1: a path through a file (ENOTDIR) is refused the same way.
    std::fs::write(dir.path().join("f.txt"), "x").unwrap();
    for given in ["nope", "/no/such/dir/anywhere", "f.txt/x"] {
        let err = run(
            &reg,
            &mut ctx,
            "bash",
            json!({"command": "touch ran.txt", "workdir": given}),
        )
        .unwrap_err();
        assert_eq!(
            err.to_string(),
            format!("workdir \"{given}\" does not exist or is not a directory. Leave workdir out to run the command in the current directory.")
        );
    }
    assert_eq!(asked.get(), 0, "no approval prompt for a missing or ENOTDIR workdir");
    assert!(!dir.path().join("ran.txt").exists(), "nothing spawned");

    let mut ctx = ctx_in(dir.path());
    ctx.refuse_mutations = true;
    let err = run(&reg, &mut ctx, "bash", json!({"command": "true", "workdir": "nope"})).unwrap_err();
    assert!(err.to_string().starts_with("workdir \"nope\" does not exist"), "{err}");
}

#[test]
fn glob_matches_and_sorts() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.rs"), "x").unwrap();
    std::fs::write(dir.path().join("b.txt"), "x").unwrap();
    std::fs::create_dir(dir.path().join("sub")).unwrap();
    std::fs::write(dir.path().join("sub/c.rs"), "x").unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());

    let out = run(&reg, &mut ctx, "glob", json!({"pattern": "**/*.rs"})).unwrap();
    assert!(out.output.contains("a.rs"));
    assert!(out.output.contains("c.rs"));
    assert!(!out.output.contains("b.txt"));

    let out = run(&reg, &mut ctx, "glob", json!({"pattern": "*.nope"})).unwrap();
    assert_eq!(out.output, "No files found");
}

/// T59: a comma outside braces is read as a list of alternatives. The
/// first pattern is the exact shape 7 of 10 parent task 5 runs sent.
#[test]
fn glob_comma_joined_pattern_finds_the_files_it_names() {
    let dir = tempfile::tempdir().unwrap();
    for f in ["alpha.txt", "beta.txt", "gamma.txt", "notes.md", "a.txt", "a,b.txt"] {
        std::fs::write(dir.path().join(f), "x").unwrap();
    }
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let closing = "(comma-separated pattern read as 3 alternatives)";

    let out = run(&reg, &mut ctx, "glob", json!({"pattern": "alpha.txt,beta.txt,gamma.txt"}))
        .unwrap();
    for f in ["alpha.txt", "beta.txt", "gamma.txt"] {
        assert!(out.output.contains(f), "{f} missing from:\n{}", out.output);
    }
    assert!(!out.output.contains("notes.md"));
    assert!(!out.output.contains("No files found"));
    assert!(out.output.ends_with(closing), "{}", out.output);
    // The title stays the raw pattern: the transcript shows what was sent.
    assert_eq!(out.title, "alpha.txt,beta.txt,gamma.txt");

    // Braces are globset's own alternation; the comma inside them is not
    // ours to read and no closing line is added.
    let out = run(&reg, &mut ctx, "glob", json!({"pattern": "*.{txt,md}"})).unwrap();
    assert!(out.output.contains("alpha.txt"));
    assert!(out.output.contains("notes.md"));
    assert!(!out.output.contains("comma-separated"), "{}", out.output);

    // The literal pattern is still in the set: a file really named a,b.txt
    // is found by a,b.txt, and the line counts the two pieces it also tried.
    let out = run(&reg, &mut ctx, "glob", json!({"pattern": "a,b.txt"})).unwrap();
    let lines: Vec<&str> = out.output.lines().collect();
    assert_eq!(lines.len(), 2, "one hit and the closing line:\n{}", out.output);
    assert!(lines[0].ends_with("/a,b.txt"), "{}", out.output);
    assert_eq!(lines[1], "(comma-separated pattern read as 2 alternatives)");

    // Spaces after the commas are trimmed away.
    let out = run(&reg, &mut ctx, "glob", json!({"pattern": "alpha.txt, gamma.txt"})).unwrap();
    assert!(out.output.contains("alpha.txt"));
    assert!(out.output.contains("gamma.txt"));
    assert!(!out.output.contains("beta.txt"));

    // An empty piece is dropped, not an error.
    let out = run(&reg, &mut ctx, "glob", json!({"pattern": "a.txt,"})).unwrap();
    assert!(out.output.contains("a.txt"));
    assert!(out.output.ends_with("(comma-separated pattern read as 1 alternative)"), "{}", out.output);

    // Nothing named: the search still finished, and the line still says
    // how the pattern was read.
    let out = run(&reg, &mut ctx, "glob", json!({"pattern": "x.nope,y.nope"})).unwrap();
    assert_eq!(
        out.output,
        "No files found\n(comma-separated pattern read as 2 alternatives)"
    );
}

/// T59 Layer B: temur has no Task tool, so glob and grep no longer send
/// an open-ended search to one. bash.txt's "TodoWrite or Task tools"
/// lines are half true (todowrite exists) and are left as they are.
#[test]
fn glob_and_grep_descriptions_name_no_task_tool() {
    let defs = Registry::standard().definitions();
    for name in ["glob", "grep"] {
        let d = defs.iter().find(|d| d.name == name).unwrap();
        assert!(!d.description.contains("Task tool"), "{name}: {}", d.description);
    }
}

#[test]
fn grep_regex_include_and_binary_skip() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.rs"), "fn main() {}\nlet x = 42;\n").unwrap();
    std::fs::write(dir.path().join("b.txt"), "main street\n").unwrap();
    std::fs::write(dir.path().join("bin.dat"), [0u8, 1, 2]).unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());

    let out = run(&reg, &mut ctx, "grep", json!({"pattern": "ma.n"})).unwrap();
    assert!(out.output.contains("a.rs:1:"));
    assert!(out.output.contains("b.txt:1:"));

    let out = run(&reg, &mut ctx, "grep", json!({"pattern": "main", "include": "*.rs"})).unwrap();
    assert!(out.output.contains("a.rs"));
    assert!(!out.output.contains("b.txt"));

    let err = run(&reg, &mut ctx, "grep", json!({"pattern": "("})).unwrap_err();
    assert!(matches!(err, ToolError::InvalidInput(_)));
}

#[test]
fn grep_include_comma_list_is_an_alternation() {
    // F24 (laptop dogfood 2026-09-28): the model wrote "README.md,*.py",
    // which globset reads as one glob with a literal comma.
    let dir = tempfile::tempdir().unwrap();
    for f in ["README.md", "x.py", "y.txt"] {
        std::fs::write(dir.path().join(f), "fetch_rows\n").unwrap();
    }
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());

    // A space after a comma is a literal inside the braces too.
    for include in ["README.md,*.py", "{README.md,*.py}", "*.py, README.md", " README.md , *.py "] {
        let out = run(&reg, &mut ctx, "grep", json!({"pattern": "fetch_rows", "include": include})).unwrap();
        assert!(out.output.starts_with("Found 2"), "{include}: {}", out.output);
        assert!(out.output.contains("README.md"), "{include}: {}", out.output);
        assert!(out.output.contains("x.py"), "{include}: {}", out.output);
        assert!(!out.output.contains("y.txt"), "{include}: {}", out.output);
    }
}

#[test]
fn grep_include_that_matches_no_file_says_so() {
    // F24: an include that turned every file away answered GREP_NO_MATCHES,
    // a finished search's answer, for a tree nobody searched.
    let dir = tempfile::tempdir().unwrap();
    for f in ["README.md", "x.py", "y.txt"] {
        std::fs::write(dir.path().join(f), "fetch_rows\n").unwrap();
    }
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());

    let out = run(&reg, &mut ctx, "grep", json!({"pattern": "fetch_rows", "include": "*.zzz"})).unwrap();
    assert!(out.output.contains("matched none of the 3 files"), "{}", out.output);
    assert!(out.output.contains("nothing was searched"), "{}", out.output);
    assert!(!out.output.contains(temur::tools::GREP_NO_MATCHES), "{}", out.output);

    // A filter that passed files and a search that found nothing is still
    // the old answer.
    let out = run(&reg, &mut ctx, "grep", json!({"pattern": "absent", "include": "*.py"})).unwrap();
    assert_eq!(out.output, temur::tools::GREP_NO_MATCHES);

    // Nothing walked, nothing to say.
    let empty = tempfile::tempdir().unwrap();
    let mut ctx = ctx_in(empty.path());
    let out = run(&reg, &mut ctx, "grep", json!({"pattern": "fetch_rows", "include": "*.zzz"})).unwrap();
    assert_eq!(out.output, temur::tools::GREP_NO_MATCHES);

    // One file walked is "1 file".
    let single = tempfile::tempdir().unwrap();
    std::fs::write(single.path().join("x.py"), "fetch_rows\n").unwrap();
    let mut ctx = ctx_in(single.path());
    let out = run(&reg, &mut ctx, "grep", json!({"pattern": "fetch_rows", "include": "*.zzz"})).unwrap();
    assert!(out.output.contains("matched none of the 1 file under"), "{}", out.output);
}

// --- T62 P1(a): grep searches a document as text ---------------------------

#[test]
fn a_compressed_pdf_is_searched_as_text_not_as_bytes() {
    // sample-resume.pdf is flate-compressed and carries NULs in its first
    // 4 KB, so the byte path skipped it entirely and answered "No matches
    // found" for text that is plainly in the document.
    let dir = tempfile::tempdir().unwrap();
    std::fs::copy(office_fixture("sample-resume.pdf"), dir.path().join("resume.pdf")).unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());

    let out = run(&reg, &mut ctx, "grep", json!({"pattern": "Jordan"})).unwrap();
    assert!(out.output.contains("resume.pdf:"), "{}", out.output);
    assert!(!out.output.contains("No matches found"), "{}", out.output);
}

#[test]
fn the_line_number_grep_reports_is_one_read_offset_accepts() {
    // The whole point of (a): a model can act on the number. grep's line N
    // and read's offset=N must name the same line of the same extracted
    // text, so the number is taken from grep and handed to read.
    let dir = tempfile::tempdir().unwrap();
    std::fs::copy(office_fixture("sample-resume.pdf"), dir.path().join("resume.pdf")).unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());

    let out = run(&reg, &mut ctx, "grep", json!({"pattern": "Experience"})).unwrap();
    let line = out
        .output
        .lines()
        .find(|l| l.contains("resume.pdf:"))
        .expect("a match line");
    // "<path>:<lineno>: <text>"
    let lineno: u64 = line
        .split(':')
        .nth(1)
        .and_then(|n| n.trim().parse().ok())
        .unwrap_or_else(|| panic!("no line number in {line}"));

    let back = run(
        &reg,
        &mut ctx,
        "read",
        json!({"filePath": dir.path().join("resume.pdf").to_str().unwrap(),
               "offset": lineno, "limit": 1}),
    )
    .unwrap();
    assert!(
        back.output.contains("Experience"),
        "grep said line {lineno} but read at that offset shows:\n{}",
        back.output
    );
}

#[test]
fn a_document_grep_cannot_extract_is_skipped_not_an_error() {
    // Extraction failure must not fail the grep: the rest of the walk is still
    // searched and the result is not an error. What it must NOT be is silent,
    // which is the whole point of the disclosure below.
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("broken.pdf"), b"%PDF-1.4\nnot really a pdf\n").unwrap();
    std::fs::write(dir.path().join("notes.txt"), "findme here\n").unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());

    let out = run(&reg, &mut ctx, "grep", json!({"pattern": "findme"})).unwrap();
    assert!(out.output.contains("notes.txt:1:"), "{}", out.output);
    assert!(out.output.contains("Found 1 matches"), "{}", out.output);
    // Matches and a skip both appear, and the skip never reads as a match.
    assert!(
        out.output.contains(
            "1 document file could not be read as text and was skipped; read it to see the error."
        ),
        "{}",
        out.output
    );
}

#[test]
fn a_document_that_cannot_be_read_as_text_is_disclosed() {
    // The residue (a) leaves: a document grep could not turn into text is the
    // only document it still skips, and answering "No matches found" for it is
    // the same false answer the raw-byte skip used to give.
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("broken.pdf"), b"%PDF-1.4\nnot really a pdf\n").unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());

    let out = run(&reg, &mut ctx, "grep", json!({"pattern": "backlog"})).unwrap();
    assert!(out.output.contains("No matches found"), "{}", out.output);
    assert!(
        out.output.contains(
            "1 document file could not be read as text and was skipped; read it to see the error."
        ),
        "{}",
        out.output
    );
}

#[test]
fn the_unreadable_document_disclosure_agrees_in_number() {
    // Both forms pinned either side of the boundary.
    for (count, want) in [
        (1usize, "1 document file could not be read as text and was skipped; read it to see the error."),
        (2usize, "2 document files could not be read as text and were skipped; read one to see the error."),
    ] {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..count {
            std::fs::write(dir.path().join(format!("b{i}.pdf")), b"%PDF-1.4\nnope\n").unwrap();
        }
        let reg = Registry::standard();
        let mut ctx = ctx_in(dir.path());
        let out = run(&reg, &mut ctx, "grep", json!({"pattern": "anything"})).unwrap();
        assert!(out.output.contains(want), "count {count}: {}", out.output);
    }
}

#[test]
fn a_readable_document_is_never_counted_as_unreadable() {
    // sample-resume.pdf is now SEARCHED, not skipped, so it must not appear in
    // the unreadable count. The inverse of the candidate-(b) test it replaces.
    let dir = tempfile::tempdir().unwrap();
    std::fs::copy(office_fixture("sample-resume.pdf"), dir.path().join("resume.pdf")).unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());

    let out = run(&reg, &mut ctx, "grep", json!({"pattern": "Jordan"})).unwrap();
    assert!(out.output.contains("resume.pdf:"), "{}", out.output);
    assert!(!out.output.contains("could not be read as text"), "{}", out.output);
}

#[test]
fn a_non_document_binary_is_still_skipped_by_bytes() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.o"), [0u8, 1, 2, 3]).unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());

    let out = run(&reg, &mut ctx, "grep", json!({"pattern": "anything"})).unwrap();
    // Exactly "No matches found": a non-document binary is skipped by bytes and
    // is NOT counted as an unreadable document.
    assert_eq!(out.output, "No matches found", "{}", out.output);
}

// --- T53 P1: a walk can be interrupted, and cannot run forever (D21) -------
//
// The shipped constants are deliberately large, so every limit test injects
// its own through ToolCtx::walk_limits rather than lowering them.

/// Files spread over a few directories, so the walk visits directory
/// entries as well as file entries.
fn generated_tree(root: &std::path::Path, files: usize) {
    let per_dir = 100;
    for i in 0..files {
        let d = root.join(format!("d{}", i / per_dir));
        if i % per_dir == 0 {
            std::fs::create_dir_all(&d).unwrap();
        }
        std::fs::write(d.join(format!("f{i}.txt")), "needle here\n").unwrap();
    }
}

#[test]
fn glob_cancel_before_walk_is_bash_shaped_interruption() {
    let dir = tempfile::tempdir().unwrap();
    generated_tree(dir.path(), 20);
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    ctx.cancel.set();

    let err = run(&reg, &mut ctx, "glob", json!({"pattern": "**/*.txt"})).unwrap_err();
    // bash's shape for an Esc mid-command: an error result carrying the
    // partial output and the same marker. Nothing was walked, so the
    // marker stands alone; "No files found" would claim a finished search.
    match err {
        ToolError::Failed(msg) => assert_eq!(msg, "(interrupted by user)"),
        other => panic!("expected Failed, got {other:?}"),
    }
}

#[test]
fn grep_cancel_before_walk_is_bash_shaped_interruption() {
    let dir = tempfile::tempdir().unwrap();
    generated_tree(dir.path(), 20);
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    ctx.cancel.set();

    let err = run(&reg, &mut ctx, "grep", json!({"pattern": "needle"})).unwrap_err();
    match err {
        ToolError::Failed(msg) => assert_eq!(msg, "(interrupted by user)"),
        other => panic!("expected Failed, got {other:?}"),
    }
}

#[test]
fn glob_cancel_midwalk_returns_promptly() {
    // 10,000 files take far longer to walk than the 15 ms the setter
    // sleeps (a warm 93,035-entry walk on this box is 0.7 s, so this tree
    // is tens of ms), which keeps the cancel landing mid-walk with a wide
    // margin. The assertion itself is only the generous wall-clock bound.
    let dir = tempfile::tempdir().unwrap();
    generated_tree(dir.path(), 10_000);
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());

    let token = ctx.cancel.clone();
    let setter = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(15));
        token.set();
    });

    let started = std::time::Instant::now();
    let res = run(&reg, &mut ctx, "glob", json!({"pattern": "**/*.txt"}));
    let elapsed = started.elapsed();
    setter.join().unwrap();

    assert!(
        elapsed < std::time::Duration::from_secs(2),
        "a cancelled walk must return promptly, took {elapsed:?}"
    );
    if let Err(ToolError::Failed(msg)) = &res {
        assert!(msg.ends_with("(interrupted by user)"), "{msg}");
    } else {
        // The walk beat the setter: acceptable, and still bounded above.
        assert!(res.is_ok(), "unexpected error shape: {res:?}");
    }
}

#[test]
fn glob_entries_cap_returns_partial_hits_and_closing_line() {
    let dir = tempfile::tempdir().unwrap();
    generated_tree(dir.path(), 50);
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    ctx.walk_limits = Some(WalkLimits {
        max_entries: 6,
        deadline: std::time::Duration::from_secs(30),
    });

    let out = run(&reg, &mut ctx, "glob", json!({"pattern": "**/*.txt"})).unwrap();
    assert!(out.output.contains("search stopped after"), "{}", out.output);
    assert!(out.output.contains("entries under"), "{}", out.output);
    assert!(
        out.output.contains("narrow the path or pattern"),
        "{}",
        out.output
    );
    let listed = out.output.lines().filter(|l| l.ends_with(".txt")).count();
    assert!(
        listed > 0 && listed < 50,
        "expected a partial listing, got {listed} of 50"
    );
}

#[test]
fn glob_deadline_returns_closing_line() {
    let dir = tempfile::tempdir().unwrap();
    generated_tree(dir.path(), 20);
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    // A zero deadline trips on the first entry, deterministically.
    ctx.walk_limits = Some(WalkLimits {
        max_entries: u64::MAX,
        deadline: std::time::Duration::ZERO,
    });

    let out = run(&reg, &mut ctx, "glob", json!({"pattern": "**/*.txt"})).unwrap();
    assert!(out.output.contains("search stopped after 0 s"), "{}", out.output);
    // A search cut short never claims it found nothing.
    assert!(!out.output.contains("No files found"), "{}", out.output);
}

#[test]
fn grep_entries_cap_returns_partial_matches_and_closing_line() {
    let dir = tempfile::tempdir().unwrap();
    generated_tree(dir.path(), 50);
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    ctx.walk_limits = Some(WalkLimits {
        max_entries: 6,
        deadline: std::time::Duration::from_secs(30),
    });

    let out = run(&reg, &mut ctx, "grep", json!({"pattern": "needle"})).unwrap();
    assert!(out.output.contains("search stopped after"), "{}", out.output);
    assert!(
        out.output.contains("narrow the path or pattern"),
        "{}",
        out.output
    );
    let hits = out.output.lines().filter(|l| l.contains("needle here")).count();
    assert!(hits > 0 && hits < 50, "expected partial matches, got {hits}");
}

#[test]
fn grep_deadline_returns_closing_line() {
    let dir = tempfile::tempdir().unwrap();
    generated_tree(dir.path(), 20);
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    ctx.walk_limits = Some(WalkLimits {
        max_entries: u64::MAX,
        deadline: std::time::Duration::ZERO,
    });

    let out = run(&reg, &mut ctx, "grep", json!({"pattern": "needle"})).unwrap();
    assert!(out.output.contains("search stopped after 0 s"), "{}", out.output);
    assert!(!out.output.contains("No matches found"), "{}", out.output);
}

#[test]
fn guard_denied_paths_stay_absent_from_a_truncated_walk() {
    // T18 order is unchanged by T53: the guard is consulted for every
    // visited entry, so stopping early can never leak one. Proven both
    // ways: guarded plus a tripped limit hides the key, and a keyless ctx
    // over the same tree still finds it (so the file really is reachable).
    let (dir, key, _normal, mut ctx) = guarded_ctx();
    let reg = Registry::standard();
    for i in 0..40 {
        std::fs::write(dir.path().join(format!("f{i}.txt")), "bulk needle\n").unwrap();
    }
    ctx.walk_limits = Some(WalkLimits {
        max_entries: 8,
        deadline: std::time::Duration::from_secs(30),
    });

    let out = run(&reg, &mut ctx, "glob", json!({"pattern": "**/*"})).unwrap();
    assert!(out.output.contains("search stopped after"), "{}", out.output);
    assert!(!out.output.contains("api.key"), "{}", out.output);

    let out = run(&reg, &mut ctx, "grep", json!({"pattern": "placeholder-not-a-real"})).unwrap();
    assert!(!out.output.contains("api.key"), "{}", out.output);

    let mut plain = ctx_in(dir.path());
    let out = run(&reg, &mut plain, "glob", json!({"pattern": "**/*.key"})).unwrap();
    assert!(out.output.contains(key.to_str().unwrap()), "{}", out.output);
}

#[test]
fn todo_write_then_read_via_ctx() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    run(&reg, &mut ctx, "todowrite", json!({"todos": [
        {"content": "port tools", "status": "completed"},
        {"content": "agent loop", "status": "pending"}
    ]})).unwrap();
    assert_eq!(ctx.todos.len(), 2);
    let out = run(&reg, &mut ctx, "todoread", json!({})).unwrap();
    assert!(out.output.contains("agent loop"));
    assert_eq!(out.title, "1 todos");
}

#[test]
fn registry_unknown_tool_and_bad_input() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let err = run(&reg, &mut ctx, "teleport", json!({})).unwrap_err();
    assert!(err.to_string().contains("unknown tool"));
    let err = run(&reg, &mut ctx, "read", json!({"filepath": "wrong-case"})).unwrap_err();
    assert!(matches!(err, ToolError::InvalidInput(_)));
}

#[test]
fn registry_truncates_oversized_output() {
    struct BigTool;
    impl Tool for BigTool {
        fn name(&self) -> &'static str { "big" }
        fn description(&self) -> &'static str { "emits a lot" }
        fn input_schema(&self) -> serde_json::Value { json!({"type":"object","properties":{}}) }
        fn execute(&self, _i: serde_json::Value, _c: &mut ToolCtx) -> Result<ToolOutput, ToolError> {
            Ok(ToolOutput { title: "big".into(), output: "x".repeat(40_000) })
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::with_tools(vec![Box::new(BigTool)]);
    let mut ctx = ctx_in(dir.path());
    let out = run(&reg, &mut ctx, "big", json!({})).unwrap();
    // No context_window configured: the cap is 30,000 exactly as pre-T19,
    // now kept as a true head + true tail around the T19 marker.
    assert!(out.output.contains(
        "(output truncated: showing the first 15000 and last 15000 of 40000 chars; \
         narrow the command, e.g. grep or head/tail, to see the elided middle)"
    ), "{}", out.output);
    assert!(out.output.len() < 40_000);
}

// --------------------------------------------------------------- T19 (P1)

/// A tool whose output makes head and tail distinguishable: 'a' x 10_000,
/// then 'b' x 10_000, then 'c' x 10_000.
struct AbcTool;
impl Tool for AbcTool {
    fn name(&self) -> &'static str { "abc" }
    fn description(&self) -> &'static str { "emits abc bands" }
    fn input_schema(&self) -> serde_json::Value { json!({"type":"object","properties":{}}) }
    fn execute(&self, _i: serde_json::Value, _c: &mut ToolCtx) -> Result<ToolOutput, ToolError> {
        let mut s = "a".repeat(10_000);
        s.push_str(&"b".repeat(10_000));
        s.push_str(&"c".repeat(10_000));
        Ok(ToolOutput { title: "abc".into(), output: s })
    }
}

#[test]
fn context_scaled_cap_keeps_true_head_and_true_tail() {
    let dir = tempfile::tempdir().unwrap();
    let mut reg = Registry::with_tools(vec![Box::new(AbcTool)]);
    reg.set_context_window(Some(8_000)); // cap 8000: head 4000, tail 4000
    let mut ctx = ctx_in(dir.path());
    let out = run(&reg, &mut ctx, "abc", json!({})).unwrap();
    let marker = "\n\n(output truncated: showing the first 4000 and last 4000 of 30000 chars; \
                  narrow the command, e.g. grep or head/tail, to see the elided middle)\n\n";
    // Exact shape: true head, one marker line, true tail, nothing else.
    assert_eq!(out.output, format!("{}{marker}{}", "a".repeat(4_000), "c".repeat(4_000)));
}

#[test]
fn context_scaled_cap_odd_split_arithmetic_is_exact() {
    // Odd cap: head = cap/2, tail = cap - head, and the marker states both.
    let dir = tempfile::tempdir().unwrap();
    let mut reg = Registry::with_tools(vec![Box::new(AbcTool)]);
    reg.set_context_window(Some(4_001)); // head 2000, tail 2001
    let mut ctx = ctx_in(dir.path());
    let out = run(&reg, &mut ctx, "abc", json!({})).unwrap();
    assert!(out.output.contains("showing the first 2000 and last 2001 of 30000 chars"));
    assert!(out.output.starts_with(&"a".repeat(2_000)));
    assert!(out.output.ends_with(&"c".repeat(2_001)));
    assert!(!out.output.starts_with(&"a".repeat(2_001)), "head must be exactly 2000");
}

#[test]
fn context_window_clamp_floor_and_ceiling() {
    let dir = tempfile::tempdir().unwrap();
    // Floor: a 1000-token window still gets a 4000-char cap.
    let mut reg = Registry::with_tools(vec![Box::new(AbcTool)]);
    reg.set_context_window(Some(1_000));
    let mut ctx = ctx_in(dir.path());
    let out = run(&reg, &mut ctx, "abc", json!({})).unwrap();
    assert!(out.output.contains("showing the first 2000 and last 2000 of 30000 chars"));
    // Ceiling: a huge window never raises the cap above 30,000; under-cap
    // output passes through untouched.
    let mut reg = Registry::with_tools(vec![Box::new(AbcTool)]);
    reg.set_context_window(Some(1_000_000));
    let out = run(&reg, &mut ctx, "abc", json!({})).unwrap();
    assert!(!out.output.contains("(output truncated:"), "30000 chars fit a 30000 cap");
    assert_eq!(out.output.chars().count(), 30_000);
}

#[test]
fn no_window_output_at_cap_passes_untouched() {
    // Exactly-at-cap output is not truncated (strictly-greater rule).
    struct AtCap;
    impl Tool for AtCap {
        fn name(&self) -> &'static str { "atcap" }
        fn description(&self) -> &'static str { "emits exactly 30000" }
        fn input_schema(&self) -> serde_json::Value { json!({"type":"object","properties":{}}) }
        fn execute(&self, _i: serde_json::Value, _c: &mut ToolCtx) -> Result<ToolOutput, ToolError> {
            Ok(ToolOutput { title: "atcap".into(), output: "z".repeat(30_000) })
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::with_tools(vec![Box::new(AtCap)]);
    let mut ctx = ctx_in(dir.path());
    let out = run(&reg, &mut ctx, "atcap", json!({})).unwrap();
    assert_eq!(out.output, "z".repeat(30_000));
}

#[test]
fn definitions_are_complete_and_ordered() {
    let reg = Registry::standard();
    let defs = reg.definitions();
    let names: Vec<&str> = defs.iter().map(|d| d.name.as_str()).collect();
    assert_eq!(
        names,
        vec!["read", "write", "edit", "bash", "glob", "grep", "spreadsheet", "todowrite", "todoread"]
    );
    for d in &defs {
        assert!(!d.description.is_empty(), "{} has empty prompt", d.name);
        assert_eq!(d.input_schema["type"], "object");
    }
}

// --------------------------------------------------------------- T6 (I3)

/// Esc reaches a running bash: token set at ~100 ms kills a 30 s sleep and
/// the result is an error carrying the interruption marker.
#[test]
fn bash_interrupted_by_cancel_token_returns_fast() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());

    let token = ctx.cancel.clone();
    let setter = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(100));
        token.set();
    });

    let start = std::time::Instant::now();
    let err = run(&reg, &mut ctx, "bash", json!({"command": "sleep 30"})).unwrap_err();
    setter.join().unwrap();

    assert!(
        start.elapsed() < std::time::Duration::from_secs(2),
        "interrupt must land within one poll slice (took {:?})",
        start.elapsed()
    );
    assert!(
        err.to_string().contains("(interrupted by user)"),
        "marker missing: {err}"
    );
}

/// A token already set when bash starts aborts before any real waiting.
#[test]
fn bash_with_preset_token_aborts_immediately() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    ctx.cancel.set();

    let start = std::time::Instant::now();
    let err = run(&reg, &mut ctx, "bash", json!({"command": "sleep 30"})).unwrap_err();
    assert!(
        start.elapsed() < std::time::Duration::from_secs(1),
        "pre-set token must abort at once (took {:?})",
        start.elapsed()
    );
    assert!(err.to_string().contains("(interrupted by user)"));
}

// ----------------------------------------------------------- T6 (E2): fuzzy

/// MUST-HOLD pin: when an exact match exists, the fuzzy pipeline is never
/// consulted and the output is byte-identical to v1 (no matcher marker).
#[test]
fn edit_exact_path_output_is_byte_identical_to_v1() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("e.txt");
    std::fs::write(&f, "a foo b").unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());

    let out = run(&reg, &mut ctx, "edit", json!({
        "filePath": f.to_str().unwrap(), "oldString": "foo", "newString": "bar"
    }))
    .unwrap();
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "a bar b");
    assert_eq!(
        out.output,
        format!("Edited {} (1 replacement(s))", f.display()),
        "the exact path must not grow a marker"
    );
}

#[test]
fn edit_fuzzy_fallback_matrix() {
    struct Case {
        name: &'static str,
        initial: &'static str,
        old: &'static str,
        new: &'static str,
        replace_all: bool,
        // Ok: (final file content, output must contain). Err: message must
        // contain — and the file must be untouched.
        expect: Result<(&'static str, &'static str), &'static str>,
        // F27: a block-anchor splice needs the lines read first (F28). A
        // case that expects NoMatch, or a line-trimmed Ambiguous, is
        // answered before that guard, so it needs no read.
        read_first: bool,
    }
    let cases = [
        Case {
            // F3: the file's indentation style (tab) survives the splice —
            // the model's spaces are swapped for the matched line's tab.
            name: "line_edge_whitespace_forgiven_file_indent_preserved",
            initial: "fn main() {\n\tlet x = 1;\n}\n",
            old: "    let x = 1;",
            new: "    let y = 2;",
            replace_all: false,
            expect: Ok(("fn main() {\n\tlet y = 2;\n}\n", "whitespace-tolerant match")),
            read_first: false,
        },
        Case {
            name: "interior_tab_vs_space_stays_not_found",
            initial: "x\nfoo\tbar\ny\n",
            old: "foo bar",
            new: "z",
            replace_all: false,
            expect: Err("not found in the file, even with whitespace-tolerant"),
            read_first: false,
        },
        Case {
            name: "crlf_file_lf_old_new_converted_rest_untouched",
            initial: "a\r\nfoo\r\nb\r\n",
            old: " foo",
            new: "bar",
            replace_all: false,
            expect: Ok(("a\r\nbar\r\nb\r\n", "whitespace-tolerant match")),
            read_first: false,
        },
        Case {
            name: "crlf_multiline_new_string_converted",
            initial: "a\r\nfoo\r\nb\r\n",
            old: "  foo",
            new: "x\ny",
            replace_all: false,
            expect: Ok(("a\r\nx\r\ny\r\nb\r\n", "whitespace-tolerant match")),
            read_first: false,
        },
        Case {
            // Uniform two-space delta across both lines (F3-compatible);
            // still exercises the no-doubled-newline splice.
            name: "trailing_newline_old_no_doubled_newline",
            initial: "x\na\nb\nc\n",
            old: "  a\n  b\n",
            new: "Q\n",
            replace_all: false,
            expect: Ok(("x\nQ\nc\n", "whitespace-tolerant match")),
            read_first: false,
        },
        Case {
            name: "eof_without_trailing_newline",
            initial: "a\nfoo",
            old: "  foo",
            new: "bar",
            replace_all: false,
            expect: Ok(("a\nbar", "whitespace-tolerant match")),
            read_first: false,
        },
        Case {
            name: "file_trailing_newline_preserved",
            initial: "a\nfoo\n",
            old: "  foo",
            new: "bar",
            replace_all: false,
            expect: Ok(("a\nbar\n", "whitespace-tolerant match")),
            read_first: false,
        },
        Case {
            name: "match_at_file_start",
            initial: "a\nb",
            old: "  a",
            new: "A",
            replace_all: false,
            expect: Ok(("A\nb", "whitespace-tolerant match")),
            read_first: false,
        },
        Case {
            name: "unicode_content_correct_splice",
            initial: "α\n\tβγ\nδ\n",
            old: " βγ",
            new: "χ",
            replace_all: false,
            expect: Ok(("α\nχ\nδ\n", "whitespace-tolerant match")),
            read_first: false,
        },
        Case {
            name: "exact_twice_keeps_v1_error_fuzzy_not_consulted",
            initial: "foo foo",
            old: "foo",
            new: "b",
            replace_all: false,
            expect: Err("appears 2 times"),
            read_first: false,
        },
        Case {
            name: "replace_all_with_fuzzy_only_match_errors",
            initial: "a\n\tfoo\n",
            old: "  foo",
            new: "b",
            replace_all: true,
            expect: Err("replaceAll requires an exact match"),
            read_first: false,
        },
        Case {
            name: "fuzzy_ambiguous_demands_more_context",
            initial: "a\nx\na\n",
            old: " a",
            new: "b",
            replace_all: false,
            expect: Err("matched 2 locations approximately"),
            read_first: false,
        },
        Case {
            name: "two_line_old_skips_block_anchor",
            initial: "start X\nend Y\n",
            old: "start X mangled\nend Y",
            new: "z",
            replace_all: false,
            expect: Err("not found in the file, even with whitespace-tolerant"),
            read_first: false,
        },
        Case {
            // F28: the one middle line is checked too. read_first stays, so
            // the middle check, not the read guard, is what refuses.
            name: "three_line_block_mangled_middle_not_found",
            initial: "fn f() {\n  actual_body();\n}\n",
            old: "fn f() {\n  imagined_body();\n}",
            new: "fn f() {\n  new_body();\n}",
            replace_all: false,
            expect: Err("not found in the file, even with whitespace-tolerant"),
            read_first: true,
        },
        Case {
            // F1: length tolerance now requires the middle-similarity
            // guard — here m1 appears in the candidate middle (1/1).
            name: "block_anchor_actual_block_longer_than_search",
            initial: "s\nm1\nm2\ne\n",
            old: "s\nm1\ne",
            new: "R",
            replace_all: false,
            expect: Ok(("R\n", "block-anchor match")),
            read_first: true,
        },
        Case {
            // F1: shorter actual block, half the search middle present.
            name: "block_anchor_actual_block_shorter_than_search",
            initial: "s\nm\ne\n",
            old: "s\nm\nx\ne",
            new: "R",
            replace_all: false,
            expect: Ok(("R\n", "block-anchor match")),
            read_first: true,
        },
        Case {
            // F1 regression (review scenario: nearest-anchor short splice).
            // A dissimilar middle with a length mismatch used to splice
            // away real code; it now refuses.
            name: "block_anchor_dissimilar_middle_refuses",
            initial: "s\nm1\nm2\ne\n",
            old: "s\nzz\ne",
            new: "R",
            replace_all: false,
            expect: Err("not found in the file, even with whitespace-tolerant"),
            read_first: false,
        },
        Case {
            // F1 regression (review scenario: inner-brace bind). The
            // nearest `}` is the if's; binding there deleted tail() and
            // reported success. Refusal, file untouched.
            name: "block_anchor_inner_brace_refuses",
            initial: "fn a() {\n    if x {\n        inner();\n    }\n    tail();\n}\n",
            old: "fn a() {\n    body();\n}",
            new: "fn a() {\n    new_body();\n}",
            replace_all: false,
            expect: Err("not found in the file, even with whitespace-tolerant"),
            read_first: false,
        },
        Case {
            // F3 regression (review scenario: nested Python, model wrote
            // the block one level shallower). The uniform +4 delta is
            // re-applied to newString: the file stays 8-space based.
            name: "indent_delta_nested_python_reindented",
            initial: "def f():\n        if cond:\n            do_a()\n        tail()\n",
            old: "    if cond:\n        do_a()",
            new: "    if cond:\n        do_b()\n        do_c()",
            replace_all: false,
            expect: Ok((
                "def f():\n        if cond:\n            do_b()\n            do_c()\n        tail()\n",
                "whitespace-tolerant match",
            )),
            read_first: false,
        },
        Case {
            // F3: tab-delta — the file's leading tab is re-applied.
            name: "indent_delta_tab_added",
            initial: "\tif x {\n\t\tgo();\n\t}\n",
            old: "if x {\n\tgo();\n}",
            new: "if x {\n\tstop();\n}",
            replace_all: false,
            expect: Ok(("\tif x {\n\t\tstop();\n\t}\n", "whitespace-tolerant match")),
            read_first: false,
        },
        Case {
            // F3: removal delta — the model over-indented; the extra two
            // spaces are stripped from newString.
            name: "indent_delta_spaces_removed",
            initial: "a()\nb()\nrest\n",
            old: "  a()\n  b()",
            new: "  c()\n  d()",
            replace_all: false,
            expect: Ok(("c()\nd()\nrest\n", "whitespace-tolerant match")),
            read_first: false,
        },
        Case {
            // F3: inconsistent per-line delta (one line +1 space, the
            // other -1) — no uniform rule exists, so the candidate is
            // rejected rather than spliced with guessed indentation.
            name: "indent_delta_inconsistent_refuses",
            initial: "  aa\nbb\n",
            old: " aa\n bb",
            new: "x",
            replace_all: false,
            expect: Err("not found in the file, even with whitespace-tolerant"),
            read_first: false,
        },
        Case {
            // F3 + CRLF: the delta is applied to the LF-shaped newString
            // first, then the whole replacement is CRLF-converted.
            name: "indent_delta_with_crlf_conversion",
            initial: "a\r\n    foo\r\nb\r\n",
            // Trailing space defeats the exact-substring path; the leading
            // delta is computed from the matched line ("" -> four spaces).
            old: "foo ",
            new: "bar\nbaz",
            replace_all: false,
            expect: Ok((
                "a\r\n    bar\r\n    baz\r\nb\r\n",
                "whitespace-tolerant match",
            )),
            read_first: false,
        },
        Case {
            // The read makes the file trusted, so the ambiguity, not the
            // read guard, answers (F28).
            name: "same_anchor_pair_twice_is_ambiguous",
            initial: "start\nm\nn\nend\nstart\nm\nz\nend\n",
            old: "start\nm\nq\nend",
            new: "R",
            replace_all: false,
            expect: Err("matched 2 locations approximately"),
            read_first: true,
        },
        Case {
            // Both candidates fail the middle check since F28 removed the
            // three-line exemption; the unread side of a true ambiguity is
            // an_ambiguous_block_anchor_on_an_unread_file_says_read_first's.
            name: "three_line_same_pair_twice_not_found",
            initial: "s\nm\ne\ns\nz\ne\n",
            old: "s\nq\ne",
            new: "R",
            replace_all: false,
            expect: Err("not found in the file, even with whitespace-tolerant"),
            read_first: false,
        },
        Case {
            name: "old_with_more_lines_than_file_no_panic",
            initial: "a\nb",
            old: "a\nb\nc\nd\ne",
            new: "z",
            replace_all: false,
            expect: Err("not found in the file, even with whitespace-tolerant"),
            read_first: false,
        },
    ];

    let reg = Registry::standard();
    for c in &cases {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("t.txt");
        std::fs::write(&f, c.initial).unwrap();
        let mut ctx = ctx_in(dir.path());
        if c.read_first {
            run(&reg, &mut ctx, "read", json!({"filePath": f.to_str().unwrap()})).unwrap();
        }
        let res = run(&reg, &mut ctx, "edit", json!({
            "filePath": f.to_str().unwrap(),
            "oldString": c.old,
            "newString": c.new,
            "replaceAll": c.replace_all,
        }));
        match (&c.expect, res) {
            (Ok((want, marker)), Ok(out)) => {
                assert_eq!(
                    std::fs::read_to_string(&f).unwrap(),
                    *want,
                    "final content mismatch in {}",
                    c.name
                );
                assert!(
                    out.output.contains(marker),
                    "{}: output {:?} missing {marker:?}",
                    c.name,
                    out.output
                );
            }
            (Err(want), Err(e)) => {
                assert!(
                    e.to_string().contains(want),
                    "{}: error {:?} missing {want:?}",
                    c.name,
                    e.to_string()
                );
                assert_eq!(
                    std::fs::read_to_string(&f).unwrap(),
                    c.initial,
                    "{}: file must be untouched on error",
                    c.name
                );
            }
            (want, got) => panic!(
                "{}: expectation mismatch (want {:?}) got Ok={}",
                c.name,
                want.as_ref().map(|(w, m)| (w, m)),
                got.is_ok()
            ),
        }
    }
}

/// F27, the dogfood shape end to end: an approximate (block-anchor) edit on
/// a file the session has not read is refused and the file is untouched;
/// after a read, an invented middle is still refused by the middle check,
/// and a middle that shares half its lines applies with the marker.
/// A refused edit does not count as a read, so neither the identical resend
/// nor an edit after a "not found" gets past the guard.
#[test]
fn an_unread_file_refuses_a_block_anchor_edit() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("report.py");
    let initial = "def total(rows):\n    s = 0\n    for r in rows:\n        s += r\n    return s\n# end\n";
    std::fs::write(&f, initial).unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let fp = f.to_str().unwrap();
    // First and last lines right, two of the four middle lines right: a
    // block-anchor candidate, so only the read-first guard can refuse it.
    let half = json!({
        "filePath": fp,
        "oldString": "def total(rows):\n    s = 0\n    for r in rows:\n        s += 2 * r\n    return 2 * s\n# end",
        "newString": "def total(rows):\n    return sum(rows)\n# end",
    });
    let err = run(&reg, &mut ctx, "edit", half.clone()).unwrap_err().to_string();
    assert!(err.contains("has not been read in this session"), "{err}");
    assert!(err.contains("block-anchor"), "{err}");
    assert_eq!(std::fs::read_to_string(&f).unwrap(), initial);

    // The identical resend is refused again: the refusal did not arm it.
    let err = run(&reg, &mut ctx, "edit", half.clone()).unwrap_err().to_string();
    assert!(err.contains("has not been read in this session"), "{err}");
    assert_eq!(std::fs::read_to_string(&f).unwrap(), initial);

    // Nor does a "not found" edit count as a read.
    let err = run(&reg, &mut ctx, "edit", json!({
        "filePath": fp, "oldString": "nothing like this", "newString": "x"
    }))
    .unwrap_err()
    .to_string();
    assert!(err.contains("not found"), "{err}");
    let err = run(&reg, &mut ctx, "edit", half.clone()).unwrap_err().to_string();
    assert!(err.contains("has not been read in this session"), "{err}");
    assert_eq!(std::fs::read_to_string(&f).unwrap(), initial);

    run(&reg, &mut ctx, "read", json!({"filePath": fp})).unwrap();
    // An invented middle with the same line count shares nothing with the
    // file's middle: refused by the middle check, read or not.
    let err = run(&reg, &mut ctx, "edit", json!({
        "filePath": fp,
        "oldString": "def total(rows):\n    db = connect()\n    q = db.query(rows)\n    out = q.all()\n    return sum(out)\n# end",
        "newString": "def total(rows):\n    return 0\n# end",
    }))
    .unwrap_err()
    .to_string();
    assert!(err.contains("not found"), "{err}");
    assert_eq!(std::fs::read_to_string(&f).unwrap(), initial);

    let out = run(&reg, &mut ctx, "edit", half).unwrap();
    assert!(out.output.contains("block-anchor match"), "{}", out.output);
    assert_eq!(
        std::fs::read_to_string(&f).unwrap(),
        "def total(rows):\n    return sum(rows)\n# end\n"
    );
}

/// F28 (review finding 1): an applied edit records no shown lines, so it
/// does not arm a block-anchor splice anywhere in the file. It still arms
/// write's coarse "may overwrite" check (T19, unchanged).
#[test]
fn f27_review_1_an_applied_edit_does_not_arm_block_anchor() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("report.py");
    let initial = "import os\ndef total(rows):\n    s = 0\n    for r in rows:\n        s += r\n    return s\n# end\n";
    std::fs::write(&f, initial).unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let fp = f.to_str().unwrap();
    run(&reg, &mut ctx, "edit", json!({
        "filePath": fp, "oldString": "import os", "newString": "import sys"
    }))
    .unwrap();
    let after_exact = initial.replace("import os", "import sys");
    assert_eq!(std::fs::read_to_string(&f).unwrap(), after_exact);
    // Two of the four middle lines invented.
    let err = run(&reg, &mut ctx, "edit", json!({
        "filePath": fp,
        "oldString": "def total(rows):\n    s = 0\n    for r in rows:\n        s += 2 * r\n    return 2 * s\n# end",
        "newString": "def total(rows):\n    return sum(rows)\n# end",
    }))
    .unwrap_err()
    .to_string();
    assert!(err.contains("has not been read in this session"), "{err}");
    assert_eq!(std::fs::read_to_string(&f).unwrap(), after_exact);
    run(&reg, &mut ctx, "write", json!({"filePath": fp, "content": "x = 1\n"})).unwrap();
}

/// F28 (review finding 4): a three-line block's one middle line is checked
/// too, so after a read an invented body is "not found".
#[test]
fn f27_review_4_a_three_line_block_is_not_found_after_a_read() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("f.rs");
    let initial = "fn f() {\n    real_call();\n}\n";
    std::fs::write(&f, initial).unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let fp = f.to_str().unwrap();
    run(&reg, &mut ctx, "read", json!({"filePath": fp})).unwrap();
    let err = run(&reg, &mut ctx, "edit", json!({
        "filePath": fp,
        "oldString": "fn f() {\n    invented_call();\n}",
        "newString": "fn f() {\n    replaced();\n}",
    }))
    .unwrap_err()
    .to_string();
    assert!(err.contains("not found"), "{err}");
    assert_eq!(std::fs::read_to_string(&f).unwrap(), initial);
}

/// Sixty lines of "line N", with a six-line block at 40-45 and another at
/// 50-55.
fn sixty_lines_two_blocks() -> String {
    let mut lines: Vec<String> = (1..=60).map(|n| format!("line {n}")).collect();
    let g = ["def g(x):", "    a = x", "    b = a", "    c = b", "    return c", "# end g"];
    let h = ["def h(y):", "    p = y", "    q = p", "    r = q", "    return r", "# end h"];
    for (i, l) in g.iter().enumerate() {
        lines[39 + i] = l.to_string();
    }
    for (i, l) in h.iter().enumerate() {
        lines[49 + i] = l.to_string();
    }
    lines.join("\n") + "\n"
}

/// F28 (review findings 2 and 1; the third part, an applied edit stales the
/// ranges, is finding 5): a block-anchor edit splices only inside lines a
/// read showed, and an applied edit leaves the rest of the file stale until
/// it is read again.
#[test]
fn a_block_anchor_edit_needs_the_lines_shown() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("big.py");
    let initial = sixty_lines_two_blocks();
    std::fs::write(&f, &initial).unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let fp = f.to_str().unwrap();
    let edit_g = json!({
        "filePath": fp,
        "oldString": "def g(x):\n    a = x\n    b = a\n    c = 2 * b\n    return 2 * c\n# end g",
        "newString": "def g(x):\n    return x\n# end g",
    });
    run(&reg, &mut ctx, "read", json!({"filePath": fp, "offset": 1, "limit": 20})).unwrap();
    let err = run(&reg, &mut ctx, "edit", edit_g.clone()).unwrap_err().to_string();
    assert!(err.contains("lines 40-45"), "{err}");
    assert!(err.contains("were not shown"), "{err}");
    assert_eq!(std::fs::read_to_string(&f).unwrap(), initial);

    run(&reg, &mut ctx, "read", json!({"filePath": fp, "offset": 40, "limit": 10})).unwrap();
    let out = run(&reg, &mut ctx, "edit", edit_g).unwrap();
    assert!(out.output.contains("block-anchor match"), "{}", out.output);
    let after_g = initial.replace(
        "def g(x):\n    a = x\n    b = a\n    c = b\n    return c\n# end g",
        "def g(x):\n    return x\n# end g",
    );
    assert_ne!(after_g, initial);
    assert_eq!(std::fs::read_to_string(&f).unwrap(), after_g);

    // The applied edit moved the file's length, so every range is stale.
    let edit_h = json!({
        "filePath": fp,
        "oldString": "def h(y):\n    p = y\n    q = p\n    r = 2 * q\n    return 2 * r\n# end h",
        "newString": "def h(y):\n    return y\n# end h",
    });
    let err = run(&reg, &mut ctx, "edit", edit_h.clone()).unwrap_err().to_string();
    assert!(err.contains("has changed since this session last read it"), "{err}");
    assert_eq!(std::fs::read_to_string(&f).unwrap(), after_g);
    run(&reg, &mut ctx, "read", json!({"filePath": fp})).unwrap();
    let out = run(&reg, &mut ctx, "edit", edit_h).unwrap();
    assert!(out.output.contains("block-anchor match"), "{}", out.output);
    assert_eq!(
        std::fs::read_to_string(&f).unwrap(),
        after_g.replace(
            "def h(y):\n    p = y\n    q = p\n    r = q\n    return r\n# end h",
            "def h(y):\n    return y\n# end h",
        )
    );
}

/// F29 (review finding 1): on a small window read stops at the registry's
/// cap in force, so its output is never cut in the middle, and the lines it
/// records as shown are exactly the lines it delivered. The default cap
/// reads the same file as before F29, with the 28 KB footer.
#[test]
fn a_read_on_a_small_window_stops_at_the_cap() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("rows.txt");
    // 600 lines of 50 chars: over 28 KB rendered, so both caps bind.
    let content: String = (1..=600).map(|n| format!("row {n:04} {}\n", "x".repeat(41))).collect();
    std::fs::write(&f, &content).unwrap();
    let fp = f.to_str().unwrap();
    let meta = std::fs::metadata(&f).unwrap();
    let (len, mtime) = (meta.len(), meta.modified().ok());

    let mut reg = Registry::standard();
    reg.set_context_window(Some(4_000));
    let mut ctx = ctx_in(dir.path());
    let out = run(&reg, &mut ctx, "read", json!({"filePath": fp})).unwrap();
    assert!(!out.output.contains("(output truncated:"), "{}", out.output);
    assert!(out.output.chars().count() <= 4_000, "{}", out.output.chars().count());
    let footer = out
        .output
        .split("bytes for this model's context window. Showing lines 1-")
        .nth(1)
        .unwrap_or_else(|| panic!("{}", out.output));
    let last: u64 = footer.split('.').next().unwrap().parse().unwrap();
    assert!(out.output.contains("(Output capped at "), "{}", out.output);
    assert!(footer.contains(&format!("Use offset={} to continue.)", last + 1)), "{footer}");
    assert!(out.output.contains(&format!("\n{last}: row {last:04} ")), "{}", out.output);
    assert!(!out.output.contains(&format!("\n{}: row", last + 1)), "{}", out.output);
    assert_eq!(ctx.shown_state(&f, 1, last, len, mtime), ShownState::Trusted);
    assert_eq!(
        ctx.shown_state(&f, last + 1, last + 1, len, mtime),
        ShownState::NotCovered { first: last + 1, last: last + 1 }
    );

    // The default cap: the 28 KB footer, as before F29.
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let out = run(&reg, &mut ctx, "read", json!({"filePath": fp})).unwrap();
    assert!(!out.output.contains("(output truncated:"), "{}", out.output);
    assert!(out.output.contains("(Output capped at 28 KB. Showing lines 1-"), "{}", out.output);
    assert!(!out.output.contains("for this model's context window"), "{}", out.output);
}

/// F29 (review finding 2): inside a batch a read records nothing until the
/// batch ends, so it grants nothing to an edit in the same batch.
#[test]
fn a_read_in_a_batch_is_shown_only_after_the_batch() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("report.py");
    std::fs::write(&f, "def total(rows):\n    return sum(rows)\n").unwrap();
    let meta = std::fs::metadata(&f).unwrap();
    let (len, mtime) = (meta.len(), meta.modified().ok());
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    ctx.begin_batch();
    run(&reg, &mut ctx, "read", json!({"filePath": f.to_str().unwrap()})).unwrap();
    assert_eq!(ctx.shown_state(&f, 1, 2, len, mtime), ShownState::NeverShown);
    ctx.end_batch();
    assert_eq!(ctx.shown_state(&f, 1, 2, len, mtime), ShownState::Trusted);
}

/// F29 (review finding 4): a line cut at 2000 chars is not shown, so a
/// block-anchor edit over it is refused; an exact edit beside it applies.
/// F30 (review finding 2): the refusal names the cut line and says edit
/// cannot change it, instead of asking for a read that cannot show it.
#[test]
fn a_line_cut_at_2000_chars_is_not_shown() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("long.py");
    let long = format!("    y = '{}'", "a".repeat(2_500));
    let initial = format!("import os\ndef f(x):\n{long}\n    return y\n# end\n");
    std::fs::write(&f, &initial).unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let fp = f.to_str().unwrap();
    let out = run(&reg, &mut ctx, "read", json!({"filePath": fp})).unwrap();
    assert!(out.output.contains("(line truncated to 2000 chars)"), "{}", out.output);
    // Four lines for the file's three (2-4): a block-anchor candidate whose
    // middle shares the cut line, so only the shown check can refuse it.
    let err = run(&reg, &mut ctx, "edit", json!({
        "filePath": fp,
        "oldString": format!("def f(x):\n{long}\n    z = 0\n    return y"),
        "newString": "def f(x):\n    return x",
    }))
    .unwrap_err()
    .to_string();
    assert!(err.contains(&format!("line 3 of {} is one read cannot show whole", f.display())), "{err}");
    assert!(err.contains("so edit cannot change it"), "{err}");
    assert_eq!(std::fs::read_to_string(&f).unwrap(), initial);
    let out = run(&reg, &mut ctx, "edit", json!({
        "filePath": fp, "oldString": "def f(x):", "newString": "def f(x, y=None):"
    }))
    .unwrap();
    assert!(!out.output.contains("block-anchor"), "{}", out.output);
    assert_eq!(
        std::fs::read_to_string(&f).unwrap(),
        initial.replace("def f(x):", "def f(x, y=None):")
    );
}

/// F30 (review finding 1): a line carrying the session key reaches the
/// model as "[redacted]", so it is not shown. A block-anchor edit copying
/// the redacted line is refused with the withheld-line text and cannot
/// write "[redacted]" over the key; an exact edit beside it applies. Five
/// lines, not three: since F28 a block-anchor middle needs half its lines
/// matching, so a three-line block over the key line never reaches the
/// shown check.
#[test]
fn a_line_carrying_the_session_key_is_not_shown() {
    let dir = tempfile::tempdir().unwrap();
    let key = "placeholder-not-a-real-key-1234";
    let f = dir.path().join("app.toml");
    let initial = format!("[server]\nurl = 'local'\nkey = '{key}'\nmode = 'dev'\n[end]\n");
    std::fs::write(&f, &initial).unwrap();
    let meta = std::fs::metadata(&f).unwrap();
    let (len, mtime) = (meta.len(), meta.modified().ok());
    let mut reg = Registry::standard();
    reg.set_redaction_key(Some(key.into()));
    let mut ctx = ctx_in(dir.path());
    let fp = f.to_str().unwrap();
    let out = run(&reg, &mut ctx, "read", json!({"filePath": fp})).unwrap();
    assert!(out.output.contains("3: key = '[redacted]'"), "{}", out.output);
    assert!(!out.output.contains(key), "{}", out.output);
    assert_eq!(ctx.shown_state(&f, 1, 5, len, mtime), ShownState::Withheld { line: 3 });
    assert_eq!(ctx.shown_state(&f, 1, 2, len, mtime), ShownState::Trusted);
    assert_eq!(ctx.shown_state(&f, 4, 5, len, mtime), ShownState::Trusted);
    let err = run(&reg, &mut ctx, "edit", json!({
        "filePath": fp,
        "oldString": "[server]\nurl = 'local'\nkey = '[redacted]'\nmode = 'dev'\n[end]",
        "newString": "[server]\nurl = 'local'\nkey = '[redacted]'\nmode = 'prod'\n[end]",
    }))
    .unwrap_err()
    .to_string();
    assert!(err.contains(&format!("line 3 of {} is one read cannot show whole", f.display())), "{err}");
    assert!(err.contains("so edit cannot change it"), "{err}");
    assert_eq!(std::fs::read_to_string(&f).unwrap(), initial);
    let out = run(&reg, &mut ctx, "edit", json!({
        "filePath": fp, "oldString": "[server]", "newString": "[app]"
    }))
    .unwrap();
    assert!(!out.output.contains("block-anchor"), "{}", out.output);
    assert_eq!(std::fs::read_to_string(&f).unwrap(), initial.replace("[server]", "[app]"));
}

/// F30: with nothing to redact (no key, or a key under 8 chars that the
/// registry never matches) the same read shows every line.
#[test]
fn a_read_with_nothing_to_redact_shows_every_line() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("app.toml");
    std::fs::write(&f, "[server]\nurl = 'local'\nkey = 'local'\nmode = 'dev'\n[end]\n").unwrap();
    let meta = std::fs::metadata(&f).unwrap();
    let (len, mtime) = (meta.len(), meta.modified().ok());
    let fp = f.to_str().unwrap();
    for key in [None, Some("local")] {
        let mut reg = Registry::standard();
        reg.set_redaction_key(key.map(String::from));
        let mut ctx = ctx_in(dir.path());
        let out = run(&reg, &mut ctx, "read", json!({"filePath": fp})).unwrap();
        assert!(out.output.contains("3: key = 'local'"), "{}", out.output);
        assert_eq!(ctx.shown_state(&f, 1, 5, len, mtime), ShownState::Trusted, "key {key:?}");
    }
}

/// F30 (review finding 2, ruling D): a withheld line answers first, even
/// in a range with a line no read visited; a later read that shows the
/// line whole clears it; a current read that withheld every line still
/// counts as a read of this version.
#[test]
fn withheld_lines_answer_first_and_a_later_read_clears_them() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("notes.txt");
    std::fs::write(&f, "a\nb\nc\nd\ne\n").unwrap();
    let meta = std::fs::metadata(&f).unwrap();
    let (len, mtime) = (meta.len(), meta.modified().ok());
    let mut ctx = ctx_in(dir.path());
    ctx.record_withheld(&f, 3, len, mtime);
    assert!(ctx.has_trusted_shown(&f, len, mtime));
    assert_eq!(ctx.shown_state(&f, 3, 3, len, mtime), ShownState::Withheld { line: 3 });
    ctx.record_shown(&f, 1, 2, len, mtime);
    assert_eq!(ctx.shown_state(&f, 1, 5, len, mtime), ShownState::Withheld { line: 3 });
    assert_eq!(ctx.shown_state(&f, 4, 5, len, mtime), ShownState::NotCovered { first: 4, last: 5 });
    ctx.record_shown(&f, 3, 5, len, mtime);
    assert_eq!(ctx.shown_state(&f, 1, 5, len, mtime), ShownState::Trusted);
}

/// F30 (review finding 4): a deferred shown record names the file the read
/// read, even when a later call in the same batch retargets the symlink it
/// went through.
#[test]
fn a_deferred_shown_record_stays_with_the_file_read() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.py");
    let b = dir.path().join("b.py");
    let link = dir.path().join("link.py");
    std::fs::write(&a, "x = 1\n").unwrap();
    std::fs::write(&b, "y = 22\n").unwrap();
    std::os::unix::fs::symlink(&a, &link).unwrap();
    let ma = std::fs::metadata(&a).unwrap();
    let mb = std::fs::metadata(&b).unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    ctx.begin_batch();
    run(&reg, &mut ctx, "read", json!({"filePath": link.to_str().unwrap()})).unwrap();
    std::fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(&b, &link).unwrap();
    ctx.end_batch();
    assert_eq!(ctx.shown_state(&a, 1, 1, ma.len(), ma.modified().ok()), ShownState::Trusted);
    assert_eq!(ctx.shown_state(&b, 1, 1, mb.len(), mb.modified().ok()), ShownState::NeverShown);
}

/// F30 (review finding 7): with no context window, a path long enough to
/// push read's bound under 28 KB gets the capped footer in bytes, without
/// the context-window clause.
#[test]
fn a_long_path_without_a_window_gets_no_window_footer() {
    let dir = tempfile::tempdir().unwrap();
    let mut deep = dir.path().to_path_buf();
    for c in ["p", "q", "r", "s", "t"] {
        deep.push(c.repeat(200));
    }
    std::fs::create_dir_all(&deep).unwrap();
    let f = deep.join("big.txt");
    let body: String = (0..1_000).map(|i| format!("row {i:04} {}\n", "z".repeat(40))).collect();
    std::fs::write(&f, body).unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let out = run(&reg, &mut ctx, "read", json!({"filePath": f.to_str().unwrap()})).unwrap();
    assert!(f.display().to_string().len() > 816, "{}", f.display());
    assert!(!out.output.contains("(output truncated:"), "{}", out.output);
    assert!(out.output.contains(" bytes. Showing lines 1-"), "{}", out.output);
    assert!(!out.output.contains("context window"), "{}", out.output);
    assert!(!out.output.contains("(Output capped at 28 KB."), "{}", out.output);
}

/// F28 (review finding 5): a file changed outside temur since the read is
/// not trusted. The change adds a line, so the test does not depend on the
/// filesystem's mtime resolution.
#[test]
fn a_file_changed_outside_temur_is_not_trusted() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("report.py");
    let initial = "def total(rows):\n    s = 0\n    for r in rows:\n        s += r\n    return s\n# end\n";
    std::fs::write(&f, initial).unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let fp = f.to_str().unwrap();
    let half = json!({
        "filePath": fp,
        "oldString": "def total(rows):\n    s = 0\n    for r in rows:\n        s += 2 * r\n    return 2 * s\n# end",
        "newString": "def total(rows):\n    return sum(rows)\n# end",
    });
    run(&reg, &mut ctx, "read", json!({"filePath": fp})).unwrap();
    let modified = format!("{initial}print(total([1]))\n");
    std::fs::write(&f, &modified).unwrap();
    let err = run(&reg, &mut ctx, "edit", half.clone()).unwrap_err().to_string();
    assert!(err.contains("has changed since this session last read it"), "{err}");
    assert_eq!(std::fs::read_to_string(&f).unwrap(), modified);
    run(&reg, &mut ctx, "read", json!({"filePath": fp})).unwrap();
    let out = run(&reg, &mut ctx, "edit", half).unwrap();
    assert!(out.output.contains("block-anchor match"), "{}", out.output);
    assert_eq!(
        std::fs::read_to_string(&f).unwrap(),
        "def total(rows):\n    return sum(rows)\n# end\nprint(total([1]))\n"
    );
}

/// F28 (review finding 6): a block-anchor ambiguity on an unread file asks
/// for a read, since widening oldString would only be refused next; after
/// the read it is the ambiguity text. A line-trimmed ambiguity keeps its
/// text, read or not.
#[test]
fn an_ambiguous_block_anchor_on_an_unread_file_says_read_first() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("t.txt");
    let initial = "start\nm\nn\nend\nstart\nm\nz\nend\n";
    std::fs::write(&f, initial).unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let fp = f.to_str().unwrap();
    let edit = json!({"filePath": fp, "oldString": "start\nm\nq\nend", "newString": "R"});
    let err = run(&reg, &mut ctx, "edit", edit.clone()).unwrap_err().to_string();
    assert!(err.contains("has not been read in this session"), "{err}");
    assert!(!err.contains("matched 2 locations"), "{err}");
    assert_eq!(std::fs::read_to_string(&f).unwrap(), initial);
    run(&reg, &mut ctx, "read", json!({"filePath": fp})).unwrap();
    let err = run(&reg, &mut ctx, "edit", edit).unwrap_err().to_string();
    assert!(err.contains("matched 2 locations approximately"), "{err}");
    assert_eq!(std::fs::read_to_string(&f).unwrap(), initial);

    let g = dir.path().join("u.txt");
    std::fs::write(&g, "a\nx\na\n").unwrap();
    let err = run(&reg, &mut ctx, "edit", json!({
        "filePath": g.to_str().unwrap(), "oldString": " a", "newString": "b"
    }))
    .unwrap_err()
    .to_string();
    assert!(err.contains("more surrounding lines"), "{err}");
    assert_eq!(std::fs::read_to_string(&g).unwrap(), "a\nx\na\n");
}

/// F28: two reads of adjacent windows cover a block between them.
#[test]
fn a_read_of_a_window_covers_only_that_window_across_two_reads() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("k.py");
    let mut lines: Vec<String> = (1..=40).map(|n| format!("line {n}")).collect();
    let k = ["def k(z):", "    a1 = z", "    a2 = a1", "    a3 = a2", "    return a3", "# end k"];
    for (i, l) in k.iter().enumerate() {
        lines[17 + i] = l.to_string();
    }
    let initial = lines.join("\n") + "\n";
    std::fs::write(&f, &initial).unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let fp = f.to_str().unwrap();
    run(&reg, &mut ctx, "read", json!({"filePath": fp, "offset": 1, "limit": 20})).unwrap();
    run(&reg, &mut ctx, "read", json!({"filePath": fp, "offset": 21, "limit": 20})).unwrap();
    let out = run(&reg, &mut ctx, "edit", json!({
        "filePath": fp,
        "oldString": "def k(z):\n    a1 = z\n    a2 = a1\n    a3 = 2 * a2\n    return 2 * a3\n# end k",
        "newString": "def k(z):\n    return z\n# end k",
    }))
    .unwrap();
    assert!(out.output.contains("block-anchor match"), "{}", out.output);
    assert_eq!(
        std::fs::read_to_string(&f).unwrap(),
        initial.replace(
            "def k(z):\n    a1 = z\n    a2 = a1\n    a3 = a2\n    return a3\n# end k",
            "def k(z):\n    return z\n# end k",
        )
    );
}

/// Invalid inputs stay invalid (unchanged from v1) and touch nothing.
#[test]
fn edit_invalid_inputs_unchanged_by_fuzzy() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("t.txt");
    std::fs::write(&f, "content\n").unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let fp = f.to_str().unwrap();

    let err = run(&reg, &mut ctx, "edit", json!({
        "filePath": fp, "oldString": "", "newString": "x"
    }))
    .unwrap_err();
    assert!(err.to_string().contains("must not be empty"));

    let err = run(&reg, &mut ctx, "edit", json!({
        "filePath": fp, "oldString": "same", "newString": "same"
    }))
    .unwrap_err();
    assert!(err.to_string().contains("newString equals oldString: there is nothing to change"));
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "content\n");
}

/// A fuzzy edit is not re-appliable: once applied, the same oldString no
/// longer matches anything — no silent double apply.
#[test]
fn edit_fuzzy_is_not_idempotently_reapplied() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("t.txt");
    std::fs::write(&f, "fn main() {\n\tlet x = 1;\n}\n").unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let input = json!({
        "filePath": f.to_str().unwrap(),
        "oldString": "    let x = 1;",
        "newString": "    let y = 2;"
    });

    run(&reg, &mut ctx, "edit", input.clone()).unwrap();
    let after_first = std::fs::read_to_string(&f).unwrap();
    let err = run(&reg, &mut ctx, "edit", input).unwrap_err();
    assert!(err.to_string().contains("not found"));
    assert_eq!(std::fs::read_to_string(&f).unwrap(), after_first);
}

// --- T18 P1: key-file guard (read/write/edit) --------------------------------
//
// HARD RULE: every test key is a placeholder string created by the test
// itself; no real key material is ever touched.

/// A tempdir with a secrets dir holding one placeholder key, a normal file
/// beside it, and a ToolCtx whose guard protects the key.
fn guarded_ctx() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf, ToolCtx) {
    let dir = tempfile::tempdir().unwrap();
    let secrets = dir.path().join("secrets");
    std::fs::create_dir_all(&secrets).unwrap();
    let key = secrets.join("api.key");
    std::fs::write(&key, "placeholder-not-a-real-key\n").unwrap();
    let normal = dir.path().join("normal.txt");
    std::fs::write(&normal, "ordinary content\n").unwrap();
    let mut ctx = ctx_in(dir.path());
    ctx.guard = temur::tools::KeyGuard::from_paths(vec![key.clone()]);
    (dir, key, normal, ctx)
}

fn assert_denied(err: ToolError, what: &str) {
    let msg = err.to_string();
    assert!(msg.contains("key isolation"), "{what}: {msg}");
    assert!(
        !msg.contains("placeholder-not-a-real-key"),
        "{what}: denial must carry no key material: {msg}"
    );
}

#[test]
fn guard_read_denies_key_by_direct_path_symlink_and_hardlink() {
    let (dir, key, normal, mut ctx) = guarded_ctx();
    let reg = Registry::standard();

    let err = run(&reg, &mut ctx, "read", json!({"filePath": key.to_str().unwrap()})).unwrap_err();
    assert_denied(err, "direct read");

    let link = dir.path().join("innocent.txt");
    std::os::unix::fs::symlink(&key, &link).unwrap();
    let err = run(&reg, &mut ctx, "read", json!({"filePath": link.to_str().unwrap()})).unwrap_err();
    assert_denied(err, "symlink read");

    let hard = dir.path().join("hard.txt");
    std::fs::hard_link(&key, &hard).unwrap();
    let err = run(&reg, &mut ctx, "read", json!({"filePath": hard.to_str().unwrap()})).unwrap_err();
    assert_denied(err, "hardlink read");

    // The rest of the world still reads fine through the same ctx.
    let out = run(&reg, &mut ctx, "read", json!({"filePath": normal.to_str().unwrap()})).unwrap();
    assert!(out.output.contains("ordinary content"));
}

#[test]
fn guard_denies_everything_under_the_secrets_dir() {
    let (_dir, key, _normal, mut ctx) = guarded_ctx();
    let reg = Registry::standard();
    let sibling = key.parent().unwrap().join("sibling.key");
    std::fs::write(&sibling, "placeholder-not-a-real-key-2\n").unwrap();

    let err =
        run(&reg, &mut ctx, "read", json!({"filePath": sibling.to_str().unwrap()})).unwrap_err();
    assert_denied(err, "sibling read");
    // Reading the DIRECTORY (listing mode) is denied too.
    let err = run(
        &reg,
        &mut ctx,
        "read",
        json!({"filePath": key.parent().unwrap().to_str().unwrap()}),
    )
    .unwrap_err();
    assert_denied(err, "secrets dir listing");
}

#[test]
fn guard_write_denies_overwrite_and_create_under_secrets_dir() {
    let (_dir, key, _normal, mut ctx) = guarded_ctx();
    let reg = Registry::standard();

    let err = run(
        &reg,
        &mut ctx,
        "write",
        json!({"filePath": key.to_str().unwrap(), "content": "clobbered"}),
    )
    .unwrap_err();
    assert_denied(err, "key overwrite");
    assert_eq!(
        std::fs::read_to_string(&key).unwrap(),
        "placeholder-not-a-real-key\n",
        "the key file must be untouched"
    );

    // A CREATE under the secrets dir is denied before create_dir_all runs.
    let target = key.parent().unwrap().join("planted/evil.txt");
    let err = run(
        &reg,
        &mut ctx,
        "write",
        json!({"filePath": target.to_str().unwrap(), "content": "x"}),
    )
    .unwrap_err();
    assert_denied(err, "create under secrets dir");
    assert!(!target.parent().unwrap().exists(), "nothing may be created");
}

#[test]
fn guard_edit_denies_key_file() {
    let (_dir, key, _normal, mut ctx) = guarded_ctx();
    let reg = Registry::standard();
    let err = run(
        &reg,
        &mut ctx,
        "edit",
        json!({
            "filePath": key.to_str().unwrap(),
            "oldString": "placeholder",
            "newString": "poisoned"
        }),
    )
    .unwrap_err();
    assert_denied(err, "edit");
    assert_eq!(
        std::fs::read_to_string(&key).unwrap(),
        "placeholder-not-a-real-key\n"
    );
}

#[test]
fn guard_keyless_ctx_reads_the_same_files_freely() {
    // The SAME layout with the default (empty) guard: everything works,
    // proving keyless behavior is untouched by T18.
    let dir = tempfile::tempdir().unwrap();
    let secrets = dir.path().join("secrets");
    std::fs::create_dir_all(&secrets).unwrap();
    let key = secrets.join("api.key");
    std::fs::write(&key, "placeholder-not-a-real-key\n").unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let out = run(&reg, &mut ctx, "read", json!({"filePath": key.to_str().unwrap()})).unwrap();
    assert!(out.output.contains("placeholder-not-a-real-key"));
    run(
        &reg,
        &mut ctx,
        "write",
        json!({"filePath": secrets.join("new.txt").to_str().unwrap(), "content": "ok"}),
    )
    .unwrap();
}

// --- T18 P2: key-file guard (grep/glob walks) --------------------------------

#[test]
fn guard_grep_never_reads_or_names_the_key_file() {
    let (dir, key, _normal, mut ctx) = guarded_ctx();
    let reg = Registry::standard();
    // The key content exists ONLY in the key file: a match would be a leak.
    let out = run(&reg, &mut ctx, "grep", json!({"pattern": "placeholder-not-a-real"})).unwrap();
    assert_eq!(out.output, "No matches found", "{}", out.output);

    // Ordinary content is still found, and the key file's PATH never
    // appears even when its lines would match a broad pattern.
    std::fs::write(dir.path().join("code.txt"), "ordinary needle here\n").unwrap();
    let out = run(&reg, &mut ctx, "grep", json!({"pattern": "needle"})).unwrap();
    assert!(out.output.contains("code.txt"), "{}", out.output);
    let out = run(&reg, &mut ctx, "grep", json!({"pattern": "."})).unwrap();
    assert!(
        !out.output.contains(key.to_str().unwrap()),
        "key path must never appear: {}",
        out.output
    );
    assert!(!out.output.contains("placeholder-not-a-real"), "{}", out.output);
}

#[test]
fn guard_glob_never_lists_key_or_secrets_dir_contents() {
    let (dir, key, _normal, mut ctx) = guarded_ctx();
    let reg = Registry::standard();
    let sibling = key.parent().unwrap().join("sibling.pem");
    std::fs::write(&sibling, "placeholder-not-a-real-key-2\n").unwrap();

    let out = run(&reg, &mut ctx, "glob", json!({"pattern": "**/*"})).unwrap();
    assert!(out.output.contains("normal.txt"), "{}", out.output);
    assert!(!out.output.contains("api.key"), "{}", out.output);
    assert!(!out.output.contains("sibling.pem"), "{}", out.output);

    // Aiming the walk INTO the secrets dir still lists nothing.
    let out = run(
        &reg,
        &mut ctx,
        "glob",
        json!({"pattern": "*", "path": key.parent().unwrap().to_str().unwrap()}),
    )
    .unwrap();
    assert_eq!(out.output, "No files found", "{}", out.output);

    let out = run(&reg, &mut ctx, "grep", json!({"pattern": "hello", "path": dir.path().to_str().unwrap()})).unwrap();
    assert_eq!(out.output, "No matches found");
}

#[test]
fn guard_grep_glob_walk_scale_sanity_and_keyless_unchanged() {
    // Walk-scale: a couple hundred files under a guarded ctx complete fine
    // (identities are stat'ed once per execute; see the guard unit test
    // snapshot_freezes_identities_once for the freeze proof).
    let (dir, key, _normal, mut ctx) = guarded_ctx();
    let reg = Registry::standard();
    for i in 0..200 {
        std::fs::write(dir.path().join(format!("f{i}.txt")), "bulk needle\n").unwrap();
    }
    let out = run(&reg, &mut ctx, "grep", json!({"pattern": "bulk needle"})).unwrap();
    assert!(out.output.contains("(Showing first 100 matches)"), "{}", out.output);
    assert!(!out.output.contains("api.key"), "{}", out.output);

    // Keyless ctx over the same tree: the key file IS found, as before T18.
    let mut plain = ctx_in(dir.path());
    let out = run(&reg, &mut plain, "grep", json!({"pattern": "placeholder-not-a-real"})).unwrap();
    assert!(out.output.contains("api.key"), "{}", out.output);
    let out = run(&reg, &mut plain, "glob", json!({"pattern": "**/*.key"})).unwrap();
    assert!(out.output.contains(key.to_str().unwrap()), "{}", out.output);
}

// --- T18 P3: bash key sandbox ------------------------------------------------
//
// Environment note: these tests assert whichever arm the environment
// makes real. On hosts with unprivileged user namespaces (WSL2, most
// desktop kernels) that is the sandboxed arm. In a container it depends on
// the runtime's seccomp policy: this project's rootless podman + crun
// PERMITS nested unshare(CLONE_NEWUSER), so the sandboxed arm runs
// in-container here too; a locked-down runtime would flip these to the
// refusal arm instead. The refusal decision itself is covered
// deterministically by the injected-probe unit tests in bash.rs, so no
// arm depends on luck to be exercised.

#[test]
fn guard_bash_sandboxed_masks_key_or_refuses() {
    let (dir, key, _normal, mut ctx) = guarded_ctx();
    let reg = Registry::standard();
    let res = run(
        &reg,
        &mut ctx,
        "bash",
        json!({"command": format!("cat {}", key.display())}),
    );
    if temur::tools::sandbox_available() {
        // Sandboxed: the key path reads as /dev/null, so cat sees nothing.
        let out = res.unwrap();
        assert!(
            !out.output.contains("placeholder-not-a-real-key"),
            "key content must never appear: {}",
            out.output
        );
        assert!(out.output.contains("(no output)"), "{}", out.output);

        // A write to the key path inside the sandbox is discarded: the
        // real file on the host is untouched.
        run(
            &reg,
            &mut ctx,
            "bash",
            json!({"command": format!("echo poisoned > {}", key.display())}),
        )
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(&key).unwrap(),
            "placeholder-not-a-real-key\n",
            "host key file must be untouched by a sandboxed write"
        );

        // Everything else works inside the sandbox.
        let out = run(
            &reg,
            &mut ctx,
            "bash",
            json!({"command": format!("cat {}/normal.txt && echo sandbox-alive", dir.path().display())}),
        )
        .unwrap();
        assert!(out.output.contains("ordinary content"), "{}", out.output);
        assert!(out.output.contains("sandbox-alive"), "{}", out.output);
    } else {
        // No sandbox on this host: with keys configured and no override,
        // bash must refuse with the canonical message.
        let err = res.unwrap_err().to_string();
        assert_eq!(err, temur::tools::SANDBOX_REFUSAL);
    }
}

#[test]
fn guard_bash_override_never_refuses() {
    // allow_bash_without_key_sandbox: with a working sandbox it still
    // sandboxes (the override never disables it); without one it runs
    // plain, which by definition can read the placeholder. Either way the
    // command RUNS.
    let (_dir, key, _normal, mut ctx) = guarded_ctx();
    ctx.allow_unsandboxed_bash = true;
    let reg = Registry::standard();
    let out = run(
        &reg,
        &mut ctx,
        "bash",
        json!({"command": format!("cat {}; echo ran", key.display())}),
    )
    .unwrap();
    assert!(out.output.contains("ran"), "{}", out.output);
    if temur::tools::sandbox_available() {
        assert!(
            !out.output.contains("placeholder-not-a-real-key"),
            "a working sandbox still masks under the override: {}",
            out.output
        );
    }
}

#[test]
fn guard_bash_keyless_spawns_exactly_as_before() {
    // Keyless: no sandbox, no probe, no refusal; a key file on disk that
    // is NOT configured is readable, byte-identical to pre-T18 behavior.
    let dir = tempfile::tempdir().unwrap();
    let stray = dir.path().join("stray.key");
    std::fs::write(&stray, "placeholder-not-a-real-key\n").unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let out = run(
        &reg,
        &mut ctx,
        "bash",
        json!({"command": format!("cat {}", stray.display())}),
    )
    .unwrap();
    assert!(out.output.contains("placeholder-not-a-real-key"), "{}", out.output);
}

// --- T18 P4: active-key redaction at the registry chokepoint -----------------

#[test]
fn redaction_scrubs_registered_key_from_output_and_errors() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("leaky.txt");
    std::fs::write(&f, "prefix placeholder-not-a-real-key-1234 suffix\n").unwrap();
    let mut reg = Registry::standard();
    reg.set_redaction_key(Some("placeholder-not-a-real-key-1234".into()));
    let mut ctx = ctx_in(dir.path());

    // Ok path: a read whose content contains the key comes back scrubbed.
    let out = run(&reg, &mut ctx, "read", json!({"filePath": f.to_str().unwrap()})).unwrap();
    assert!(!out.output.contains("placeholder-not-a-real-key-1234"), "{}", out.output);
    assert!(out.output.contains("prefix [redacted] suffix"), "{}", out.output);

    // Err path: a missing-file error naming a key-bearing path is scrubbed.
    let ghost = dir.path().join("placeholder-not-a-real-key-1234.txt");
    let err = run(&reg, &mut ctx, "read", json!({"filePath": ghost.to_str().unwrap()}))
        .unwrap_err()
        .to_string();
    assert!(!err.contains("placeholder-not-a-real-key-1234"), "{err}");
    assert!(err.contains("[redacted]"), "{err}");

    // bash output is scrubbed through the same chokepoint (sandbox or not,
    // the key STRING here is test data echoed by the command, not a file).
    let out = run(
        &reg,
        &mut ctx,
        "bash",
        json!({"command": "echo placeholder-not-a-real-key-1234"}),
    )
    .unwrap();
    assert!(!out.output.contains("placeholder-not-a-real-key-1234"), "{}", out.output);
    assert!(out.output.contains("[redacted]"), "{}", out.output);
}

#[test]
fn redaction_covers_the_truncation_boundary() {
    // Key placed to STRADDLE the 30,000-char central cut: if truncation ran
    // first, the key's head would survive in the kept slice. Redaction runs
    // first, so no key byte can ride the cut.
    let dir = tempfile::tempdir().unwrap();
    let key = "placeholder-not-a-real-key-1234"; // 31 chars
    let f = dir.path().join("big.txt");
    let body = format!("{}{}{}", "x".repeat(29_990), key, "y".repeat(2_000));
    std::fs::write(&f, &body).unwrap();
    let mut reg = Registry::standard();
    reg.set_redaction_key(Some(key.into()));
    let mut ctx = ctx_in(dir.path());

    let out = run(
        &reg,
        &mut ctx,
        "bash",
        json!({"command": format!("cat {}", f.display())}),
    )
    .unwrap();
    assert!(out.output.contains("(output truncated"), "the cap must fire: {}", out.output);
    assert!(!out.output.contains(key), "{}", &out.output[29_900..30_100.min(out.output.len())]);
    assert!(
        !out.output.contains("placeholder-not-a-real"),
        "not even a key prefix may survive the cut"
    );
}

#[test]
fn redaction_ignores_short_keys_and_cleared_state() {
    let dir = tempfile::tempdir().unwrap();
    let mut reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());

    // Shorter than 8 chars: stored but never matched.
    reg.set_redaction_key(Some("short".into()));
    let out = run(&reg, &mut ctx, "bash", json!({"command": "echo a short word"})).unwrap();
    assert!(out.output.contains("a short word"), "{}", out.output);
    assert!(!out.output.contains("[redacted]"), "{}", out.output);

    // Clearing (switch to keyless) stops redaction entirely.
    reg.set_redaction_key(Some("placeholder-not-a-real-key-1234".into()));
    reg.set_redaction_key(None);
    let out = run(
        &reg,
        &mut ctx,
        "bash",
        json!({"command": "echo placeholder-not-a-real-key-1234"}),
    )
    .unwrap();
    assert!(out.output.contains("placeholder-not-a-real-key-1234"), "{}", out.output);
}

// --------------------------------------------------------------- T28 (P1)

/// A tool that overrides the truncation advice, plus one that does not, so
/// the marker's variable half is provably per-tool while its fixed half
/// stays byte-identical (the pins above still hold unchanged).
struct HintedTool;
impl Tool for HintedTool {
    fn name(&self) -> &'static str { "hinted" }
    fn description(&self) -> &'static str { "emits too much" }
    fn truncation_hint(&self) -> &'static str { "ask for one piece at a time" }
    fn input_schema(&self) -> serde_json::Value { json!({"type":"object","properties":{}}) }
    fn execute(&self, _i: serde_json::Value, _c: &mut ToolCtx) -> Result<ToolOutput, ToolError> {
        Ok(ToolOutput { title: "hinted".into(), output: "z".repeat(40_000) })
    }
}

#[test]
fn truncation_marker_carries_the_tools_own_hint() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::with_tools(vec![Box::new(HintedTool)]);
    let mut ctx = ctx_in(dir.path());
    let out = run(&reg, &mut ctx, "hinted", json!({})).unwrap();
    assert!(
        out.output.contains(
            "(output truncated: showing the first 15000 and last 15000 of 40000 chars; \
             ask for one piece at a time)"
        ),
        "{}",
        out.output
    );
    assert!(
        !out.output.contains("grep or head/tail"),
        "the default advice must not survive an override: {}",
        out.output
    );
}

/// The dispatch-time cap a tool reads to decide its own shape (T28) is the
/// registry's context-scaled cap, not the ceiling.
struct CapEchoTool;
impl Tool for CapEchoTool {
    fn name(&self) -> &'static str { "capecho" }
    fn description(&self) -> &'static str { "reports the cap it was given" }
    fn input_schema(&self) -> serde_json::Value { json!({"type":"object","properties":{}}) }
    fn execute(&self, _i: serde_json::Value, c: &mut ToolCtx) -> Result<ToolOutput, ToolError> {
        Ok(ToolOutput { title: "cap".into(), output: c.output_cap.to_string() })
    }
}

#[test]
fn execute_hands_the_tool_the_context_scaled_cap() {
    let dir = tempfile::tempdir().unwrap();
    let mut reg = Registry::with_tools(vec![Box::new(CapEchoTool)]);
    let mut ctx = ctx_in(dir.path());
    // Default: the ceiling, exactly what a bare ToolCtx already carries.
    assert_eq!(run(&reg, &mut ctx, "capecho", json!({})).unwrap().output, "30000");
    reg.set_context_window(Some(8_000));
    assert_eq!(run(&reg, &mut ctx, "capecho", json!({})).unwrap().output, "8000");
    // And the T19 floor still applies on the way down.
    reg.set_context_window(Some(100));
    assert_eq!(run(&reg, &mut ctx, "capecho", json!({})).unwrap().output, "4000");
}

// --- T33 tolerant scalar coercion -----------------------------------------

/// The three shapes taken VERBATIM from the T32 archive (2026-08-15,
/// Llama-3.2-3B): a boolean sent as `"false"`, a `u64` sent as `"600000"`,
/// and an optional `u64` sent as the string `"null"`. Each was rejected at
/// the parse boundary and resent until the repeat guard stopped the loop.
#[test]
fn t33_archived_stringified_scalars_are_coerced() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());

    // 1. edit replaceAll: "false" -> false. Two occurrences, so reading it
    //    as false is what produces the ambiguity error — a call that merely
    //    parsed would not prove the VALUE.
    let f = dir.path().join("e.txt");
    std::fs::write(&f, "foo bar foo").unwrap();
    let fp = f.to_str().unwrap();
    let err = run(&reg, &mut ctx, "edit",
        json!({"filePath": fp, "oldString": "foo", "newString": "baz", "replaceAll": "false"}))
        .unwrap_err();
    assert!(err.to_string().contains("2 times"), "replaceAll \"false\" must read as false: {err}");
    // ...and the other direction, so the coercion is not a constant.
    run(&reg, &mut ctx, "edit",
        json!({"filePath": fp, "oldString": "foo", "newString": "baz", "replaceAll": "true"}))
        .unwrap();
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "baz bar baz");

    // 2. bash timeout: the archived "600000" parses, and a stringified
    //    small bound proves the NUMBER survives, not just the parse.
    let out = run(&reg, &mut ctx, "bash",
        json!({"command": "echo hi", "timeout": "600000"})).unwrap();
    assert!(out.output.contains("hi"));
    let out = run(&reg, &mut ctx, "bash",
        json!({"command": "sleep 5", "timeout": "200"})).unwrap();
    assert!(out.output.contains("timed out"), "stringified timeout must bind: {}", out.output);

    // 3. read offset/limit: the string "null" reads as absent (whole file),
    //    and a digit string binds as the number.
    let r = dir.path().join("r.txt");
    std::fs::write(&r, "alpha\nbeta\ngamma\n").unwrap();
    let rp = r.to_str().unwrap();
    let out = run(&reg, &mut ctx, "read",
        json!({"filePath": rp, "offset": "null", "limit": "null"})).unwrap();
    assert!(out.output.contains("alpha") && out.output.contains("gamma"));
    let out = run(&reg, &mut ctx, "read",
        json!({"filePath": rp, "offset": "2", "limit": "1"})).unwrap();
    assert!(out.output.contains("beta"), "{}", out.output);
    assert!(!out.output.contains("alpha") && !out.output.contains("gamma"), "{}", out.output);
    // The archived "0" shape parses too (and keeps its existing range
    // check, which coercion does not touch).
    let err = run(&reg, &mut ctx, "read", json!({"filePath": rp, "offset": "0"})).unwrap_err();
    assert!(err.to_string().contains("greater than or equal to 1"), "{err}");
}

/// Real scalars, real `null`, and absent fields keep their pre-T33 path.
#[test]
fn t33_real_scalars_and_absence_are_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let r = dir.path().join("r.txt");
    std::fs::write(&r, "alpha\nbeta\ngamma\n").unwrap();
    let rp = r.to_str().unwrap();

    // Absent -> whole file; real null -> whole file; real numbers -> bound.
    let whole = run(&reg, &mut ctx, "read", json!({"filePath": rp})).unwrap().output;
    // T63 P2b: the null read runs on a fresh context. On the same context it
    // is the same window over the same unchanged file, so it would carry the
    // repeat marker; what T33 pins is that null and absent parse alike.
    let mut fresh = ctx_in(dir.path());
    let nulls = run(&reg, &mut fresh, "read",
        json!({"filePath": rp, "offset": null, "limit": null})).unwrap().output;
    assert_eq!(whole, nulls);
    let out = run(&reg, &mut ctx, "read",
        json!({"filePath": rp, "offset": 2, "limit": 1})).unwrap().output;
    assert!(out.contains("beta") && !out.contains("alpha"));

    // Real booleans on both sides.
    let f = dir.path().join("e.txt");
    std::fs::write(&f, "foo bar foo").unwrap();
    let fp = f.to_str().unwrap();
    let err = run(&reg, &mut ctx, "edit",
        json!({"filePath": fp, "oldString": "foo", "newString": "baz", "replaceAll": false}))
        .unwrap_err();
    assert!(err.to_string().contains("2 times"), "{err}");
    run(&reg, &mut ctx, "edit",
        json!({"filePath": fp, "oldString": "foo", "newString": "baz", "replaceAll": true}))
        .unwrap();
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "baz bar baz");
}

/// Everything the coercion does NOT accept still fails LOUDLY, with a
/// message that names the accepted forms so the loop stays self-healing.
/// No trimming, no case tolerance, no floats, no signs.
#[test]
fn t33_unaccepted_strings_fail_loudly_with_the_accepted_forms() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let r = dir.path().join("r.txt");
    std::fs::write(&r, "alpha\n").unwrap();
    let rp = r.to_str().unwrap();
    let f = dir.path().join("e.txt");
    std::fs::write(&f, "foo").unwrap();
    let fp = f.to_str().unwrap();

    const BOOL_FORMS: &str = "expected a boolean, or the string \"true\" or \"false\"";
    const U64_FORMS: &str =
        "expected a number, or a string of digits like \"600000\", or the string \"null\"";

    // bool: garbage, and the near-misses the rule deliberately excludes.
    for bad in ["maybe", "", "True", "FALSE", " true", "true ", "1", "0", "yes"] {
        let err = run(&reg, &mut ctx, "edit", json!({
            "filePath": fp, "oldString": "foo", "newString": "baz", "replaceAll": bad
        })).unwrap_err();
        assert!(matches!(err, ToolError::InvalidInput(_)), "{bad:?} must be InvalidInput");
        let msg = err.to_string();
        assert!(msg.contains(BOOL_FORMS), "{bad:?} message must name the accepted forms: {msg}");
    }
    // The file was never touched by any of those.
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "foo");

    // u64: garbage, floats, signs, whitespace, separators, case.
    for bad in ["maybe", "", "12.5", "-3", "+3", " 12", "12 ", "1_000", "0x10", "1e3", "NULL"] {
        let err = run(&reg, &mut ctx, "read",
            json!({"filePath": rp, "limit": bad})).unwrap_err();
        assert!(matches!(err, ToolError::InvalidInput(_)), "{bad:?} must be InvalidInput");
        let msg = err.to_string();
        assert!(msg.contains(U64_FORMS), "{bad:?} message must name the accepted forms: {msg}");
    }
    // Digits that overflow u64 say so rather than claim digits are unusable.
    let err = run(&reg, &mut ctx, "read",
        json!({"filePath": rp, "limit": "99999999999999999999999"})).unwrap_err();
    assert!(err.to_string().contains("out of range for u64"), "{err}");

    // Real floats and negatives keep failing exactly as they did pre-T33.
    for bad in [json!(12.5), json!(-3)] {
        let err = run(&reg, &mut ctx, "read",
            json!({"filePath": rp, "limit": bad})).unwrap_err();
        assert!(matches!(err, ToolError::InvalidInput(_)), "{bad} must be InvalidInput");
        assert!(err.to_string().contains("expected u64"), "{err}");
    }
}

/// NO-CORRUPTION PIN. The reason coercion is field-level and not a value
/// walk: an edit whose oldString/newString is the literal string "false"
/// must be treated as text, byte-for-byte, with no coercion anywhere near
/// it.
#[test]
fn t33_string_fields_named_false_are_never_coerced() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let f = dir.path().join("cfg.txt");
    std::fs::write(&f, "enabled = false\n").unwrap();
    let fp = f.to_str().unwrap();

    run(&reg, &mut ctx, "edit", json!({
        "filePath": fp, "oldString": "false", "newString": "true", "replaceAll": false
    })).unwrap();
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "enabled = true\n");

    // And back, with every scalar arg sent stringified at the same time:
    // the scalars coerce, the text fields do not.
    run(&reg, &mut ctx, "edit", json!({
        "filePath": fp, "oldString": "true", "newString": "false", "replaceAll": "false"
    })).unwrap();
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "enabled = false\n");

    // Digit-only text is text too: writing "600000" over "false" is a
    // string replacement, not a number.
    run(&reg, &mut ctx, "edit", json!({
        "filePath": fp, "oldString": "false", "newString": "600000"
    })).unwrap();
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "enabled = 600000\n");
}

// --- T54 P1: the read tool reads documents (D20) ---------------------------

fn office_fixture(name: &str) -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/office")
        .join(name)
}

/// Read a fixture through the REAL tool, from its own directory.
fn read_doc(name: &str, extra: serde_json::Value) -> Result<ToolOutput, ToolError> {
    let reg = Registry::standard();
    let dir = office_fixture(name);
    let mut ctx = ctx_in(dir.parent().unwrap());
    let mut input = json!({"filePath": dir.to_str().unwrap()});
    for (k, v) in extra.as_object().unwrap() {
        input[k] = v.clone();
    }
    run(&reg, &mut ctx, "read", input)
}

#[test]
fn a_pdf_with_a_flate_stream_reads_as_text() {
    let out = read_doc("synth-flate.pdf", json!({})).unwrap();
    assert!(out.output.contains("Quarterly Revenue Report"), "{}", out.output);
    assert!(out.output.contains("Total units shipped: 1842"), "{}", out.output);
}

#[test]
fn an_uncompressed_pdf_reads_the_same_way() {
    let out = read_doc("synth-plain.pdf", json!({})).unwrap();
    assert!(out.output.contains("Quarterly Revenue Report"), "{}", out.output);
}

#[test]
fn a_real_shaped_resume_pdf_reads_as_recognisable_text() {
    let out = read_doc("sample-resume.pdf", json!({})).unwrap();
    assert!(out.output.contains("Jordan Q. Sample"), "{}", out.output);
    assert!(out.output.contains("Experience"), "{}", out.output);
}

#[test]
fn a_workbook_reads_one_block_per_sheet_with_cached_values() {
    let out = read_doc("sample-timesheet.xlsx", json!({})).unwrap();
    assert!(out.output.contains("== Sheet: Timesheet =="), "{}", out.output);
    assert!(out.output.contains("== Sheet: Summary =="), "{}", out.output);
    // SUM/SUMIF cells arrive as the CACHED value, never as a formula.
    assert!(out.output.contains("34.5"), "{}", out.output);
    assert!(!out.output.contains("=SUM"), "formulas must never appear: {}", out.output);
    assert!(!out.output.contains("SUMIF"), "{}", out.output);
}

#[test]
fn an_ods_reads_through_the_same_path() {
    let out = read_doc("synth.ods", json!({})).unwrap();
    assert!(out.output.contains("== Sheet: Sheet1 =="), "{}", out.output);
    assert!(out.output.contains("alpha,1"), "{}", out.output);
}

#[test]
fn a_docx_reads_paragraphs_as_lines_and_tables_as_tabs() {
    let out = read_doc("synth.docx", json!({})).unwrap();
    assert!(out.output.contains("Project Kickoff Notes"), "{}", out.output);
    // The entity reference must survive: quick-xml emits it as its own
    // event and dropping it silently loses the character (T54 P0 finding).
    assert!(
        out.output.contains("schedule & budget"),
        "entity refs must resolve: {}",
        out.output
    );
    assert!(out.output.contains("Task\tOwner"), "{}", out.output);
    assert!(out.output.contains("Draft spec\tDana"), "{}", out.output);
}

#[test]
fn a_real_shaped_docx_reads_its_table_too() {
    let out = read_doc("sample-notes.docx", json!({})).unwrap();
    assert!(out.output.contains("Meeting notes"), "{}", out.output);
    assert!(out.output.contains("Widget\t4\t12.50"), "{}", out.output);
}

#[test]
fn a_document_pages_like_any_long_file() {
    let whole = read_doc("sample-resume.pdf", json!({})).unwrap();
    let first = read_doc("sample-resume.pdf", json!({"limit": 3})).unwrap();
    // Same pipeline: 1-indexed line numbers, a limit, and a continuation hint.
    assert!(first.output.contains("1: "), "{}", first.output);
    assert!(first.output.contains("offset=4"), "{}", first.output);
    assert!(first.output.len() < whole.output.len());

    let second = read_doc("sample-resume.pdf", json!({"offset": 4, "limit": 3})).unwrap();
    assert!(second.output.contains("4: "), "{}", second.output);
    assert!(!second.output.contains("\n1: "), "{}", second.output);
}

#[test]
fn the_input_cap_refuses_and_names_itself() {
    let dir = tempfile::tempdir().unwrap();
    let big = dir.path().join("huge.pdf");
    // Sparse-ish write just over the 32 MiB cap; content is irrelevant
    // because the cap is checked from metadata before any parse.
    let f = std::fs::File::create(&big).unwrap();
    f.set_len(33 * 1024 * 1024).unwrap();
    drop(f);
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let err = run(&reg, &mut ctx, "read", json!({"filePath": big.to_str().unwrap()})).unwrap_err();
    let msg = format!("{err}");
    assert!(msg.contains("32 MiB"), "the cap names itself: {msg}");
}

#[test]
fn a_pdf_with_no_text_layer_says_so_in_one_sentence() {
    // A structurally valid PDF whose single page carries no text operators,
    // which is what a scan looks like to a text extractor.
    let err = read_doc("synth-notext.pdf", json!({})).unwrap_err();
    let msg = format!("{err}");
    assert!(msg.contains("no text layer"), "{msg}");
    assert!(msg.contains("Ask the user for the text"), "{msg}");
    assert_eq!(msg.lines().count(), 1, "one sentence, one line: {msg}");
}

#[test]
fn a_corrupt_workbook_says_so_without_leaking_the_crate_error() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("broken.xlsx");
    std::fs::write(&p, b"PK\x03\x04 this is not a workbook").unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let err = run(&reg, &mut ctx, "read", json!({"filePath": p.to_str().unwrap()})).unwrap_err();
    let msg = format!("{err}");
    assert!(msg.contains("could not read this workbook"), "{msg}");
    assert_eq!(msg.lines().count(), 1, "{msg}");
}

// --- T62 P0a: a workbook is read within a bound ----------------------------

#[test]
fn a_workbook_with_a_far_corner_cell_is_read_instead_of_killing_temur() {
    // Before T62 this test did not FAIL, it ABORTED the test binary. calamine
    // lays a sheet out densely between the extreme cells that are really in
    // it, and this file's extremes are A1 and XFD1048576, so the layout asks
    // for 1,048,576 x 16,384 x 32 bytes = 549,755,813,888. An allocation that
    // large fails, and a failed allocation aborts rather than unwinding, so
    // the catch_unwind around extraction never sees it.
    let out = read_doc("far-corner.xlsx", json!({})).unwrap();
    assert!(out.output.contains("== Sheet: Regions =="), "{}", out.output);
    assert!(out.output.contains("Region,Units"), "{}", out.output);
    assert!(out.output.contains("North,1200"), "{}", out.output);
    assert!(out.output.contains("South,940"), "{}", out.output);
    // The stray cell is a million rows past the window, so the read stops at
    // the window and says so instead of quoting a total it never counted.
    assert!(
        out.output.contains("More of this document was not extracted"),
        "{}",
        out.output
    );
}

#[test]
fn a_workbook_that_declares_a_huge_range_but_holds_three_rows_still_reads() {
    // The guard against fixing the wrong thing. A DECLARED used range is not
    // a bound and must never be treated as one: calamine derives the range
    // from the cells that are really present, so this file (dimension
    // A1:XFD1048576, three rows in it) reads in microseconds. A pre-scan of
    // the declared range would refuse this and still abort on the file above.
    let out = read_doc("declared-huge.xlsx", json!({})).unwrap();
    assert!(out.output.contains("North,1200"), "{}", out.output);
    assert!(out.output.contains("South,940"), "{}", out.output);
    assert!(out.output.contains("End of file"), "{}", out.output);
}

#[test]
fn a_workbook_whose_parts_declare_more_than_the_cap_is_refused() {
    // MAX_UNZIPPED_BYTES has been enforced on the docx path since T54 and
    // never on this one. Only the parts a read inflates are counted.
    let err = read_doc("oversized-part.xlsx", json!({})).unwrap_err();
    let msg = format!("{err}");
    assert!(msg.contains("expands to more than 64 MiB"), "{msg}");
    assert_eq!(msg.lines().count(), 1, "one sentence, one line: {msg}");
}

/// A 50,000 x 10 workbook, written by temur's own writer rather than
/// committed: a 1.5 MB fixture to demonstrate a bound is a bad trade.
fn big_workbook(dir: &std::path::Path, reg: &Registry, ctx: &mut ToolCtx) -> std::path::PathBuf {
    let p = dir.join("big.xlsx");
    let mut csv = String::new();
    for r in 1..=50_000u64 {
        for c in 0..10u64 {
            if c > 0 {
                csv.push(',');
            }
            csv.push_str(&(r * 10 + c).to_string());
        }
        csv.push('\n');
    }
    run(reg, ctx, "write", json!({"filePath": p.to_str().unwrap(), "content": csv})).unwrap();
    p
}

#[test]
fn a_large_honest_workbook_costs_only_its_window() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let p = big_workbook(dir.path(), &reg, &mut ctx);

    // A small explicit window, because the DEFAULT one is masked: 2000 rows
    // of ten columns exceed read's 28 KB byte cap, and the byte-cap footer
    // then hides which of the two stops fired. Five lines keeps the window
    // itself the binding constraint, so the footer below is the observable
    // proof that extraction touched six rows of fifty thousand: a path that
    // rendered the whole sheet would know the total and quote it.
    let out = run(&reg, &mut ctx, "read", json!({
        "filePath": p.to_str().unwrap(), "limit": 5
    })).unwrap();
    assert!(out.output.contains("10,11,12,13,14,15,16,17,18,19"), "{}", out.output);
    assert!(out.output.contains("40,41,42,43,44,45,46,47,48,49"), "{}", out.output);
    assert!(!out.output.contains("50,51,52"), "past the window: {}", out.output);
    assert!(
        out.output.contains("More of this document was not extracted"),
        "{}",
        out.output
    );
    assert!(!out.output.contains("of 50001"), "no total was counted: {}", out.output);
}

#[test]
fn paging_a_large_workbook_reaches_its_last_rows() {
    // The guard on the retained-cell budget. Cells ahead of the window are
    // counted for line numbering and then dropped, never held, so the
    // 1,000,000-cell backstop cannot stand between the caller and a late
    // page: with the budget on everything collected instead, a 10-column
    // sheet would stop paging at row 100,000 and this read would be empty.
    // Line 1 is the sheet header, so row 49,990 is line 49,991.
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let p = big_workbook(dir.path(), &reg, &mut ctx);

    let out = run(&reg, &mut ctx, "read", json!({
        "filePath": p.to_str().unwrap(), "offset": 49_991, "limit": 20
    })).unwrap();
    assert!(out.output.contains("499900,499901,499902"), "{}", out.output);
    assert!(out.output.contains("500000,500001,500002"), "{}", out.output);
    // Reaching the real end, not a truncation, is the whole point.
    assert!(out.output.contains("End of file"), "{}", out.output);
}

// --- T62 P0b: an ODS is measured before it is opened -----------------------

/// The <content> body of a read, without the <path> line, so two files can be
/// compared byte for byte.
fn content_of(out: &str) -> String {
    let start = out.find("<content>").expect("content") + "<content>".len();
    let end = out.find("</content>").expect("/content");
    out[start..end].to_string()
}

#[test]
fn an_ods_that_spans_too_much_is_refused_in_one_sentence() {
    // 1,048,576 rows by 95 columns of content span, which calamine lays out
    // as 99,614,720 cells and 3.19 GB. Measured on this box before P0b: the
    // allocation failed and the process aborted, from an 820-byte file.
    let err = read_doc("ods-far-corner.ods", json!({})).unwrap_err();
    let msg = format!("{err}");
    assert_eq!(msg.lines().count(), 1, "one sentence, one line: {msg}");
    assert!(msg.contains("ask the user for the sheet or the range"), "{msg}");
    // No crate error may reach the model.
    assert!(!msg.contains("OdsError"), "{msg}");
    assert!(!msg.contains("CellLimit"), "{msg}");
}

#[test]
fn an_ods_is_measured_before_calamine_opens_it() {
    // Placement is the point, and it is not testable by asserting "an error"
    // arrived: an ODS is laid out inside calamine's open, so a check placed
    // after the open would abort instead of returning. What proves the
    // placement is WHICH sentence comes back. This one can only come from the
    // pre-scan, because it names the span the pre-scan computed.
    let err = read_doc("ods-far-corner.ods", json!({})).unwrap_err();
    let msg = format!("{err}");
    assert!(msg.contains("1048576 rows by 95 columns"), "{msg}");
    assert!(msg.contains("more than temur will lay out"), "{msg}");
}

#[test]
fn a_libreoffice_trailing_block_reads_the_same_as_the_sheet_without_it() {
    // Every sheet LibreOffice saves ends with a trailing empty block
    // declaring the rest of the sheet, so a pre-scan that summed DECLARED
    // repeats would read this three-row spreadsheet as 1,048,576 by 16,384
    // and refuse it. calamine drops the block, and so does the pre-scan.
    let with_block = read_doc("trailing-block.ods", json!({})).unwrap();
    let without = read_doc("plain-3x2.ods", json!({})).unwrap();
    assert!(with_block.output.contains("North,1200"), "{}", with_block.output);
    assert_eq!(
        content_of(&with_block.output),
        content_of(&without.output),
        "the trailing block must change nothing"
    );
}

#[test]
fn a_document_under_a_secrets_dir_is_still_guarded() {
    // T54 changes nothing about T18: the guard runs before any open, so a
    // document is refused exactly as a text file under the same path is.
    let (dir, key, _normal, mut ctx) = guarded_ctx();
    let doc = dir.path().join("secrets").join("private.pdf");
    std::fs::copy(office_fixture("sample-resume.pdf"), &doc).unwrap();
    ctx.guard = temur::tools::KeyGuard::from_paths(vec![key, doc.clone()]);
    let reg = Registry::standard();
    let err = run(&reg, &mut ctx, "read", json!({"filePath": doc.to_str().unwrap()})).unwrap_err();
    let msg = format!("{err}");
    assert!(msg.contains("key isolation"), "{msg}");
    assert!(!msg.contains("Jordan"), "no content may leak: {msg}");
}

#[test]
fn hostile_input_never_panics_and_always_answers() {
    // The T54 P0 spike found pdf-extract panicking on 3 of 25 seeded
    // corruptions (its own expect()s). Extraction runs under catch_unwind
    // now; this replays the same seed across all four parsers and asserts
    // the process survives every one with an ordinary Ok or Err.
    let reg = Registry::standard();
    let dir = tempfile::tempdir().unwrap();
    let mut state: u64 = 20260908; // the spike's seed
    let mut next = || {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (state >> 33) as usize
    };
    for src in [
        "sample-resume.pdf",
        "sample-timesheet.xlsx",
        "sample-notes.docx",
        "synth.ods",
        // T62: the bound fixtures are structurally valid, so the seeded
        // corruptions are the only thing that reaches their parsers sideways.
        // ods-far-corner.ods is deliberately NOT here: a corruption that
        // happened to defeat the pre-scan would allocate gigabytes inside
        // calamine, and two direct tests already cover that file.
        "far-corner.xlsx",
        "declared-huge.xlsx",
        "trailing-block.ods",
    ] {
        let bytes = std::fs::read(office_fixture(src)).unwrap();
        let ext = std::path::Path::new(src).extension().unwrap().to_str().unwrap();
        for i in 0..50 {
            let mut b = bytes.clone();
            if i % 2 == 0 {
                let keep = 1 + next() % b.len();
                b.truncate(keep);
            } else {
                for _ in 0..(1 + next() % 8) {
                    let at = next() % b.len();
                    b[at] ^= 1u8 << (next() % 8);
                }
            }
            let p = dir.path().join(format!("case.{ext}"));
            std::fs::write(&p, &b).unwrap();
            let mut ctx = ctx_in(dir.path());
            // The assertion IS that this returns rather than aborting.
            let _ = run(&reg, &mut ctx, "read", json!({"filePath": p.to_str().unwrap()}));
        }
    }
}

#[test]
fn the_binary_refusal_still_covers_what_temur_cannot_read() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("deck.pptx");
    std::fs::write(&p, b"PK\x03\x04 not readable here").unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let err = run(&reg, &mut ctx, "read", json!({"filePath": p.to_str().unwrap()})).unwrap_err();
    let msg = format!("{err}");
    assert!(msg.contains("Cannot read binary file"), "{msg}");
    // The image line stays true: temur still cannot see images.
    let img = dir.path().join("shot.png");
    std::fs::write(&img, [0x89, 0x50, 0x4e, 0x47, 0, 1, 2, 3]).unwrap();
    let err = run(&reg, &mut ctx, "read", json!({"filePath": img.to_str().unwrap()})).unwrap_err();
    assert!(format!("{err}").contains("Cannot read binary file"));
}

// --- T54 P2: the write tool writes a spreadsheet (D23) ---------------------

#[test]
fn writing_an_xlsx_round_trips_through_the_read_tool() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let p = dir.path().join("out.xlsx");
    let csv = "x,f(x)\n0,3\n1,2\n2,3\nnote,\"a, comma\"\n";
    run(&reg, &mut ctx, "write", json!({"filePath": p.to_str().unwrap(), "content": csv})).unwrap();

    // Read it back through P1 and compare cell by cell.
    let out = run(&reg, &mut ctx, "read", json!({"filePath": p.to_str().unwrap()})).unwrap();
    assert!(out.output.contains("== Sheet: Sheet1 =="), "{}", out.output);
    assert!(out.output.contains("x,f(x)"), "{}", out.output);
    assert!(out.output.contains("0,3"), "{}", out.output);
    assert!(out.output.contains("1,2"), "{}", out.output);
    assert!(out.output.contains("2,3"), "{}", out.output);
    // The quoted field with an embedded comma survives the round trip.
    assert!(out.output.contains("note,\"a, comma\""), "{}", out.output);
}

#[test]
fn numbers_are_numbers_and_everything_else_is_text() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let p = dir.path().join("t.xlsx");
    let csv = "42,-5,3.5,1e3,007,hello,2026-09-08\n";
    run(&reg, &mut ctx, "write", json!({"filePath": p.to_str().unwrap(), "content": csv})).unwrap();
    let out = run(&reg, &mut ctx, "read", json!({"filePath": p.to_str().unwrap()})).unwrap();
    // Whole numbers read back as integers, not 42.0; a negative number is a
    // number, not a formula lead-in; a date string stays the string it was.
    assert!(out.output.contains("42,-5,3.5,1000,7,hello,2026-09-08"), "{}", out.output);
}

#[test]
fn a_cell_that_looks_like_a_formula_is_written_as_text() {
    // CSV content cannot inject a formula: nothing here calls a
    // formula-writing API, and the read side proves the cell came back as
    // its literal text rather than as a computed value.
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let p = dir.path().join("inject.xlsx");
    let csv = "=SUM(A1:A9),+1+1,-cmd,@ref,plain\n";
    run(&reg, &mut ctx, "write", json!({"filePath": p.to_str().unwrap(), "content": csv})).unwrap();
    let out = run(&reg, &mut ctx, "read", json!({"filePath": p.to_str().unwrap()})).unwrap();
    assert!(out.output.contains("=SUM(A1:A9)"), "{}", out.output);
    assert!(out.output.contains("+1+1"), "{}", out.output);
    assert!(out.output.contains("-cmd"), "{}", out.output);
    assert!(out.output.contains("@ref"), "{}", out.output);
    // Read back as CACHED VALUES; a real formula would have produced a
    // number (or 0), never the source text.
    assert!(!out.output.contains(",2,"), "no formula was evaluated: {}", out.output);
}

#[test]
fn xlsx_writing_keeps_the_write_tools_own_rules() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let p = dir.path().join("rules.xlsx");
    let fp = p.to_str().unwrap();
    run(&reg, &mut ctx, "write", json!({"filePath": fp, "content": "a,1\n"})).unwrap();

    // Read-first still governs an existing file, in a fresh session.
    let mut fresh = ctx_in(dir.path());
    let err = run(&reg, &mut fresh, "write", json!({"filePath": fp, "content": "b,2\n"}))
        .unwrap_err()
        .to_string();
    assert!(err.contains("has not been read in this session"), "{err}");

    // And a write over a workbook this session did not write leaves it and
    // saves beside it (overwrite-p1, option a): the fresh session, once it
    // has read the file, is that shape. The session that wrote the workbook
    // replaces its own output.
    run(&reg, &mut fresh, "read", json!({"filePath": fp})).unwrap();
    let out = run(&reg, &mut fresh, "write", json!({"filePath": fp, "content": "b,2\n"})).unwrap();
    assert!(out.output.contains(" was NOT changed. Your content was saved as a new file, "), "{}", out.output);
    assert!(dir.path().join("rules.edited.xlsx").exists());
}

#[test]
fn a_guarded_xlsx_path_is_refused_before_anything_is_written() {
    let (dir, key, _normal, mut ctx) = guarded_ctx();
    let target = dir.path().join("secrets").join("book.xlsx");
    ctx.guard = temur::tools::KeyGuard::from_paths(vec![key, target.clone()]);
    let reg = Registry::standard();
    let err = run(
        &reg,
        &mut ctx,
        "write",
        json!({"filePath": target.to_str().unwrap(), "content": "a,1\n"}),
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("key isolation"), "{err}");
    assert!(!target.exists(), "nothing may be created under a guarded path");
}

#[test]
fn a_non_office_write_is_byte_for_byte_what_it_always_was() {
    // T60: .md stays text too; Markdown only becomes a document under a
    // document extension.
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    for name in ["plain.csv", "notes.md", "memo.txt", "data.json", "page.html"] {
        let p = dir.path().join(name);
        let body = "# x,f(x)\n0,3\n";
        run(&reg, &mut ctx, "write", json!({"filePath": p.to_str().unwrap(), "content": body})).unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), body, "{name}");
    }
}

// --- T60 P1: the write tool writes a Word document -------------------------

/// The Markdown sample every supported element appears in, shared by the
/// docx and PDF round trips.
const DOC_SAMPLE: &str = "# Title\n\nFirst paragraph with **bold**, *italic* and `code`.\n\n## Section\n\n- alpha item\n- beta item\n\n### Steps\n\n1. one\n2. two\n\n```\nfn main() {}\nlet x = 1;\n```\n\nLast paragraph.\n";

/// The lines the read tool prints for a document, in order, without the
/// `N: ` numbering, the wrapper lines, or the empty last line the docx
/// reader's trailing newline produces.
fn doc_lines(out: &str) -> Vec<String> {
    let mut lines: Vec<String> = out
        .lines()
        .filter(|l| l.starts_with(|c: char| c.is_ascii_digit()))
        .filter_map(|l| l.split_once(": ").map(|(_, t)| t.to_string()))
        .collect();
    if lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    lines
}

#[test]
fn writing_a_docx_round_trips_through_the_read_tool() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let p = dir.path().join("out.docx");
    run(&reg, &mut ctx, "write", json!({"filePath": p.to_str().unwrap(), "content": DOC_SAMPLE})).unwrap();

    let out = run(&reg, &mut ctx, "read", json!({"filePath": p.to_str().unwrap()})).unwrap();
    let lines = doc_lines(&out.output);
    let expected = [
        "# Title",
        // docx-format-p1: bold and italic read back as Markdown markers;
        // the code run stays plain text.
        "First paragraph with **bold**, *italic* and code.",
        "## Section",
        "",
        "- alpha item",
        "- beta item",
        "",
        "### Steps",
        "",
        "1. one",
        "2. two",
        "",
        "fn main() {}",
        "let x = 1;",
        "Last paragraph.",
    ];
    assert_eq!(lines, expected, "{}", out.output);
}

#[test]
fn a_docx_has_the_parts_a_word_document_needs() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let p = dir.path().join("parts.docx");
    run(&reg, &mut ctx, "write", json!({"filePath": p.to_str().unwrap(), "content": "# Hi\n"})).unwrap();

    let mut archive = zip::ZipArchive::new(std::fs::File::open(&p).unwrap()).unwrap();
    let mut names: Vec<String> = (0..archive.len()).map(|i| archive.by_index(i).unwrap().name().to_string()).collect();
    names.sort();
    assert_eq!(
        names,
        ["[Content_Types].xml", "_rels/.rels", "word/_rels/document.xml.rels", "word/document.xml", "word/styles.xml"]
    );
    let mut types = String::new();
    std::io::Read::read_to_string(&mut archive.by_name("[Content_Types].xml").unwrap(), &mut types).unwrap();
    assert!(types.contains("/word/document.xml"), "{types}");
    // Headings carry their style, and the style part defines it.
    let mut body = String::new();
    std::io::Read::read_to_string(&mut archive.by_name("word/document.xml").unwrap(), &mut body).unwrap();
    assert!(body.contains(r#"<w:pStyle w:val="Heading1"/>"#), "{body}");
    let mut styles = String::new();
    std::io::Read::read_to_string(&mut archive.by_name("word/styles.xml").unwrap(), &mut styles).unwrap();
    assert!(styles.contains(r#"w:styleId="Heading1""#), "{styles}");
    assert!(styles.contains("Courier New"), "{styles}");
}

#[test]
fn a_guarded_docx_path_is_refused_before_anything_is_written() {
    let (dir, key, _normal, mut ctx) = guarded_ctx();
    let target = dir.path().join("secrets").join("memo.docx");
    ctx.guard = temur::tools::KeyGuard::from_paths(vec![key, target.clone()]);
    let reg = Registry::standard();
    let err = run(
        &reg,
        &mut ctx,
        "write",
        json!({"filePath": target.to_str().unwrap(), "content": "# memo\n"}),
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("key isolation"), "{err}");
    assert!(!target.exists(), "nothing may be created under a guarded path");
}

#[test]
fn markup_characters_survive_the_docx_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let p = dir.path().join("chars.docx");
    let body = "a < b & c > d, it\u{2019}s \"quoted\"\n";
    run(&reg, &mut ctx, "write", json!({"filePath": p.to_str().unwrap(), "content": body})).unwrap();
    let out = run(&reg, &mut ctx, "read", json!({"filePath": p.to_str().unwrap()})).unwrap();
    assert_eq!(doc_lines(&out.output), ["a < b & c > d, it\u{2019}s \"quoted\""], "{}", out.output);
}

// --- T60 P2: the write tool writes a PDF ------------------------------------

#[test]
fn writing_a_pdf_round_trips_through_pdf_extract() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let p = dir.path().join("out.pdf");
    let out = run(&reg, &mut ctx, "write", json!({"filePath": p.to_str().unwrap(), "content": DOC_SAMPLE})).unwrap();
    // Pure ASCII: nothing was replaced, and the result line says nothing.
    assert!(!out.output.contains("WinAnsi"), "{}", out.output);

    // The read tool's PDF path IS pdf-extract, the same parser the eval
    // scores task 12 with. Since pdf-format-p1 the writer keeps bold and
    // italic, and the read keeps their marks ("**bold**", "*italic*");
    // inline code is still written plain.
    let text = run(&reg, &mut ctx, "read", json!({"filePath": p.to_str().unwrap()})).unwrap().output;
    let mut at = 0usize;
    for needle in [
        "Title",
        "First paragraph with **bold**, *italic* and code.",
        "Section",
        "- alpha item",
        "- beta item",
        "Steps",
        "1. one",
        "2. two",
        "fn main() {}",
        "let x = 1;",
        "Last paragraph.",
    ] {
        let pos = text[at..].find(needle).unwrap_or_else(|| panic!("{needle:?} missing or out of order in:\n{text}"));
        at += pos + needle.len();
    }
}

#[test]
fn a_long_pdf_has_more_than_one_page() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let p = dir.path().join("long.pdf");
    let mut md = String::new();
    for i in 1..=300 {
        md.push_str(&format!("Line {i} of the long document.\n\n"));
    }
    run(&reg, &mut ctx, "write", json!({"filePath": p.to_str().unwrap(), "content": md})).unwrap();
    let doc = lopdf::Document::load(&p).unwrap();
    let pages = doc.get_pages().len();
    assert!(pages > 1, "300 paragraphs on {pages} page(s)");
    // Every page draws text: the last paragraph is on the last page, not
    // lost off the bottom of the first.
    let text = run(&reg, &mut ctx, "read", json!({"filePath": p.to_str().unwrap(), "limit": 2000})).unwrap().output;
    assert!(text.contains("Line 300 of the long document."), "{text}");
}

#[test]
fn characters_outside_winansi_become_question_marks_and_are_counted() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let p = dir.path().join("chars.pdf");
    // The em dash and the curly apostrophe ARE WinAnsi (0x97, 0x92) and
    // must survive; the CJK character and the check mark are not.
    let body = "Rollout \u{2014} it\u{2019}s done \u{6f22} \u{2713}\n";
    let out = run(&reg, &mut ctx, "write", json!({"filePath": p.to_str().unwrap(), "content": body})).unwrap();
    assert!(out.output.ends_with(", 2 characters outside WinAnsi replaced)"), "{}", out.output);
    let text = run(&reg, &mut ctx, "read", json!({"filePath": p.to_str().unwrap()})).unwrap().output;
    assert!(text.contains("Rollout \u{2014} it\u{2019}s done ? ?"), "{text}");

    // Pure ASCII reports nothing.
    let q = dir.path().join("ascii.pdf");
    let out = run(&reg, &mut ctx, "write", json!({"filePath": q.to_str().unwrap(), "content": "plain\n"})).unwrap();
    assert!(!out.output.contains("replaced"), "{}", out.output);
}

/// (font, size, text) for every Tj in a temur-written (uncompressed) PDF,
/// page by page, in drawing order.
fn pdf_draws(p: &std::path::Path) -> Vec<(String, i64, String)> {
    let doc = lopdf::Document::load(p).unwrap();
    let mut out = Vec::new();
    for (_, id) in doc.get_pages() {
        let content = lopdf::content::Content::decode(&doc.get_page_content(id).unwrap()).unwrap();
        let (mut font, mut size) = (String::new(), 0);
        for op in content.operations {
            match op.operator.as_str() {
                "Tf" => {
                    font = String::from_utf8_lossy(op.operands[0].as_name().unwrap()).into_owned();
                    size = op.operands[1].as_i64().unwrap();
                }
                "Tj" => {
                    let text = String::from_utf8_lossy(op.operands[0].as_str().unwrap()).into_owned();
                    out.push((font.clone(), size, text));
                }
                _ => {}
            }
        }
    }
    out
}

/// pdf-headings-p1, the .pdf twin of docx_headings_survive_read_then_write:
/// what the read tool shows of a temur PDF, written back through the write
/// tool, draws the same headings at the same sizes in Helvetica-Bold.
/// Control: fails on 5786857, where the headings come back as 11 pt body.
#[test]
fn pdf_headings_survive_read_then_write() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let a = dir.path().join("a.pdf");
    run(&reg, &mut ctx, "write", json!({"filePath": a.to_str().unwrap(), "content": "# A\n\ntext\n\n## B\n\n### C"})).unwrap();
    let text = read_body(&mut ctx, &a);
    let b = dir.path().join("b.pdf");
    run(&reg, &mut ctx, "write", json!({"filePath": b.to_str().unwrap(), "content": text})).unwrap();
    let want: Vec<(String, i64, String)> = [("F2", 16, "A"), ("F1", 11, "text"), ("F2", 14, "B"), ("F2", 12, "C")]
        .iter()
        .map(|(f, s, t)| (f.to_string(), *s, t.to_string()))
        .collect();
    assert_eq!(pdf_draws(&a), want);
    assert_eq!(pdf_draws(&b), want, "read back as:\n{text}");
}

// --- T65 P2: math written into a document ----------------------------------

/// The dogfood finding: math written into a document stayed raw LaTeX. The
/// T45 acceptance example now reads in a .docx the way it reads on screen,
/// and the two structural commands a line of text can hold get plain forms.
#[test]
fn math_written_into_a_docx_renders_as_it_does_on_screen() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let p = dir.path().join("math.docx");
    let body = "Solve $ \\int 2x \\cos(x^2)\\,dx $ with $\\frac{1}{4}$, $\\frac{x+1}{2}$ and $\\sqrt{x+1}$.\n";
    run(&reg, &mut ctx, "write", json!({"filePath": p.to_str().unwrap(), "content": body})).unwrap();

    let out = run(&reg, &mut ctx, "read", json!({"filePath": p.to_str().unwrap()})).unwrap();
    let lines = doc_lines(&out.output);
    let line = lines.first().expect("a paragraph");
    for needle in ["Solve ∫ 2x cos(x²) dx", "1/4", "(x+1)/2", "√(x+1)"] {
        assert!(line.contains(needle), "{needle:?} missing from {line:?}");
    }
    assert!(!line.contains("\\frac"), "no LaTeX source left: {line:?}");
    assert!(!line.contains('$'), "the delimiters are gone: {line:?}");
}

/// A PDF's page is WinAnsi. Every substitution that reaches it fits the
/// encoding, so nothing the pass produces is counted as replaced, and a
/// command whose glyph has no slot keeps its source rather than becoming the
/// `?` the encoder would write.
#[test]
fn math_written_into_a_pdf_stays_within_winansi() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let p = dir.path().join("math.pdf");
    let body = "Here $x^2$, $x^4$, $\\frac{a+b}{2}$, $\\int f$ and $\\sqrt{x}$.\n";
    let out = run(&reg, &mut ctx, "write", json!({"filePath": p.to_str().unwrap(), "content": body})).unwrap();
    assert!(!out.output.contains("outside WinAnsi"), "nothing became a `?`: {}", out.output);

    let text = run(&reg, &mut ctx, "read", json!({"filePath": p.to_str().unwrap()})).unwrap().output;
    for needle in ["x²", "x^4", "(a+b)/2", "\\int f", "sqrt(x)"] {
        assert!(text.contains(needle), "{needle:?} missing from:\n{text}");
    }
    assert!(!text.contains("\\frac"), "the fraction took its plain form:\n{text}");
}

/// The currency guard is the screen's, unchanged: a `$` span with no LaTeX
/// signal in it is money and is written as the model typed it.
#[test]
fn money_in_a_docx_is_not_mistaken_for_math() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let p = dir.path().join("money.docx");
    run(&reg, &mut ctx, "write", json!({"filePath": p.to_str().unwrap(), "content": "costs $5 and $10\n"})).unwrap();
    let out = run(&reg, &mut ctx, "read", json!({"filePath": p.to_str().unwrap()})).unwrap();
    assert_eq!(doc_lines(&out.output), ["costs $5 and $10"], "{}", out.output);
}

/// The exclusion contract is the screen's too: a code span and a code block
/// keep their source bytes while the prose around them is substituted.
#[test]
fn code_in_a_written_document_is_never_substituted() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let p = dir.path().join("code.docx");
    let body = "Math $\\frac{1}{2}$ but `\\frac{a}{b}` stays.\n\n```\n\\frac{a}{b}\n```\n";
    run(&reg, &mut ctx, "write", json!({"filePath": p.to_str().unwrap(), "content": body})).unwrap();

    let out = run(&reg, &mut ctx, "read", json!({"filePath": p.to_str().unwrap()})).unwrap();
    let lines = doc_lines(&out.output);
    assert!(
        lines.iter().any(|l| l.contains("\\frac{a}{b} stays.")),
        "the inline code span is verbatim: {lines:?}"
    );
    assert!(
        lines.iter().any(|l| l == "\\frac{a}{b}"),
        "the code block is verbatim: {lines:?}"
    );
}

// --- T65 P3: review findings 3, 6, 7 and the T65-8 (A)(1) control ---------

/// T65 P3 (review finding 3): a half-done rename is refused, and the refusal
/// now says how to finish it. The review's own measurement is the second
/// half of this test: widening oldString by the character that follows it
/// takes the same edit through.
#[test]
fn a_mixed_replace_all_says_how_to_finish_the_rename() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let p = dir.path().join("m.py");
    let before = "def parse_all(x):\n    return parse(x)\n\nparse(a)\nparse(b)\n";
    std::fs::write(&p, before).unwrap();
    run(&reg, &mut ctx, "read", json!({"filePath": p.to_str().unwrap()})).unwrap();

    let refused = run(
        &reg,
        &mut ctx,
        "edit",
        json!({"filePath": p.to_str().unwrap(), "oldString": "parse", "newString": "parse_all", "replaceAll": true}),
    )
    .unwrap_err()
    .to_string();
    assert!(refused.contains("1 of 4 match sites already carry newString"), "{refused}");
    assert!(refused.contains("widen oldString"), "the way out is named: {refused}");
    assert_eq!(std::fs::read_to_string(&p).unwrap(), before, "nothing was applied");

    // The widened oldString finishes it, which is what the hint asks for.
    let out = run(
        &reg,
        &mut ctx,
        "edit",
        json!({"filePath": p.to_str().unwrap(), "oldString": "parse(", "newString": "parse_all(", "replaceAll": true}),
    )
    .unwrap();
    assert!(out.output.contains("3 replacement(s)"), "{}", out.output);
    assert_eq!(
        std::fs::read_to_string(&p).unwrap(),
        "def parse_all(x):\n    return parse_all(x)\n\nparse_all(a)\nparse_all(b)\n"
    );
}

/// T65 P3 (review finding 6): the repeat marker used to trust length and
/// modification time alone, so an edit that kept the length and had its
/// mtime put back read as unchanged. The body decides now.
#[test]
fn a_same_length_edit_with_the_mtime_put_back_is_not_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let p = dir.path().join("t.txt");
    std::fs::write(&p, "one\ntwo\nthree\n").unwrap();
    let first = run(&reg, &mut ctx, "read", json!({"filePath": p.to_str().unwrap()})).unwrap();
    assert!(!first.output.contains("[unchanged"), "the first read marks nothing");
    let when = std::fs::metadata(&p).unwrap().modified().unwrap();

    // Same length, different bytes, and the modification time restored: the
    // shape a build step or a checkout leaves behind.
    std::fs::write(&p, "one\ntwo\nthrew\n").unwrap();
    std::fs::File::options().write(true).open(&p).unwrap().set_modified(when).unwrap();
    assert_eq!(std::fs::metadata(&p).unwrap().modified().unwrap(), when);

    let again = run(&reg, &mut ctx, "read", json!({"filePath": p.to_str().unwrap()})).unwrap();
    assert!(!again.output.contains("[unchanged"), "the file changed: {}", again.output);
    assert!(again.output.contains("3: threw"), "{}", again.output);
}

/// T65 P3 (review finding 7): a pattern on both sides of the writer's wrap
/// point used to report the sentence twice, once whole and once as its tail.
/// The carried line is consumed, so it is neither searched nor shown again.
#[test]
fn a_carried_continuation_line_is_not_a_second_hit() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    // "Kestrel" falls before AND after the 90-character wrap, and the first
    // extracted line ends "spring", which is not the end of a sentence.
    let sentence = "The Kestrel refit slipped because the Kestrel yard could not berth her before the spring tide, and the Kestrel crew stood down for a week while the dock was cleared.";
    let pdf = dir.path().join("refit.pdf");
    run(&reg, &mut ctx, "write", json!({"filePath": pdf.to_str().unwrap(), "content": sentence})).unwrap();

    let out = run(&reg, &mut ctx, "grep", json!({"pattern": "Kestrel"})).unwrap();
    let hits: Vec<&str> = out.output.lines().filter(|l| l.contains("refit.pdf:")).collect();
    assert_eq!(hits.len(), 1, "one sentence, one hit: {}", out.output);
    assert!(hits[0].contains("Kestrel refit slipped"), "{}", hits[0]);
    assert!(hits[0].contains("Kestrel crew stood down"), "the continuation is carried: {}", hits[0]);
    assert!(out.output.contains("Found 1 matches"), "the tail is not counted again: {}", out.output);
}

/// T65-8 (A)(1): the LaTeX pass parses with MD_OPTIONS and the document
/// writer with none, so their agreement about what is code is a measurement
/// rather than a guarantee. probes.log measured it; this pins it. A table
/// row whose code span holds an unescaped pipe keeps its bytes.
#[test]
fn a_code_span_in_a_table_row_keeps_its_bytes_in_a_document() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let p = dir.path().join("tbl.docx");
    let body = "| `$\\frac{a}{b}$|z` | w |\n| --- | --- |\n| c | d |\n";
    run(&reg, &mut ctx, "write", json!({"filePath": p.to_str().unwrap(), "content": body})).unwrap();

    let out = run(&reg, &mut ctx, "read", json!({"filePath": p.to_str().unwrap()})).unwrap();
    let lines = doc_lines(&out.output);
    assert!(
        lines.iter().any(|l| l.contains("$\\frac{a}{b}$|z")),
        "the code span is verbatim: {lines:?}"
    );
    assert!(
        !lines.iter().any(|l| l.contains("a/b")),
        "and was never substituted: {lines:?}"
    );
}

#[test]
fn a_guarded_pdf_path_is_refused_before_anything_is_written() {
    let (dir, key, _normal, mut ctx) = guarded_ctx();
    let target = dir.path().join("secrets").join("summary.pdf");
    ctx.guard = temur::tools::KeyGuard::from_paths(vec![key, target.clone()]);
    let reg = Registry::standard();
    let err = run(
        &reg,
        &mut ctx,
        "write",
        json!({"filePath": target.to_str().unwrap(), "content": "# summary\n"}),
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("key isolation"), "{err}");
    assert!(!target.exists(), "nothing may be created under a guarded path");
}

#[test]
fn the_write_description_says_what_it_can_write() {
    for profile in [PromptProfile::Full, PromptProfile::Compact] {
        let defs = Registry::standard().with_profile(profile).definitions();
        let d = defs.iter().find(|d| d.name == "write").unwrap();
        assert!(d.description.contains(".docx or .pdf path takes Markdown"), "{}", d.description);
        assert!(!d.description.contains("Never create binary formats"), "{}", d.description);
    }
}

// --- T60 P2b: a failed converter and a misnamed workbook point at write -----

const NUDGE: &str = "No converter is installed here. The write tool writes a .pdf or .docx from Markdown";

#[test]
fn a_missing_converter_names_the_write_tool() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    // Case 1: a document named and the shell's 127.
    let out = run(&reg, &mut ctx, "bash", json!({"command": "pdftk x output y.pdf"})).unwrap();
    assert!(out.output.contains("(exit code 127)"), "{}", out.output);
    assert_eq!(out.output.matches(NUDGE).count(), 1, "{}", out.output);
    // Case 1, the install shape: the install fails and the command
    // names the document, so it fires whatever the exit code.
    let out = run(&reg, &mut ctx, "bash", json!({"command": "pip3 install fpdf2 && python3 -c 'open(\"out.pdf\")'"})).unwrap();
    assert!(!out.output.contains("exit code 0"), "{}", out.output);
    assert_eq!(out.output.matches(NUDGE).count(), 1, "{}", out.output);
    // A failed install that names no document is any failed install.
    let out = run(&reg, &mut ctx, "bash", json!({"command": "pip3 install fpdf2"})).unwrap();
    assert!(!out.output.contains("exit code 0"), "{}", out.output);
    assert!(!out.output.contains(NUDGE), "{}", out.output);
    // 127 without a document name is any typo, not a converter hunt.
    let out = run(&reg, &mut ctx, "bash", json!({"command": "nosuchcmd"})).unwrap();
    assert!(!out.output.contains(NUDGE), "{}", out.output);
    // A document named but a different failure, and no install word.
    let out = run(&reg, &mut ctx, "bash", json!({"command": "ls missing.pdf"})).unwrap();
    assert!(!out.output.contains("exit code 0"), "{}", out.output);
    assert!(!out.output.contains(NUDGE), "{}", out.output);
}

/// v046 B4: a converter hunt that names no document fires the nudge
/// through a real spawn (the shell's 127 for a converter name).
#[test]
fn a_converter_hunt_without_a_document_name_names_the_write_tool() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let out = run(&reg, &mut ctx, "bash", json!({"command": "pdflatmk-v046-missing summary.tex"})).unwrap();
    assert!(out.output.contains("(exit code 127)"), "{}", out.output);
    assert_eq!(out.output.matches(NUDGE).count(), 1, "{}", out.output);
    // Success: no nudge, even with a converter name in the command.
    let out = run(&reg, &mut ctx, "bash", json!({"command": "echo pandoc"})).unwrap();
    assert!(!out.output.contains(NUDGE), "{}", out.output);
    // An unrelated failure: no nudge.
    let out = run(&reg, &mut ctx, "bash", json!({"command": "false"})).unwrap();
    assert!(!out.output.contains(NUDGE), "{}", out.output);
}

#[test]
fn text_redirected_into_a_document_name_names_the_write_tool() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    // Case 2: exit 0, plain text under the .pdf name.
    let out = run(&reg, &mut ctx, "bash", json!({"command": "echo hi > out.pdf"})).unwrap();
    let expected = format!("{} is not a PDF: it starts with plain text. {}", dir.path().join("out.pdf").display(), NUDGE);
    assert!(out.output.contains(&expected), "{}", out.output);
    assert_eq!(out.output.matches(NUDGE).count(), 1, "{}", out.output);
    // And under a .docx name, through a quoted heredoc-style redirect.
    let out = run(&reg, &mut ctx, "bash", json!({"command": "printf 'memo' >\"memo.docx\""})).unwrap();
    assert!(out.output.contains("memo.docx is not a Word document"), "{}", out.output);
    // A real PDF from the write tool, copied: the header is genuine.
    let a = dir.path().join("a.pdf");
    run(&reg, &mut ctx, "write", json!({"filePath": a.to_str().unwrap(), "content": "# real\n"})).unwrap();
    let out = run(&reg, &mut ctx, "bash", json!({"command": "cp a.pdf b.pdf"})).unwrap();
    assert!(!out.output.contains(NUDGE), "{}", out.output);
    // A file that existed before the command is not blamed on it. The
    // mtime check allows 100 ms for the kernel's coarse timestamps, so
    // the file has to be older than that when the command starts.
    std::thread::sleep(std::time::Duration::from_millis(250));
    let out = run(&reg, &mut ctx, "bash", json!({"command": "ls out.pdf"})).unwrap();
    assert!(!out.output.contains(NUDGE), "{}", out.output);
    // Once, even when a redirect and a 127 could both match.
    let out = run(&reg, &mut ctx, "bash", json!({"command": "echo hi > again.pdf; nosuchconverter again.pdf"})).unwrap();
    assert!(out.output.contains("(exit code 127)"), "{}", out.output);
    assert_eq!(out.output.matches(NUDGE).count(), 1, "{}", out.output);
}

#[test]
fn the_spreadsheet_tool_refuses_a_path_that_is_not_a_workbook() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let p = dir.path().join("summary.pdf");
    let err = run(&reg, &mut ctx, "spreadsheet", json!({
        "filePath": p.to_str().unwrap(), "sheets": [{"name": "S", "rows": [[1]]}]
    })).unwrap_err().to_string();
    assert!(err.contains("writes .xlsx workbooks only"), "{err}");
    assert!(err.contains("call write with the document path and Markdown content"), "{err}");
    assert!(!p.exists(), "nothing may be created under a refused path");
    // Before the guard: a guarded non-workbook path gets this sentence,
    // not the key-isolation one, and still nothing exists.
    let (gdir, key, _normal, mut gctx) = guarded_ctx();
    let target = gdir.path().join("secrets").join("book.docx");
    gctx.guard = temur::tools::KeyGuard::from_paths(vec![key, target.clone()]);
    let err = run(&reg, &mut gctx, "spreadsheet", json!({
        "filePath": target.to_str().unwrap(), "sheets": [{"name": "S", "rows": [[1]]}]
    })).unwrap_err().to_string();
    assert!(err.contains("writes .xlsx workbooks only"), "{err}");
    assert!(!target.exists());
}

// --- T54 P3: charts, the one new surface (D23) -----------------------------

#[test]
fn the_d23_request_end_to_end() {
    // "make an excel file, then create a chart mapping every x,y integer
    // on f(x) = x^2 - 2x + 3 from 0 to 10" -- the dogfood request that
    // dead-ended on a missing libreoffice.
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let p = dir.path().join("fx.xlsx");

    let mut rows = vec![json!(["x", "f(x)"])];
    for x in 0..=10i64 {
        rows.push(json!([x, x * x - 2 * x + 3]));
    }
    let out = run(
        &reg,
        &mut ctx,
        "spreadsheet",
        json!({
            "filePath": p.to_str().unwrap(),
            "sheets": [{"name": "Data", "rows": rows}],
            "charts": [{
                "sheet": "Data", "chartType": "line", "title": "f(x) = x^2 - 2x + 3",
                "categories": "A2:A12",
                "series": [{"name": "f(x)", "values": "B2:B12"}],
                "anchor": "D2"
            }]
        }),
    )
    .unwrap();
    assert!(out.output.contains("1 sheet, 1 chart"), "{}", out.output);

    // Read back through P1: the values are right and no formula appears.
    let back = run(&reg, &mut ctx, "read", json!({"filePath": p.to_str().unwrap()})).unwrap();
    assert!(back.output.contains("== Sheet: Data =="), "{}", back.output);
    for (x, y) in (0..=10i64).map(|x| (x, x * x - 2 * x + 3)) {
        assert!(back.output.contains(&format!("{x},{y}")), "missing {x},{y}: {}", back.output);
    }

    // The chart part is really in the workbook.
    let f = std::fs::File::open(&p).unwrap();
    let mut zip = zip::ZipArchive::new(f).unwrap();
    let names: Vec<String> = (0..zip.len()).map(|i| zip.by_index(i).unwrap().name().to_string()).collect();
    assert!(names.iter().any(|n| n == "xl/charts/chart1.xml"), "{names:?}");
    let mut xml = String::new();
    {
        use std::io::Read;
        zip.by_name("xl/charts/chart1.xml").unwrap().read_to_string(&mut xml).unwrap();
    }
    assert!(xml.contains("<c:lineChart>"), "chart type in xml");
    assert!(xml.contains("f(x)"), "series name in xml");
}

#[test]
fn multiple_sheets_and_charts_in_one_call() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let p = dir.path().join("multi.xlsx");
    let out = run(
        &reg,
        &mut ctx,
        "spreadsheet",
        json!({
            "filePath": p.to_str().unwrap(),
            "sheets": [
                {"name": "A", "rows": [["n", "v"], [1, 10], [2, 20]]},
                {"name": "B", "rows": [["n", "v"], [1, 5], [2, 6]]}
            ],
            "charts": [
                {"sheet": "A", "chartType": "column", "series": [{"values": "B2:B3"}]},
                {"sheet": "B", "chartType": "pie", "series": [{"values": "B2:B3"}]}
            ]
        }),
    )
    .unwrap();
    assert!(out.output.contains("2 sheets, 2 charts"), "{}", out.output);
    let back = run(&reg, &mut ctx, "read", json!({"filePath": p.to_str().unwrap()})).unwrap();
    assert!(back.output.contains("== Sheet: A =="), "{}", back.output);
    assert!(back.output.contains("== Sheet: B =="), "{}", back.output);
}

#[test]
fn an_out_of_range_series_is_an_error_naming_the_range() {
    // Never a silently empty chart: an empty frame looks like a temur bug
    // to the user and tells the model nothing.
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let p = dir.path().join("bad.xlsx");
    let err = run(
        &reg,
        &mut ctx,
        "spreadsheet",
        json!({
            "filePath": p.to_str().unwrap(),
            "sheets": [{"name": "Data", "rows": [["n"], [1], [2]]}],
            "charts": [{"sheet": "Data", "chartType": "line", "series": [{"values": "B2:B99"}]}]
        }),
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("B2:B99"), "names the range: {err}");
    assert!(err.contains("Data"), "names the sheet: {err}");
    assert!(!p.exists(), "nothing is written when a range is wrong");
}

#[test]
fn bad_chart_input_is_rejected_with_the_accepted_forms() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let p = dir.path().join("x.xlsx");
    let base = |charts: serde_json::Value| {
        json!({
            "filePath": p.to_str().unwrap(),
            "sheets": [{"name": "Data", "rows": [["n"], [1]]}],
            "charts": charts
        })
    };
    let err = run(&reg, &mut ctx, "spreadsheet",
        base(json!([{"sheet": "Data", "chartType": "donut", "series": [{"values": "A1:A1"}]}])))
        .unwrap_err().to_string();
    assert!(err.contains("line, column, bar, scatter, pie"), "{err}");

    let err = run(&reg, &mut ctx, "spreadsheet",
        base(json!([{"sheet": "Data", "chartType": "line", "series": [{"values": "not-a-range"}]}])))
        .unwrap_err().to_string();
    assert!(err.contains("A1 range"), "{err}");

    let err = run(&reg, &mut ctx, "spreadsheet",
        base(json!([{"sheet": "Nope", "chartType": "line", "series": [{"values": "A1:A1"}]}])))
        .unwrap_err().to_string();
    assert!(err.contains("Nope"), "{err}");
}

#[test]
fn the_spreadsheet_tool_keeps_the_same_file_rules() {
    let (dir, key, _normal, mut ctx) = guarded_ctx();
    let target = dir.path().join("secrets").join("book.xlsx");
    ctx.guard = temur::tools::KeyGuard::from_paths(vec![key, target.clone()]);
    let reg = Registry::standard();
    let err = run(&reg, &mut ctx, "spreadsheet", json!({
        "filePath": target.to_str().unwrap(),
        "sheets": [{"name": "S", "rows": [[1]]}]
    })).unwrap_err().to_string();
    assert!(err.contains("key isolation"), "{err}");
    assert!(!target.exists());

    // Read-first governs an existing workbook in a fresh session.
    let plain = tempfile::tempdir().unwrap();
    let p = plain.path().join("r.xlsx");
    let mut c1 = ctx_in(plain.path());
    run(&reg, &mut c1, "spreadsheet", json!({
        "filePath": p.to_str().unwrap(), "sheets": [{"name": "S", "rows": [[1]]}]
    })).unwrap();
    let mut c2 = ctx_in(plain.path());
    let err = run(&reg, &mut c2, "spreadsheet", json!({
        "filePath": p.to_str().unwrap(), "sheets": [{"name": "S", "rows": [[2]]}]
    })).unwrap_err().to_string();
    assert!(err.contains("has not been read in this session"), "{err}");

    // T60 P2b: an .xlsx write is what it always was, whatever the case of
    // the extension, and the workbook reads back.
    let upper = plain.path().join("R2.XLSX");
    run(&reg, &mut c1, "spreadsheet", json!({
        "filePath": upper.to_str().unwrap(), "sheets": [{"name": "S", "rows": [["k", 7]]}]
    })).unwrap();
    let out = run(&reg, &mut c1, "read", json!({"filePath": upper.to_str().unwrap()})).unwrap();
    assert!(out.output.contains("k,7"), "{}", out.output);
}

#[test]
fn a1_parsing_covers_the_shapes_a_model_writes() {
    use temur::tools::office_a1 as a1;
    assert_eq!(a1::cell("A1"), Some((0, 0)));
    assert_eq!(a1::cell("D2"), Some((1, 3)));
    assert_eq!(a1::cell("Z10"), Some((9, 25)));
    assert_eq!(a1::cell("AA1"), Some((0, 26)));
    assert_eq!(a1::cell("$B$7"), Some((6, 1)));
    assert_eq!(a1::cell("1A"), None);
    assert_eq!(a1::cell(""), None);
    assert_eq!(a1::range("A2:A12"), Some((1, 0, 11, 0)));
    // Reversed corners normalize rather than erroring.
    assert_eq!(a1::range("A12:A2"), Some((1, 0, 11, 0)));
    assert_eq!(a1::range("B7"), Some((6, 1, 6, 1)));
    assert_eq!(a1::range("nope"), None);
}

#[test]
fn the_new_tool_is_served_in_both_profiles() {
    // Registration rule for spreadsheet: served in both profiles. (Since
    // fold-head-p1 the compact profile does drop todowrite and todoread,
    // COMPACT_PROFILE_DROPS; spreadsheet is not among them.)
    for profile in [PromptProfile::Full, PromptProfile::Compact] {
        let defs = Registry::standard().with_profile(profile).definitions();
        let d = defs.iter().find(|d| d.name == "spreadsheet").expect("registered");
        assert!(!d.description.is_empty());
        // It must say WHEN to prefer it over write, or it will be reached
        // for whenever a spreadsheet is mentioned.
        assert!(d.description.contains("write tool"), "{}", d.description);
        assert!(d.description.to_lowercase().contains("chart"), "{}", d.description);
    }
}

#[test]
fn the_obvious_spelling_of_chart_type_is_still_accepted() {
    // T33: tolerance at the argument boundary, not in the declared schema.
    // The schema says chartType (T34: no property named "type"), but a
    // model that writes "type" is understood rather than refused.
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let p = dir.path().join("alias.xlsx");
    run(&reg, &mut ctx, "spreadsheet", json!({
        "filePath": p.to_str().unwrap(),
        "sheets": [{"name": "D", "rows": [["n"], [1], [2]]}],
        "charts": [{"sheet": "D", "type": "line", "series": [{"values": "A2:A3"}]}]
    })).unwrap();
    assert!(p.exists());
}

// --- T60 P0: the eval's read-back hook ------------------------------------

/// Not an assertion: scripts/weak_model_eval.sh's host-side scorer for
/// tasks 11 and 12 (memo-docx, summary-pdf). With TEMUR_EVAL_READBACK set
/// to a path, this runs the read tool on it and prints the tool's output,
/// or its error, between two marker lines, so the eval can judge a
/// document the model wrote through temur's own docx and PDF parsers (the
/// ones compiled into the binary under test) rather than through a host
/// tool the box may not have. Unset, which is every ordinary test run, it
/// does nothing and passes.
#[test]
fn eval_read_back() {
    let path = match std::env::var_os("TEMUR_EVAL_READBACK") {
        Some(p) => std::path::PathBuf::from(p),
        None => return,
    };
    let reg = Registry::standard();
    let root = path.parent().map(|p| p.to_path_buf()).unwrap_or_default();
    let mut ctx = ctx_in(&root);
    // An optional window, so a caller can page the whole document instead of
    // only the default first screen. The read tool's byte cap fires at any
    // limit, so proving two files extract to the same TEXT takes more than one
    // call; T62 Ruling T62-4 preflight (ii) needs the pages past the first.
    let mut input = json!({"filePath": path.to_string_lossy()});
    if let Some(v) = std::env::var_os("TEMUR_EVAL_READBACK_OFFSET") {
        if let Ok(n) = v.to_string_lossy().parse::<u64>() {
            input["offset"] = json!(n);
        }
    }
    let res = run(&reg, &mut ctx, "read", input);
    println!("READBACK-BEGIN");
    match res {
        Ok(out) => println!("{}", out.output),
        Err(e) => println!("ERROR: {e}"),
    }
    println!("READBACK-END");
}

/// T62 P1: the same hook in the other direction, so the eval can build task
/// 13's fixture through temur's OWN write path.
///
/// Why a test hook rather than the binary: `write` is a tool, reachable only
/// from a model turn, and a model cannot produce an exact fixture. This is
/// the mechanism `eval_read_back` already established and that tasks 11 and
/// 12 are already scored by, so the eval already trusts it: the same code,
/// compiled for the same target, run in the same container image.
///
/// Does nothing at all unless both env vars are set, so it is inert in every
/// ordinary run of the suite.
#[test]
fn eval_write_pdf() {
    let (src, dst) = match (
        std::env::var_os("TEMUR_EVAL_WRITE_SRC"),
        std::env::var_os("TEMUR_EVAL_WRITE_PDF"),
    ) {
        (Some(a), Some(b)) => (std::path::PathBuf::from(a), std::path::PathBuf::from(b)),
        _ => return,
    };
    let body = std::fs::read_to_string(&src).expect("markdown source");
    let reg = Registry::standard();
    let root = dst.parent().map(|p| p.to_path_buf()).unwrap_or_default();
    let mut ctx = ctx_in(&root);
    let res = run(
        &reg,
        &mut ctx,
        "write",
        json!({"filePath": dst.to_string_lossy(), "content": body}),
    );
    println!("WRITEPDF-BEGIN");
    match res {
        Ok(out) => println!("{}", out.output),
        Err(e) => println!("ERROR: {e}"),
    }
    println!("WRITEPDF-END");
}

/// T63 P4 (c): extracted PDF text wraps a long sentence at the writer's line
/// width, and a hit on the first half used to show only that half (task 13
/// quoted "which the board has approved." from a line ending "which the
/// board"). A prose document hit now carries the next extracted line, once,
/// at the hit's own line number. A raw text file is unchanged.
#[test]
fn a_document_hit_carries_the_rest_of_a_wrapped_sentence() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let sentence = "The Kestrel-class hull survey is deferred to the 2027 dry-dock window, which the board accepted on the understanding that the interim checks continue.";
    let pdf = dir.path().join("wrapped.pdf");
    run(&reg, &mut ctx, "write", json!({"filePath": pdf.to_str().unwrap(), "content": sentence})).unwrap();
    std::fs::write(
        dir.path().join("wrapped.txt"),
        "The Kestrel note, which the board\naccepted later.\n",
    )
    .unwrap();

    let out = run(&reg, &mut ctx, "grep", json!({"pattern": "Kestrel"})).unwrap();
    let pdf_hit = out.output.lines().find(|l| l.contains("wrapped.pdf:")).expect("a pdf hit");
    assert!(
        pdf_hit.contains("Kestrel-class") && pdf_hit.contains("accepted on the understanding"),
        "the hit must carry the continuation: {}",
        out.output
    );
    let txt_hit = out.output.lines().find(|l| l.contains("wrapped.txt:")).expect("a txt hit");
    assert!(txt_hit.ends_with("which the board"), "a raw file is unchanged: {}", out.output);

    // The number is still the hit's own line: read at that offset shows it.
    let n: u64 = pdf_hit
        .split(':')
        .nth(1)
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or_else(|| panic!("no line number in {pdf_hit}"));
    let back = run(
        &reg,
        &mut ctx,
        "read",
        json!({"filePath": pdf.to_str().unwrap(), "offset": n, "limit": 1}),
    )
    .unwrap();
    assert!(back.output.contains("Kestrel-class"), "{}", back.output);
}

/// T63 P2a, the EDIT IDEMPOTENCY GUARD (named so; the edit tool's own "F3"
/// is the indentation-delta feature). The repro from the spec: an edit whose
/// newString extends oldString in place, sent twice, appended twice, because
/// oldString still matches inside the already-edited line.
#[test]
fn an_already_applied_edit_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("cart.py");
    std::fs::write(
        &f,
        "def total(items):\n    total = 0\n    for item in items:\n        total += item[\"qty\"]\n    return total\n",
    )
    .unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let old = "        total += item[\"qty\"]";
    let new = format!("{old} * item[\"unit_price\"]");
    let args = json!({"filePath": f.to_str().unwrap(), "oldString": old, "newString": new});

    run(&reg, &mut ctx, "edit", args.clone()).unwrap();
    let once = std::fs::read_to_string(&f).unwrap();
    assert_eq!(once.matches("unit_price").count(), 1, "{once}");

    let second = run(&reg, &mut ctx, "edit", args);
    let after = std::fs::read_to_string(&f).unwrap();
    assert_eq!(after, once, "the second identical edit must not change the file:\n{after}");
    let err = second.expect_err("the second identical edit must be refused");
    assert!(err.to_string().contains("this edit looks already applied"), "{err}");
}

/// T63 P2a: a wrap edit, where newString contains oldString but is not yet
/// in the file, still applies. Resending it is refused, and replaceAll
/// refuses when any site is already applied rather than applying it twice.
#[test]
fn a_wrap_edit_applies_once_and_replace_all_never_double_applies() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("w.js");
    std::fs::write(&f, "foo();\n").unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let wrap = json!({"filePath": f.to_str().unwrap(), "oldString": "foo()", "newString": "try { foo() }"});
    run(&reg, &mut ctx, "edit", wrap.clone()).unwrap();
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "try { foo() };\n");
    let again = run(&reg, &mut ctx, "edit", wrap).expect_err("the resent wrap must be refused");
    assert!(again.to_string().contains("this edit looks already applied"), "{again}");
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "try { foo() };\n");

    // replaceAll with one site already applied and one fresh: refused, file untouched.
    let g = dir.path().join("r.txt");
    std::fs::write(&g, "a = 1 + tax\nb = 1\n").unwrap();
    let all = json!({"filePath": g.to_str().unwrap(), "oldString": "1", "newString": "1 + tax", "replaceAll": true});
    let refused = run(&reg, &mut ctx, "edit", all).expect_err("an applied site must refuse replaceAll");
    assert!(refused.to_string().contains("this edit looks already applied"), "{refused}");
    assert!(
        refused.to_string().contains("With replaceAll, 1 of 2 match sites already carry newString, so nothing was changed."),
        "a mixed replaceAll says how many sites are done: {refused}"
    );
    assert_eq!(std::fs::read_to_string(&g).unwrap(), "a = 1 + tax\nb = 1\n");
}

/// T63 P2b (b): an identical read of an unchanged file says so on its first
/// line and still returns the content. A changed file, a different window,
/// and a directory read normally.
#[test]
fn a_repeated_identical_read_is_marked_unchanged() {
    const MARK: &str = "[unchanged: identical to your previous read of this file]";
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("notes.txt");
    std::fs::write(&f, "one\ntwo\nthree\n").unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let args = json!({"filePath": f.to_str().unwrap()});

    let first = run(&reg, &mut ctx, "read", args.clone()).unwrap().output;
    assert!(!first.contains(MARK), "{first}");
    let second = run(&reg, &mut ctx, "read", args.clone()).unwrap().output;
    assert!(second.starts_with(MARK), "{second}");
    assert!(second.contains("2: two"), "the content is still returned: {second}");

    // Same window, changed file: not identical.
    std::fs::write(&f, "one\ntwo\nthree\nfour\n").unwrap();
    let changed = run(&reg, &mut ctx, "read", args).unwrap().output;
    assert!(!changed.contains(MARK), "{changed}");
    assert!(changed.contains("4: four"), "{changed}");

    // Same file, different window: not identical.
    let windowed =
        run(&reg, &mut ctx, "read", json!({"filePath": f.to_str().unwrap(), "offset": 2})).unwrap().output;
    assert!(!windowed.contains(MARK), "{windowed}");

    // A directory listing is never marked.
    let dir_args = json!({"filePath": dir.path().to_str().unwrap()});
    run(&reg, &mut ctx, "read", dir_args.clone()).unwrap();
    let dir_again = run(&reg, &mut ctx, "read", dir_args).unwrap().output;
    assert!(!dir_again.contains(MARK), "{dir_again}");
}

/// T63 P2b (a): an edit whose newString equals oldString says there is
/// nothing to change and to move on.
#[test]
fn an_edit_with_nothing_to_change_says_to_continue() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("same.txt");
    std::fs::write(&f, "x = 1\n").unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let err = run(
        &reg,
        &mut ctx,
        "edit",
        json!({"filePath": f.to_str().unwrap(), "oldString": "x = 1", "newString": "x = 1"}),
    )
    .expect_err("an edit with nothing to change must be refused");
    assert!(
        err.to_string().contains(
            "newString equals oldString: there is nothing to change. If the file already reads the way you want, do not edit it again; continue with the task."
        ),
        "{err}"
    );
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "x = 1\n");
}

// --------------------------------------------------------- T64 P0a
// F9 and F10: edit says why it cannot change a file, and a write over an
// existing document leaves it and saves beside it (overwrite-p1, which
// replaced T64 P0a's move-aside).

#[test]
fn edit_names_the_real_reason_it_cannot_read_a_file() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let edit = |ctx: &mut ToolCtx, p: &std::path::Path| {
        run(&reg, ctx, "edit", json!({"filePath": p.to_str().unwrap(), "oldString": "a", "newString": "b"}))
            .unwrap_err()
            .to_string()
    };

    // Missing is the only case that says File not found.
    let err = edit(&mut ctx, &dir.path().join("nope.txt"));
    assert!(err.contains("File not found"), "{err}");

    // Latin-1 text: it exists, and decoded it would even match oldString.
    let latin1 = dir.path().join("latin1.txt");
    std::fs::write(&latin1, b"caf\xe9 a\n").unwrap();
    let err = edit(&mut ctx, &latin1);
    assert!(err.contains("is not UTF-8 text"), "{err}");
    assert!(!err.contains("File not found"), "{err}");
    assert_eq!(std::fs::read(&latin1).unwrap(), b"caf\xe9 a\n");

    // Any other failure reports the io error itself.
    let sub = dir.path().join("sub");
    std::fs::create_dir(&sub).unwrap();
    let err = edit(&mut ctx, &sub);
    assert!(err.contains("Cannot read"), "{err}");
    assert!(!err.contains("File not found"), "{err}");

    // An edit that read nothing does not arm write's read-first rule.
    let err = run(&reg, &mut ctx, "write", json!({"filePath": latin1.to_str().unwrap(), "content": "x"}))
        .unwrap_err()
        .to_string();
    assert!(err.contains("has not been read in this session"), "{err}");
}

#[test]
fn edit_on_a_document_says_what_temur_can_do_instead() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let book = dir.path().join("book.xlsx");
    run(&reg, &mut ctx, "write", json!({"filePath": book.to_str().unwrap(), "content": "a,1\n"})).unwrap();
    let notes = dir.path().join("notes.docx");
    std::fs::copy(office_fixture("synth.docx"), &notes).unwrap();
    // Upper case: write decides by the lowercased extension, so edit does too.
    let report = dir.path().join("report.PDF");
    std::fs::copy(office_fixture("synth-plain.pdf"), &report).unwrap();

    // v047: an .xlsx is now edited in place (edit/xlsx.rs), so only the
    // .docx and the .pdf keep this refusal.
    let out = run(&reg, &mut ctx, "edit", json!({"filePath": book.to_str().unwrap(), "oldString": "a", "newString": "b"})).unwrap();
    assert!(out.output.contains("1 cell(s) changed (Sheet1!A1)"), "{}", out.output);
    for p in [&notes, &report] {
        let before = std::fs::read(p).unwrap();
        let err = run(&reg, &mut ctx, "edit", json!({"filePath": p.to_str().unwrap(), "oldString": "a", "newString": "b"}))
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("temur cannot edit documents in place; read shows their text; write builds a new document from your content and saves it beside this one, which stays unchanged"),
            "{err}"
        );
        assert_eq!(std::fs::read(p).unwrap(), before, "{}", p.display());
    }

    // The refusal read nothing, so it does not arm write's read-first rule.
    let err = run(&reg, &mut ctx, "write", json!({"filePath": notes.to_str().unwrap(), "content": "# x\n"}))
        .unwrap_err()
        .to_string();
    assert!(err.contains("has not been read in this session"), "{err}");
}

/// overwrite-p1 (option a): the result text of a document write that left
/// `original` alone and saved the content to `new`.
fn saved_beside(original: &std::path::Path, new: &std::path::Path, counts: &str) -> String {
    format!(
        "{} was NOT changed. Your content was saved as a new file, {} {counts}. Tell the user the new version is at {} and the original is unchanged at {}.",
        original.display(),
        new.display(),
        new.display(),
        original.display()
    )
}

fn dir_names(dir: &std::path::Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[test]
fn a_write_over_a_document_leaves_the_original_and_saves_beside_it() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    for (name, edited, v1, v2, v3) in [
        ("book.xlsx", "book.edited.xlsx", "a,1\n", "b,2\n", "c,3\n"),
        ("notes.docx", "notes.edited.docx", "# One\n", "# Two\n", "# Three\n"),
        ("report.pdf", "report.edited.pdf", "one\n", "two\n", "three\n"),
    ] {
        let p = dir.path().join(name);
        let fp = p.to_str().unwrap();
        let new = dir.path().join(edited);

        // A new document goes to the path asked for.
        let out = run(&reg, &mut ctx, "write", json!({"filePath": fp, "content": v1})).unwrap();
        assert!(out.output.starts_with("Created "), "{}", out.output);
        assert!(!new.exists(), "{name}");
        let first = std::fs::read(&p).unwrap();

        // Read-first still governs a document in a fresh session, and a
        // refused write writes nothing anywhere.
        let mut fresh = ctx_in(dir.path());
        let err = run(&reg, &mut fresh, "write", json!({"filePath": fp, "content": v2}))
            .unwrap_err()
            .to_string();
        assert!(err.contains("has not been read in this session"), "{err}");
        assert!(!new.exists(), "{name}");

        run(&reg, &mut fresh, "read", json!({"filePath": fp})).unwrap();
        // The fresh session did not write this file, so it stays as it is,
        // byte for byte, and the content goes to the new path.
        let out = run(&reg, &mut fresh, "write", json!({"filePath": fp, "content": v2})).unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), first, "{name}");
        let n = std::fs::metadata(&new).unwrap().len();
        assert_eq!(out.output, saved_beside(&p, &new, &format!("({n} bytes)")));
        assert_eq!(out.title, new.display().to_string());
        let second = std::fs::read(&new).unwrap();
        assert_ne!(second, first, "{name}");

        // A later write to the same requested path goes to the same new
        // path, over temur's own copy, and still leaves the original.
        let out = run(&reg, &mut fresh, "write", json!({"filePath": fp, "content": v3})).unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), first, "{name}");
        let n = std::fs::metadata(&new).unwrap().len();
        assert_eq!(out.output, saved_beside(&p, &new, &format!("({n} bytes)")));
        assert_ne!(std::fs::read(&new).unwrap(), second, "{name}");
    }
    assert_eq!(
        dir_names(dir.path()),
        ["book.edited.xlsx", "book.xlsx", "notes.docx", "notes.edited.docx", "report.edited.pdf", "report.pdf"]
    );
}

/// overwrite-p1 (option a): a name somebody else's file holds is skipped,
/// and so is one a dangling link holds; the -N count goes on from 2.
#[test]
fn the_new_path_steps_past_names_that_are_not_temurs_own() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let p = dir.path().join("report.pdf");
    std::fs::copy(office_fixture("synth-plain.pdf"), &p).unwrap();
    let taken = dir.path().join("report.edited.pdf");
    std::fs::write(&taken, "the user's own edited copy").unwrap();
    let dangling = dir.path().join("report.edited-2.pdf");
    std::os::unix::fs::symlink(dir.path().join("nowhere.pdf"), &dangling).unwrap();
    let original = std::fs::read(&p).unwrap();

    run(&reg, &mut ctx, "read", json!({"filePath": p.to_str().unwrap()})).unwrap();
    let out = run(&reg, &mut ctx, "write", json!({"filePath": p.to_str().unwrap(), "content": "new\n"})).unwrap();
    let new = dir.path().join("report.edited-3.pdf");
    let n = std::fs::metadata(&new).unwrap().len();
    assert_eq!(out.output, saved_beside(&p, &new, &format!("({n} bytes)")));
    assert_eq!(std::fs::read(&p).unwrap(), original);
    assert_eq!(std::fs::read(&taken).unwrap(), b"the user's own edited copy");
    assert!(std::fs::symlink_metadata(&dangling).unwrap().file_type().is_symlink());
    assert!(!dir.path().join("nowhere.pdf").exists());
}

/// overwrite-p1 (option a): the copy temur saved is the user's once they
/// change it. The next write leaves it too and takes the next name.
#[test]
fn an_edited_copy_changed_outside_temur_is_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let p = dir.path().join("notes.docx");
    std::fs::copy(office_fixture("synth.docx"), &p).unwrap();
    let fp = p.to_str().unwrap();
    run(&reg, &mut ctx, "read", json!({"filePath": fp})).unwrap();
    run(&reg, &mut ctx, "write", json!({"filePath": fp, "content": "# Two\n"})).unwrap();
    let edited = dir.path().join("notes.edited.docx");
    // A DIFFERENT length, so the stamp differs whatever the filesystem's
    // mtime granularity is.
    let outside = b"saved from Word, and a different length entirely".to_vec();
    std::fs::write(&edited, &outside).unwrap();

    let out = run(&reg, &mut ctx, "write", json!({"filePath": fp, "content": "# Three\n"})).unwrap();
    let new = dir.path().join("notes.edited-2.docx");
    let n = std::fs::metadata(&new).unwrap().len();
    assert_eq!(out.output, saved_beside(&p, &new, &format!("({n} bytes)")));
    assert_eq!(std::fs::read(&edited).unwrap(), outside);
}

/// overwrite-p1 (option a): a document temur created in this session is
/// its own, so a later write to that path replaces it directly (T65 P1)
/// and makes no copy.
#[test]
fn a_document_temur_wrote_is_replaced_directly() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let p = dir.path().join("report.pdf");
    let fp = p.to_str().unwrap();
    run(&reg, &mut ctx, "write", json!({"filePath": fp, "content": "one\n"})).unwrap();
    let first = std::fs::read(&p).unwrap();
    let out = run(&reg, &mut ctx, "write", json!({"filePath": fp, "content": "two, and longer\n"})).unwrap();
    let n = std::fs::metadata(&p).unwrap().len();
    assert_eq!(out.output, format!("Replaced {} ({n} bytes)", p.display()));
    assert_eq!(out.title, fp);
    assert_ne!(std::fs::read(&p).unwrap(), first);
    assert_eq!(dir_names(dir.path()), ["report.pdf"]);
}

/// overwrite-p1 (option a), CONTROL: temur's own last write is the only
/// document it writes over. Anything else changed the file, so the file is
/// the user's newest version and is left alone.
#[test]
fn a_document_changed_outside_temur_is_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let p = dir.path().join("notes.docx");
    let fp = p.to_str().unwrap();
    run(&reg, &mut ctx, "write", json!({"filePath": fp, "content": "# One\n"})).unwrap();
    let outside = b"saved from Word, and a different length entirely".to_vec();
    std::fs::write(&p, &outside).unwrap();

    let out = run(&reg, &mut ctx, "write", json!({"filePath": fp, "content": "# Two\n"})).unwrap();
    let new = dir.path().join("notes.edited.docx");
    let n = std::fs::metadata(&new).unwrap().len();
    assert_eq!(out.output, saved_beside(&p, &new, &format!("({n} bytes)")));
    assert_eq!(std::fs::read(&p).unwrap(), outside);
}

/// overwrite-p1 (option a): a write to a new copy that fails leaves the
/// original as it was and no half-written copy beside it.
#[test]
fn a_document_write_that_fails_leaves_the_original_and_no_copy() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let p = dir.path().join("wide.xlsx");
    let fp = p.to_str().unwrap();
    run(&reg, &mut ctx, "write", json!({"filePath": fp, "content": "a,1\n"})).unwrap();
    let before = std::fs::read(&p).unwrap();

    // 16,385 fields: one past Excel's column limit, which the workbook
    // writer refuses.
    let too_wide = format!("{}\n", ",".repeat(16_384));
    let mut fresh = ctx_in(dir.path());
    run(&reg, &mut fresh, "read", json!({"filePath": fp})).unwrap();
    let err = run(&reg, &mut fresh, "write", json!({"filePath": fp, "content": too_wide}))
        .unwrap_err()
        .to_string();
    assert!(err.contains("more rows or columns than a worksheet can hold"), "{err}");
    assert!(err.ends_with(&format!("; {} was NOT changed", p.display())), "{err}");
    assert_eq!(std::fs::read(&p).unwrap(), before);
    assert_eq!(dir_names(dir.path()), ["wide.xlsx"]);
}

/// overwrite-p1 (option a): a failed write over temur's own copy leaves the
/// original too, and the retry lands on the same copy.
#[test]
fn a_failed_write_over_temurs_own_copy_keeps_the_original() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let p = dir.path().join("wide.xlsx");
    let fp = p.to_str().unwrap();
    let new = dir.path().join("wide.edited.xlsx");
    run(&reg, &mut ctx, "write", json!({"filePath": fp, "content": "a,1\n"})).unwrap();
    let original = std::fs::read(&p).unwrap();

    let mut fresh = ctx_in(dir.path());
    run(&reg, &mut fresh, "read", json!({"filePath": fp})).unwrap();
    run(&reg, &mut fresh, "write", json!({"filePath": fp, "content": "b,2\n"})).unwrap();
    assert!(new.exists());

    let too_wide = format!("{}\n", ",".repeat(16_384));
    let err = run(&reg, &mut fresh, "write", json!({"filePath": fp, "content": too_wide}))
        .unwrap_err()
        .to_string();
    assert!(err.contains("more rows or columns than a worksheet can hold"), "{err}");
    assert_eq!(std::fs::read(&p).unwrap(), original);

    let out = run(&reg, &mut fresh, "write", json!({"filePath": fp, "content": "c,3\n"})).unwrap();
    assert_eq!(std::fs::read(&p).unwrap(), original);
    let n = std::fs::metadata(&new).unwrap().len();
    assert_eq!(out.output, saved_beside(&p, &new, &format!("({n} bytes)")));
    assert_eq!(dir_names(dir.path()), ["wide.edited.xlsx", "wide.xlsx"]);
}

/// overwrite-p1 (option a): a write through a SYMLINK to a document leaves
/// the link and the file it points at as they are; the copy is a regular
/// file beside the link.
#[test]
fn a_write_through_a_symlink_leaves_the_link_and_its_target() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();

    let target = dir.path().join("target.docx");
    let mut owner = ctx_in(dir.path());
    run(&reg, &mut owner, "write", json!({"filePath": target.to_str().unwrap(), "content": "# One\n"})).unwrap();
    let target_bytes = std::fs::read(&target).unwrap();

    let link = dir.path().join("link.docx");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let new = dir.path().join("link.edited.docx");

    // A FRESH ctx, which does not own the target.
    let mut other = ctx_in(dir.path());
    let fp = link.to_str().unwrap();
    run(&reg, &mut other, "read", json!({"filePath": fp})).unwrap();
    let out = run(&reg, &mut other, "write", json!({"filePath": fp, "content": "# Two\n"})).unwrap();
    let n = std::fs::metadata(&new).unwrap().len();
    assert_eq!(out.output, saved_beside(&link, &new, &format!("({n} bytes)")));

    assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
    assert_eq!(std::fs::read_link(&link).unwrap(), target);
    assert_eq!(std::fs::read(&target).unwrap(), target_bytes);
    assert!(std::fs::symlink_metadata(&new).unwrap().file_type().is_file());
    let back = run(&reg, &mut other, "read", json!({"filePath": new.to_str().unwrap()})).unwrap();
    assert!(back.output.contains("Two"), "{}", back.output);
}

#[test]
fn the_spreadsheet_tool_leaves_the_workbook_and_saves_beside_it() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let p = dir.path().join("plot.xlsx");
    let new = dir.path().join("plot.edited.xlsx");
    let book = |label: &str| {
        json!({"filePath": p.to_str().unwrap(), "sheets": [{"name": "Data", "rows": [["label", label]]}], "charts": []})
    };

    let out = run(&reg, &mut ctx, "spreadsheet", book("one")).unwrap();
    assert!(out.output.starts_with("Created "), "{}", out.output);

    // temur's own workbook is replaced directly.
    let out = run(&reg, &mut ctx, "spreadsheet", book("again")).unwrap();
    assert!(out.output.starts_with(&format!("Replaced {} (1 sheet, 0 charts, ", p.display())), "{}", out.output);
    assert!(!new.exists());
    let first = std::fs::read(&p).unwrap();

    // A later session did not write it, so it stays as it is.
    let mut fresh = ctx_in(dir.path());
    run(&reg, &mut fresh, "read", json!({"filePath": p.to_str().unwrap()})).unwrap();
    let out = run(&reg, &mut fresh, "spreadsheet", book("two")).unwrap();
    assert_eq!(std::fs::read(&p).unwrap(), first);
    let n = std::fs::metadata(&new).unwrap().len();
    assert_eq!(out.output, saved_beside(&p, &new, &format!("(1 sheet, 0 charts, {n} bytes)")));
    assert_eq!(out.title, new.display().to_string());

    // A third call goes to the same new path, and so does a write call:
    // both tools are one lineage.
    let out = run(&reg, &mut fresh, "spreadsheet", book("three")).unwrap();
    assert_eq!(std::fs::read(&p).unwrap(), first);
    let n = std::fs::metadata(&new).unwrap().len();
    assert_eq!(out.output, saved_beside(&p, &new, &format!("(1 sheet, 0 charts, {n} bytes)")));
    let out = run(&reg, &mut fresh, "write", json!({"filePath": p.to_str().unwrap(), "content": "four,4\n"})).unwrap();
    assert_eq!(std::fs::read(&p).unwrap(), first);
    let n = std::fs::metadata(&new).unwrap().len();
    assert_eq!(out.output, saved_beside(&p, &new, &format!("({n} bytes)")));
    assert_eq!(dir_names(dir.path()), ["plot.edited.xlsx", "plot.xlsx"]);
}

#[test]
fn plain_text_over_an_ods_leaves_the_workbook_and_saves_beside_it() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    // Upper case: the rule ignores case and the copy keeps the spelling.
    let p = dir.path().join("sheet.ODS");
    let new = dir.path().join("sheet.edited.ODS");
    std::fs::copy(office_fixture("plain-3x2.ods"), &p).unwrap();
    let original = std::fs::read(&p).unwrap();

    run(&reg, &mut ctx, "read", json!({"filePath": p.to_str().unwrap()})).unwrap();
    let out = run(&reg, &mut ctx, "write", json!({"filePath": p.to_str().unwrap(), "content": "x,y\n"})).unwrap();
    assert_eq!(std::fs::read(&p).unwrap(), original);
    // write has no .ods writer: the new file is the plain text it was given.
    assert_eq!(std::fs::read(&new).unwrap(), b"x,y\n");
    assert_eq!(out.output, saved_beside(&p, &new, "(4 bytes)"));
}

/// overwrite-p1 (option a): text files keep the old rule. A write over a
/// text file that was read replaces it in place and makes no copy.
#[test]
fn a_write_over_a_text_file_still_replaces_it() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    for name in ["notes.txt", "data.csv", "page.md"] {
        let p = dir.path().join(name);
        std::fs::write(&p, "old content\n").unwrap();
        run(&reg, &mut ctx, "read", json!({"filePath": p.to_str().unwrap()})).unwrap();
        let out = run(&reg, &mut ctx, "write", json!({"filePath": p.to_str().unwrap(), "content": "new\n"})).unwrap();
        assert_eq!(out.output, format!("Overwrote {} (4 bytes, replaced 12 bytes of prior content)", p.display()));
        assert_eq!(std::fs::read(&p).unwrap(), b"new\n");
    }
    assert_eq!(dir_names(dir.path()), ["data.csv", "notes.txt", "page.md"]);
}

// --------------------------------------------------------- T64 P0 (R4)

#[test]
fn a_docx_code_block_keeps_its_indentation() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let p = dir.path().join("code.docx");
    let content = "Before.\n\n```\nfn main() {\n  two\n    four\n        eight\n\ttab\n}\n```\n\nAfter.\n";
    run(&reg, &mut ctx, "write", json!({"filePath": p.to_str().unwrap(), "content": content})).unwrap();
    let out = run(&reg, &mut ctx, "read", json!({"filePath": p.to_str().unwrap()})).unwrap();
    assert_eq!(
        doc_lines(&out.output),
        ["Before.", "fn main() {", "  two", "    four", "        eight", "\ttab", "}", "After."],
        "{}",
        out.output
    );
}

// --------------------------------------------------------- T64 P4 (F-5)

/// A .docx holding nothing but the given `word/document.xml`. The reader
/// opens that one entry, so no other part is needed; the point is to feed it
/// XML that temur's own writer would never emit.
fn docx_with_document_xml(path: &std::path::Path, xml: &str) {
    let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    zip.start_file("word/document.xml", zip::write::SimpleFileOptions::default())
        .unwrap();
    std::io::Write::write_all(&mut zip, xml.as_bytes()).unwrap();
    zip.finish().unwrap();
}

#[test]
fn a_pretty_printed_docx_does_not_read_back_its_own_xml_indentation() {
    // T64 P4 (Amendment 3, F-5). quick-xml runs with trim_text(false), so
    // the newlines and four-space indentation BETWEEN these elements arrive
    // as Text events. Collecting them made a foreign document's XML layout
    // look like content: R4's trim_end() kept it in front of every Code
    // line, and an ordinary paragraph got it between its runs.
    //
    // The stray `&amp;amp;` between the two runs is the entity half of the same
    // claim: entity references arrive as their own event, so the guard has
    // to cover GeneralRef as well as Text or an `&amp;` outside any w:t lands
    // in the paragraph. Without the GeneralRef guard this reads "one& two".
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let p = dir.path().join("pretty.docx");
    docx_with_document_xml(
        &p,
        concat!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n",
            "<w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\">\n",
            "    <w:body>\n",
            "        <w:p>\n",
            "            <w:pPr>\n",
            "                <w:pStyle w:val=\"Code\"/>\n",
            "            </w:pPr>\n",
            "            <w:r>\n",
            "                <w:t xml:space=\"preserve\">    four spaces of code</w:t>\n",
            "            </w:r>\n",
            "        </w:p>\n",
            "        <w:p>\n",
            "            <w:r>\n",
            "                <w:t>one</w:t>\n",
            "            </w:r>\n",
            "            &amp;amp;\n",
            "            <w:r>\n",
            "                <w:t xml:space=\"preserve\"> two</w:t>\n",
            "            </w:r>\n",
            "        </w:p>\n",
            "    </w:body>\n",
            "</w:document>\n",
        ),
    );
    let out = run(&reg, &mut ctx, "read", json!({"filePath": p.to_str().unwrap()})).unwrap();
    // The Code paragraph keeps the four spaces that are inside its w:t and
    // gains nothing; the two runs join with nothing added between them.
    assert_eq!(
        doc_lines(&out.output),
        ["    four spaces of code", "one two"],
        "{}",
        out.output
    );
}

// --------------------------------------------------- T64 P1b follow-up (A2)

#[test]
fn the_registry_names_the_tools_whose_results_only_acknowledge_a_change() {
    let reg = Registry::standard();
    for name in ["edit", "write", "spreadsheet", "todowrite"] {
        assert!(reg.acknowledges(name), "{name}");
    }
    // bash's output is information; so is every read-only tool's.
    for name in ["bash", "read", "grep", "glob", "todoread", "skill", "no-such-tool"] {
        assert!(!reg.acknowledges(name), "{name}");
    }
}

// --- U2: limit 0 / timeout 0 mean "not given" --------------------------------

/// U2 (v043): "limit": 0, as a number or as the string "0", reads like an
/// absent limit (the 2000-line default), not zero lines. F phase: a model
/// sent it, got "(Showing lines 1-0 of 22 ...)" and invented the content.
#[test]
fn read_limit_zero_means_the_default() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("f.txt");
    std::fs::write(&f, "alpha\nbeta\ngamma\n").unwrap();
    let reg = Registry::standard();
    let path = f.to_str().unwrap();
    for limit in [json!(0), json!("0")] {
        let mut ctx = ctx_in(dir.path());
        let out = run(&reg, &mut ctx, "read", json!({"filePath": path, "limit": limit})).unwrap();
        assert!(out.output.contains("1: alpha"), "{}", out.output);
        assert!(out.output.contains("3: gamma"), "{}", out.output);
        assert!(out.output.contains("(End of file - total 3 lines)"), "{}", out.output);
        assert!(!out.output.contains("Showing lines 1-0"), "{}", out.output);
        let mut ctx = ctx_in(dir.path());
        let absent = run(&reg, &mut ctx, "read", json!({"filePath": path})).unwrap();
        assert_eq!(out.output, absent.output, "limit 0 must read exactly like no limit");
    }
    // offset with limit 0: from the offset to the end, like an absent limit.
    let mut ctx = ctx_in(dir.path());
    let out = run(&reg, &mut ctx, "read", json!({"filePath": path, "offset": 2, "limit": 0})).unwrap();
    assert!(out.output.contains("2: beta") && out.output.contains("3: gamma"), "{}", out.output);
    assert!(!out.output.contains("1: alpha"), "{}", out.output);
}

/// U2: negatives stay a loud InvalidInput (the u64 parse), unchanged.
#[test]
fn read_negative_limit_is_still_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("f.txt");
    std::fs::write(&f, "alpha\n").unwrap();
    let reg = Registry::standard();
    for limit in [json!(-1), json!("-1")] {
        let mut ctx = ctx_in(dir.path());
        let err = run(&reg, &mut ctx, "read", json!({"filePath": f.to_str().unwrap(), "limit": limit}));
        assert!(matches!(err, Err(ToolError::InvalidInput(_))), "{err:?}");
    }
}

/// U2 (v043): "timeout": 0, as a number or the string "0", runs with the
/// default timeout instead of killing the command at once.
#[test]
fn bash_timeout_zero_means_the_default() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    for timeout in [json!(0), json!("0")] {
        let mut ctx = ctx_in(dir.path());
        let out = run(&reg, &mut ctx, "bash", json!({"command": "sleep 0.2; echo done", "timeout": timeout})).unwrap();
        assert!(out.output.contains("done"), "{}", out.output);
        assert!(!out.output.contains("timed out"), "{}", out.output);
    }
    let mut ctx = ctx_in(dir.path());
    let err = run(&reg, &mut ctx, "bash", json!({"command": "true", "timeout": -1}));
    assert!(matches!(err, Err(ToolError::InvalidInput(_))), "{err:?}");
}

/// U2: the schema descriptions say what 0 means.
#[test]
fn read_and_bash_schemas_say_zero_means_the_default() {
    let reg = Registry::standard();
    let defs: String = reg.definitions().iter().map(|d| d.input_schema.to_string()).collect();
    assert!(defs.contains("The maximum number of lines to read (defaults to 2000; 0 means the default)"));
    assert!(defs.contains("Optional timeout in milliseconds (0 means the default)"));
}

/// v046 B2: an oldString that differs from one place in the file only in
/// its quotes gets the not-found text plus one sentence naming the line;
/// nothing is applied. Two such places, or none: the not-found text byte
/// for byte, as before.
#[test]
fn edit_quote_only_miss_names_the_line_and_applies_nothing() {
    const NOT_FOUND: &str = "oldString was not found in the file, even with whitespace-tolerant matching. Re-read the file and copy the text exactly.";
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let f = dir.path().join("greet.py");
    let edit = |ctx: &mut ToolCtx, old: &str, all: bool| {
        run(
            &reg,
            ctx,
            "edit",
            json!({"filePath": f.to_str().unwrap(), "oldString": old, "newString": "X", "replaceAll": all}),
        )
        .unwrap_err()
        .to_string()
    };

    // Quote-only miss, single line: hint names line 3. Mixed quotes too.
    let body = "import sys\n\nprint('Hello, ' + name)\n";
    std::fs::write(&f, body).unwrap();
    let hint = |at: &str| {
        format!("{NOT_FOUND} A match that differs only in quotes (' and \") exists at {at}; copy it exactly, with the file's quotes.")
    };
    assert_eq!(edit(&mut ctx, "print(\"Hello, \" + name)", false), hint("line 3"));
    assert_eq!(edit(&mut ctx, "print(\"Hello, ' + name)", false), hint("line 3"));
    // replaceAll takes the same not-found path.
    assert_eq!(edit(&mut ctx, "print(\"Hello, \" + name)", true), hint("line 3"));
    // Spanning lines: the range is named.
    std::fs::write(&f, "a = 'x'\nb = \"y\"\nc\n").unwrap();
    assert_eq!(edit(&mut ctx, "a = \"x\"\nb = 'y'", false), hint("lines 1-2"));
    // Nothing applied.
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "a = 'x'\nb = \"y\"\nc\n");

    // Ambiguous: two quote-only matches -> no hint.
    std::fs::write(&f, "print('a')\nprint('a')\n").unwrap();
    assert_eq!(edit(&mut ctx, "print(\"a\")", false), NOT_FOUND);
    // Overlapping places count too: `''` sits twice in `'''` -> no hint.
    std::fs::write(&f, "x = '''\n").unwrap();
    assert_eq!(edit(&mut ctx, "\"\"", false), NOT_FOUND);
    // A multi-byte first character stays on a char boundary: one place.
    std::fs::write(&f, "s = \u{e9}'x'\n").unwrap();
    assert_eq!(edit(&mut ctx, "\u{e9}\"x\"", false), hint("line 1"));
    // No match even with quotes folded, and no quote at all: unchanged text.
    std::fs::write(&f, body).unwrap();
    assert_eq!(edit(&mut ctx, "print(\"Goodbye\")", false), NOT_FOUND);
    assert_eq!(edit(&mut ctx, "no such line", false), NOT_FOUND);
    assert_eq!(std::fs::read_to_string(&f).unwrap(), body);
}


/// v046 B5: a read that is not found, where the project directory holds a
/// file of the same name, names that file in one more sentence. Every
/// other not-found answer is unchanged.
#[test]
fn read_not_found_names_the_project_file_of_the_same_name() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("app.log"), "x\n").unwrap();
    std::fs::create_dir(dir.path().join("logs")).unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let read = |ctx: &mut ToolCtx, p: &str| {
        run(&reg, ctx, "read", json!({"filePath": p})).unwrap_err().to_string()
    };
    // Outside, wrong prefix: the project file is named.
    let got = read(&mut ctx, "/nonexistent-v046/app.log");
    assert_eq!(
        got,
        format!(
            "File not found: /nonexistent-v046/app.log. The project directory has {}: read that path.",
            dir.path().join("app.log").display()
        )
    );
    // Inside, a wrong subdirectory: the same hint.
    assert!(read(&mut ctx, "sub/app.log").ends_with(": read that path."));
    // No such file in the project: byte-identical to before.
    assert_eq!(read(&mut ctx, "/nonexistent-v046/other.log"), "File not found: /nonexistent-v046/other.log");
    let missing = dir.path().join("missing.txt");
    assert_eq!(read(&mut ctx, "missing.txt"), format!("File not found: {}", missing.display()));
    // A directory of that name is not a file to read: no hint.
    assert_eq!(read(&mut ctx, "/nonexistent-v046/logs"), "File not found: /nonexistent-v046/logs");
    // A protected file of that name is never named.
    std::fs::write(dir.path().join("api.key"), "placeholder-not-a-real-key\n").unwrap();
    ctx.guard = temur::tools::KeyGuard::from_paths(vec![dir.path().join("api.key")]);
    assert_eq!(read(&mut ctx, "/nonexistent-v046/api.key"), "File not found: /nonexistent-v046/api.key");
}

// ------------------------------------------------- v047: .xlsx edit in place

/// The test workbook, written entry by entry from hand XML (no workbook
/// library, and nothing from emend): a Plan sheet with a bold, filled
/// header, a column width, a number format on B, B2:B5 values and
/// B6 =SUM(B2:B5) with its cached value; a Notes sheet with a text that
/// holds a comma, a date and a boolean; a defined name; a calcChain.
fn plan_xlsx(path: &std::path::Path) {
    let entries: [(&str, &str); 9] = [
        ("[Content_Types].xml", r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/><Override PartName="/xl/worksheets/sheet2.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/><Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/><Override PartName="/xl/sharedStrings.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sharedStrings+xml"/><Override PartName="/xl/calcChain.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.calcChain+xml"/></Types>"#),
        ("_rels/.rels", r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#),
        ("xl/workbook.xml", r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Plan" sheetId="1" r:id="rId1"/><sheet name="Notes" sheetId="2" r:id="rId2"/></sheets><definedNames><definedName name="Budget">Plan!$B$2:$B$5</definedName></definedNames><calcPr calcId="191029"/></workbook>"#),
        ("xl/_rels/workbook.xml.rels", r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet2.xml"/><Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/><Relationship Id="rId4" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/sharedStrings" Target="sharedStrings.xml"/><Relationship Id="rId5" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/calcChain" Target="calcChain.xml"/></Relationships>"#),
        ("xl/styles.xml", r##"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><numFmts count="1"><numFmt numFmtId="164" formatCode="#,##0"/></numFmts><fonts count="2"><font><sz val="11"/><name val="Calibri"/></font><font><b/><sz val="11"/><name val="Calibri"/></font></fonts><fills count="3"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill><fill><patternFill patternType="solid"><fgColor rgb="FFDDEBF7"/></patternFill></fill></fills><borders count="1"><border><left/><right/><top/><bottom/><diagonal/></border></borders><cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs><cellXfs count="4"><xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/><xf numFmtId="0" fontId="1" fillId="2" borderId="0" xfId="0" applyFont="1" applyFill="1"/><xf numFmtId="164" fontId="0" fillId="0" borderId="0" xfId="0" applyNumberFormat="1"/><xf numFmtId="14" fontId="0" fillId="0" borderId="0" xfId="0" applyNumberFormat="1"/></cellXfs></styleSheet>"##),
        ("xl/sharedStrings.xml", r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" count="9" uniqueCount="9"><si><t>Item</t></si><si><t>Budget</t></si><si><t>Rent</t></si><si><t>Marketing</t></si><si><t>Travel</t></si><si><t>Staff</t></si><si><t>Total</t></si><si><t>Plan for 2027, draft</t></si><si><t>Reviewed</t></si></sst>"#),
        ("xl/worksheets/sheet1.xml", r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><dimension ref="A1:B6"/><cols><col min="1" max="1" width="18" customWidth="1"/></cols><sheetData><row r="1"><c r="A1" s="1" t="s"><v>0</v></c><c r="B1" s="1" t="s"><v>1</v></c></row><row r="2"><c r="A2" t="s"><v>2</v></c><c r="B2" s="2"><v>1200</v></c></row><row r="3"><c r="A3" t="s"><v>3</v></c><c r="B3" s="2"><v>3800</v></c></row><row r="4"><c r="A4" t="s"><v>4</v></c><c r="B4" s="2"><v>900</v></c></row><row r="5"><c r="A5" t="s"><v>5</v></c><c r="B5" s="2"><v>6000</v></c></row><row r="6"><c r="A6" t="s"><v>6</v></c><c r="B6" s="2"><f>SUM(B2:B5)</f><v>11900</v></c></row></sheetData></worksheet>"#),
        ("xl/worksheets/sheet2.xml", r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" t="s"><v>7</v></c><c r="B1" s="3"><v>46000</v></c></row><row r="2"><c r="A2" t="s"><v>8</v></c><c r="B2" t="b"><v>0</v></c></row></sheetData></worksheet>"#),
        ("xl/calcChain.xml", r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<calcChain xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><c r="B6" i="1"/></calcChain>"#),
    ];
    let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    for (name, xml) in entries {
        zip.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
        std::io::Write::write_all(&mut zip, xml.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
}

/// Every entry of a zip: its name and its raw (still compressed) bytes, in
/// archive order.
fn raw_entries(path: &std::path::Path) -> Vec<(String, Vec<u8>)> {
    let mut z = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
    (0..z.len())
        .map(|i| {
            let mut e = z.by_index_raw(i).unwrap();
            let mut b = Vec::new();
            std::io::Read::read_to_end(&mut e, &mut b).unwrap();
            (e.name().to_string(), b)
        })
        .collect()
}

fn entry_text(path: &std::path::Path, name: &str) -> String {
    let mut z = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
    let mut s = String::new();
    std::io::Read::read_to_string(&mut z.by_name(name).unwrap(), &mut s).unwrap();
    s
}

/// The `<c ...>...</c>` elements of a sheet part, in order.
fn sheet_cells(xml: &str) -> Vec<String> {
    xml.split("<c ").skip(1).map(|c| format!("<c {}", c.split("</c>").next().unwrap())).collect()
}

fn xlsx_edit(ctx: &mut ToolCtx, path: &std::path::Path, old: &str, new: &str) -> Result<ToolOutput, ToolError> {
    let reg = Registry::standard();
    run(&reg, ctx, "edit", json!({"filePath": path.to_str().unwrap(), "oldString": old, "newString": new}))
}

fn read_body(ctx: &mut ToolCtx, path: &std::path::Path) -> String {
    let reg = Registry::standard();
    let out = run(&reg, ctx, "read", json!({"filePath": path.to_str().unwrap()})).unwrap().output;
    let body = out.split("<content>\n").nth(1).unwrap().split("\n(End of file").next().unwrap();
    body.lines()
        .map(|l| l.split_once(": ").map(|(_, t)| t).unwrap_or(""))
        .collect::<Vec<_>>()
        .join("\n")
}

/// v047 (option B): one changed value leaves every other zip entry
/// byte-identical (raw, still compressed), changes exactly one `<c>` in the
/// sheet, keeps the formula and the cell's style, and asks for a
/// recalculation on open in workbook.xml's calcPr and nowhere else.
#[test]
fn xlsx_edit_changes_one_cell_and_nothing_else() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("plan.xlsx");
    plan_xlsx(&p);
    let before = raw_entries(&p);
    let sheet_before = entry_text(&p, "xl/worksheets/sheet1.xml");
    let wb_before = entry_text(&p, "xl/workbook.xml");
    let mut ctx = ctx_in(dir.path());
    let out = xlsx_edit(&mut ctx, &p, "Marketing,3800", "Marketing,4200").unwrap();
    assert_eq!(
        out.output,
        format!("Edited {} in place: 1 cell(s) changed (Plan!B3). Formulas are recalculated when the workbook is next opened in a spreadsheet application; read shows their old values until then.", p.display())
    );
    let after = raw_entries(&p);
    assert_eq!(
        before.iter().map(|e| &e.0).collect::<Vec<_>>(),
        after.iter().map(|e| &e.0).collect::<Vec<_>>(),
        "the entry list and its order are kept"
    );
    for ((name, b), (_, a)) in before.iter().zip(&after) {
        if name != "xl/worksheets/sheet1.xml" && name != "xl/workbook.xml" {
            assert_eq!(b, a, "{name} changed");
        }
    }
    let sheet_after = entry_text(&p, "xl/worksheets/sheet1.xml");
    let (cb, ca) = (sheet_cells(&sheet_before), sheet_cells(&sheet_after));
    assert_eq!(cb.len(), ca.len());
    let differing: Vec<_> = cb.iter().zip(&ca).filter(|(b, a)| b != a).collect();
    assert_eq!(differing.len(), 1, "{differing:?}");
    assert_eq!(differing[0].1, r#"<c r="B3" s="2"><v>4200</v>"#);
    assert!(sheet_after.contains("<f>SUM(B2:B5)</f><v>11900</v>"), "{sheet_after}");
    assert!(sheet_after.contains(r#"<cols><col min="1" max="1" width="18" customWidth="1"/></cols>"#));
    let wb_after = entry_text(&p, "xl/workbook.xml");
    assert_eq!(wb_after, wb_before.replace(r#"<calcPr calcId="191029"/>"#, r#"<calcPr calcId="191029" fullCalcOnLoad="1"/>"#));
    // read shows the new value, and the stale cached sum until recalculation.
    let body = read_body(&mut ctx, &p);
    assert!(body.contains("Marketing,4200\n"), "{body}");
    assert!(body.contains("Total,11900\n"), "{body}");
}

/// v047: the edit view is read's text byte for byte: an oldString made of
/// the WHOLE of read's body (line numbers removed) matches exactly once.
#[test]
fn xlsx_edit_matches_the_whole_of_reads_text() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("plan.xlsx");
    plan_xlsx(&p);
    let mut ctx = ctx_in(dir.path());
    let body = read_body(&mut ctx, &p);
    let body = body.trim_end_matches('\n');
    assert!(body.starts_with("== Sheet: Plan ==\nItem,Budget\nRent,1200\n"), "{body}");
    assert!(body.contains("== Sheet: Notes ==\n\"Plan for 2027, draft\","), "{body}");
    let out = xlsx_edit(&mut ctx, &p, body, &body.replace("Travel,900", "Travel,950")).unwrap();
    assert!(out.output.contains("1 cell(s) changed (Plan!B4)"), "{}", out.output);
    assert!(read_body(&mut ctx, &p).contains("Travel,950\n"));
}

/// v047: each refusal fires with its exact sentence and writes nothing.
#[test]
fn xlsx_edit_refusals_are_exact_and_write_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("plan.xlsx");
    plan_xlsx(&p);
    let original = std::fs::read(&p).unwrap();
    let mut ctx = ctx_in(dir.path());
    let shown = p.to_str().unwrap();
    let date = read_body(&mut ctx, &p).lines().find(|l| l.starts_with("\"Plan for 2027")).unwrap().rsplit(',').next().unwrap().to_string();
    let cases: Vec<(&str, String, String)> = vec![
        ("shape", "Marketing,3800".into(), "Marketing,3800\nExtra,1".into()),
        ("shape", "Marketing,3800".into(), "Marketing,3800,9".into()),
        ("shape", "== Sheet: Notes ==".into(), "== Sheet: Memo ==".into()),
        ("formula", "Total,11900".into(), "Total,12000".into()),
        ("quote", "Marketing,3800".into(), "Marketing,38\"00".into()),
        ("date", format!(",{date}"), ",2026-01-01".into()),
        ("prefix", "3: Marketing,3800".into(), "3: Marketing,4200".into()),
        ("same", "Marketing,3800".into(), "\"Marketing\",3800".into()),
    ];
    for (what, old, new) in cases {
        let err = xlsx_edit(&mut ctx, &p, &old, &new).unwrap_err().to_string();
        let want = match what {
            "shape" => format!("{shown}: edit can change the values of existing rows and columns of a workbook, not add or remove rows, columns or sheets; a value that holds a comma must be in double quotes."),
            "formula" => format!("{shown}: B6 on sheet Plan holds a formula, which edit does not change; read shows its last computed value."),
            "quote" => format!("{shown}: the new text has a double quote edit cannot read as CSV in sheet Plan; quote a value that holds a comma or a quote, and double any quote inside it."),
            "date" => format!("{shown}: B1 on sheet Notes holds a date, which edit does not change."),
            "prefix" => "oldString was not found in the workbook's text as read shows it. Re-read the file and copy the text exactly. oldString carries read's line numbers (\"N: \"); leave them out and copy the row text after them.".to_string(),
            _ => format!("{shown}: the change leaves every cell's value as it was, so nothing was written."),
        };
        assert!(err.ends_with(&want), "{what}: {err}");
        assert_eq!(std::fs::read(&p).unwrap(), original, "{what} wrote the file");
    }
    // Many matches without replaceAll: the text edit's own sentence.
    let n = read_body(&mut ctx, &p).matches("00").count();
    assert!(n > 1);
    let err = xlsx_edit(&mut ctx, &p, "00", "01").unwrap_err().to_string();
    assert!(err.contains(&format!("oldString appears {n} times in the file. Provide more surrounding context to make it unique, or set replaceAll to true.")), "{err}");
    // .xlsm: refused before anything opens it.
    let m = dir.path().join("plan.xlsm");
    std::fs::copy(&p, &m).unwrap();
    let err = xlsx_edit(&mut ctx, &m, "Marketing,3800", "Marketing,4200").unwrap_err().to_string();
    assert!(err.ends_with(&format!("{}: temur cannot edit a macro-enabled workbook in place; read shows its text.", m.to_str().unwrap())), "{err}");
    // A file that is not a workbook.
    let bad = dir.path().join("bad.xlsx");
    std::fs::write(&bad, b"not a zip at all").unwrap();
    let err = xlsx_edit(&mut ctx, &bad, "a", "b").unwrap_err().to_string();
    // v048: the whole message. The reason is spreadsheet_error's own
    // sentence (office.rs), whatever calamine or zip reported.
    assert_eq!(
        err,
        format!("{}: temur cannot edit this workbook in place (temur could not read this workbook: it is malformed or not a spreadsheet); read shows its text; write builds a whole new workbook from your content and saves it beside this one, unless temur wrote this one in this session.", bad.to_str().unwrap())
    );
    // docx and pdf keep today's refusal.
    for ext in ["docx", "pdf"] {
        let d = dir.path().join(format!("x.{ext}"));
        std::fs::write(&d, b"x").unwrap();
        let err = xlsx_edit(&mut ctx, &d, "a", "b").unwrap_err().to_string();
        assert!(err.ends_with(&format!("{}: temur cannot edit documents in place; read shows their text; write builds a new document from your content and saves it beside this one, which stays unchanged", d.display())), "{err}");
    }
}

/// v047 formula cells (M2 x r1 shape): a newString that changes B3 and the
/// Total row's shown value writes B3 only; B6's `<c>` stays byte-identical
/// (formula and cached value), every entry but sheet1 and workbook.xml is
/// byte-identical, and the result names the skipped cell.
#[test]
fn xlsx_edit_leaves_a_changed_formula_cell_and_applies_the_rest() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("plan.xlsx");
    plan_xlsx(&p);
    let before = raw_entries(&p);
    let sheet_before = entry_text(&p, "xl/worksheets/sheet1.xml");
    let mut ctx = ctx_in(dir.path());
    let out = xlsx_edit(
        &mut ctx,
        &p,
        "Marketing,3800\nTravel,900\nStaff,6000\nTotal,11900",
        "Marketing,4200\nTravel,900\nStaff,6000\nTotal,12300",
    )
    .unwrap();
    assert_eq!(
        out.output,
        format!("Edited {} in place: 1 cell(s) changed (Plan!B3). B6 on sheet Plan holds a formula and was left as it is. Formulas are recalculated when the workbook is next opened in a spreadsheet application; read shows their old values until then.", p.display())
    );
    let after = raw_entries(&p);
    assert_eq!(before.len(), after.len());
    for ((name, b), (_, a)) in before.iter().zip(&after) {
        if name != "xl/worksheets/sheet1.xml" && name != "xl/workbook.xml" {
            assert_eq!(b, a, "{name} changed");
        }
    }
    let (cb, ca) = (sheet_cells(&sheet_before), sheet_cells(&entry_text(&p, "xl/worksheets/sheet1.xml")));
    assert_eq!(cb.len(), ca.len());
    let differing: Vec<_> = cb.iter().zip(&ca).filter(|(b, a)| b != a).collect();
    assert_eq!(differing.len(), 1, "{differing:?}");
    assert_eq!(differing[0].1, r#"<c r="B3" s="2"><v>4200</v>"#);
    let b6 = |cells: &[String]| cells.iter().find(|c| c.starts_with(r#"<c r="B6""#)).unwrap().clone();
    assert_eq!(b6(&ca), b6(&cb));
    assert_eq!(b6(&ca), r#"<c r="B6" s="2"><f>SUM(B2:B5)</f><v>11900</v>"#);
}

/// v047 formula cells: several skipped on one sheet are listed with the
/// sheet named once; on several sheets they are named as `Sheet!A1`.
#[test]
fn xlsx_edit_names_several_skipped_formula_cells() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("plan.xlsx");
    plan_xlsx(&p);
    // Rewrite the fixture with B5 and Notes!A2 as formulas too.
    let mut z = zip::ZipArchive::new(std::fs::File::open(&p).unwrap()).unwrap();
    let mut entries = Vec::new();
    for i in 0..z.len() {
        let mut e = z.by_index(i).unwrap();
        let mut s = String::new();
        std::io::Read::read_to_string(&mut e, &mut s).unwrap();
        entries.push((e.name().to_string(), s));
    }
    drop(z);
    for (name, xml) in entries.iter_mut() {
        if name == "xl/worksheets/sheet1.xml" {
            *xml = xml.replace(r#"<c r="B5" s="2"><v>6000</v></c>"#, r#"<c r="B5" s="2"><f>B2*5</f><v>6000</v></c>"#);
        }
        if name == "xl/worksheets/sheet2.xml" {
            *xml = xml.replace(r#"<c r="A2" t="s"><v>8</v></c>"#, r#"<c r="A2" t="str"><f>"Reviewed"</f><v>Reviewed</v></c>"#);
        }
    }
    let mut w = zip::ZipWriter::new(std::fs::File::create(&p).unwrap());
    for (name, xml) in &entries {
        w.start_file(name.as_str(), zip::write::SimpleFileOptions::default()).unwrap();
        std::io::Write::write_all(&mut w, xml.as_bytes()).unwrap();
    }
    w.finish().unwrap();
    let mut ctx = ctx_in(dir.path());
    let before = std::fs::read(&p).unwrap();
    let out = xlsx_edit(&mut ctx, &p, "Staff,6000\nTotal,11900", "Staff,6500\nTotal,12400").unwrap_err().to_string();
    assert!(out.ends_with(&format!("{}: B5 on sheet Plan holds a formula, which edit does not change; read shows its last computed value.", p.display())), "{out}");
    assert_eq!(std::fs::read(&p).unwrap(), before);
    let out = xlsx_edit(&mut ctx, &p, "Rent,1200\nMarketing,3800\nTravel,900\nStaff,6000\nTotal,11900", "Rent,1300\nMarketing,3800\nTravel,900\nStaff,6500\nTotal,12400").unwrap();
    assert!(out.output.contains("1 cell(s) changed (Plan!B2). B5, B6 on sheet Plan hold formulas and were left as they are. Formulas"), "{}", out.output);
    // Formula cells on two sheets beside a changed value: `Sheet!A1` names.
    let date = read_body(&mut ctx, &p).lines().find(|l| l.starts_with("\"Plan for 2027")).unwrap().rsplit(',').next().unwrap().to_string();
    let out = xlsx_edit(
        &mut ctx,
        &p,
        &format!("Total,11900\n== Sheet: Notes ==\n\"Plan for 2027, draft\",{date}\nReviewed,false"),
        &format!("Total,1\n== Sheet: Notes ==\n\"Plan for 2028, draft\",{date}\nChecked,false"),
    )
    .unwrap();
    assert!(out.output.contains("1 cell(s) changed (Notes!A1). Plan!B6, Notes!A2 hold formulas and were left as they are. Formulas"), "{}", out.output);
    assert!(entry_text(&p, "xl/worksheets/sheet2.xml").contains(r#"<c r="A2" t="str"><f>"Reviewed"</f><v>Reviewed</v></c>"#));
    // Only formula cells changed: today's refusal for the first, nothing written.
    let before = std::fs::read(&p).unwrap();
    let out = xlsx_edit(&mut ctx, &p, "Staff,6000\nTotal,11900", "Staff,1\nTotal,2").unwrap_err().to_string();
    assert!(out.ends_with(&format!("{}: B5 on sheet Plan holds a formula, which edit does not change; read shows its last computed value.", p.display())), "{out}");
    assert_eq!(std::fs::read(&p).unwrap(), before);
}

/// v047 formula cells: a changed formula cell skipped beside a changed
/// date cell still refuses on the date, and writes nothing.
#[test]
fn xlsx_edit_formula_skip_with_a_date_change_refuses_on_the_date() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("plan.xlsx");
    plan_xlsx(&p);
    let original = std::fs::read(&p).unwrap();
    let mut ctx = ctx_in(dir.path());
    let date = read_body(&mut ctx, &p).lines().find(|l| l.starts_with("\"Plan for 2027")).unwrap().rsplit(',').next().unwrap().to_string();
    let err = xlsx_edit(
        &mut ctx,
        &p,
        &format!("Total,11900\n== Sheet: Notes ==\n\"Plan for 2027, draft\",{date}"),
        "Total,12300\n== Sheet: Notes ==\n\"Plan for 2027, draft\",2026-01-01",
    )
    .unwrap_err()
    .to_string();
    assert!(err.ends_with(&format!("{}: B1 on sheet Notes holds a date, which edit does not change.", p.display())), "{err}");
    assert_eq!(std::fs::read(&p).unwrap(), original);
}

/// v0.46.4 (the v047 guard removed): the first write to an existing .xlsx
/// is not refused; it saves beside the original, which stays as it is
/// (overwrite-p1). Read-first still comes first.
#[test]
fn the_first_write_over_an_existing_workbook_saves_beside_it_with_no_refusal() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("plan.xlsx");
    plan_xlsx(&p);
    let original = std::fs::read(&p).unwrap();
    let prev = dir.path().join("plan.edited.xlsx");
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    // Read-first still comes first.
    let err = run(&reg, &mut ctx, "write", json!({"filePath": "plan.xlsx", "content": "a,1\n"})).unwrap_err().to_string();
    assert!(err.contains("has not been read in this session"), "{err}");
    assert!(!prev.exists());
    run(&reg, &mut ctx, "read", json!({"filePath": "plan.xlsx"})).unwrap();
    let out = run(&reg, &mut ctx, "write", json!({"filePath": "plan.xlsx", "content": "a,1\n"})).unwrap();
    assert!(out.output.contains(" was NOT changed. Your content was saved as a new file, ") && out.output.contains("plan.edited.xlsx ("), "{}", out.output);
    assert_eq!(std::fs::read(&p).unwrap(), original);
    assert!(prev.exists());
    // Another spelling of the same path lands on the same new file.
    let out = run(&reg, &mut ctx, "write", json!({"filePath": p.to_str().unwrap(), "content": "b,2\n"})).unwrap();
    assert!(out.output.contains("plan.edited.xlsx ("), "{}", out.output);
    assert_eq!(std::fs::read(&p).unwrap(), original);
    assert_eq!(dir_names(dir.path()), ["plan.edited.xlsx", "plan.xlsx"]);
}

/// v0.46.4 (the v047 guard removed): the spreadsheet tool is the same, and
/// either tool's first call is not refused.
#[test]
fn the_first_spreadsheet_call_over_an_existing_workbook_saves_beside_it_with_no_refusal() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("plan.xlsx");
    plan_xlsx(&p);
    let original = std::fs::read(&p).unwrap();
    let prev = dir.path().join("plan.edited.xlsx");
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let book = json!({"filePath": "./plan.xlsx", "sheets": [{"name": "Plan", "rows": [["Item", "Budget"]]}], "charts": []});
    run(&reg, &mut ctx, "read", json!({"filePath": "plan.xlsx"})).unwrap();
    let out = run(&reg, &mut ctx, "spreadsheet", book).unwrap();
    assert!(out.output.contains(" was NOT changed. Your content was saved as a new file, ") && out.output.contains("plan.edited.xlsx ("), "{}", out.output);
    assert_eq!(std::fs::read(&p).unwrap(), original);
    assert!(prev.exists());

    // A first write, then spreadsheet, on another workbook: both go to the
    // same new file, and the workbook stays as it is.
    let q = dir.path().join("other.xlsx");
    plan_xlsx(&q);
    let other = std::fs::read(&q).unwrap();
    run(&reg, &mut ctx, "read", json!({"filePath": "other.xlsx"})).unwrap();
    let out = run(&reg, &mut ctx, "write", json!({"filePath": "other.xlsx", "content": "a,1\n"})).unwrap();
    assert!(out.output.contains("other.edited.xlsx ("), "{}", out.output);
    let out = run(&reg, &mut ctx, "spreadsheet", json!({"filePath": "other.xlsx", "sheets": [{"name": "S", "rows": [["a"]]}], "charts": []})).unwrap();
    assert!(out.output.contains("other.edited.xlsx ("), "{}", out.output);
    assert_eq!(std::fs::read(&q).unwrap(), other);
}

/// A workbook temur created in this session, by write or by spreadsheet, is
/// rewritten by either tool with no refusal; a fresh session (as after
/// --continue) saves beside it, also with no refusal (v0.46.4).
#[test]
fn a_workbook_this_session_created_is_rewritten_and_a_fresh_session_saves_beside_it() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let out = run(&reg, &mut ctx, "write", json!({"filePath": "new.xlsx", "content": "a,1\n"})).unwrap();
    assert!(out.output.starts_with("Created "), "{}", out.output);
    run(&reg, &mut ctx, "write", json!({"filePath": "new.xlsx", "content": "b,2\n"})).unwrap();
    run(&reg, &mut ctx, "spreadsheet", json!({"filePath": "new.xlsx", "sheets": [{"name": "S", "rows": [["c"]]}], "charts": []})).unwrap();
    let out = run(&reg, &mut ctx, "spreadsheet", json!({"filePath": "made.xlsx", "sheets": [{"name": "S", "rows": [["a"]]}], "charts": []})).unwrap();
    assert!(out.output.starts_with("Created "), "{}", out.output);
    run(&reg, &mut ctx, "spreadsheet", json!({"filePath": "made.xlsx", "sheets": [{"name": "S", "rows": [["b"]]}], "charts": []})).unwrap();
    run(&reg, &mut ctx, "write", json!({"filePath": "made.xlsx", "content": "c,3\n"})).unwrap();
    assert_eq!(dir_names(dir.path()), ["made.xlsx", "new.xlsx"]);
    // A fresh session (as after --continue) finds them existing workbooks.
    let mut fresh = ctx_in(dir.path());
    run(&reg, &mut fresh, "read", json!({"filePath": "new.xlsx"})).unwrap();
    let out = run(&reg, &mut fresh, "write", json!({"filePath": "new.xlsx", "content": "d,4\n"})).unwrap();
    assert!(out.output.contains(" was NOT changed. Your content was saved as a new file, ") && out.output.contains("new.edited.xlsx ("), "{}", out.output);
}

/// v056 (K3 A1): an approver that counts its questions and gives the
/// answer the test has set, for the interactive tests below.
fn counting_approver(
    ctx: &mut ToolCtx,
) -> (
    std::rc::Rc<std::cell::Cell<u64>>,
    std::rc::Rc<std::cell::Cell<temur::tools::ApprovalAnswer>>,
) {
    use temur::tools::{ApprovalAnswer, ApprovalRequest};
    let asked = std::rc::Rc::new(std::cell::Cell::new(0u64));
    let answer = std::rc::Rc::new(std::cell::Cell::new(ApprovalAnswer::AllowOnce));
    let (n, a) = (std::rc::Rc::clone(&asked), std::rc::Rc::clone(&answer));
    ctx.approver = Some(Box::new(move |_: &ApprovalRequest| {
        n.set(n.get().checked_add(1).expect("approval count overflowed u64"));
        a.get()
    }));
    (asked, answer)
}

/// v0.46.4 (the v047 guard removed): in an interactive session the first
/// write over an existing workbook is asked once and saves beside it. Same
/// for spreadsheet.
#[test]
fn interactive_first_write_over_a_workbook_is_asked_once_and_saves_beside_it() {
    asked_once_and_saved_beside("write", json!({"filePath": "plan.xlsx", "content": "a,1\n"}));
}

#[test]
fn interactive_first_spreadsheet_over_a_workbook_is_asked_once_and_saves_beside_it() {
    asked_once_and_saved_beside(
        "spreadsheet",
        json!({"filePath": "plan.xlsx", "sheets": [{"name": "S", "rows": [["a"]]}], "charts": []}),
    );
}

fn asked_once_and_saved_beside(tool: &str, input: serde_json::Value) {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("plan.xlsx");
    plan_xlsx(&p);
    let original = std::fs::read(&p).unwrap();
    let prev = dir.path().join("plan.edited.xlsx");
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let (asked, _answer) = counting_approver(&mut ctx);
    run(&reg, &mut ctx, "read", json!({"filePath": "plan.xlsx"})).unwrap();
    assert_eq!(asked.get(), 0, "{tool}");
    let out = run(&reg, &mut ctx, tool, input).unwrap();
    assert_eq!(asked.get(), 1, "{tool}: the first call is asked once");
    assert!(out.output.contains(" was NOT changed. Your content was saved as a new file, ") && out.output.contains("plan.edited.xlsx ("), "{tool}: {}", out.output);
    assert_eq!(std::fs::read(&p).unwrap(), original, "{tool}");
    assert!(prev.exists(), "{tool}");
}

/// A denied first write over a workbook writes nothing and says so; the
/// next call is asked once and saves beside it (v0.46.4, no guard).
#[test]
fn interactive_denied_write_over_a_workbook_then_approved() {
    use temur::tools::ApprovalAnswer;
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("plan.xlsx");
    plan_xlsx(&p);
    let original = std::fs::read(&p).unwrap();
    let prev = dir.path().join("plan.edited.xlsx");
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let (asked, answer) = counting_approver(&mut ctx);
    let input = json!({"filePath": "plan.xlsx", "content": "a,1\n"});
    run(&reg, &mut ctx, "read", json!({"filePath": "plan.xlsx"})).unwrap();
    assert_eq!(asked.get(), 0);
    answer.set(ApprovalAnswer::Deny);
    let err = run(&reg, &mut ctx, "write", input.clone()).unwrap_err().to_string();
    assert_eq!(err, temur::tools::approval_denied_text("write"));
    assert_eq!(asked.get(), 1);
    assert_eq!(std::fs::read(&p).unwrap(), original, "a denied call changes nothing");
    assert!(!prev.exists());
    answer.set(ApprovalAnswer::AllowOnce);
    let out = run(&reg, &mut ctx, "write", input).unwrap();
    assert_eq!(asked.get(), 2, "two questions in all");
    assert!(out.output.contains(" was NOT changed. Your content was saved as a new file, ") && out.output.contains("plan.edited.xlsx ("), "{}", out.output);
    assert_eq!(std::fs::read(&p).unwrap(), original);
    assert!(prev.exists());
}

/// v056 (K3 A1): a new workbook is asked once, by either tool.
#[test]
fn write_guard_interactive_new_workbook_is_asked_once() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let (asked, _answer) = counting_approver(&mut ctx);
    let out = run(&reg, &mut ctx, "write", json!({"filePath": "new.xlsx", "content": "a,1\n"})).unwrap();
    assert!(out.output.starts_with("Created "), "{}", out.output);
    assert_eq!(asked.get(), 1);
    let out = run(&reg, &mut ctx, "spreadsheet", json!({"filePath": "made.xlsx", "sheets": [{"name": "S", "rows": [["a"]]}], "charts": []})).unwrap();
    assert!(out.output.starts_with("Created "), "{}", out.output);
    assert_eq!(asked.get(), 2);
}

/// Dogfood fixes p2 (P1, 2026-12-08): read-first is decided before the
/// question. An unread existing workbook is refused by read-first with no
/// question (v0.45.8 asked first, then refused whatever the answer); after
/// a read the call is asked once and saves beside it (v0.46.4, no guard).
/// Same for spreadsheet.
#[test]
fn interactive_read_first_refuses_a_workbook_before_asking() {
    read_first_refused_then_asked_once("write", json!({"filePath": "plan.xlsx", "content": "a,1\n"}));
}

#[test]
fn interactive_spreadsheet_read_first_refuses_a_workbook_before_asking() {
    read_first_refused_then_asked_once(
        "spreadsheet",
        json!({"filePath": "plan.xlsx", "sheets": [{"name": "S", "rows": [["a"]]}], "charts": []}),
    );
}

fn read_first_refused_then_asked_once(tool: &str, input: serde_json::Value) {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("plan.xlsx");
    plan_xlsx(&p);
    let original = std::fs::read(&p).unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let (asked, _answer) = counting_approver(&mut ctx);
    let err = run(&reg, &mut ctx, tool, input.clone()).unwrap_err().to_string();
    assert_eq!(
        err,
        format!("{} exists but has not been read in this session. Read it first, or use edit for targeted changes.", p.display()),
        "{tool}"
    );
    assert_eq!(asked.get(), 0, "{tool}: no question for a call read-first refuses");
    assert_eq!(std::fs::read(&p).unwrap(), original, "{tool}");
    run(&reg, &mut ctx, "read", json!({"filePath": "plan.xlsx"})).unwrap();
    run(&reg, &mut ctx, tool, input).unwrap();
    assert_eq!(asked.get(), 1, "{tool}: one question in all");
    // overwrite-p1: the workbook stays as it is; the content is beside it.
    assert_eq!(std::fs::read(&p).unwrap(), original, "{tool}: left as it is");
    assert!(dir.path().join("plan.edited.xlsx").exists(), "{tool}: saved beside it");
}

/// Dogfood fixes p2 (P1): the same order for write on an unread existing
/// text file: refused by read-first with no question; after a read the
/// write is asked once and goes through.
#[test]
fn write_read_first_refuses_an_unread_text_file_before_asking() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("notes.txt");
    std::fs::write(&p, "old\n").unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let (asked, _answer) = counting_approver(&mut ctx);
    let input = json!({"filePath": "notes.txt", "content": "new\n"});
    let err = run(&reg, &mut ctx, "write", input.clone()).unwrap_err().to_string();
    assert!(err.contains("has not been read in this session"), "{err}");
    assert_eq!(asked.get(), 0, "no question for a call read-first refuses");
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "old\n");
    run(&reg, &mut ctx, "read", json!({"filePath": "notes.txt"})).unwrap();
    run(&reg, &mut ctx, "write", input).unwrap();
    assert_eq!(asked.get(), 1, "asked once");
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "new\n");
}

/// Dogfood fixes p2 (P1): only read-first moved. A failure before it
/// still comes after the question, as before: the T18 key guard (write
/// and spreadsheet), and arguments that do not parse.
#[test]
fn checks_before_read_first_still_fail_after_the_question() {
    let (dir, _key, _normal, mut ctx) = guarded_ctx();
    let reg = Registry::standard();
    let (asked, _answer) = counting_approver(&mut ctx);
    let err = run(&reg, &mut ctx, "write", json!({"filePath": "secrets/api.key", "content": "x\n"})).unwrap_err();
    assert_denied(err, "write over a key");
    assert_eq!(asked.get(), 1, "write: asked, then the key guard refuses");
    let xl = dir.path().join("secrets").join("k.xlsx");
    std::fs::write(&xl, "not a workbook").unwrap();
    let err = run(
        &reg,
        &mut ctx,
        "spreadsheet",
        json!({"filePath": "secrets/k.xlsx", "sheets": [{"name": "S", "rows": [["a"]]}]}),
    )
    .unwrap_err();
    assert_denied(err, "spreadsheet under the secrets dir");
    assert_eq!(asked.get(), 2, "spreadsheet: asked, then the key guard refuses");
    std::fs::write(dir.path().join("plain.txt"), "old\n").unwrap();
    let err = run(&reg, &mut ctx, "write", json!({"filePath": "plain.txt"})).unwrap_err().to_string();
    assert!(!err.contains("has not been read"), "{err}");
    assert_eq!(asked.get(), 3, "unparsable arguments: asked, then refused as before");
}

/// v056 (K3 A1): after "allow for this session" there is no question, and
/// the first write over a workbook saves beside it (v0.46.4, no guard).
#[test]
fn interactive_session_allow_then_a_write_over_a_workbook_saves_beside_it() {
    use temur::tools::ApprovalAnswer;
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("plan.xlsx");
    plan_xlsx(&p);
    let original = std::fs::read(&p).unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let (asked, answer) = counting_approver(&mut ctx);
    answer.set(ApprovalAnswer::AllowSession);
    run(&reg, &mut ctx, "write", json!({"filePath": "other.txt", "content": "x\n"})).unwrap();
    assert_eq!(asked.get(), 1);
    run(&reg, &mut ctx, "read", json!({"filePath": "plan.xlsx"})).unwrap();
    let input = json!({"filePath": "plan.xlsx", "content": "a,1\n"});
    let out = run(&reg, &mut ctx, "write", input).unwrap();
    assert!(out.output.contains("plan.edited.xlsx ("), "{}", out.output);
    assert_eq!(std::fs::read(&p).unwrap(), original);
    assert_eq!(asked.get(), 1, "no question after a session allow");
}

/// A .docx and a text file: a fresh session's write saves the .docx beside
/// and replaces the text file.
#[test]
fn write_guard_leaves_other_files_alone() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    run(&reg, &mut ctx, "write", json!({"filePath": "notes.docx", "content": "# One\n"})).unwrap();
    std::fs::write(dir.path().join("notes.txt"), "one\n").unwrap();
    let mut fresh = ctx_in(dir.path());
    for name in ["notes.docx", "notes.txt"] {
        run(&reg, &mut fresh, "read", json!({"filePath": name})).unwrap();
        run(&reg, &mut fresh, "write", json!({"filePath": name, "content": "# Two\n"})).unwrap();
    }
    assert_eq!(std::fs::read_to_string(dir.path().join("notes.txt")).unwrap(), "# Two\n");
    // The .docx is not guarded; this fresh session did not write it, so it
    // stays and the new one is saved beside it (overwrite-p1).
    assert!(dir.path().join("notes.edited.docx").exists());
}

/// v047: what the typed text becomes: a number only when read would print
/// it back as typed, text otherwise (inline), a boolean stays a boolean,
/// an empty value clears the cell, and replaceAll changes every match.
#[test]
fn xlsx_edit_cell_types() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("plan.xlsx");
    plan_xlsx(&p);
    let mut ctx = ctx_in(dir.path());
    xlsx_edit(&mut ctx, &p, "Rent,1200", "Rent,007").unwrap();
    xlsx_edit(&mut ctx, &p, "Reviewed,false", "Reviewed,true").unwrap();
    xlsx_edit(&mut ctx, &p, "Travel,900", "Travel,").unwrap();
    let sheet = entry_text(&p, "xl/worksheets/sheet1.xml");
    assert!(sheet.contains(r#"<c r="B2" s="2" t="inlineStr"><is><t xml:space="preserve">007</t></is></c>"#), "{sheet}");
    assert!(sheet.contains(r#"<c r="B4" s="2"/>"#) || sheet.contains(r#"<c r="B4" s="2"></c>"#), "{sheet}");
    let notes = entry_text(&p, "xl/worksheets/sheet2.xml");
    assert!(notes.contains(r#"<c r="B2" t="b"><v>1</v></c>"#), "{notes}");
    let body = read_body(&mut ctx, &p);
    assert!(body.contains("Rent,007\n") && body.contains("Reviewed,true\n") && body.contains("Travel\n"), "{body}");
    // replaceAll: two rows end in 6000; both change.
    xlsx_edit(&mut ctx, &p, "Rent,007", "Rent,6000").unwrap();
    let reg = Registry::standard();
    let out = run(&reg, &mut ctx, "edit", json!({"filePath": p.to_str().unwrap(), "oldString": ",6000\n", "newString": ",6100\n", "replaceAll": true})).unwrap();
    assert!(out.output.contains("2 cell(s) changed (Plan!B2, Plan!B5)"), "{}", out.output);
}

/// v047: a symlinked path is edited through the link, as a text edit's
/// std::fs::write does (the link stays a link); a file with two hard links
/// is written through so both names see the change; the mode is kept.
#[cfg(unix)]
#[test]
fn xlsx_edit_through_links_keeps_links_and_mode() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("plan.xlsx");
    plan_xlsx(&p);
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o640)).unwrap();
    let link = dir.path().join("link.xlsx");
    std::os::unix::fs::symlink(&p, &link).unwrap();
    let mut ctx = ctx_in(dir.path());
    xlsx_edit(&mut ctx, &link, "Marketing,3800", "Marketing,4200").unwrap();
    assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
    assert!(read_body(&mut ctx, &p).contains("Marketing,4200\n"));
    assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o640);
    let hard = dir.path().join("hard.xlsx");
    std::fs::hard_link(&p, &hard).unwrap();
    xlsx_edit(&mut ctx, &p, "Staff,6000", "Staff,6100").unwrap();
    assert!(read_body(&mut ctx, &hard).contains("Staff,6100\n"));
    assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o640);
    let leftovers: Vec<_> = std::fs::read_dir(dir.path()).unwrap().filter_map(|e| e.ok()).map(|e| e.file_name()).filter(|n| n.to_string_lossy().contains("temur-edit")).collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
}

// ------------------------------------------------- v048: xlsx edit follow-ups

/// A one-sheet workbook named Sheet1 whose `<sheetData>` is `rows` (inline
/// strings and numbers only; no styles or shared strings).
fn one_sheet_xlsx(path: &std::path::Path, rows: &str) {
    let sheet = format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>{rows}</sheetData></worksheet>"#);
    let entries: [(&str, &str); 5] = [
        ("[Content_Types].xml", r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/></Types>"#),
        ("_rels/.rels", r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#),
        ("xl/workbook.xml", r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Sheet1" sheetId="1" r:id="rId1"/></sheets></workbook>"#),
        ("xl/_rels/workbook.xml.rels", r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#),
        ("xl/worksheets/sheet1.xml", &sheet),
    ];
    let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    for (name, xml) in entries {
        zip.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
        std::io::Write::write_all(&mut zip, xml.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
}

fn inline(r: &str, t: &str) -> String {
    format!(r#"<c r="{r}" t="inlineStr"><is><t>{t}</t></is></c>"#)
}

/// v048: a boolean cell given anything but true or false becomes text,
/// never a number.
#[test]
fn xlsx_edit_a_boolean_cell_takes_only_true_or_false() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("plan.xlsx");
    plan_xlsx(&p);
    let before = sheet_cells(&entry_text(&p, "xl/worksheets/sheet2.xml"));
    let mut ctx = ctx_in(dir.path());
    let out = xlsx_edit(&mut ctx, &p, "Reviewed,false", "Reviewed,1").unwrap();
    assert!(out.output.contains("1 cell(s) changed (Notes!B2)"), "{}", out.output);
    let after = sheet_cells(&entry_text(&p, "xl/worksheets/sheet2.xml"));
    assert_eq!(before.len(), after.len());
    let b2 = after.iter().find(|c| c.starts_with(r#"<c r="B2""#)).unwrap();
    assert_eq!(b2, r#"<c r="B2" t="inlineStr"><is><t xml:space="preserve">1</t></is>"#);
    assert!(read_body(&mut ctx, &p).contains("Reviewed,1\n"));
}

/// v048: a sheet whose first cell is C4 (row and column offsets both
/// non-zero) maps the text back to the right cells, and its view is
/// read's text.
#[test]
fn xlsx_edit_a_sheet_that_starts_at_c4() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("offset.xlsx");
    let rows = format!(
        r#"<row r="4">{}{}</row><row r="5">{}<c r="D5"><v>1200</v></c></row><row r="7">{}<c r="E7"><v>9</v></c></row>"#,
        inline("C4", "Item"),
        inline("D4", "Cost"),
        inline("C5", "Rent"),
        inline("C7", "Staff")
    );
    one_sheet_xlsx(&p, &rows);
    let mut ctx = ctx_in(dir.path());
    let body = read_body(&mut ctx, &p);
    assert_eq!(body.trim_end_matches('\n'), "== Sheet: Sheet1 ==\nItem,Cost\nRent,1200\n\nStaff,,9");
    let before = sheet_cells(&entry_text(&p, "xl/worksheets/sheet1.xml"));
    // The whole read body as oldString matches exactly once (view == read).
    let whole = body.trim_end_matches('\n');
    let out = xlsx_edit(&mut ctx, &p, whole, &whole.replace("Rent,1200", "Rent,1300")).unwrap();
    assert!(out.output.contains("1 cell(s) changed (Sheet1!D5)"), "{}", out.output);
    let out = xlsx_edit(&mut ctx, &p, "Staff,,9", "Staff,,10").unwrap();
    assert!(out.output.contains("1 cell(s) changed (Sheet1!E7)"), "{}", out.output);
    let after = sheet_cells(&entry_text(&p, "xl/worksheets/sheet1.xml"));
    assert_eq!(before.len(), after.len());
    for (b, a) in before.iter().zip(&after) {
        if b.starts_with(r#"<c r="D5""#) {
            assert_eq!(a, r#"<c r="D5"><v>1300</v>"#);
        } else if b.starts_with(r#"<c r="E7""#) {
            assert_eq!(a, r#"<c r="E7"><v>10</v>"#);
        } else {
            assert_eq!(a, b);
        }
    }
}

/// v048: a workbook whose view would need more than the 64 MiB memory
/// estimate is refused before it is laid out (300 rows of A and XFD: 300 x
/// 16,384 empty slots x 16 bytes = 75 MiB counted, a few KB of XML), and
/// nothing is written. read still shows it.
#[test]
fn xlsx_edit_refuses_a_workbook_over_the_memory_limit() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("wide.xlsx");
    let rows: String = (1..=300u32).map(|r| format!(r#"<row r="{r}"><c r="A{r}"><v>1</v></c><c r="XFD{r}"><v>2</v></c></row>"#)).collect();
    one_sheet_xlsx(&p, &rows);
    let original = std::fs::read(&p).unwrap();
    let mut ctx = ctx_in(dir.path());
    let err = xlsx_edit(&mut ctx, &p, "1,", "3,").unwrap_err().to_string();
    assert_eq!(
        err,
        format!("{}: temur cannot edit this workbook in place (it is over the 64 MiB memory limit for an in-place edit); read shows its text; write builds a whole new workbook from your content and saves it beside this one, unless temur wrote this one in this session.", p.display())
    );
    assert_eq!(std::fs::read(&p).unwrap(), original);
    let reg = Registry::standard();
    assert!(run(&reg, &mut ctx, "read", json!({"filePath": p.to_str().unwrap(), "limit": 2})).is_ok());
}

/// v048: a temporary file of the name an edit would use is skipped and
/// left as it was; when all 16 names are taken the edit is refused, writes
/// nothing and removes none of them.
#[test]
fn xlsx_edit_never_removes_a_temp_file_it_did_not_create() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("plan.xlsx");
    plan_xlsx(&p);
    let pid = std::process::id();
    let name = |n: u32| dir.path().join(format!(".plan.xlsx.temur-edit-{pid}-{n}.tmp"));
    std::fs::write(name(0), b"not ours").unwrap();
    let mut ctx = ctx_in(dir.path());
    xlsx_edit(&mut ctx, &p, "Marketing,3800", "Marketing,4200").unwrap();
    assert!(read_body(&mut ctx, &p).contains("Marketing,4200\n"));
    assert_eq!(std::fs::read(name(0)).unwrap(), b"not ours");
    assert!(!name(1).exists());
    for n in 1..16 {
        std::fs::write(name(n), b"not ours").unwrap();
    }
    let original = std::fs::read(&p).unwrap();
    let err = xlsx_edit(&mut ctx, &p, "Marketing,4200", "Marketing,4300").unwrap_err().to_string();
    assert_eq!(
        err,
        format!("{}: temur cannot edit this workbook in place (could not create a temporary file beside it: .plan.xlsx.temur-edit-{pid}-15.tmp already exists); read shows its text; write builds a whole new workbook from your content and saves it beside this one, unless temur wrote this one in this session.", p.display())
    );
    assert_eq!(std::fs::read(&p).unwrap(), original);
    for n in 0..16 {
        assert_eq!(std::fs::read(name(n)).unwrap(), b"not ours", "{n}");
    }
}

// ------------------------------------------- v050: safe writes and size bounds

#[cfg(unix)]
fn is_root() -> bool {
    // SAFETY: geteuid has no preconditions.
    unsafe { libc::geteuid() == 0 }
}

#[cfg(unix)]
fn inode(p: &std::path::Path) -> u64 {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(p).unwrap().ino()
}

fn edit_json(p: &std::path::Path, old: &str, new: &str) -> serde_json::Value {
    json!({"filePath": p.to_str().unwrap(), "oldString": old, "newString": new})
}

fn no_temps(dir: &std::path::Path) {
    let left: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.contains(".temur-"))
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

/// Row A: a text edit and a write over a file with two hard links keep the
/// inode, so both names show the change.
#[cfg(unix)]
#[test]
fn text_edit_and_write_go_through_hard_links() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.txt");
    let b = dir.path().join("b.txt");
    std::fs::write(&a, "one\ntwo\n").unwrap();
    std::fs::hard_link(&a, &b).unwrap();
    let ino = inode(&a);
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    run(&reg, &mut ctx, "edit", edit_json(&a, "two", "TWO")).unwrap();
    assert_eq!(std::fs::read_to_string(&b).unwrap(), "one\nTWO\n");
    assert_eq!(inode(&a), ino);
    run(&reg, &mut ctx, "write", json!({"filePath": a.to_str().unwrap(), "content": "three\n"})).unwrap();
    assert_eq!(std::fs::read_to_string(&b).unwrap(), "three\n");
    assert_eq!(inode(&a), ino);
    no_temps(dir.path());
}

/// Row H: a read-only file in a writable directory is refused by text edit,
/// write and xlsx edit, and keeps its bytes. (v0.45.1's xlsx edit renamed
/// over it.) Root writes any file, so the test does not apply there.
#[cfg(unix)]
#[test]
fn a_read_only_file_is_refused_and_unchanged() {
    use std::os::unix::fs::PermissionsExt;
    if is_root() {
        eprintln!("v050 read-only test: SKIPPED (running as root)");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("ro.txt");
    std::fs::write(&f, "keep me\n").unwrap();
    std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o444)).unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let err = run(&reg, &mut ctx, "edit", edit_json(&f, "keep", "lose")).unwrap_err().to_string();
    assert_eq!(err, format!("{}: writing the edited file failed (Permission denied (os error 13)); the file is unchanged.", f.display()));
    run(&reg, &mut ctx, "read", json!({"filePath": f.to_str().unwrap()})).unwrap();
    let err = run(&reg, &mut ctx, "write", json!({"filePath": f.to_str().unwrap(), "content": "x"})).unwrap_err().to_string();
    assert_eq!(err, format!("{}: writing the new content failed (Permission denied (os error 13)); the file is unchanged.", f.display()));
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "keep me\n");
    let p = dir.path().join("plan.xlsx");
    plan_xlsx(&p);
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o444)).unwrap();
    let before = std::fs::read(&p).unwrap();
    assert!(xlsx_edit(&mut ctx, &p, "Marketing,3800", "Marketing,4200").is_err());
    assert_eq!(std::fs::read(&p).unwrap(), before);
    no_temps(dir.path());
}

/// Row D (item 3b): a writable file in a directory that takes no new files
/// is edited and written through a temporary in the system temp dir; the
/// xlsx edit, refused there in v0.45.1, works too.
#[cfg(unix)]
#[test]
fn a_writable_file_in_an_unwritable_directory_is_written() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let sub = dir.path().join("locked");
    std::fs::create_dir(&sub).unwrap();
    let f = sub.join("f.txt");
    std::fs::write(&f, "alpha\n").unwrap();
    let p = sub.join("plan.xlsx");
    plan_xlsx(&p);
    std::fs::set_permissions(&sub, std::fs::Permissions::from_mode(0o555)).unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let r1 = run(&reg, &mut ctx, "edit", edit_json(&f, "alpha", "beta"));
    let r2 = run(&reg, &mut ctx, "write", json!({"filePath": f.to_str().unwrap(), "content": "gamma\n"}));
    let r3 = xlsx_edit(&mut ctx, &p, "Marketing,3800", "Marketing,4200");
    let text = std::fs::read_to_string(&f).unwrap();
    let body = read_body(&mut ctx, &p);
    std::fs::set_permissions(&sub, std::fs::Permissions::from_mode(0o755)).unwrap();
    r1.unwrap();
    r2.unwrap();
    r3.unwrap();
    assert_eq!(text, "gamma\n");
    assert!(body.contains("Marketing,4200\n"), "{body}");
    no_temps(&sub);
}

/// Row C (item 3a): a user xattr survives a text edit and an xlsx edit (the
/// inode is kept). A filesystem without user xattrs skips, and says so.
#[cfg(target_os = "linux")]
#[test]
fn xattrs_survive_text_and_xlsx_edits() {
    use std::os::unix::ffi::OsStrExt;
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("x.txt");
    std::fs::write(&f, "alpha\n").unwrap();
    let p = dir.path().join("plan.xlsx");
    plan_xlsx(&p);
    let set = |path: &std::path::Path| -> bool {
        let c = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
        // SAFETY: valid C strings and a 1-byte value.
        unsafe { libc::setxattr(c.as_ptr(), c"user.temur".as_ptr(), b"1".as_ptr().cast(), 1, 0) == 0 }
    };
    let has = |path: &std::path::Path| -> bool {
        let c = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
        let mut v = [0u8; 4];
        // SAFETY: `v` holds 4 writable bytes.
        unsafe { libc::getxattr(c.as_ptr(), c"user.temur".as_ptr(), v.as_mut_ptr().cast(), 4) == 1 }
    };
    if !set(&f) || !set(&p) {
        println!("v050 xattr test: SKIPPED (setxattr user.temur failed: {})", std::io::Error::last_os_error());
        return;
    }
    println!("v050 xattr test: RAN");
    let (fi, pi) = (inode(&f), inode(&p));
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    run(&reg, &mut ctx, "edit", edit_json(&f, "alpha", "beta")).unwrap();
    xlsx_edit(&mut ctx, &p, "Marketing,3800", "Marketing,4200").unwrap();
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "beta\n");
    assert!(has(&f) && has(&p));
    assert_eq!((inode(&f), inode(&p)), (fi, pi));
    no_temps(dir.path());
}

/// Row E: a text edit and a write through a symlink change its target and
/// leave the link a link. Row E2: a write over a dangling link is refused,
/// for text and for a document, and creates nothing.
#[cfg(unix)]
#[test]
fn symlinks_are_followed_and_dangling_ones_refused() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("t.txt");
    std::fs::write(&target, "alpha\n").unwrap();
    let link = dir.path().join("l.txt");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    run(&reg, &mut ctx, "edit", edit_json(&link, "alpha", "beta")).unwrap();
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "beta\n");
    run(&reg, &mut ctx, "write", json!({"filePath": link.to_str().unwrap(), "content": "gamma\n"})).unwrap();
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "gamma\n");
    assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
    no_temps(dir.path());
    for name in ["gone.txt", "gone.docx"] {
        let missing = dir.path().join(format!("missing-{name}"));
        let dangling = dir.path().join(name);
        std::os::unix::fs::symlink(&missing, &dangling).unwrap();
        let err = run(&reg, &mut ctx, "write", json!({"filePath": dangling.to_str().unwrap(), "content": "# x\n"}))
            .unwrap_err()
            .to_string();
        assert_eq!(
            err,
            format!(
                "{} is a symbolic link to {}, which does not exist; write does not create files through a dangling link. Write to the target path itself if that is the file you mean.",
                dangling.display(),
                missing.display()
            )
        );
        assert!(!missing.exists());
    }
}

/// Row F: a new file gets the mode std::fs::write gives (0666 less the
/// umask), and no temporary is used.
#[cfg(unix)]
#[test]
fn a_new_file_gets_the_default_mode() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let plain = dir.path().join("plain.txt");
    std::fs::write(&plain, "x").unwrap();
    let f = dir.path().join("new.txt");
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let out = run(&reg, &mut ctx, "write", json!({"filePath": f.to_str().unwrap(), "content": "hello\n"})).unwrap();
    assert!(out.output.starts_with("Created "), "{}", out.output);
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "hello\n");
    let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&f), mode(&plain));
    no_temps(dir.path());
}

/// Item 2: edit refuses a text file over 4 MiB before reading it, and an
/// edit whose result would be over 4 MiB before building it.
#[test]
fn edit_refuses_files_and_results_over_its_bound() {
    let dir = tempfile::tempdir().unwrap();
    let big = dir.path().join("big.txt");
    let f = std::fs::File::create(&big).unwrap();
    f.set_len(4 * 1024 * 1024 + 1).unwrap(); // sparse
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let err = run(&reg, &mut ctx, "edit", edit_json(&big, "a", "b")).unwrap_err().to_string();
    assert_eq!(
        err,
        format!("{} is 4194305 bytes, over the 4 MiB limit for files edit changes; nothing was changed. Change it with bash, or ask the user.", big.display())
    );
    let grow = dir.path().join("grow.txt");
    std::fs::write(&grow, "x".repeat(1024 * 1024)).unwrap();
    let mut input = edit_json(&grow, "x", "yyyyy");
    input["replaceAll"] = json!(true);
    let err = run(&reg, &mut ctx, "edit", input).unwrap_err().to_string();
    assert_eq!(
        err,
        format!("{}: the edited file would be 5242880 bytes, over the 4 MiB limit for files edit changes; nothing was changed.", grow.display())
    );
    assert_eq!(std::fs::metadata(&grow).unwrap().len(), 1024 * 1024);
}

/// Item 2: grep skips a text file over 32 MiB unread and says so; the
/// files under the bound are still searched.
#[test]
fn grep_skips_files_over_its_bound_with_a_count_line() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("small.txt"), "needle\n").unwrap();
    let big = std::fs::File::create(dir.path().join("big1.txt")).unwrap();
    big.set_len(32 * 1024 * 1024 + 1).unwrap(); // sparse
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let out = run(&reg, &mut ctx, "grep", json!({"pattern": "needle"})).unwrap().output;
    assert!(out.contains("small.txt:1: needle"), "{out}");
    assert!(out.ends_with("\n1 file over the 32 MiB grep limit was skipped; search it with bash."), "{out}");
    let big = std::fs::File::create(dir.path().join("big2.txt")).unwrap();
    big.set_len(32 * 1024 * 1024 + 1).unwrap();
    let out = run(&reg, &mut ctx, "grep", json!({"pattern": "absent"})).unwrap().output;
    assert_eq!(out, "No matches found\n2 files over the 32 MiB grep limit were skipped; search them with bash.");
}

/// A5: an .xls over 8 MiB is refused by size before calamine opens it.
#[test]
fn read_refuses_an_xls_over_its_bound() {
    let dir = tempfile::tempdir().unwrap();
    let x = dir.path().join("old.xls");
    let f = std::fs::File::create(&x).unwrap();
    f.set_len(8 * 1024 * 1024 + 1).unwrap(); // sparse
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let err = run(&reg, &mut ctx, "read", json!({"filePath": x.to_str().unwrap()})).unwrap_err().to_string();
    assert!(
        err.contains("This .xls file is 8388609 bytes, over the 8 MiB limit for .xls workbooks temur reads; ask the user to save it as .xlsx, or extract the part you need with bash."),
        "{err}"
    );
}

/// Row E2 follow-up: a symlink loop is refused with its reason, not
/// reported as a file created by something else.
#[cfg(unix)]
#[test]
fn a_symlink_loop_is_refused_with_its_reason() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.txt");
    let b = dir.path().join("b.txt");
    std::os::unix::fs::symlink(&b, &a).unwrap();
    std::os::unix::fs::symlink(&a, &b).unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let err = run(&reg, &mut ctx, "write", json!({"filePath": a.to_str().unwrap(), "content": "x"})).unwrap_err().to_string();
    assert!(err.starts_with(&format!("{} is a symbolic link write cannot follow (", a.display())), "{err}");
    assert!(err.ends_with("); nothing was written."), "{err}");
}

/// A skills directory holding one skill named `demo`.
fn one_skill_dir() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let skill_dir = dir.path().join("demo");
    std::fs::create_dir_all(&skill_dir).unwrap();
    std::fs::write(skill_dir.join("SKILL.md"), "---\nname: demo\ndescription: d\n---\n# Demo\n")
        .unwrap();
    dir
}

/// The registry a session over `skill_dir` gets, built as startup builds
/// it: from the enumeration that also feeds the system prompt's skills list.
fn session_registry(skill_dir: &std::path::Path) -> Registry {
    let dirs = vec![skill_dir.to_path_buf()];
    let installed = temur::skills::enumerate(&dirs);
    Registry::for_session(dirs, &installed)
}

/// D22: with no skill installed the `skill` tool is not registered. Its
/// description points at an `<available_skills>` list the system prompt
/// leaves out in that case, and a weak model then guesses names.
#[test]
fn no_skill_installed_means_no_skill_tool() {
    let empty = tempfile::tempdir().unwrap();
    for dirs in [vec![], vec![empty.path().to_path_buf()], vec![std::path::PathBuf::from("/nonexistent")]] {
        let installed = temur::skills::enumerate(&dirs);
        assert!(installed.is_empty());
        for profile in [PromptProfile::Full, PromptProfile::Compact] {
            let defs = Registry::for_session(dirs.clone(), &installed)
                .with_profile(profile)
                .definitions();
            assert!(!defs.iter().any(|d| d.name == "skill"), "{dirs:?}");
            let standard: Vec<String> = Registry::standard()
                .with_profile(profile)
                .definitions()
                .into_iter()
                .map(|d| d.name)
                .collect();
            let got: Vec<String> = defs.into_iter().map(|d| d.name).collect();
            assert_eq!(got, standard, "exactly the standard set, in order");
        }
    }
}

/// D22: with at least one skill installed the `skill` tool is registered,
/// and LAST, so the standard tools keep their prompt-cache prefix.
#[test]
fn one_skill_installed_means_the_skill_tool_rides_last() {
    let skills = one_skill_dir();
    for profile in [PromptProfile::Full, PromptProfile::Compact] {
        let defs = session_registry(skills.path()).with_profile(profile).definitions();
        assert_eq!(defs.last().map(|d| d.name.as_str()), Some("skill"));
        assert_eq!(defs.iter().filter(|d| d.name == "skill").count(), 1);
        let standard: Vec<String> = Registry::standard()
            .with_profile(profile)
            .definitions()
            .into_iter()
            .map(|d| d.name)
            .collect();
        let head: Vec<String> = defs[..defs.len() - 1].iter().map(|d| d.name.clone()).collect();
        assert_eq!(head, standard, "the standard set first, unchanged");
    }
}

/// nudge-copy-p1 (v): both tools that save beside a document record the
/// pair on the context, once per distinct pair, and clearing forgets them.
#[test]
fn a_saved_beside_write_is_recorded_on_the_context() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let doc = dir.path().join("notes.docx");
    let book = dir.path().join("plot.xlsx");
    let sheet = |label: &str| {
        json!({"filePath": book.to_str().unwrap(), "sheets": [{"name": "Data", "rows": [["label", label]]}], "charts": []})
    };
    run(&reg, &mut ctx, "write", json!({"filePath": doc.to_str().unwrap(), "content": "One\n"})).unwrap();
    run(&reg, &mut ctx, "spreadsheet", sheet("one")).unwrap();
    // temur's own documents are replaced, not saved beside: nothing recorded.
    assert!(ctx.saved_beside().is_empty());

    let mut fresh = ctx_in(dir.path());
    run(&reg, &mut fresh, "read", json!({"filePath": book.to_str().unwrap()})).unwrap();
    run(&reg, &mut fresh, "spreadsheet", sheet("two")).unwrap();
    run(&reg, &mut fresh, "read", json!({"filePath": doc.to_str().unwrap()})).unwrap();
    run(&reg, &mut fresh, "write", json!({"filePath": doc.to_str().unwrap(), "content": "Two\n"})).unwrap();
    run(&reg, &mut fresh, "write", json!({"filePath": doc.to_str().unwrap(), "content": "Three\n"})).unwrap();
    assert_eq!(
        fresh.saved_beside(),
        [
            (book.clone(), dir.path().join("plot.edited.xlsx")),
            (doc.clone(), dir.path().join("notes.edited.docx")),
        ]
    );
    fresh.clear_saved_beside();
    assert!(fresh.saved_beside().is_empty());
}

// --- orig-shell-p1: bash reports a change to an original saved beside ----

/// A .docx whose parts are STORED, as the task 16 and 17 eval fixtures were
/// before orig-shell-p1, so a byte-level sed can reach the text.
fn stored_docx(path: &std::path::Path, text: &str) {
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Stored);
    let mut z = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    let parts = [
        ("[Content_Types].xml", "<?xml version=\"1.0\"?><Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"/>".to_string()),
        ("_rels/.rels", "<?xml version=\"1.0\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"/>".to_string()),
        ("word/document.xml", format!(
            "<?xml version=\"1.0\"?><w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:body><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:body></w:document>"
        )),
        ("word/styles.xml", "<?xml version=\"1.0\"?><w:styles xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"/>".to_string()),
    ];
    for (name, body) in parts {
        z.start_file(name, opts).unwrap();
        std::io::Write::write_all(&mut z, body.as_bytes()).unwrap();
    }
    z.finish().unwrap();
}

/// read, then write over an original temur did not make: the write saves
/// beside it. Returns (original, new) as the context recorded them.
fn saved_beside_pair(reg: &Registry, ctx: &mut ToolCtx, dir: &std::path::Path) -> (std::path::PathBuf, std::path::PathBuf) {
    let doc = dir.join("policy.docx");
    stored_docx(&doc, "The front desk opens on Tuesday at 08:00.");
    let fp = doc.to_str().unwrap();
    run(reg, ctx, "read", json!({"filePath": fp})).unwrap();
    run(reg, ctx, "write", json!({"filePath": fp, "content": "The front desk opens on Thursday at 08:00.\n"})).unwrap();
    let pair = ctx.saved_beside().last().cloned().expect("the write saved beside");
    assert_eq!(pair.1, dir.join("policy.edited.docx"));
    pair
}

fn changed_note(pair: &(std::path::PathBuf, std::path::PathBuf)) -> String {
    format!(
        "Note: {} changed while this command ran. temur had left it as it was and saved your edit as {}.",
        pair.0.display(),
        pair.1.display()
    )
}

fn bash(reg: &Registry, ctx: &mut ToolCtx, dir: &std::path::Path, command: &str) -> String {
    run(reg, ctx, "bash", json!({"command": command, "workdir": dir.to_str().unwrap()})).unwrap().output
}

/// p0's change: a sed that lengthens the stored text by a byte. The note
/// names both paths, and the archive no longer reads, as temur's own read
/// then fails too.
#[test]
fn bash_changing_the_original_names_both_paths() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let pair = saved_beside_pair(&reg, &mut ctx, dir.path());
    let out = bash(&reg, &mut ctx, dir.path(), "sed -i 's/Tuesday/Thursday/' policy.docx");
    assert_eq!(
        out,
        format!(
            "(no output)\n\n{} It no longer opens as a .docx file: a part of it cannot be read.",
            changed_note(&pair)
        )
    );
}

/// A same-length change keeps every offset, so the part's CRC is what fails.
#[test]
fn bash_same_length_change_fails_the_checksum() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let pair = saved_beside_pair(&reg, &mut ctx, dir.path());
    let out = bash(&reg, &mut ctx, dir.path(), "sed -i 's/Tuesday/Fridayy/' policy.docx");
    assert_eq!(
        out,
        format!(
            "(no output)\n\n{} It no longer opens as a .docx file: a part of it fails its checksum.",
            changed_note(&pair)
        )
    );
}

#[test]
fn bash_deleting_the_original_says_it_no_longer_exists() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let pair = saved_beside_pair(&reg, &mut ctx, dir.path());
    let out = bash(&reg, &mut ctx, dir.path(), "rm policy.docx");
    assert_eq!(
        out,
        format!(
            "(no output)\n\nNote: {} no longer exists after this command. temur had left it as it was and saved your edit as {}.",
            pair.0.display(),
            pair.1.display()
        )
    );
}

/// The copy renamed over the original: different bytes, a document that
/// opens (temur wrote it), so the plain changed note and no clause.
#[test]
fn bash_renaming_the_copy_over_the_original_is_a_change() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let pair = saved_beside_pair(&reg, &mut ctx, dir.path());
    let out = bash(&reg, &mut ctx, dir.path(), "mv policy.edited.docx policy.docx");
    assert_eq!(out, format!("(no output)\n\n{}", changed_note(&pair)));
}

#[test]
fn bash_reading_the_original_gives_no_note() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let pair = saved_beside_pair(&reg, &mut ctx, dir.path());
    let out = bash(&reg, &mut ctx, dir.path(), "cat policy.docx > /dev/null; od -c policy.docx | head -n 1 > /dev/null; echo read");
    assert_eq!(out, "read\n");
    // Armed: the check is live, and a real change right after is reported.
    let out = bash(&reg, &mut ctx, dir.path(), "mv policy.edited.docx policy.docx");
    assert_eq!(out, format!("(no output)\n\n{}", changed_note(&pair)));
}

/// touch moves only the modification time: same bytes, so no note, and the
/// stamp takes the new time, so a later real change is still reported once.
#[test]
fn bash_touch_alone_gives_no_note() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let pair = saved_beside_pair(&reg, &mut ctx, dir.path());
    let out = bash(&reg, &mut ctx, dir.path(), "touch -d '2001-01-01 00:00:00' policy.docx && echo touched");
    assert_eq!(out, "touched\n");
    let out = bash(&reg, &mut ctx, dir.path(), "mv policy.edited.docx policy.docx");
    assert_eq!(out, format!("(no output)\n\n{}", changed_note(&pair)));
}

#[test]
fn bash_reports_a_change_once() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let pair = saved_beside_pair(&reg, &mut ctx, dir.path());
    let out = bash(&reg, &mut ctx, dir.path(), "mv policy.edited.docx policy.docx");
    assert_eq!(out, format!("(no output)\n\n{}", changed_note(&pair)));
    assert_eq!(bash(&reg, &mut ctx, dir.path(), "echo again"), "again\n");
}

/// Q2: a change made outside bash between two calls (simulated with
/// std::fs, not bash) is taken as the new state before the next command
/// runs, so that command's result has no note.
#[test]
fn an_outside_change_between_bash_calls_gives_no_note() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let pair = saved_beside_pair(&reg, &mut ctx, dir.path());
    assert_eq!(bash(&reg, &mut ctx, dir.path(), "echo one"), "one\n");
    std::fs::write(&pair.0, b"saved from Word, and a different length entirely").unwrap();
    assert_eq!(bash(&reg, &mut ctx, dir.path(), "echo two"), "two\n");
    // Armed: a change this command makes after the outside one is reported.
    let out = bash(&reg, &mut ctx, dir.path(), "mv policy.edited.docx policy.docx");
    assert_eq!(out, format!("(no output)\n\n{}", changed_note(&pair)));
}

/// The fingerprints are session-long: a change in a later turn (the
/// per-turn pair list cleared, as the session does at each turn start) is
/// still reported.
#[test]
fn a_change_in_a_later_turn_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let pair = saved_beside_pair(&reg, &mut ctx, dir.path());
    ctx.clear_saved_beside();
    assert!(ctx.saved_beside().is_empty());
    let out = bash(&reg, &mut ctx, dir.path(), "mv policy.edited.docx policy.docx");
    assert_eq!(out, format!("(no output)\n\n{}", changed_note(&pair)));
}

/// The note goes last, so the registry's head-and-tail cut keeps it even at
/// the smallest cap (4,000 chars, 2,000 kept from the end).
#[test]
fn the_note_survives_the_output_cap() {
    let dir = tempfile::tempdir().unwrap();
    let mut reg = Registry::standard();
    reg.set_context_window(Some(1)); // clamps to the 4,000-char floor
    let mut ctx = ctx_in(dir.path());
    let pair = saved_beside_pair(&reg, &mut ctx, dir.path());
    let out = bash(&reg, &mut ctx, dir.path(), "head -c 100000 /dev/zero | tr '\\0' x; mv policy.edited.docx policy.docx");
    assert!(out.contains("(output truncated"), "the cut happened: {}", &out[..200.min(out.len())]);
    assert!(out.ends_with(&format!("\n\n{}", changed_note(&pair))), "note kept at the end: {out:?}");
}

/// The timeout path (an Ok result) carries the note after its marker.
#[test]
fn the_note_is_added_on_a_timeout() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let pair = saved_beside_pair(&reg, &mut ctx, dir.path());
    let out = run(&reg, &mut ctx, "bash", json!({
        "command": "mv policy.edited.docx policy.docx; sleep 5",
        "workdir": dir.path().to_str().unwrap(),
        "timeout": 500
    })).unwrap().output;
    assert_eq!(out, format!("(command timed out after 500 ms)\n\n{}", changed_note(&pair)));
}

/// The interrupt path (an error result) carries the note too.
#[test]
fn the_note_is_added_on_an_interrupt() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let pair = saved_beside_pair(&reg, &mut ctx, dir.path());
    let token = ctx.cancel.clone();
    let setter = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(500));
        token.set();
    });
    let err = run(&reg, &mut ctx, "bash", json!({
        "command": "mv policy.edited.docx policy.docx; sleep 30",
        "workdir": dir.path().to_str().unwrap()
    })).unwrap_err();
    setter.join().unwrap();
    match err {
        ToolError::Failed(text) => assert_eq!(text, format!("(interrupted by user)\n\n{}", changed_note(&pair))),
        other => panic!("expected Failed, got {other:?}"),
    }
}

#[test]
fn an_original_that_is_no_longer_a_zip_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let pair = saved_beside_pair(&reg, &mut ctx, dir.path());
    let out = bash(&reg, &mut ctx, dir.path(), "printf 'plain text now' > policy.docx");
    // T60's misnamed-document nudge fires on this command as well, before
    // the note; the note is last.
    assert!(out.starts_with(&format!("{} is not a Word document", pair.0.display())), "{out:?}");
    assert!(
        out.ends_with(&format!("\n\n{} It no longer opens as a .docx file: it is not a zip archive.", changed_note(&pair))),
        "{out:?}"
    );
}

#[test]
fn an_original_without_its_main_part_names_the_part() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let pair = saved_beside_pair(&reg, &mut ctx, dir.path());
    let other = dir.path().join("other.zip");
    let mut z = zip::ZipWriter::new(std::fs::File::create(&other).unwrap());
    z.start_file("readme.txt", zip::write::SimpleFileOptions::default()).unwrap();
    std::io::Write::write_all(&mut z, b"not a document").unwrap();
    z.finish().unwrap();
    let out = bash(&reg, &mut ctx, dir.path(), "cp other.zip policy.docx");
    assert_eq!(
        out,
        format!("(no output)\n\n{} It no longer opens as a .docx file: it has no word/document.xml part.", changed_note(&pair))
    );
}

/// No save-beside pair in the session: bash results are exactly what they
/// were before this check existed (the STOP rule's case). The expected
/// strings are 0e78b8f's output for the same commands.
#[test]
fn bash_without_a_saved_beside_pair_is_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    std::fs::write(dir.path().join("a.txt"), "Tuesday\n").unwrap();
    assert_eq!(bash(&reg, &mut ctx, dir.path(), "sed -i 's/Tuesday/Thursday/' a.txt"), "(no output)");
    assert_eq!(bash(&reg, &mut ctx, dir.path(), "cat a.txt"), "Thursday\n");
    assert_eq!(bash(&reg, &mut ctx, dir.path(), "rm a.txt; exit 3"), "(exit code 3)");
    let out = run(&reg, &mut ctx, "bash", json!({"command": "sleep 5", "workdir": dir.path().to_str().unwrap(), "timeout": 300})).unwrap().output;
    assert_eq!(out, "(command timed out after 300 ms)");
}

// --- redirect-wipe-p1: bash reports a change to a document you read ------

/// A copy of a fixture document in `dir`, read through the real tool, so the
/// session watches it. Returns its path and length.
fn read_document_copy(reg: &Registry, ctx: &mut ToolCtx, dir: &std::path::Path, fixture: &str, name: &str) -> (std::path::PathBuf, u64) {
    let doc = dir.join(name);
    std::fs::copy(office_fixture(fixture), &doc).unwrap();
    run(reg, ctx, "read", json!({"filePath": doc.to_str().unwrap()})).unwrap();
    let len = std::fs::metadata(&doc).unwrap().len();
    (doc, len)
}

fn no_copy_changed_note(doc: &std::path::Path) -> String {
    format!("Note: {} changed while this command ran. temur kept no copy of it.", doc.display())
}

/// B22's shape: a redirect that empties the document before the command
/// fails. Control: on 1e1496a the read pdf is not watched and the result
/// has no note.
#[test]
fn bash_emptying_a_read_pdf_says_how_big_it_was() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let (doc, len) = read_document_copy(&reg, &mut ctx, dir.path(), "synth-plain.pdf", "notes.pdf");
    assert_eq!(len, 703);
    let out = bash(&reg, &mut ctx, dir.path(), "printf '' > notes.pdf");
    assert_eq!(std::fs::metadata(&doc).unwrap().len(), 0);
    assert!(
        out.ends_with(&format!(
            "\n\nNote: {} was emptied by this command (0 bytes; it was 703 bytes before it ran). temur kept no copy of it.",
            doc.display()
        )),
        "{out:?}"
    );
}

/// t13 A4's shape: the document replaced by an error message.
#[test]
fn bash_replacing_a_read_pdf_says_it_changed() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let (doc, _) = read_document_copy(&reg, &mut ctx, dir.path(), "synth-plain.pdf", "notes.pdf");
    let out = bash(&reg, &mut ctx, dir.path(), "echo err > notes.pdf");
    assert_eq!(std::fs::read(&doc).unwrap(), b"err\n");
    assert!(out.ends_with(&format!("\n\n{}", no_copy_changed_note(&doc))), "{out:?}");
}

#[test]
fn bash_deleting_a_read_docx_says_it_no_longer_exists() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let (doc, _) = read_document_copy(&reg, &mut ctx, dir.path(), "synth.docx", "notes.docx");
    let out = bash(&reg, &mut ctx, dir.path(), "rm notes.docx");
    assert_eq!(
        out,
        format!("(no output)\n\nNote: {} no longer exists after this command. temur kept no copy of it.", doc.display())
    );
}

/// A changed docx that no longer opens gets the same clause as a
/// saved-beside original.
#[test]
fn bash_breaking_a_read_docx_names_the_problem() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let (doc, _) = read_document_copy(&reg, &mut ctx, dir.path(), "synth.docx", "notes.docx");
    let out = bash(&reg, &mut ctx, dir.path(), "printf 'plain text now' > notes.docx");
    assert!(
        out.ends_with(&format!("\n\n{} It no longer opens as a .docx file: it is not a zip archive.", no_copy_changed_note(&doc))),
        "{out:?}"
    );
}

/// pdf-headings-p2 B36's shape: sed -i that matches nothing rewrites the
/// file with the same bytes. No note.
#[test]
fn bash_sed_that_changes_nothing_in_a_read_docx_gives_no_note() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let (doc, _) = read_document_copy(&reg, &mut ctx, dir.path(), "synth.docx", "notes.docx");
    let before = std::fs::read(&doc).unwrap();
    assert_eq!(bash(&reg, &mut ctx, dir.path(), "sed -i s/zzz/yyy/ notes.docx"), "(no output)");
    assert_eq!(std::fs::read(&doc).unwrap(), before);
    // Armed: a real change right after is reported.
    let out = bash(&reg, &mut ctx, dir.path(), "rm notes.docx");
    assert!(out.ends_with("temur kept no copy of it."), "{out:?}");
}

/// A read pdf that temur's write then saved beside keeps orig-shell-p1's
/// wording, byte for byte, for a change and for emptying alike.
#[test]
fn a_read_pdf_saved_beside_keeps_the_saved_beside_wording() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let (doc, _) = read_document_copy(&reg, &mut ctx, dir.path(), "synth-plain.pdf", "notes.pdf");
    run(&reg, &mut ctx, "write", json!({"filePath": doc.to_str().unwrap(), "content": "# Notes\n\nThe office opens at 08:00.\n"})).unwrap();
    let pair = ctx.saved_beside().last().cloned().expect("the write saved beside");
    assert_eq!(pair.0, doc);
    let saved_beside_note = format!(
        "Note: {} changed while this command ran. temur had left it as it was and saved your edit as {}.",
        pair.0.display(),
        pair.1.display()
    );
    let out = bash(&reg, &mut ctx, dir.path(), "echo err > notes.pdf");
    assert!(out.ends_with(&format!("\n\n{saved_beside_note}")), "{out:?}");
    let out = bash(&reg, &mut ctx, dir.path(), "printf '' > notes.pdf");
    assert!(out.ends_with(&format!("\n\n{saved_beside_note}")), "{out:?}");
    assert!(!out.contains("kept no copy"), "{out:?}");
}

/// redirect-wipe-p1 amendment: temur's own write between bash calls. A read
/// pdf that the write saves beside: a bash call that leaves the original
/// alone gives no note, and one that empties it gives the saved-beside
/// wording, not the no-copy wording.
#[test]
fn own_write_between_bash_calls_keeps_the_saved_beside_wording() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let (doc, _) = read_document_copy(&reg, &mut ctx, dir.path(), "synth-plain.pdf", "notes.pdf");
    assert_eq!(bash(&reg, &mut ctx, dir.path(), "echo before"), "before\n");
    run(&reg, &mut ctx, "write", json!({"filePath": doc.to_str().unwrap(), "content": "# Notes\n\nThe office opens at 08:00.\n"})).unwrap();
    let pair = ctx.saved_beside().last().cloned().expect("the write saved beside");
    assert_eq!(pair.0, doc);
    assert_eq!(bash(&reg, &mut ctx, dir.path(), "ls notes.pdf > /dev/null && echo untouched"), "untouched\n");
    let out = bash(&reg, &mut ctx, dir.path(), "printf '' > notes.pdf");
    assert_eq!(std::fs::metadata(&doc).unwrap().len(), 0);
    assert!(
        out.ends_with(&format!(
            "\n\nNote: {} changed while this command ran. temur had left it as it was and saved your edit as {}.",
            pair.0.display(),
            pair.1.display()
        )),
        "{out:?}"
    );
    assert!(!out.contains("kept no copy"), "{out:?}");
}

/// Not a document: an overwrite of a read .txt is an ordinary edit.
#[test]
fn bash_overwriting_a_read_txt_gives_no_note() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let txt = dir.path().join("notes.txt");
    std::fs::write(&txt, "Tuesday\n").unwrap();
    run(&reg, &mut ctx, "read", json!({"filePath": txt.to_str().unwrap()})).unwrap();
    assert_eq!(bash(&reg, &mut ctx, dir.path(), "echo err > notes.txt"), "(no output)");
    assert_eq!(bash(&reg, &mut ctx, dir.path(), "printf '' > notes.txt"), "(no output)");
    assert_eq!(bash(&reg, &mut ctx, dir.path(), "rm notes.txt"), "(no output)");
}

/// A change made outside bash between two calls (std::fs, not bash) is
/// taken before the next command runs: no note.
#[test]
fn an_outside_change_to_a_read_pdf_between_bash_calls_gives_no_note() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let (doc, _) = read_document_copy(&reg, &mut ctx, dir.path(), "synth-plain.pdf", "notes.pdf");
    assert_eq!(bash(&reg, &mut ctx, dir.path(), "echo one"), "one\n");
    std::fs::write(&doc, b"saved from another program").unwrap();
    assert_eq!(bash(&reg, &mut ctx, dir.path(), "echo two"), "two\n");
    // Armed: a change this command makes after the outside one is reported,
    // and the size is the one last seen (26 bytes), not the read's.
    let out = bash(&reg, &mut ctx, dir.path(), "printf '' > notes.pdf");
    assert!(
        out.ends_with(&format!(
            "\n\nNote: {} was emptied by this command (0 bytes; it was 26 bytes before it ran). temur kept no copy of it.",
            doc.display()
        )),
        "{out:?}"
    );
}

#[test]
fn a_change_to_a_read_pdf_is_reported_once() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let (doc, _) = read_document_copy(&reg, &mut ctx, dir.path(), "synth-plain.pdf", "notes.pdf");
    let out = bash(&reg, &mut ctx, dir.path(), "echo err > notes.pdf");
    assert!(out.ends_with(&format!("\n\n{}", no_copy_changed_note(&doc))), "{out:?}");
    assert_eq!(bash(&reg, &mut ctx, dir.path(), "echo again"), "again\n");
}

/// A session that read no document (only a .txt): bash results are what
/// they were at 1e1496a, as the orig-shell-p1 test pins for a session with
/// no read at all.
#[test]
fn bash_after_reading_only_a_txt_is_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let txt = dir.path().join("a.txt");
    std::fs::write(&txt, "Tuesday\n").unwrap();
    run(&reg, &mut ctx, "read", json!({"filePath": txt.to_str().unwrap()})).unwrap();
    // A document in the folder that was never read is not watched either.
    std::fs::copy(office_fixture("synth-plain.pdf"), dir.path().join("unread.pdf")).unwrap();
    assert_eq!(bash(&reg, &mut ctx, dir.path(), "sed -i 's/Tuesday/Thursday/' a.txt"), "(no output)");
    assert_eq!(bash(&reg, &mut ctx, dir.path(), "printf '' > unread.pdf; rm a.txt; exit 3"), "(exit code 3)");
}

// --- safety-copy-p1: a read document is copied, and the note names the copy

/// A one-page PDF padded inside its content stream to exactly `size`
/// bytes (the same builder as tests/cli.rs), so a size can be chosen.
fn sized_pdf(size: u64) -> Vec<u8> {
    let text = "BT\n/F1 12 Tf\n72 720 Td\n(Harbour office notes) Tj\nET\n";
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

/// A session that keeps copies under `<dir>/state/originals`.
fn copying_ctx(dir: &std::path::Path) -> (ToolCtx, std::path::PathBuf) {
    let root = dir.join("state").join("originals");
    let mut ctx = ctx_in(dir);
    ctx.set_originals(root.clone(), "20261218-120000-42".into());
    (ctx, root)
}

/// Every kept copy under `root`, sorted.
fn kept_copies(root: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    for d in std::fs::read_dir(root).into_iter().flatten().flatten() {
        for f in std::fs::read_dir(d.path()).into_iter().flatten().flatten() {
            out.push(f.path());
        }
    }
    out.sort();
    out
}

fn kept_sentence(copy: &std::path::Path) -> String {
    format!("temur kept a copy of it as it was before the command: {}.", copy.display())
}

#[test]
fn safety_copy_a_read_document_gets_one_copy_with_its_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let (mut ctx, root) = copying_ctx(dir.path());
    let (doc, _) = read_document_copy(&reg, &mut ctx, dir.path(), "synth-plain.pdf", "notes.pdf");
    let copies = kept_copies(&root);
    assert_eq!(copies, [root.join("20261218-120000-42").join("1-notes.pdf")]);
    assert_eq!(std::fs::read(&copies[0]).unwrap(), std::fs::read(&doc).unwrap());
}

/// The same bytes read again make no second copy, nor does a touch (mtime
/// is not part of the key, Ruling c); a change and a read make a new one.
#[test]
fn safety_copy_one_copy_per_state() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let (mut ctx, root) = copying_ctx(dir.path());
    let (doc, _) = read_document_copy(&reg, &mut ctx, dir.path(), "synth-plain.pdf", "notes.pdf");
    run(&reg, &mut ctx, "read", json!({"filePath": doc.to_str().unwrap()})).unwrap();
    let f = std::fs::File::options().write(true).open(&doc).unwrap();
    f.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(5)).unwrap();
    drop(f);
    run(&reg, &mut ctx, "read", json!({"filePath": doc.to_str().unwrap()})).unwrap();
    assert_eq!(kept_copies(&root).len(), 1);
    let pdf2 = sized_pdf(2000);
    std::fs::write(&doc, &pdf2).unwrap();
    run(&reg, &mut ctx, "read", json!({"filePath": doc.to_str().unwrap()})).unwrap();
    let copies = kept_copies(&root);
    assert_eq!(copies.len(), 2);
    assert_eq!(std::fs::read(&copies[1]).unwrap(), pdf2);
}

#[test]
fn safety_copy_never_for_a_non_document_or_a_guarded_path() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let (mut ctx, root) = copying_ctx(dir.path());
    let txt = dir.path().join("notes.txt");
    std::fs::write(&txt, "Tuesday\n").unwrap();
    run(&reg, &mut ctx, "read", json!({"filePath": txt.to_str().unwrap()})).unwrap();
    let secrets = dir.path().join("secrets");
    std::fs::create_dir(&secrets).unwrap();
    std::fs::write(secrets.join("key"), "k").unwrap();
    let guarded = secrets.join("doc.pdf");
    std::fs::copy(office_fixture("synth-plain.pdf"), &guarded).unwrap();
    ctx.guard = temur::tools::KeyGuard::from_paths([secrets.join("key")]);
    assert!(run(&reg, &mut ctx, "read", json!({"filePath": guarded.to_str().unwrap()})).is_err());
    assert!(!root.exists(), "nothing was copied, so no dir was made");
}

/// The three read-only note forms name the copy, and the copy holds the
/// document as it was before the command.
#[test]
fn safety_copy_each_note_form_names_the_copy() {
    for (cmd, form) in [
        ("printf '' > notes.pdf", "was emptied by this command (0 bytes; it was 703 bytes before it ran)."),
        ("echo err > notes.pdf", "changed while this command ran."),
        ("rm notes.pdf", "no longer exists after this command."),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let reg = Registry::standard();
        let (mut ctx, root) = copying_ctx(dir.path());
        let (doc, _) = read_document_copy(&reg, &mut ctx, dir.path(), "synth-plain.pdf", "notes.pdf");
        let out = bash(&reg, &mut ctx, dir.path(), cmd);
        let copy = &kept_copies(&root)[0];
        assert!(
            out.ends_with(&format!("\n\nNote: {} {form} {}", doc.display(), kept_sentence(copy))),
            "{cmd}: {out:?}"
        );
        assert_eq!(std::fs::read(copy).unwrap(), std::fs::read(office_fixture("synth-plain.pdf")).unwrap());
    }
}

/// A copy of an older state is never named: after an outside change that
/// was not read, the note is redirect-wipe-p1's; after a read of the new
/// state, the new copy is named.
#[test]
fn safety_copy_a_stale_copy_is_never_named() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let (mut ctx, root) = copying_ctx(dir.path());
    let (doc, _) = read_document_copy(&reg, &mut ctx, dir.path(), "synth-plain.pdf", "notes.pdf");
    std::fs::write(&doc, b"saved from another program").unwrap();
    let out = bash(&reg, &mut ctx, dir.path(), "printf '' > notes.pdf");
    assert!(
        out.ends_with(&format!(
            "\n\nNote: {} was emptied by this command (0 bytes; it was 26 bytes before it ran). temur kept no copy of it.",
            doc.display()
        )),
        "{out:?}"
    );
    let pdf = sized_pdf(1500);
    std::fs::write(&doc, &pdf).unwrap();
    run(&reg, &mut ctx, "read", json!({"filePath": doc.to_str().unwrap()})).unwrap();
    let out = bash(&reg, &mut ctx, dir.path(), "rm notes.pdf");
    let copies = kept_copies(&root);
    assert_eq!(copies.len(), 2);
    assert!(out.ends_with(&kept_sentence(&copies[1])), "{out:?}");
    assert_eq!(std::fs::read(&copies[1]).unwrap(), pdf);
}

/// Over 16 MiB: no copy and the "too large" wording; exactly 16 MiB is
/// copied.
#[test]
fn safety_copy_over_16_mib_is_too_large() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let (mut ctx, root) = copying_ctx(dir.path());
    let big = dir.path().join("big.pdf");
    let len = 16 * 1024 * 1024 + 1;
    std::fs::write(&big, sized_pdf(len)).unwrap();
    run(&reg, &mut ctx, "read", json!({"filePath": big.to_str().unwrap()})).unwrap();
    assert!(kept_copies(&root).is_empty());
    let out = bash(&reg, &mut ctx, dir.path(), "rm big.pdf");
    assert!(
        out.ends_with(&format!(
            "\n\nNote: {} no longer exists after this command. temur kept no copy of it: it is too large ({len} bytes).",
            big.display()
        )),
        "{out:?}"
    );
    let edge = dir.path().join("edge.pdf");
    std::fs::write(&edge, sized_pdf(16 * 1024 * 1024)).unwrap();
    run(&reg, &mut ctx, "read", json!({"filePath": edge.to_str().unwrap()})).unwrap();
    assert_eq!(kept_copies(&root).len(), 1);
}

/// Setting off (no originals) and a state dir that cannot be made: the
/// read succeeds and the note is redirect-wipe-p1's, byte for byte.
#[test]
fn safety_copy_off_or_unwritable_keeps_the_old_wording() {
    for unwritable in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let reg = Registry::standard();
        let mut ctx = ctx_in(dir.path());
        if unwritable {
            // A regular file where the state dir should be: no copy, as
            // root too.
            std::fs::write(dir.path().join("state"), "not a dir").unwrap();
            ctx.set_originals(dir.path().join("state").join("originals"), "id".into());
        }
        let (doc, len) = read_document_copy(&reg, &mut ctx, dir.path(), "synth-plain.pdf", "notes.pdf");
        assert_eq!(len, 703);
        let out = bash(&reg, &mut ctx, dir.path(), "printf '' > notes.pdf");
        assert!(
            out.ends_with(&format!(
                "\n\nNote: {} was emptied by this command (0 bytes; it was 703 bytes before it ran). temur kept no copy of it.",
                doc.display()
            )),
            "unwritable={unwritable}: {out:?}"
        );
    }
}

/// Saved beside: the copy sentence is appended only when a copy of the
/// state before the command exists; otherwise orig-shell-p1's wording.
#[test]
fn safety_copy_saved_beside_appends_only_on_a_match() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let (mut ctx, root) = copying_ctx(dir.path());
    let (doc, _) = read_document_copy(&reg, &mut ctx, dir.path(), "synth-plain.pdf", "notes.pdf");
    run(&reg, &mut ctx, "write", json!({"filePath": doc.to_str().unwrap(), "content": "# Notes\n\nThe office opens at 08:00.\n"})).unwrap();
    let pair = ctx.saved_beside().last().cloned().expect("the write saved beside");
    let saved_beside_note = format!(
        "Note: {} changed while this command ran. temur had left it as it was and saved your edit as {}.",
        pair.0.display(),
        pair.1.display()
    );
    let out = bash(&reg, &mut ctx, dir.path(), "echo err > notes.pdf");
    let copy = &kept_copies(&root)[0];
    assert!(out.ends_with(&format!("\n\n{saved_beside_note} {}", kept_sentence(copy))), "{out:?}");
    // Before this one the original was "err\n", of which there is no copy.
    let out = bash(&reg, &mut ctx, dir.path(), "printf '' > notes.pdf");
    assert!(out.ends_with(&format!("\n\n{saved_beside_note}")), "{out:?}");
}

// --- cleanup-p1 A4: a read .xlsx that no longer opens, per copy state ------

const A4_CLAUSE: &str = "It no longer opens as a .xlsx file: it is not a zip archive.";

/// A copy kept: the note names it, then the clause.
#[test]
fn a4_xlsx_no_longer_opens_with_a_kept_copy() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let (mut ctx, root) = copying_ctx(dir.path());
    let (doc, _) = read_document_copy(&reg, &mut ctx, dir.path(), "sample-timesheet.xlsx", "plan.xlsx");
    let out = bash(&reg, &mut ctx, dir.path(), "printf 'plain text now' > plan.xlsx");
    let copies = kept_copies(&root);
    assert_eq!(copies.len(), 1);
    assert!(
        out.ends_with(&format!(
            "\n\nNote: {} changed while this command ran. {} {A4_CLAUSE}",
            doc.display(),
            kept_sentence(&copies[0])
        )),
        "{out:?}"
    );
    assert_eq!(std::fs::read(&copies[0]).unwrap(), std::fs::read(office_fixture("sample-timesheet.xlsx")).unwrap());
}

/// Copies off: redirect-wipe-p1's sentence, then the clause.
#[test]
fn a4_xlsx_no_longer_opens_with_no_copy_kept() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let (doc, _) = read_document_copy(&reg, &mut ctx, dir.path(), "sample-timesheet.xlsx", "plan.xlsx");
    let out = bash(&reg, &mut ctx, dir.path(), "printf 'plain text now' > plan.xlsx");
    assert!(out.ends_with(&format!("\n\n{} {A4_CLAUSE}", no_copy_changed_note(&doc))), "{out:?}");
}

/// Over 16 MiB before the command: the "too large" sentence, then the
/// clause (the file after the command is small enough to be checked).
#[test]
fn a4_xlsx_no_longer_opens_after_a_copy_too_large() {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let (mut ctx, root) = copying_ctx(dir.path());
    // The fixture's parts plus one stored part that pads it past 16 MiB.
    let doc = dir.path().join("big.xlsx");
    {
        let mut src = zip::ZipArchive::new(std::fs::File::open(office_fixture("sample-timesheet.xlsx")).unwrap()).unwrap();
        let mut z = zip::ZipWriter::new(std::fs::File::create(&doc).unwrap());
        for i in 0..src.len() {
            let mut f = src.by_index(i).unwrap();
            let name = f.name().to_string();
            let mut bytes = Vec::new();
            std::io::Read::read_to_end(&mut f, &mut bytes).unwrap();
            z.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            std::io::Write::write_all(&mut z, &bytes).unwrap();
        }
        let stored = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        z.start_file("docProps/pad.bin", stored).unwrap();
        std::io::Write::write_all(&mut z, &vec![0u8; 16 * 1024 * 1024]).unwrap();
        z.finish().unwrap();
    }
    let len = std::fs::metadata(&doc).unwrap().len();
    assert!(len > 16 * 1024 * 1024, "{len}");
    run(&reg, &mut ctx, "read", json!({"filePath": doc.to_str().unwrap()})).unwrap();
    assert!(kept_copies(&root).is_empty());
    let out = bash(&reg, &mut ctx, dir.path(), "printf 'plain text now' > big.xlsx");
    assert!(
        out.ends_with(&format!(
            "\n\nNote: {} changed while this command ran. temur kept no copy of it: it is too large ({len} bytes). {A4_CLAUSE}",
            doc.display()
        )),
        "{out:?}"
    );
}

/// path-guard-p1: everything under `root`: each path with a file's bytes, a
/// link's target or `dir`. Two equal trees mean a call changed nothing.
#[cfg(unix)]
fn tree(root: &std::path::Path) -> Vec<(std::path::PathBuf, String)> {
    let mut out = Vec::new();
    let mut todo = vec![root.to_path_buf()];
    while let Some(dir) = todo.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let p = entry.unwrap().path();
            let kind = std::fs::symlink_metadata(&p).unwrap().file_type();
            let what = if kind.is_symlink() {
                format!("link to {}", std::fs::read_link(&p).unwrap().display())
            } else if kind.is_dir() {
                todo.push(p.clone());
                "dir".to_string()
            } else {
                format!("{:?}", std::fs::read(&p).unwrap())
            };
            out.push((p, what));
        }
    }
    out.sort();
    out
}

#[cfg(unix)]
const PLACEHOLDER_KEY: &str = "PLACEHOLDER-NOT-A-KEY\n";

/// The file tools that open the path they are given, each with the file
/// names it can write: `write` builds a document for three of its names.
#[cfg(unix)]
const PATH_TOOLS: [(&str, &str); 7] = [
    ("read", "api.key"),
    ("edit", "api.key"),
    ("write", "api.key"),
    ("write", "key.xlsx"),
    ("write", "key.docx"),
    ("write", "key.pdf"),
    ("spreadsheet", "key.xlsx"),
];

#[cfg(unix)]
fn path_args(tool: &str, path: &str) -> serde_json::Value {
    match tool {
        "read" => json!({"filePath": path}),
        "edit" => json!({"filePath": path, "oldString": "PLACEHOLDER", "newString": "CHANGED"}),
        "write" => json!({"filePath": path, "content": "CHANGED\n"}),
        _ => json!({"filePath": path, "sheets": [{"name": "S", "rows": [[1]]}]}),
    }
}

/// A project directory beside a `keys` directory, and a context whose guard
/// is built from a config that names `keys/<name>`, as startup builds it.
/// `proj/link` leads to `keys/sub`.
#[cfg(unix)]
fn key_fixture(name: &str, key_exists: bool) -> (tempfile::TempDir, std::path::PathBuf, ToolCtx) {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    std::fs::create_dir_all(base.join("proj")).unwrap();
    std::fs::create_dir_all(base.join("keys/sub")).unwrap();
    std::os::unix::fs::symlink(base.join("keys/sub"), base.join("proj/link")).unwrap();
    let key = base.join("keys").join(name);
    if key_exists {
        std::fs::write(&key, PLACEHOLDER_KEY).unwrap();
    }
    let cfg: temur::config::Config = serde_json::from_value(
        json!({"provider": "openai-compat", "openai_compat": {"model": "m", "api_key_file": key}}),
    )
    .unwrap();
    let mut ctx = ToolCtx::new(base.join("proj"));
    ctx.guard = temur::tools::KeyGuard::from_selection(
        &cfg.resolve_base().unwrap(),
        &cfg.resolved_profiles().unwrap(),
    );
    assert_eq!(ctx.guard.protected_files(), &[key]);
    (tmp, base, ctx)
}

/// What resolve_path says about `path`, whose `..` follows `dir`.
#[cfg(unix)]
fn dotdot_refusal(path: &std::path::Path, dir: &std::path::Path) -> String {
    format!(
        "{} has a `..` after {}, which is not an existing directory; nothing was read or written. Give a path without `..` through a missing directory.",
        path.display(),
        dir.display()
    )
}

/// path-guard-p1: a configured key file, there or not, is not reached by a
/// path that goes through a missing directory and then `..`. Nothing on disk
/// changes and the missing directory is not created.
#[cfg(unix)]
fn key_not_reached_past_a_missing_directory(key_exists: bool) {
    let mut wrong = Vec::new();
    for (tool, name) in PATH_TOOLS {
        for (shape, missing) in [
            ("{base}/missing/../keys/{name}", "{base}/missing"),
            ("missing/../../keys/{name}", "{base}/proj/missing"),
            ("link/../missing/../{name}", "{base}/proj/link/../missing"),
        ] {
            let (_tmp, base, mut ctx) = key_fixture(name, key_exists);
            let fill = |s: &str| s.replace("{base}", base.to_str().unwrap()).replace("{name}", name);
            let (path, missing) = (fill(shape), fill(missing));
            let before = tree(&base);
            let got = run(&Registry::standard(), &mut ctx, tool, path_args(tool, &path));
            if tree(&base) != before {
                wrong.push(format!("{tool} {shape} ({name}): the disk changed"));
            }
            // A guard refusal is as good; the third shape's directory is
            // under the key's own, so that is the one it gets.
            let want = if shape.starts_with("link") {
                format!("access to {missing} is blocked: configured key files are not readable by tools (key isolation)")
            } else {
                dotdot_refusal(&ctx.cwd.join(&path), std::path::Path::new(&missing))
            };
            match got {
                Err(e) if e.to_string() == want => {}
                Err(e) => wrong.push(format!("{tool} {shape} ({name}): refused with {e}")),
                Ok(o) => wrong.push(format!("{tool} {shape} ({name}): ran, {}", o.output)),
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[cfg(unix)]
#[test]
fn an_existing_key_is_not_reached_past_a_missing_directory() {
    key_not_reached_past_a_missing_directory(true);
}

#[cfg(unix)]
#[test]
fn an_absent_key_is_not_created_past_a_missing_directory() {
    key_not_reached_past_a_missing_directory(false);
}

/// path-guard-p1: no file tool creates a key file through a dangling link;
/// spreadsheet refuses with write's text.
#[cfg(unix)]
#[test]
fn a_dangling_link_to_an_absent_key_creates_nothing() {
    let mut wrong = Vec::new();
    for (tool, name) in PATH_TOOLS {
        let (_tmp, base, mut ctx) = key_fixture(name, false);
        let (key, link) = (base.join("keys").join(name), base.join("proj").join(name));
        std::os::unix::fs::symlink(&key, &link).unwrap();
        let before = tree(&base);
        let got = run(&Registry::standard(), &mut ctx, tool, path_args(tool, name));
        if tree(&base) != before {
            wrong.push(format!("{tool} ({name}): the disk changed"));
        }
        let want = match tool {
            "read" | "edit" => format!("File not found: {}", link.display()),
            _ => format!(
                "{} is a symbolic link to {}, which does not exist; {tool} does not create files through a dangling link. Write to the target path itself if that is the file you mean.",
                link.display(),
                key.display()
            ),
        };
        match got {
            Err(e) if e.to_string() == want => {}
            Err(e) => wrong.push(format!("{tool} ({name}): refused with {e}")),
            Ok(o) => wrong.push(format!("{tool} ({name}): ran, {}", o.output)),
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// path-guard-p1: a link that leads nowhere else, a loop, is refused by
/// spreadsheet as write refuses it.
#[cfg(unix)]
#[test]
fn spreadsheet_refuses_a_looping_link() {
    let dir = tempfile::tempdir().unwrap();
    let link = dir.path().join("loop.xlsx");
    std::os::unix::fs::symlink(&link, &link).unwrap();
    let mut ctx = ctx_in(dir.path());
    let err = run(&Registry::standard(), &mut ctx, "spreadsheet", path_args("spreadsheet", "loop.xlsx"))
        .unwrap_err()
        .to_string();
    assert!(err.contains(" is a symbolic link spreadsheet cannot follow ("), "{err}");
    assert!(err.ends_with("); nothing was written."), "{err}");
}

/// path-guard-p1: with no key configured at all, an existing file this
/// session has not read is not replaced past a missing directory. Before,
/// it was, for the three names write and spreadsheet build documents for.
#[cfg(unix)]
#[test]
fn an_unread_file_is_not_replaced_past_a_missing_directory() {
    let mut wrong = Vec::new();
    for (tool, name) in [
        ("spreadsheet", "data.xlsx"),
        ("write", "data.xlsx"),
        ("write", "data.docx"),
        ("write", "data.pdf"),
        ("write", "data.txt"),
        ("edit", "data.txt"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(name);
        std::fs::write(&file, "PLACEHOLDER: the user's own data\n").unwrap();
        let before = tree(dir.path());
        let mut ctx = ctx_in(dir.path());
        let path = format!("missing/../{name}");
        let got = run(&Registry::standard(), &mut ctx, tool, path_args(tool, &path));
        if tree(dir.path()) != before {
            wrong.push(format!("{tool} {path}: the disk changed"));
        }
        let want = dotdot_refusal(&dir.path().join(&path), &dir.path().join("missing"));
        match got {
            Err(e) if e.to_string() == want => {}
            Err(e) => wrong.push(format!("{tool} {path}: refused with {e}")),
            Ok(o) => wrong.push(format!("{tool} {path}: ran, {}", o.output)),
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// path-guard-p1: the check is on the directory before each `..`, however
/// the path is spelled, and it holds for all six file tools.
#[cfg(unix)]
#[test]
fn every_dotdot_needs_an_existing_directory_before_it() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path();
    std::fs::create_dir(base.join("sub")).unwrap();
    std::fs::write(base.join("f.txt"), "PLACEHOLDER\n").unwrap();
    std::os::unix::fs::symlink(base.join("nowhere"), base.join("dangling")).unwrap();
    let before = tree(base);
    let reg = Registry::standard();
    for (path, stops_at) in [
        ("missing/../f.txt", "missing"),
        ("missing/./../f.txt", "missing"),
        ("missing//../f.txt", "missing"),
        ("a/b/../../f.txt", "a/b"),
        ("sub/../missing/../f.txt", "sub/../missing"),
        ("sub/missing/..", "sub/missing"),
        ("f.txt/../f.txt", "f.txt"),
        ("dangling/../f.txt", "dangling"),
    ] {
        let want = dotdot_refusal(&base.join(path), &base.join(stops_at));
        for tool in ["read", "edit", "write", "glob", "grep"] {
            let args = match tool {
                "glob" => json!({"pattern": "*", "path": path}),
                "grep" => json!({"pattern": "PLACEHOLDER", "path": path}),
                _ => path_args(tool, path),
            };
            let mut ctx = ctx_in(base);
            let err = run(&reg, &mut ctx, tool, args).unwrap_err().to_string();
            // Path::display keeps `./` and `//`, so the two texts agree.
            assert_eq!(err, want, "{tool} {path}");
        }
    }
    assert_eq!(tree(base), before);
}

/// path-guard-p1: what must go on working: `..` after a directory that
/// exists, a new file in new directories, and `..` after a linked directory,
/// which leads to the parent of the link's target, as the kernel opens it.
#[cfg(unix)]
#[test]
fn paths_with_an_existing_directory_before_dotdot_still_work() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path();
    std::fs::create_dir_all(base.join("proj/sub")).unwrap();
    std::fs::create_dir_all(base.join("other/deep")).unwrap();
    std::os::unix::fs::symlink(base.join("other/deep"), base.join("proj/link")).unwrap();
    let proj = base.join("proj");
    let reg = Registry::standard();
    for (tool, path, lands) in [
        ("write", "sub/../x.txt", "proj/x.txt"),
        ("write", "new/dir/x.txt", "proj/new/dir/x.txt"),
        ("write", "sub/../new2/dir/x.docx", "proj/new2/dir/x.docx"),
        ("write", "link/../x.txt", "other/x.txt"),
        ("write", "../up.txt", "up.txt"),
        ("spreadsheet", "sub/../x.xlsx", "proj/x.xlsx"),
        ("spreadsheet", "new3/dir/x.xlsx", "proj/new3/dir/x.xlsx"),
        ("spreadsheet", "link/../x.xlsx", "other/x.xlsx"),
    ] {
        let mut ctx = ctx_in(&proj);
        assert!(!base.join(lands).exists(), "{path}");
        let out = run(&reg, &mut ctx, tool, path_args(tool, path)).unwrap();
        assert!(out.output.starts_with("Created "), "{}", out.output);
        assert!(base.join(lands).is_file(), "{tool} {path}");
        run(&reg, &mut ctx, "read", json!({"filePath": path})).unwrap();
    }
    assert!(!proj.join("x").exists());
    // The guard judges the same path the same way: link/.. is keys here.
    let (_tmp, base, mut ctx) = key_fixture("key.xlsx", true);
    let before = tree(&base);
    for tool in ["read", "write", "spreadsheet"] {
        let err = run(&reg, &mut ctx, tool, path_args(tool, "link/../key.xlsx")).unwrap_err().to_string();
        assert!(err.contains("key isolation"), "{tool}: {err}");
    }
    assert_eq!(tree(&base), before);
}

/// path-guard-p1: a workbook that cannot be built leaves no file at a new
/// path and gives its own reason; at an existing workbook's path it leaves
/// that one as it was and no copy beside it.
#[cfg(unix)]
#[test]
fn a_workbook_that_cannot_be_built_leaves_nothing() {
    let reg = Registry::standard();
    let too_wide = ",".repeat(16_384);
    for (tool, args, reason) in [
        ("write", json!({"filePath": "b.xlsx", "content": too_wide}), "more rows or columns than a worksheet can hold"),
        (
            "spreadsheet",
            json!({"filePath": "b.xlsx", "sheets": [{"name": "S", "rows": [[1]]}],
                "charts": [{"sheet": "S", "chartType": "line", "series": [{"values": "B2:B99"}]}]}),
            "B2:B99",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut ctx = ctx_in(dir.path());
        let err = run(&reg, &mut ctx, tool, args.clone()).unwrap_err().to_string();
        assert!(err.contains(reason) && !err.contains("writing the new file failed"), "{tool}: {err}");
        assert_eq!(tree(dir.path()), [], "{tool}");

        std::fs::copy(office_fixture("sample-timesheet.xlsx"), dir.path().join("b.xlsx")).unwrap();
        run(&reg, &mut ctx, "read", json!({"filePath": "b.xlsx"})).unwrap();
        let before = tree(dir.path());
        let err = run(&reg, &mut ctx, tool, args).unwrap_err().to_string();
        assert!(err.contains(reason) && err.contains("was NOT changed"), "{tool}: {err}");
        assert_eq!(tree(dir.path()), before, "{tool}");
    }
}

/// link-swap-p1: every document writer, through the real tools and through a
/// directory link: created, then rewritten in place (same inode, nothing of
/// the longer first version left), the link still a link, and no other file
/// beside it.
#[test]
fn each_document_is_created_and_rewritten_through_a_directory_link() {
    use std::os::unix::fs::MetadataExt;
    let long = "seven 7\n".repeat(400);
    let sheet = |p: &str, n: usize| json!({"filePath": p, "sheets": [{"name": "S", "rows": vec![vec!["seven 7"]; n]}]});
    for (tool, name) in [("write", "w.xlsx"), ("write", "w.docx"), ("write", "w.pdf"), ("spreadsheet", "s.xlsx")] {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("real")).unwrap();
        std::os::unix::fs::symlink("real", dir.path().join("link")).unwrap();
        let reg = Registry::standard();
        let mut ctx = ctx_in(dir.path());
        let path = format!("link/{name}");
        let input = |n: usize| match tool {
            "spreadsheet" => sheet(&path, n),
            _ => json!({"filePath": path, "content": long[..8 * n]}),
        };
        let real = dir.path().join("real").join(name);
        let out = run(&reg, &mut ctx, tool, input(400)).unwrap();
        assert!(out.output.starts_with("Created "), "{}", out.output);
        let first = std::fs::metadata(&real).unwrap();
        let out = run(&reg, &mut ctx, tool, input(1)).unwrap();
        assert!(out.output.starts_with("Replaced "), "{}", out.output);
        let second = std::fs::metadata(&real).unwrap();
        assert_eq!(first.ino(), second.ino(), "{name}");
        assert!(second.len() < first.len(), "{name}");
        assert!(out.output.contains(&format!("{} bytes", second.len())), "{}", out.output);
        let back = run(&reg, &mut ctx, "read", json!({"filePath": path})).unwrap().output;
        assert_eq!(back.matches("seven 7").count(), 1, "{back}");
        assert!(dir.path().join("link").is_symlink());
        assert_eq!(std::fs::read_dir(dir.path().join("real")).unwrap().count(), 1, "{name}");
    }
}

// --- write-ident-p1: write replaces the file it read ------------------------

/// What another program does to `p` after this session read or wrote it.
fn outside(how: &str, p: &std::path::Path) {
    let new = p.with_file_name("save.tmp");
    let save = |text: &str| {
        std::fs::write(&new, text).unwrap();
        std::fs::rename(&new, p).unwrap();
    };
    match how {
        "nothing" => {}
        "rewrite in place" => std::fs::write(p, "theirs, longer").unwrap(),
        "move away and back" => {
            std::fs::rename(p, &new).unwrap();
            std::fs::rename(&new, p).unwrap();
        }
        "rename over" => save("theirs"),
        // ext4 gives the number of the file read to the second new one here,
        // and to the new file below.
        "rename over twice" => {
            save("between");
            save("theirs");
        }
        "delete and create" => {
            std::fs::remove_file(p).unwrap();
            std::fs::write(p, "theirs").unwrap();
        }
        _ => panic!("{how}"),
    }
}

/// `r.txt`, last seen by this session's `last` call, then changed as `how`.
fn seen_then_changed(last: &str, how: &str) -> (tempfile::TempDir, Registry, ToolCtx, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let reg = Registry::standard();
    let mut ctx = ctx_in(dir.path());
    let p = dir.path().join("r.txt");
    std::fs::write(&p, "older text").unwrap();
    run(&reg, &mut ctx, "read", json!({"filePath": p})).unwrap();
    match last {
        "read" => {}
        "write" => drop(run(&reg, &mut ctx, "write", json!({"filePath": p, "content": "first"})).unwrap()),
        "edit" => drop(run(&reg, &mut ctx, "edit", json!({"filePath": p, "oldString": "older", "newString": "new"})).unwrap()),
        _ => panic!("{last}"),
    }
    // Longer than the clock step a creation time is rounded to.
    std::thread::sleep(std::time::Duration::from_millis(20));
    outside(how, &p);
    (dir, reg, ctx, p)
}

/// `write` says so, changes nothing, and works after a new read.
fn refused_until_read(last: &str, how: &str) {
    let (dir, reg, mut ctx, p) = seen_then_changed(last, how);
    let input = json!({"filePath": p, "content": "mine"});
    let err = run(&reg, &mut ctx, "write", input.clone()).map(|o| o.output).unwrap_err().to_string();
    assert_eq!(
        err,
        format!("{} is not the file this session last read or wrote; nothing was written. Read it, then write again.", p.display()),
        "{last}, {how}"
    );
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "theirs", "{last}, {how}");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1, "{last}, {how}");
    run(&reg, &mut ctx, "read", json!({"filePath": p})).unwrap();
    run(&reg, &mut ctx, "write", input).unwrap();
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "mine", "{last}, {how}");
}

#[test]
fn write_refuses_another_file_renamed_onto_the_path() {
    for last in ["read", "write", "edit"] {
        refused_until_read(last, "rename over");
    }
}

/// The inode number of the file read is often in use again. Ten tries, as
/// it is not on every file system or every time.
#[test]
fn write_refuses_a_second_save_by_rename() {
    (0..10).for_each(|_| refused_until_read("read", "rename over twice"));
}

/// As above.
#[test]
fn write_refuses_a_file_deleted_and_created_anew() {
    (0..10).for_each(|_| refused_until_read("read", "delete and create"));
}

/// The same file, whatever is in it now, is replaced as before.
#[test]
fn write_still_replaces_the_file_it_read_wrote_or_edited() {
    for last in ["read", "write", "edit"] {
        for how in ["nothing", "rewrite in place", "move away and back"] {
            let (_dir, reg, mut ctx, p) = seen_then_changed(last, how);
            if let Err(e) = run(&reg, &mut ctx, "write", json!({"filePath": p, "content": "mine"})) {
                panic!("{last}, {how}: {e}");
            }
            assert_eq!(std::fs::read_to_string(&p).unwrap(), "mine", "{last}, {how}");
        }
    }
}

/// A read by one name counts for a write by another, through a link.
#[test]
fn write_asks_about_the_file_behind_a_link() {
    for (read, write) in [("link.txt", "r.txt"), ("r.txt", "link.txt")] {
        for how in ["nothing", "rename over"] {
            let dir = tempfile::tempdir().unwrap();
            let reg = Registry::standard();
            let mut ctx = ctx_in(dir.path());
            let p = dir.path().join("r.txt");
            std::fs::write(&p, "older").unwrap();
            std::os::unix::fs::symlink("r.txt", dir.path().join("link.txt")).unwrap();
            run(&reg, &mut ctx, "read", json!({"filePath": read})).unwrap();
            outside(how, &p);
            let done = run(&reg, &mut ctx, "write", json!({"filePath": write, "content": "mine"}));
            let want = if how == "nothing" { "mine" } else { "theirs" };
            assert_eq!(done.is_ok(), how == "nothing", "{read}, {write}, {how}");
            assert_eq!(std::fs::read_to_string(&p).unwrap(), want, "{read}, {write}, {how}");
            assert!(dir.path().join("link.txt").is_symlink());
        }
    }
}

/// A document is never refused for this: another program's is left as it is
/// and the new one goes beside it, as before.
#[test]
fn a_document_renamed_onto_the_path_is_kept_and_the_new_one_saved_beside() {
    for (tool, name) in [("write", "r.xlsx"), ("write", "r.docx"), ("spreadsheet", "r.xlsx")] {
        let dir = tempfile::tempdir().unwrap();
        let reg = Registry::standard();
        let mut ctx = ctx_in(dir.path());
        let (p, other) = (dir.path().join(name), dir.path().join(format!("other-{name}")));
        for f in [&p, &other] {
            run(&reg, &mut ctx_in(dir.path()), "write", json!({"filePath": f, "content": "a,7\n"})).unwrap();
        }
        run(&reg, &mut ctx, "read", json!({"filePath": p})).unwrap();
        let theirs = std::fs::read(&other).unwrap();
        std::fs::rename(&other, &p).unwrap();
        let input = match tool {
            "spreadsheet" => json!({"filePath": p, "sheets": [{"name": "S", "rows": [["b"]]}]}),
            _ => json!({"filePath": p, "content": "b,8\n"}),
        };
        let out = run(&reg, &mut ctx, tool, input).unwrap_or_else(|e| panic!("{tool} {name}: {e}")).output;
        assert!(out.contains("saved as a new file"), "{out}");
        assert!(std::fs::read(&p).unwrap() == theirs, "{tool} {name}: their document was changed");
    }
}

/// Refused before the user is asked, as an unread file is.
#[test]
fn write_does_not_ask_before_refusing_another_file() {
    let (_dir, reg, mut ctx, p) = seen_then_changed("read", "rename over");
    let (asked, _answer) = counting_approver(&mut ctx);
    run(&reg, &mut ctx, "write", json!({"filePath": p, "content": "mine"})).unwrap_err();
    assert_eq!(asked.get(), 0);
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "theirs");
}
