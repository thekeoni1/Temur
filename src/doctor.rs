//! `temur doctor` (T14): read-only config and environment diagnosis.
//!
//! One PASS/WARN/FAIL line per check; exit SUCCESS iff no FAIL. Strictly
//! read-only: nothing is created, written, or fixed, and the reachability
//! probes send no HTTP request at all, just a TCP connect plus, for https,
//! a TLS handshake through the same rustls(ring)+webpki-roots stack as
//! tls-probe.
//!
//! Key files are JUDGED by metadata only (existence, mode, size, mtime),
//! and the checks that judge them never read their contents. T56 added the
//! one place a key is read at all: the model check for a KEYED selection
//! sends one authenticated listing GET to that selection's own configured
//! endpoint, through the same loader `/models` uses, and only when
//! metadata already says the file holds something. No doctor line can
//! carry a key byte; a test asserts it. See [`model_check`].

use crate::config::Config;
use std::io::Write;
use std::path::Path;

/// Seconds for connect and handshake I/O; generous for a LAN, short enough
/// that a dead hosted endpoint cannot stall the whole report.
const PROBE_TIMEOUT_SECS: u64 = 5;

struct Report<'a> {
    out: &'a mut dyn Write,
    warns: u32,
    fails: u32,
    passes: u32,
}

impl Report<'_> {
    fn pass(&mut self, msg: &str) -> std::io::Result<()> {
        self.passes += 1;
        writeln!(self.out, "PASS: {msg}")
    }
    fn warn(&mut self, msg: &str) -> std::io::Result<()> {
        self.warns += 1;
        writeln!(self.out, "WARN: {msg}")
    }
    fn fail(&mut self, msg: &str) -> std::io::Result<()> {
        self.fails += 1;
        writeln!(self.out, "FAIL: {msg}")
    }
}

/// The permission rules, through the validator startup runs, and the two
/// mistakes it cannot refuse: a rule that allows any command, and a
/// misspelled key, which temur ignores like any unknown one.
fn permission_check(r: &mut Report<'_>, cfg: &Config, cfg_path: &Path) -> std::io::Result<()> {
    let keys = std::fs::read_to_string(cfg_path)
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&s).ok());
    for key in keys.iter().flat_map(|m| m.keys()) {
        if key.starts_with("perm") && key != "permission" && key != "permissions" {
            r.warn(&format!("unknown key {key:?} in config.json is ignored; permission rules go under \"permission\""))?;
        }
    }
    let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    let set = match cfg.permissions(&cwd, home.as_deref()) {
        Ok(set) => set,
        Err(e) => return r.fail(&format!("{e}")),
    };
    let (builtin, user): (Vec<_>, Vec<_>) = set.rules().partition(|r| r.builtin);
    if user.is_empty() {
        writeln!(r.out, "NOTE: permission rules: none in config.json")?;
    } else {
        r.pass(&format!("permission rules: {} from config.json", user.len()))?;
    }
    for rule in &user {
        writeln!(r.out, "NOTE: permission rule: {} {}", rule.action.word(), rule.label())?;
        if rule.allows_any_command() {
            r.warn(&format!(
                "permission rule allow {} lets the model run any command without asking; allow narrower commands instead",
                rule.label()
            ))?;
        }
    }
    let builtin: Vec<String> = builtin.iter().map(|r| format!("{} {}", r.action.word(), r.label())).collect();
    writeln!(r.out, "NOTE: built-in permission rules: {}", builtin.join(", "))
}

/// Run every check against the config at `cfg_path`. Returns `Ok(true)`
/// iff no check FAILed (WARNs are healthy). `no_network` skips the
/// reachability probes.
pub fn run(
    cfg_path: &Path,
    no_network: bool,
    out: &mut dyn Write,
) -> std::io::Result<bool> {
    // The real sandbox probe (T18): local process spawns only, no network,
    // no writes; still read-only in every sense that matters here.
    let current_exe = std::env::current_exe().ok();
    let path_var = std::env::var_os("PATH");
    run_with_sandbox_probe(
        cfg_path,
        no_network,
        out,
        &crate::tools::sandbox_available,
        &InstallProbe {
            current_exe: current_exe.as_deref(),
            path_var: path_var.as_deref(),
        },
    )
}

/// What the T13 F4 install check compares: the running binary's own path
/// and the PATH it searches for an installed `temur`. Injected rather than
/// read from the environment inside the check, so tests can stage both
/// sides in a temp dir instead of depending on where the host happens to
/// keep its binaries. Either field absent means "nothing to compare".
struct InstallProbe<'a> {
    current_exe: Option<&'a Path>,
    path_var: Option<&'a std::ffi::OsStr>,
}

/// [`run`] with the bash-sandbox availability probe and the install-skew
/// inputs injected, so tests can exercise the unavailable arm on hosts
/// where the real probe passes, and stage a fake install on a fake PATH.
fn run_with_sandbox_probe(
    cfg_path: &Path,
    no_network: bool,
    out: &mut dyn Write,
    sandbox_probe: &dyn Fn() -> bool,
    install: &InstallProbe<'_>,
) -> std::io::Result<bool> {
    let mut r = Report {
        out,
        warns: 0,
        fails: 0,
        passes: 0,
    };

    // Config presence, parse, and eager validation: the same accessors
    // startup runs, so doctor and the real thing cannot disagree.
    let cfg: Config = match Config::load_from_reporting(cfg_path) {
        Ok((_, false)) => {
            r.fail(&format!(
                "no config file at {}; run temur init to create a starter config (see README.md, section \"Configure\")",
                cfg_path.display()
            ))?;
            return finish(r);
        }
        Ok((cfg, true)) => {
            r.pass(&format!("config parsed: {}", cfg_path.display()))?;
            cfg
        }
        Err(e) => {
            r.fail(&format!("config unreadable: {e}"))?;
            return finish(r);
        }
    };

    if let Err(e) = cfg.prompt_profile_spec() {
        r.fail(&format!("{e}"))?;
    }
    if let Err(e) = cfg.session_max_bytes() {
        r.fail(&format!("{e}"))?;
    }
    if let Err(e) = cfg.cost_advisory_step_usd() {
        r.fail(&format!("{e}"))?;
    }
    if let Err(e) = cfg.validate_approve_mutations().map_err(crate::error::Error::Config) {
        r.fail(&format!("{e}"))?;
    }
    permission_check(&mut r, &cfg, cfg_path)?;
    let profiles = match cfg.resolved_profiles() {
        Ok(p) => p,
        Err(e) => {
            r.fail(&format!("{e}"))?;
            return finish(r);
        }
    };
    let active = match cfg.startup_selection(&profiles) {
        Ok((name, resolved)) => {
            r.pass(&format!(
                "active selection: {}provider \"{}\", model \"{}\", {}",
                name.map(|n| format!("profile \"{n}\", ")).unwrap_or_default(),
                resolved.provider,
                resolved.model,
                resolved.base_url
            ))?;
            resolved
        }
        Err(e) => {
            r.fail(&format!("{e}"))?;
            return finish(r);
        }
    };
    // T63 P4 (D26): a hosted openai-compat endpoint bills per request, which a
    // local model server does not, and the base URL alone does not say so.
    if active.provider == "openai-compat" && !crate::provider::is_local_endpoint(&active.base_url) {
        writeln!(r.out, "NOTE: this profile is hosted; requests cost money on the provider's terms")?;
    }

    // Credentials, active selection first (FAILs are startup blockers),
    // then every named profile's key file (WARN only: an unusable inactive
    // profile does not block startup, but the user should know).
    let rotate_days = cfg.key_rotate_warn_days;
    match (&active.provider[..], &active.api_key_file) {
        (_, Some(path)) => key_file_check(&mut r, "", Path::new(path), true, rotate_days)?,
        ("openai-compat", None) => {
            r.pass("credentials: keyless (no api_key_file configured)")?
        }
        (_, None) => match std::env::var_os("APP_SECRET_FILE") {
            Some(p) => {
                key_file_check(&mut r, "APP_SECRET_FILE ", Path::new(&p), true, rotate_days)?
            }
            None => r.fail(
                "provider \"anthropic\" needs a key: no api_key_file in the config and APP_SECRET_FILE is not set",
            )?,
        },
    }
    for (name, p) in &profiles {
        if let Some(path) = &p.api_key_file {
            if active.api_key_file.as_deref() != Some(path.as_str()) {
                let prefix = format!("profile \"{name}\" ");
                key_file_check(&mut r, &prefix, Path::new(path), false, rotate_days)?;
            }
        }
    }

    // T18: key isolation + bash sandbox status. The guard here is built by
    // the SAME construction rule as startup (KeyGuard::from_selection), so
    // this report cannot disagree with what the session enforces.
    let guard = crate::tools::KeyGuard::from_selection(&active, &profiles);
    if guard.is_empty() {
        r.pass("key isolation: keyless config, no key files to guard")?;
        writeln!(r.out, "NOTE: bash key sandbox: not needed (keyless config)")?;
    } else {
        r.pass(&format!(
            "key isolation: {} key file(s) guarded (tools cannot read them)",
            guard.protected_files().len()
        ))?;
        if sandbox_probe() {
            r.pass("bash key sandbox: available (unprivileged user namespaces)")?;
        } else if cfg.allow_bash_without_key_sandbox {
            r.warn(
                "bash key sandbox: unavailable on this kernel, and allow_bash_without_key_sandbox is true: bash will run WITHOUT the key sandbox (the other tools stay guarded)",
            )?;
        } else {
            r.warn(
                "bash key sandbox: unavailable on this kernel (no unprivileged user namespaces): an interactive session will ask per-command approval before running bash unsandboxed; non-interactive runs refuse. Setting allow_bash_without_key_sandbox to true in config.json accepts running it unsandboxed; it answers only the key sandbox question, so the mutation prompt still applies, and a -p or piped run still needs --allow-mutations (the other tools stay guarded; see README.md, section \"Untrusted hosts\")",
            )?;
        }
    }

    // Install skew (T13 F4). Offline and metadata/bytes only, so it sits
    // here with the other local checks, before anything that can touch a
    // network.
    install_check(&mut r, install)?;

    // Sessions dir: writable if present, creatable if not. access(2) only,
    // nothing is created.
    let sessions = crate::session_store::sessions_dir(cfg.sessions_dir.as_deref());
    sessions_dir_check(&mut r, &sessions)?;

    // Reachability: one probe per distinct base_url across the active
    // selection and every profile. TCP connect + TLS handshake only; no
    // request of any kind is sent.
    if no_network {
        writeln!(r.out, "SKIP: reachability probes (--no-network)")?;
        writeln!(r.out, "SKIP: model checks (--no-network)")?;
    } else {
        let mut urls: std::collections::BTreeSet<&str> =
            std::collections::BTreeSet::new();
        urls.insert(&active.base_url);
        urls.extend(profiles.values().map(|p| p.base_url.as_str()));
        for url in urls {
            match probe(url) {
                Ok(what) => r.pass(&format!("reachable: {url} ({what})"))?,
                Err(e) => r.fail(&format!("unreachable: {url}: {e}"))?,
            }
        }
        // Model checks (T15, amended by T56): is each configured model
        // actually served? Keyless openai-compat selections go through the
        // unauthenticated listing (list_models_keyless: cannot touch a key
        // file by construction); keyed selections now get ONE
        // authenticated listing each, to their own configured endpoint,
        // and none at all when the key file is missing or empty. Both are
        // short-timeout and cached per base_url, and a failed listing is a
        // plain note, never a FAIL, because the probe above already
        // reported connectivity.
        let mut listings: std::collections::BTreeMap<String, Result<Vec<String>, String>> =
            std::collections::BTreeMap::new();
        model_check(&mut r, "", &active, &mut listings)?;
        for (name, p) in &profiles {
            if *p == active {
                continue; // the active profile: already checked above
            }
            let prefix = format!("profile \"{name}\" ");
            model_check(&mut r, &prefix, p, &mut listings)?;
        }
    }

    // Context-window checks (T22). The llama.cpp /props probe is the
    // SECOND keyless request doctor may make (same amendment contract as
    // the model listing: unauthenticated by construction, short timeout,
    // keyless openai-compat profiles only, never under --no-network).
    // Independently of the probe, a profile with NO context_window gets a
    // one-line NOTE: the T20 context advisory and the T19 tool-output
    // scaling are off without it, whatever the provider. Probes are
    // cached per base_url like the listings.
    let mut props: std::collections::BTreeMap<String, Option<u64>> =
        std::collections::BTreeMap::new();
    context_check(&mut r, "", &active, no_network, &mut props)?;
    for (name, p) in &profiles {
        if *p == active {
            continue; // the active profile: already checked above
        }
        let prefix = format!("profile \"{name}\" ");
        context_check(&mut r, &prefix, p, no_network, &mut props)?;
    }

    // T42 P5: the same shape, one level up. A window and a token cap that
    // contradict each other is a config fact, so it is checked wherever a
    // window is configured, probe or no probe.
    max_tokens_check(&mut r, "", &active)?;
    for (name, p) in &profiles {
        if *p == active {
            continue;
        }
        max_tokens_check(&mut r, &format!("profile \"{name}\" "), p)?;
    }

    // The definitions the checks below send, built once and shared so
    // every probe sends the same set. Building them enumerates the skill
    // directories (the `skill` tool rides only when one is installed,
    // D22); `session_system_prompt` enumerates them again for its skills
    // section each time it is called, so a doctor run enumerates more
    // than once.
    let memory_dir = cfg.memory.then(|| crate::memory::dir(cfg_path));
    let defs = session_tool_definitions(&cfg, &active, memory_dir.as_deref());

    // Prompt floor (T41). The ACTIVE selection only, same reason as the
    // tools-drop probe below: the offline half is cheap, but the measured
    // half POSTs, and one POST per configured profile is more than a
    // report should cost.
    // T55: what a session started HERE would load into its prompt. Doctor
    // is a diagnostic, so unlike a session it says "none" out loud.
    {
        let pi = crate::project::load(
            &std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from(".")),
            &guard,
            crate::project::cap_chars(active.context_window),
            cfg.project_instructions,
        );
        match (&pi.summary, cfg.project_instructions) {
            (Some(line), _) => r.pass(line)?,
            (None, false) => r.pass(
                "project instructions: disabled by config (project_instructions: false)",
            )?,
            (None, true) => r.pass(
                "project instructions: none here (looked for TEMUR.md, then AGENTS.md, in the repository root and the working directory)",
            )?,
        }
    }
    let mut memory = crate::memory::Loaded::default();
    if let Some(dir) = &memory_dir {
        memory = crate::memory::load(dir, &guard);
        for problem in &memory.problems {
            r.warn(problem)?;
        }
        // The WARN stands alone when a whole file, or every line, was left out.
        if !memory.skipped && (memory.summary.is_some() || memory.problems.is_empty()) {
            let line = memory.summary.as_deref().unwrap_or("memory: empty");
            r.pass(&crate::memory::cat(&[line, " (", &dir.to_string_lossy(), ")"]))?;
        }
    } else {
        r.pass("memory: disabled by config (memory: false)")?;
    }
    prompt_floor_check(&mut r, &cfg, &active, &defs, no_network, &guard, &memory.block)?;

    // Tools-drop probe (T31). The ACTIVE selection only, because unlike
    // the checks above this one POSTs, and two requests per configured
    // profile is more than a report should cost.
    let rendered = tools_drop_check(&mut r, &active, &defs, no_network)?;

    // Tool-call probe (T69 1e). Only where the tools-drop probe ran and
    // found the tools rendered: a template that drops them has no tool
    // call to shape, and that WARN already says so.
    if rendered {
        tool_call_shape_check(&mut r, &cfg, &active, &defs, &guard, &memory.block)?;
    }

    finish(r)
}

/// One context-window check (T22). Four outcomes when the /props probe
/// answered: PASS on an exact match; WARN naming both values and the
/// consequence direction on a mismatch (configured larger than the server
/// allocation means the advisory fires too late and requests can fail at
/// the real limit; smaller is safe but early); WARN suggesting the exact
/// config line when context_window is unset. No probe answer (keyed
/// profile, --no-network, or a non-llama.cpp server, all normal): a NOTE
/// when context_window is unset, silence when it is set. NOTEs and WARNs
/// never affect the exit code.
fn context_check(
    r: &mut Report<'_>,
    prefix: &str,
    p: &crate::config::ResolvedProfile,
    no_network: bool,
    props: &mut std::collections::BTreeMap<String, Option<u64>>,
) -> std::io::Result<()> {
    let probed = if !no_network && p.provider == "openai-compat" && p.api_key_file.is_none() {
        *props.entry(p.base_url.clone()).or_insert_with(|| {
            // T63 P4 (D25, Ruling T63-7): the same probe startup uses, so the
            // two never disagree about served. doctor always wants served,
            // so it asks for both halves and keeps the /props fallback
            // (T65 P3, review finding 8).
            crate::provider::probe_server_context(
                &p.base_url,
                &p.model,
                crate::provider::Wanted::ServedAndTrained,
                std::time::Duration::from_secs(crate::provider::KEYLESS_LISTING_TIMEOUT_SECS),
            )
            .served
        })
    } else {
        None
    };
    match (probed, p.context_window) {
        (Some(n), Some(c)) if c == n => r.pass(&format!(
            "{prefix}context_window {c} matches the server context allocation (n_ctx {n}) at {}",
            p.base_url
        )),
        (Some(n), Some(c)) if c > n => r.warn(&format!(
            "{prefix}context_window {c} is larger than the server context allocation (n_ctx {n}) at {}: the context advisory fires too late and requests can fail at the real limit",
            p.base_url
        )),
        (Some(n), Some(c)) => {
            // T63 P4 (D25): a small configured window also costs the full
            // profile and the larger tool-output cap, not just advisory timing.
            let below = if c < crate::config::PROMPT_AUTO_COMPACT_BELOW {
                format!(
                    "; below {} that also means the compact profile and the 8k tool-output cap",
                    crate::config::PROMPT_AUTO_COMPACT_BELOW
                )
            } else {
                String::new()
            };
            r.warn(&format!(
                "{prefix}context_window {c} is smaller than the server context allocation (n_ctx {n}) at {}: safe, but the advisory fires earlier than it needs to{below}",
                p.base_url
            ))
        }
        (Some(n), None) => r.warn(&format!(
            "{prefix}no context_window configured; the server at {} allocates n_ctx {n}: add \"context_window\": {n} to the profile",
            p.base_url
        )),
        (None, None) => writeln!(
            r.out,
            "NOTE: {prefix}no context_window configured: the context usage advisory and context-scaled tool-output caps are off for this profile"
        ),
        (None, Some(_)) => Ok(()),
    }
}

/// T42 P5: `max_tokens` larger than `context_window` (T41/v0.30.1 queue
/// item), WARN only.
///
/// Two consequences when this was written, and the second is the one
/// people miss. The context advisory's second arm was
/// `window - used < max_tokens`, which is true by construction whenever
/// the cap exceeds the whole window: the advisory then fired on the FIRST
/// response of every session, at any usage, and said `/compact` about a
/// window that is barely touched. Seen live on 2026-08-30 in the v0.30.1
/// smoke (step 3e), where the anthropic default `max_tokens` of 32000 rode
/// along on an openai-compat profile that never named its own, against a
/// 12,288-token local window. Underneath that, every request reserves
/// more completion than the server can hold at all.
///
/// Since T69 (C2) the first consequence holds for a reasoning model id
/// only: for any other id the arm reserves at most a quarter of the
/// window. The WARN therefore states the second consequence alone, which
/// is true for every id.
///
/// Never a FAIL: it is a live-able configuration, it is exactly what a
/// hand-written local config falls into, and doctor's exit code is for
/// things that are broken. Silent when the two are consistent, and silent
/// when no window is configured, since there is then nothing to compare
/// against (the context check above already says so in that case).
///
/// T66 P3: then, for an openai-compat selection whose model id looks like a
/// reasoning model, whether the cap leaves room to think
/// ([`crate::config::reasoning_max_tokens`]) and whether the window is big
/// enough to raise it. Anthropic and the rest stay silent: their thinking
/// has its own budget.
fn max_tokens_check(
    r: &mut Report<'_>,
    prefix: &str,
    p: &crate::config::ResolvedProfile,
) -> std::io::Result<()> {
    if let Some(window) = p.context_window {
        if u64::from(p.max_tokens) > window {
            r.warn(&format!(
                "{prefix}max_tokens {} is larger than context_window {window}: every request reserves more output than the window can hold; lower max_tokens below {window} or raise context_window",
                p.max_tokens
            ))?;
        }
    }
    if p.provider != "openai-compat" || !crate::config::looks_like_reasoning_model(&p.model) {
        return Ok(());
    }
    let (m, n) = (&p.model, p.max_tokens);
    let want = crate::config::reasoning_max_tokens(p.context_window);
    let mut warned = false;
    if n < want {
        r.warn(&format!(
            "{prefix}model {m} looks like a reasoning model and max_tokens is {n}: its thinking counts against that cap; set \"max_tokens\": {want} in config.json"
        ))?;
        warned = true;
    }
    if let Some(w) = p.context_window.filter(|w| *w < 32768) {
        r.warn(&format!(
            "{prefix}model {m} looks like a reasoning model and the context window is {w}: start llama-server with -c 32768 or more, then set \"context_window\" and \"max_tokens\" to match"
        ))?;
        warned = true;
    }
    if !warned {
        r.pass(&format!(
            "{prefix}model {m} looks like a reasoning model; max_tokens {n} covers its thinking"
        ))?;
    }
    Ok(())
}

/// The tool definitions a real session would send, for the tools-drop
/// probe (T34). Construction mirrors startup exactly: the same skill-dir
/// resolution (env override, else config, else the built-in defaults) and
/// the selection's own resolved prompt profile, because the profile
/// decides which description set goes on the wire and therefore what the
/// server has to render.
///
/// The `skill` tool rides only when at least one skill is installed, by the
/// same rule as startup ([`crate::tools::Registry::for_session`] over the
/// same enumeration), so a machine with no skills installed probes without
/// it, as its sessions run without it.
fn session_tool_definitions(
    cfg: &Config,
    p: &crate::config::ResolvedProfile,
    memory_dir: Option<&Path>,
) -> Vec<crate::provider::ToolDef> {
    let skill_override = std::env::var("TEMUR_SKILLS_DIR")
        .or_else(|_| std::env::var("OPENCODE_SKILLS_DIR"))
        .ok()
        .or_else(|| cfg.skills_dir.clone());
    let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    let skill_dirs =
        crate::skills::skill_dirs(skill_override.as_deref(), &cwd, home.as_deref());
    let installed = crate::skills::enumerate(&skill_dirs);
    let mut registry =
        crate::tools::Registry::for_session(skill_dirs, &installed).with_profile(p.prompt_profile);
    if let Some(dir) = memory_dir {
        registry = registry.with_memory(dir.to_path_buf());
    }
    registry.definitions()
}

/// The system prompt a session would send for this selection, assembled
/// exactly as main's `rebuild_system` closure assembles it: the config
/// override wins in either profile, `{cwd}` is the real working
/// directory, and the skills section is appended. Doctor cannot call that
/// closure (it lives in the binary, over locals main owns), so it rebuilds
/// from the same three ingredients; [`crate::prompt`] holds the templates
/// so at least the text itself cannot drift between the two.
fn session_system_prompt(
    cfg: &Config,
    p: &crate::config::ResolvedProfile,
    guard: &crate::tools::KeyGuard,
    memory: &str,
) -> String {
    let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    // Doctor has no --mock. A malformed TEMUR_TODAY falls back to the clock
    // here as it does in a session, and the session is where it is reported.
    let (date, _) =
        crate::prompt::prompt_date(false, std::env::var("TEMUR_TODAY").ok().as_deref(), now);
    let base = cfg.system_prompt.clone().unwrap_or_else(|| {
        crate::prompt::render(
            crate::prompt::system_prompt_template(p.prompt_profile),
            &cwd.display().to_string(),
            &date,
        )
    });
    let skill_override = std::env::var("TEMUR_SKILLS_DIR")
        .or_else(|_| std::env::var("OPENCODE_SKILLS_DIR"))
        .ok()
        .or_else(|| cfg.skills_dir.clone());
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    let skill_dirs =
        crate::skills::skill_dirs(skill_override.as_deref(), &cwd, home.as_deref());
    // T55: the project block is part of the real prefix, so a floor that
    // left it out would under-report what a turn actually costs.
    let project = crate::project::load(
        &cwd,
        guard,
        crate::project::cap_chars(p.context_window),
        cfg.project_instructions,
    );
    crate::prompt::assemble(
        &base,
        crate::skills::system_prompt_section(&crate::skills::enumerate(&skill_dirs)).as_deref(),
        &(project.block + memory),
    )
}

/// Fraction of the context window the prompt floor may occupy before the
/// floor check WARNs. 40% is where F6's measurements stop being a tax and
/// start being the budget: the full profile's 6,991 tokens are 57% of a
/// 12,288-token window, which is the configuration desktop experiments 3
/// and 4 watched exhaust itself.
const PROMPT_FLOOR_WARN_PERCENT: u64 = 40;

/// Bytes-to-tokens divisor for the offline estimate. Deliberately crude
/// and deliberately named: see [`PROMPT_FLOOR_ESTIMATE_NOTE`] for what it
/// gets wrong and by how much.
const PROMPT_FLOOR_CHARS_PER_TOKEN: u64 = 4;

/// The offline half of the floor, in one place so the check and the tie
/// test that guards [`crate::config::PROMPT_AUTO_COMPACT_BELOW`] cannot
/// measure it differently: system-prompt bytes plus definition bytes
/// (description text and the serialized schema, which is what goes on the
/// wire), over [`PROMPT_FLOOR_CHARS_PER_TOKEN`].
fn floor_estimate(system: &str, defs: &[crate::provider::ToolDef]) -> u64 {
    let tool_bytes: u64 = defs
        .iter()
        .map(|d| {
            d.description.len() as u64
                + serde_json::to_string(&d.input_schema)
                    .map(|s| s.len() as u64)
                    .unwrap_or(0)
        })
        .sum();
    (system.len() as u64 + tool_bytes).div_ceil(PROMPT_FLOOR_CHARS_PER_TOKEN)
}

/// What the estimate is worth, printed only when an estimate is the
/// number being reported.
///
/// The note deliberately does NOT quote an error percentage or a
/// direction. The calibration is re-measured whenever the prefix
/// changes, because a stale reference is worse than none: T53's D22
/// sentence moved both templates, and T54's `spreadsheet` definition
/// moved both again, T63's date line moved both a third time, and the
/// `memory` tool a fourth.
/// Current figures (2026-12-30, Qwen3-4B-Instruct-2507 Q4_K_M,
/// `context_window` 12288, cwd /home/dev/temur-desktop, no skills
/// installed, nothing saved in memory): 7,630 counted tokens for the full
/// profile and 2,876 for the compact one, both the request rendered by
/// llama.cpp `server-b10438` (`/apply-template`) and counted by its
/// `/tokenize`. On 2026-12-22 they were 7,264 and 2,650, which that method
/// gives again for v0.49.3; a full prefill then took 294 s on a CPU, just
/// inside the 300 s probe bound, so a slower CPU server may not answer the
/// measured line in time. On 2026-10-27 they were
/// 7,501 and 3,267; since then the skill tool is offered only when a skill
/// is installed, some tool texts grew, and the compact profile dropped
/// todowrite and todoread (562 tokens). On 2026-09-14 they were 7,448
/// and 3,220, and the build without the date line counted 7,430 and 3,202,
/// so the line costs 18 tokens in each profile. That cwd is a short path; a
/// longer working directory raises both figures. Earlier references:
/// 2026-09-08's 7,433 and 3,205, T53's 6,972 and 2,744, and F6's pre-T53
/// 6,991 and 2,763 (RUNBOOK, 2026-08-29). The +461 both profiles gained
/// between T53 and 2026-09-08 is one tool definition, and it is the same
/// number twice because the compact profile then trimmed DESCRIPTIONS and
/// did not drop tools. The full profile's definitions are pinned by
/// tests/full_profile_bytes.rs. Against the current full figure this
/// estimator reads 7,785 with the same binary and cwd, i.e. 2.0% HIGH, and
/// against the compact one 2,562, i.e. 10.9% low: the
/// estimate and the count weigh the same bytes but chars/4 is not
/// tokenization, and a different cwd path or skill set moves both.
/// Anyone who wants the real number can have it, from the measured
/// line, for one request.
const PROMPT_FLOOR_ESTIMATE_NOTE: &str =
    "NOTE: that estimate is prompt bytes divided by 4, which is not tokenization: expect it to be off by some percent in either direction. A networked run against a keyless openai-compat server reports a measured figure instead. Reference measurement (2026-12-30, llama.cpp, Qwen3-4B-Instruct-2507, measured from a short working-directory path; a longer one raises both): 7,630 tokens for the full profile, 2,876 for the compact one.";

/// What moves the number, printed with every floor line, measured or not.
/// Both ingredients are things the reader can change and neither is
/// obvious from the number alone.
const PROMPT_FLOOR_INPUTS_NOTE: &str =
    "NOTE: the prompt floor moves with the length of the cwd path and the number of installed skills, both of which ride in the system prompt";

/// The prompt floor (T41): how much of the context window is spent before
/// the user's first word.
///
/// T40 finding F6 measured temur's own floor at 6,991 tokens on the full
/// profile and 2,763 on the compact one. On a 12,288-token local server
/// that is 57% of the window gone before the task starts, and desktop
/// experiments 3 and 4 found context exhaustion to be the dominant
/// Terminal-Bench failure mode at those sizes. The number is knowable
/// offline and cheap to measure exactly, so doctor reports it.
///
/// Two halves. The ESTIMATE always runs: system prompt bytes plus tool
/// description and schema bytes, divided by
/// [`PROMPT_FLOOR_CHARS_PER_TOKEN`]. It is honest about being an estimate
/// because chars/4 is not tokenization. The MEASURED half runs under the
/// same gate as the tools-drop probe (keyless openai-compat, network on)
/// and asks the server that will actually serve this session: one POST,
/// one generated token, carrying the real system prompt and the real
/// definitions. When it answers, its number is the one judged; when it
/// does not, doctor names the outcome and falls back to the estimate,
/// rather than letting the estimate stand under a line that announced a
/// measurement.
///
/// Reports the ACTIVE selection only, and never FAILs: a floor that is
/// too large is a configuration to change, not a broken install.
fn prompt_floor_check(
    r: &mut Report<'_>,
    cfg: &Config,
    p: &crate::config::ResolvedProfile,
    defs: &[crate::provider::ToolDef],
    no_network: bool,
    guard: &crate::tools::KeyGuard,
    memory: &str,
) -> std::io::Result<()> {
    use crate::provider::ProbeOutcome;
    let system = session_system_prompt(cfg, p, guard, memory);
    let estimate = floor_estimate(&system, defs);

    // The measured half, under the tools-drop gate. Anything short of a
    // usable count (keyed selection, --no-network, a server that refuses
    // or reports no usage) falls back to the estimate, which is why the
    // estimate is computed first and unconditionally.
    let probe_gate = !no_network && p.provider == "openai-compat" && p.api_key_file.is_none();
    let measured = if probe_gate {
        // This request carries the system prompt AND every definition, so
        // it is the largest prefill doctor asks for and it runs first. Say
        // so and flush before going quiet for it, exactly as the
        // tools-drop check does for its own pair.
        writeln!(
            r.out,
            "NOTE: measuring the prompt floor against the server; on a CPU-only server this is a large prefill (up to {}s)",
            crate::provider::TOOLS_DROP_PROBE_TIMEOUT_SECS
        )?;
        let _ = r.out.flush();
        let outcome = crate::provider::probe_prompt_tokens(
            &p.base_url,
            &p.model,
            Some(defs),
            Some(&system),
            std::time::Duration::from_secs(crate::provider::TOOLS_DROP_PROBE_TIMEOUT_SECS),
        );
        // Having announced a measurement, say when it did not happen.
        // Otherwise the estimate line below reads as the measurement the
        // NOTE above promised, and the slowest case is exactly the one
        // that NOTE warns about: a CPU-only server that cannot prefill
        // the system prompt and every definition inside the bound. Same
        // shape as the tools-drop probe's own inconclusive arm.
        let why = match &outcome {
            ProbeOutcome::Ok(_) => None,
            ProbeOutcome::Unreachable => Some(format!(
                "the server at {} did not answer within {}s (a slow local server may need longer to prefill the system prompt and every definition)",
                p.base_url,
                crate::provider::TOOLS_DROP_PROBE_TIMEOUT_SECS
            )),
            ProbeOutcome::HttpError { status, message } => Some(format!(
                "the server at {} rejected the request (HTTP {status}: {message})",
                p.base_url
            )),
            ProbeOutcome::NoUsage => Some(format!(
                "the server at {} reported no usable prompt_tokens",
                p.base_url
            )),
        };
        if let Some(why) = why {
            writeln!(
                r.out,
                "NOTE: prompt floor measurement inconclusive: {why}; the figure below is the estimate"
            )?;
        }
        match outcome {
            ProbeOutcome::Ok(n) => Some(n),
            _ => None,
        }
    } else {
        None
    };
    if no_network {
        writeln!(r.out, "SKIP: prompt floor measurement (--no-network)")?;
    }

    let (kind, tokens, tilde) = match measured {
        Some(n) => ("measured", n, ""),
        None => ("estimate", estimate, "~"),
    };
    let Some(window) = p.context_window else {
        // Nothing to compare against: report the number and say why there
        // is no verdict, rather than inventing a window to divide by.
        writeln!(
            r.out,
            "NOTE: prompt floor ({kind}): {tilde}{tokens} tokens; no context_window is configured, so there is nothing to compare it against"
        )?;
        return floor_notes(r, measured.is_none());
    };
    let percent = tokens.saturating_mul(100) / window.max(1);
    let line = format!(
        "prompt floor ({kind}): {tilde}{tokens} tokens; window {window}; {percent}% of the window"
    );
    if percent < PROMPT_FLOOR_WARN_PERCENT {
        r.pass(&line)?;
    } else if p.prompt_profile == crate::tools::PromptProfile::Compact {
        // Already on the small prompts and still over the line: the knob
        // this check usually points at is spent, so point at the other one.
        r.warn(&format!(
            "{line} is spent before the task starts, and the compact profile is ALREADY active: raise context_window, or serve a model with a larger window"
        ))?;
    } else {
        r.warn(&format!(
            "{line} is spent before the task starts; set prompt_profile to \"compact\" or raise context_window"
        ))?;
    }
    floor_notes(r, measured.is_none())
}

/// The trailing notes for one floor line: what moves the number, always,
/// and what the estimate gets wrong, only when the number IS an estimate.
fn floor_notes(r: &mut Report<'_>, estimated: bool) -> std::io::Result<()> {
    if estimated {
        writeln!(r.out, "{PROMPT_FLOOR_ESTIMATE_NOTE}")?;
    }
    writeln!(r.out, "{PROMPT_FLOOR_INPUTS_NOTE}")
}

/// The tools-drop probe (T31, widened by T34). llama.cpp's `--jinja` mode
/// SILENTLY drops the tools array when the model's chat template has no
/// tool support: the request returns HTTP 200, the server logs nothing, and
/// the response carries no signal at all, so every tool call the agent
/// could make simply never happens. Confirmed on b10423-a94d563ed on
/// 2026-08-14: gemma-3-4b 10/10, Phi-4-mini 4/4 and SmolLM2 31/31
/// prompt_tokens with and without a tools array, against a Qwen3-4B control
/// that moved. Tracked upstream at ggml-org/llama.cpp#27129. This probe
/// reproduced those three counts live on 2026-08-15 across ten served
/// models (T32 P2).
///
/// temur can see what the server will not say: send the same tiny
/// completion twice, once bare and once with tools, and compare the
/// prompt-token counts. A template that rendered the tools MUST cost more
/// prompt tokens; identical counts mean the array went nowhere.
///
/// T34 sends temur's REAL tool definitions, not one synthetic minimal
/// tool. The synthetic version answered the wrong question: on 2026-08-17
/// a Hermes-2-Pro template probed PASS (221 -> 290 prompt_tokens) and then
/// HTTP 400d on every real request, because rendering temur's actual
/// schemas threw inside the template and the toy schema never did. A probe
/// that carries what a turn carries catches that class immediately, which
/// is the third arm below.
///
/// Costs two requests of ~1 generated token each, and only ever runs for
/// the ACTIVE selection, on a keyless openai-compat endpoint, with network
/// checks enabled. Never FAILs: a degraded server is a known world, and
/// doctor stays honest but calm.
///
/// Returns whether the probe ran and found the tools rendered (its PASS
/// arm), which is the gate for [`tool_call_shape_check`].
fn tools_drop_check(
    r: &mut Report<'_>,
    p: &crate::config::ResolvedProfile,
    defs: &[crate::provider::ToolDef],
    no_network: bool,
) -> std::io::Result<bool> {
    use crate::tools_drop::Verdict;
    if no_network || p.provider != "openai-compat" || p.api_key_file.is_some() {
        return Ok(false);
    }
    let timeout =
        std::time::Duration::from_secs(crate::provider::TOOLS_DROP_PROBE_TIMEOUT_SECS);
    // The second request makes the server prefill every tool definition, so
    // on a CPU-only local server this check is the slow one (measured 106s,
    // 2026-08-18). Say so before going quiet for it, rather than after.
    let bytes: usize = defs.iter().map(|d| d.description.len()).sum();
    writeln!(
        r.out,
        "NOTE: tools-drop probe: sending {} tool definitions (~{}KB) to {}; a local server must prefill all of it, which can take minutes the first time",
        defs.len(),
        bytes / 1024,
        p.base_url
    )?;
    let _ = r.out.flush();
    let bare = crate::provider::probe_prompt_tokens(&p.base_url, &p.model, None, None, timeout);
    let with_tools =
        crate::provider::probe_prompt_tokens(&p.base_url, &p.model, Some(defs), None, timeout);
    // The classification is shared with the session-start warning
    // (T69 1d); only the wording below is doctor's.
    let verdict = crate::tools_drop::verdict(bare, with_tools);
    let rendered = matches!(verdict, Verdict::Rendered { .. });
    match verdict {
        Verdict::Dropped { tokens: a } => r.warn(&format!(
            "the server at {} appears to drop tool definitions for \"{}\" (prompt_tokens {a} with and without temur's tools): the chat template has no tool support, so tool calls can silently never happen",
            p.base_url, p.model
        )),
        Verdict::Rendered { bare: a, with_tools: b } => r.pass(&format!(
            "the server at {} renders temur's tool definitions for \"{}\" (prompt_tokens {a} without tools, {b} with)",
            p.base_url, p.model
        )),
        // The Hermes catch: the server is alive and answers a bare
        // completion, and rejects the request the moment temur's real tool
        // definitions are attached. Every turn this session makes will fail
        // exactly here, so the server's own words are worth repeating.
        Verdict::Rejected { status, message } => r.warn(&format!(
            "the server at {} rejected temur's tool definitions for \"{}\" (HTTP {status}: {message}): every turn that sends tools will fail the same way",
            p.base_url, p.model
        )),
        // A bare request that answered and a with-tools request that never
        // did is almost always the prefill above running past the bound,
        // not a dead server: say which, so nobody reads it as "no signal".
        Verdict::Unanswered => writeln!(
            r.out,
            "NOTE: tools-drop probe at {} inconclusive: the server answered a bare completion but not the one carrying temur's tools within {}s (a slow local server may need longer to prefill them)",
            p.base_url,
            crate::provider::TOOLS_DROP_PROBE_TIMEOUT_SECS
        ),
        Verdict::NoSignal => writeln!(
            r.out,
            "NOTE: tools-drop probe at {} skipped: the server reported no usable prompt_tokens",
            p.base_url
        ),
    }?;
    Ok(rendered)
}

/// The tool-call probe's transport: the chat transport with the probe's
/// own bounds, and no re-send. The shared retry policy lives inside the
/// provider and re-sends a retryable failure up to twice; a probe that
/// carries the whole prompt should ask once. A retryable failure sets the
/// probe's own cancel token, and the retry loop returns the pending error
/// unchanged when it sees the token during its wait, so the NOTE quotes
/// what the server said. The wait must exist for that: with
/// `Retry-After: 0` the loop skips it, meets the token at the top of the
/// next attempt and answers "interrupted by user" in place of the
/// server's words. So a status error goes back without its `Retry-After`
/// and the loop takes its own backoff, which the token ends at once. A
/// failure that is not retryable is left alone, which keeps the
/// provider's one token-cap-name retry (D19) working.
struct OneShotTransport {
    inner: crate::provider::openai_compat::transport::HttpTransport,
    cancel: crate::cancel::CancelToken,
}

impl crate::provider::transport::Transport for OneShotTransport {
    fn post_stream(
        &self,
        url: &str,
        api_key: &str,
        body: &str,
    ) -> Result<Box<dyn std::io::Read>, crate::provider::transport::TransportError> {
        use crate::provider::transport::TransportError;
        match self.inner.post_stream(url, api_key, body) {
            Err(e) if e.retryable() => {
                self.cancel.set();
                Err(match e {
                    TransportError::Status { code, body, .. } => TransportError::Status {
                        code,
                        retry_after: None,
                        body,
                    },
                    other => other,
                })
            }
            res => res,
        }
    }
}

/// What the tool-call probe asks. Two files, so a model that writes
/// several calls in one message has a reason to. The same prompt drew the
/// rejection from both Llama models in all 30 hand-made requests of T69
/// phase 0 (arm 0b, 2026-11-17).
const TOOL_CALL_PROBE_PROMPT: &str =
    "Read a.txt and b.txt in this directory, then tell me what each file says.";

/// The response cap for the tool-call probe: room for two short calls,
/// and a bound on what a slow server is asked to generate.
const TOOL_CALL_PROBE_MAX_TOKENS: u32 = 256;

/// How a model answered the tool-call probe.
#[derive(Debug, PartialEq)]
enum ToolCallShape {
    /// At least one call arrived through the tool interface with
    /// arguments that parsed and are not empty.
    Native,
    /// The server rejected the output after delivering whole calls, and
    /// the provider kept them (T69 1c).
    Kept,
    /// The server rejected the output and delivered no whole call.
    Rejected,
    /// No call through the interface; the text holds one the text-call
    /// recovery recognizes.
    TextCall,
    /// An answer with no call of either kind.
    NoCall,
    /// Anything else: the provider's error text, or doctor's own words
    /// for an answer whose only tool calls were cut or empty.
    Inconclusive(String),
}

/// Pure, so each arm is testable without a server. `kept` is whether the
/// provider raised its kept-call notice during the stream.
fn classify_tool_call_probe(
    result: &Result<crate::provider::ResponseMessage, crate::provider::ProviderError>,
    kept: bool,
    tool_names: &[String],
) -> ToolCallShape {
    use crate::provider::{ContentBlock, ProviderError};
    match result {
        Ok(_) if kept => ToolCallShape::Kept,
        Ok(msg) => {
            // A call whose arguments did not parse (`input_raw` is set)
            // was cut, most likely by the probe's own token cap. It shows
            // the model reached for the interface and nothing more.
            //
            // A call with no arguments at all is not a PASS either. The
            // probe asks for a read, which needs one, and a call cut right
            // after its name reaches this function as an empty object: the
            // provider maps empty raw arguments to `{}`, so a literal `{}`
            // from the model cannot be told apart here and gets the same
            // NOTE.
            let (mut cut, mut empty) = (false, false);
            for b in &msg.content {
                match b {
                    ContentBlock::ToolUse { input_raw: None, input, .. } => {
                        if input.as_object().is_some_and(|o| o.is_empty()) {
                            empty = true;
                        } else {
                            return ToolCallShape::Native;
                        }
                    }
                    ContentBlock::ToolUse { .. } => cut = true,
                    _ => {}
                }
            }
            if cut {
                return ToolCallShape::Inconclusive(
                    "the answer ended inside a tool call, before its arguments were complete"
                        .into(),
                );
            }
            if empty {
                return ToolCallShape::Inconclusive(
                    "the answer held a tool call with no arguments".into(),
                );
            }
            let text: String = msg
                .content
                .iter()
                .filter_map(|b| match b {
                    ContentBlock::Text { text } => Some(text.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n");
            if crate::agent::recover::detect_text_tool_call(&text, tool_names) {
                ToolCallShape::TextCall
            } else {
                ToolCallShape::NoCall
            }
        }
        Err(ProviderError::Api { message, .. })
            if message.contains(crate::provider::openai_compat::PEG_NATIVE_REJECT) =>
        {
            ToolCallShape::Rejected
        }
        Err(e) => ToolCallShape::Inconclusive(e.to_string()),
    }
}

/// The tool-call probe (T69 1e). The tools-drop probe shows that the
/// template renders the tools. It does not show what happens when the
/// model answers with them, and the all-models dogfood of 2026-11-16 had
/// two families at 0/24 under a green doctor: Llama 3.1 and 3.2, whose
/// output the server's parser rejected, and Qwen2.5-Coder, which wrote
/// its calls as JSON text.
///
/// One streamed request through the real openai-compat provider, with the
/// session's system prompt and tool definitions and a prompt that invites
/// two steps, capped at [`TOOL_CALL_PROBE_MAX_TOKENS`]. Keyless by
/// construction: the caller is gated on a keyless openai-compat selection
/// and the provider is built with no key, so no auth header is sent.
/// Nothing is executed; the answer is only classified. Never FAILs, the
/// same rule as the tools-drop probe. One answer is one sample: a model
/// that passes here can still be rejected on another prompt.
///
/// Bounds: the same [`crate::provider::TOOLS_DROP_PROBE_TIMEOUT_SECS`] the
/// two older probes allow, here for the response head and again between
/// stream reads, and no re-send (see [`OneShotTransport`]).
fn tool_call_shape_check(
    r: &mut Report<'_>,
    cfg: &Config,
    p: &crate::config::ResolvedProfile,
    defs: &[crate::provider::ToolDef],
    guard: &crate::tools::KeyGuard,
    memory: &str,
) -> std::io::Result<()> {
    use crate::provider::{ContentBlock, Provider, RequestMessage, Role, StreamEvent};
    writeln!(
        r.out,
        "NOTE: tool-call probe: asking \"{}\" at {} for a two-step answer (up to {} generated tokens; waits up to {}s for the server)",
        p.model,
        p.base_url,
        TOOL_CALL_PROBE_MAX_TOKENS,
        crate::provider::TOOLS_DROP_PROBE_TIMEOUT_SECS
    )?;
    let _ = r.out.flush();
    let cancel = crate::cancel::CancelToken::new();
    let bound = std::time::Duration::from_secs(crate::provider::TOOLS_DROP_PROBE_TIMEOUT_SECS);
    let provider = crate::provider::openai_compat::OpenAiCompatProvider::new(
        p.base_url.clone(),
        None,
        p.max_tokens_parameter.unwrap_or_default(),
        Box::new(OneShotTransport {
            inner: crate::provider::openai_compat::transport::HttpTransport::with_timeouts(
                std::time::Duration::from_secs(crate::provider::transport::CHAT_CONNECT_TIMEOUT_SECS),
                bound,
                bound,
            ),
            cancel: cancel.clone(),
        }),
    );
    let req = crate::provider::ChatRequest {
        model: p.model.clone(),
        max_tokens: TOOL_CALL_PROBE_MAX_TOKENS,
        system: Some(session_system_prompt(cfg, p, guard, memory)),
        thinking: false,
        temperature: None,
        top_p: None,
        messages: vec![RequestMessage {
            role: Role::User,
            content: vec![ContentBlock::Text {
                text: TOOL_CALL_PROBE_PROMPT.into(),
            }],
        }],
        tools: defs.to_vec(),
    };
    let mut kept = false;
    let result = provider.stream(
        &req,
        &mut |ev| {
            if let StreamEvent::Notice(n) = &ev {
                if n.starts_with(crate::provider::openai_compat::KEPT_CALLS_NOTICE_PREFIX) {
                    kept = true;
                }
            }
        },
        &cancel,
    );
    let names: Vec<String> = defs.iter().map(|d| d.name.clone()).collect();
    match classify_tool_call_probe(&result, kept, &names) {
        ToolCallShape::Native => r.pass(&format!(
            "\"{}\" at {} answered the tool-call probe with a call through the tool interface",
            p.model, p.base_url
        )),
        ToolCallShape::Kept => r.warn(&format!(
            "the server at {} rejected part of the tool-call output of \"{}\" (several calls in one message): temur keeps the first call and goes on, and the calls after it are lost",
            p.base_url, p.model
        )),
        ToolCallShape::Rejected => r.warn(&format!(
            "the server at {} rejected the tool-call output of \"{}\" and delivered no whole call: a turn that goes this way ends on the server's error",
            p.base_url, p.model
        )),
        ToolCallShape::TextCall => r.warn(&format!(
            "\"{}\" at {} answered the tool-call probe with a call written as text, not through the tool interface; temur's text-call recovery is {}",
            p.model,
            p.base_url,
            if cfg.prose_tool_calls { "on" } else { "off (prose_tool_calls: false)" }
        )),
        ToolCallShape::NoCall => writeln!(
            r.out,
            "NOTE: tool-call probe at {} inconclusive: \"{}\" answered without a tool call",
            p.base_url, p.model
        ),
        ToolCallShape::Inconclusive(why) => writeln!(
            r.out,
            "NOTE: tool-call probe at {} inconclusive: {why}",
            p.base_url
        ),
    }
}

/// How many server ids a model-mismatch WARN prints before folding the
/// rest into a count.
const MODEL_WARN_LIST_CAP: usize = 10;

/// One model check (T15, amended by T56). PASS when the configured model
/// is in the endpoint's listing; WARN (never FAIL) when it is not, naming
/// the model and up to [`MODEL_WARN_LIST_CAP`] listed ids, because ids get
/// aliased (Ollama tags, llama.cpp path names, hosted aliases) and an
/// exact match is only advisory. Listings are cached per base_url so a
/// shared endpoint is asked once.
///
/// T15 built this on ONE UNAUTHENTICATED listing request, so that doctor
/// "cannot touch key files by construction". T56 amends that for KEYED
/// selections, deliberately. D24 watched doctor report 8 PASS / 0 FAIL
/// over a model id the key could not use, on the strength of a `SKIP:
/// model check would need an authenticated request` line, and the first
/// message then failed with a raw provider 404. So doctor may now make at
/// most ONE authenticated listing per distinct keyed base_url, to the
/// CONFIGURED endpoint only (the same place the key goes on every turn, so
/// no new trust relationship is created), through the same
/// [`crate::provider::list_models_live_with_timeout`] the `/models`
/// command uses, and never under `--no-network`. The keyless path keeps
/// T15's one request and its message strings; since v0.38.6 (S6) both
/// paths strip one leading `models/` from the configured model and from
/// every listed id before comparing, and no doctor line ever carries a
/// key byte.
///
/// Two rules keep the amendment honest.
///
/// NO KEY, NO REQUEST: when the key file is missing, empty, or not a
/// regular file, the listing is not ATTEMPTED. The decision is made here,
/// from metadata, BEFORE a connection is opened, rather than being a
/// loader failure caught afterwards; see [`no_key_no_request`].
///
/// ABSENT IS NOT INVALID: a configured id that some listed dated id
/// extends (`<id>-YYYYMMDD`, [`crate::provider::is_dated_alias`]) counts
/// as listed, and everything else absent is an advisory WARN, never a FAIL
/// and never the word "invalid". Hosted providers omit live aliases from
/// their own listings (`claude-haiku-4-5` is unlisted while
/// `claude-haiku-4-5-20251001` is listed) and proxies alias freely.
fn model_check(
    r: &mut Report<'_>,
    prefix: &str,
    p: &crate::config::ResolvedProfile,
    listings: &mut std::collections::BTreeMap<String, Result<Vec<String>, String>>,
) -> std::io::Result<()> {
    let timeout =
        std::time::Duration::from_secs(crate::provider::KEYLESS_LISTING_TIMEOUT_SECS);
    // "Keyed" is anything that would put a credential on the wire. A
    // base_url has ONE auth shape within a config, so keyed and keyless
    // answers can share the cache map without a keyless answer ever
    // standing in for an authenticated one.
    let keyed = p.provider != "openai-compat" || p.api_key_file.is_some();
    if keyed {
        if let Some(why) = no_key_no_request(p) {
            return writeln!(
                r.out,
                "NOTE: {prefix}model check at {} skipped: {why} (no request sent)",
                p.base_url
            );
        }
    }
    let outcome = listings.entry(p.base_url.clone()).or_insert_with(|| {
        if keyed {
            crate::provider::list_models_live_with_timeout(p, Some(timeout))
                .map(|entries| entries.into_iter().map(|e| e.id).collect())
                .map_err(|e| e.to_string())
        } else {
            crate::provider::list_models_keyless(&p.base_url, timeout).map_err(|e| e.to_string())
        }
    });
    // Non-2xx, timeout, bad JSON, a key file that turned unreadable
    // between the check above and the read: a plain note, never a FAIL,
    // because the probe line already reported connectivity. The listing
    // helpers build their errors from the URL and the status alone, so no
    // header and no key byte can ride along; a test asserts it.
    let ids = match outcome {
        Ok(ids) => ids,
        Err(e) => {
            return writeln!(
                r.out,
                "NOTE: {prefix}model check at {} skipped: {e}",
                p.base_url
            )
        }
    };
    // T64 P0 (R2): strip one leading `models/` on both sides, as the REPL does.
    // A listing that holds an id both with and without the prefix names
    // one model, so the stripped list keeps its first occurrence only.
    let model = crate::commands::bare_id(&p.model);
    let mut seen = std::collections::BTreeSet::new();
    let ids: Vec<&str> = ids
        .iter()
        .map(|i| crate::commands::bare_id(i))
        .filter(|i| seen.insert(*i))
        .collect();
    if ids.iter().any(|i| *i == model) {
        return if keyed {
            r.pass(&format!(
                "{prefix}model \"{}\" is in the listing at {} (one authenticated GET)",
                p.model, p.base_url
            ))
        } else {
            r.pass(&format!(
                "{prefix}model \"{}\" is in the server listing at {}",
                p.model, p.base_url
            ))
        };
    }
    // The alias rule applies to the keyed path only: the keyless listing
    // is a local server's own file names, and T15's strings are pinned.
    // The `models/` strip above is not part of that rule: since v0.38.6 it
    // applies to both paths.
    if keyed {
        if let Some(dated) =
            crate::provider::newest_dated_alias(model, ids.iter().copied())
        {
            return r.pass(&format!(
                "{prefix}model \"{}\" matches {dated} in the listing at {} (one authenticated GET)",
                p.model, p.base_url
            ));
        }
    }
    if ids.is_empty() {
        return r.warn(&format!(
            "{prefix}model \"{}\": the {} at {} lists no models",
            p.model,
            if keyed { "provider" } else { "server" },
            p.base_url
        ));
    }
    let shown: Vec<&str> = ids
        .iter()
        .take(MODEL_WARN_LIST_CAP)
        .copied()
        .collect();
    let more = if ids.len() > MODEL_WARN_LIST_CAP {
        format!(" and {} more", ids.len() - MODEL_WARN_LIST_CAP)
    } else {
        String::new()
    };
    if keyed {
        r.warn(&format!(
            "{prefix}model \"{}\" is not in the listing at {} (listed: {}{more}; advisory only, servers may alias ids)",
            p.model,
            p.base_url,
            shown.join(", ")
        ))
    } else {
        r.warn(&format!(
            "{prefix}model \"{}\" is not in the server listing at {} (server lists: {}{more}; advisory only, servers may alias ids)",
            p.model,
            p.base_url,
            shown.join(", ")
        ))
    }
}

/// The T56 no-key-no-request rule: `Some(reason)` when a KEYED model check
/// must not open a connection at all, `None` when the credential is there
/// to be read.
///
/// Metadata only, through the same [`inspect_key_file`] the key-file
/// checks use, so doctor cannot classify the same file two ways. This runs
/// BEFORE the listing rather than letting the loader fail inside it, and
/// the difference is not cosmetic: the sandbox's baked snapshots configure
/// a key path holding an EMPTY file, and a build of one of those snapshots
/// must make ZERO egress to a real provider. `--no-network` would also
/// achieve that and is the wrong tool, since it drops the reachability
/// line those proofs assert on.
fn no_key_no_request(p: &crate::config::ResolvedProfile) -> Option<String> {
    let path = match &p.api_key_file {
        Some(path) => std::path::PathBuf::from(path),
        None => match std::env::var_os("APP_SECRET_FILE") {
            Some(v) => std::path::PathBuf::from(v),
            None => {
                return Some(
                    "no api_key_file is configured and APP_SECRET_FILE is not set".to_string(),
                )
            }
        },
    };
    match inspect_key_file(&path) {
        KeyState::Missing => Some("the key file is missing".to_string()),
        KeyState::NotAFile => Some("the key file is not a regular file".to_string()),
        KeyState::Empty => Some("the key file is empty".to_string()),
        KeyState::LooseMode(_) | KeyState::Good(_) => None,
    }
}

fn finish(r: Report<'_>) -> std::io::Result<bool> {
    writeln!(
        r.out,
        "doctor: {} pass, {} warn, {} fail",
        r.passes, r.warns, r.fails
    )?;
    Ok(r.fails == 0)
}

/// Metadata-only inspection: what state is this key file in? Contents are
/// never read.
enum KeyState {
    Missing,
    NotAFile,
    Empty,
    /// Non-empty but group/other bits are set (the mode is carried).
    LooseMode(u32),
    /// Non-empty, tight mode.
    Good(u32),
}

fn inspect_key_file(path: &Path) -> KeyState {
    use std::os::unix::fs::PermissionsExt;
    let meta = match std::fs::metadata(path) {
        Ok(m) => m,
        Err(_) => return KeyState::Missing,
    };
    if !meta.is_file() {
        return KeyState::NotAFile;
    }
    if meta.len() == 0 {
        return KeyState::Empty;
    }
    let mode = meta.permissions().mode() & 0o7777;
    if mode & 0o077 != 0 {
        KeyState::LooseMode(mode)
    } else {
        KeyState::Good(mode)
    }
}

/// Emit one line for a key file. `blocking` (the active selection cannot
/// start without this file) makes problems FAILs; otherwise they are WARNs
/// (an unusable inactive profile does not block startup, but the user
/// should know before a /model switch hits it). A loose mode is advisory
/// either way: startup would still work.
fn key_file_check(
    r: &mut Report<'_>,
    prefix: &str,
    path: &Path,
    blocking: bool,
    rotate_days: u64,
) -> std::io::Result<()> {
    let label = format!("{prefix}key file {}", path.display());
    let (problem, msg) = match inspect_key_file(path) {
        KeyState::Missing => (
            true,
            format!("{label}: missing; create it and paste your key in with your editor"),
        ),
        KeyState::NotAFile => (true, format!("{label}: not a regular file")),
        KeyState::Empty => (
            true,
            format!("{label}: empty (by size); paste your key in with your editor"),
        ),
        KeyState::LooseMode(mode) => {
            r.warn(&format!(
                "{label}: mode {mode:o} allows group/other access; chmod 600 recommended"
            ))?;
            return key_rotation_check(r, prefix, path, rotate_days);
        }
        KeyState::Good(mode) => {
            r.pass(&format!(
                "{label}: present, non-empty (by size), mode {mode:o}"
            ))?;
            return key_rotation_check(r, prefix, path, rotate_days);
        }
    };
    debug_assert!(problem);
    if blocking {
        r.fail(&msg)
    } else {
        r.warn(&msg)
    }
}

/// Rotation reminder (T17 P4): WARN when a present, non-empty key file's
/// mtime is at least `rotate_days` old. mtime is metadata like mode and
/// size; contents are still never read, and the WARN never affects the
/// exit code. 0 disables; a future or unreadable mtime is a silent skip
/// (clock skew is not the user's key hygiene problem).
fn key_rotation_check(
    r: &mut Report<'_>,
    prefix: &str,
    path: &Path,
    rotate_days: u64,
) -> std::io::Result<()> {
    if rotate_days == 0 {
        return Ok(());
    }
    let Ok(meta) = std::fs::metadata(path) else {
        return Ok(());
    };
    let Ok(mtime) = meta.modified() else {
        return Ok(());
    };
    let Ok(age) = std::time::SystemTime::now().duration_since(mtime) else {
        return Ok(());
    };
    let days = age.as_secs() / 86_400;
    if days >= rotate_days {
        r.warn(&format!(
            "{prefix}key file {} unchanged for {days} days; consider rotating the key at the provider and pasting the new one (temur init --add re-prompts)",
            path.display()
        ))?;
    }
    Ok(())
}

/// Install skew (T13 F4): is the `temur` on PATH the binary that is
/// running? A stale install is a real source of confusion, since the
/// operator rebuilds, then runs a months-old copy from `~/.local/bin` and
/// sees bugs that were already fixed.
///
/// Metadata and BYTES only. This check never executes what it finds:
/// running a binary discovered on PATH is precisely what a diagnostic
/// tool must not do, so the version on the other side is inferred from
/// its contents, never asked for. Never a FAIL (a second copy is a
/// legitimate setup), and independent of `--no-network`.
///
/// Silence when there is nothing to compare: no `temur` on PATH, no
/// readable `current_exe`, or files that cannot be read.
fn install_check(r: &mut Report<'_>, probe: &InstallProbe<'_>) -> std::io::Result<()> {
    let (Some(current), Some(path_var)) = (probe.current_exe, probe.path_var) else {
        return Ok(());
    };
    // First hit wins: that is the one the shell would run.
    let Some(found) = std::env::split_paths(path_var)
        .map(|dir| dir.join("temur"))
        .find(|c| c.is_file())
    else {
        return Ok(());
    };
    let version = env!("CARGO_PKG_VERSION");
    // The same file reached by two spellings (symlink, ., relative path)
    // is not skew.
    if let (Ok(a), Ok(b)) = (
        std::fs::canonicalize(&found),
        std::fs::canonicalize(current),
    ) {
        if a == b {
            return r.pass(&format!(
                "install: the temur on PATH ({}) is this running binary (temur {version})",
                found.display()
            ));
        }
    }
    match same_bytes(&found, current) {
        None => Ok(()),
        Some(true) => r.pass(&format!(
            "install: the temur on PATH ({}) is a byte-identical copy of this running binary (temur {version})",
            found.display()
        )),
        Some(false) => {
            let (fm, cm) = (mtime_of(&found), mtime_of(current));
            let advice = match (fm, cm) {
                (Some(f), Some(c)) if c > f => "the PATH copy is the older one, so \"temur\" in a shell is a stale install: reinstall it with scripts/install.sh (which installs to ~/.local/bin)",
                (Some(f), Some(c)) if f > c => "the PATH copy is the newer one, so this session is running an older build: rebuild, or run the copy on PATH",
                _ => "reinstall with scripts/install.sh (which installs to ~/.local/bin), or rebuild, so the two agree",
            };
            r.warn(&format!(
                "install: the temur on PATH ({}) is a DIFFERENT build from the one running ({}); PATH copy modified {}, running binary modified {}: {advice}",
                found.display(),
                current.display(),
                age_phrase(fm),
                age_phrase(cm)
            ))
        }
    }
}

/// Whether two files hold identical bytes. Sizes are compared first, so
/// the common answer costs two stats and no read. `None` means one of
/// them could not be read, which is not a finding about either.
fn same_bytes(a: &Path, b: &Path) -> Option<bool> {
    let (ma, mb) = (std::fs::metadata(a).ok()?, std::fs::metadata(b).ok()?);
    // u64 deliberately (these are file sizes, not in-memory extents).
    let (la, lb): (u64, u64) = (ma.len(), mb.len());
    if la != lb {
        return Some(false);
    }
    Some(std::fs::read(a).ok()? == std::fs::read(b).ok()?)
}

fn mtime_of(p: &Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(p).ok()?.modified().ok()
}

/// Age in whole days, matching how the key-rotation reminder speaks. A
/// future or unreadable mtime is said plainly rather than guessed at.
fn age_phrase(t: Option<std::time::SystemTime>) -> String {
    match t.and_then(|t| std::time::SystemTime::now().duration_since(t).ok()) {
        Some(d) => format!("{} day(s) ago", d.as_secs() / 86_400),
        None => "at an unknown time".to_string(),
    }
}

fn sessions_dir_check(r: &mut Report<'_>, dir: &Path) -> std::io::Result<()> {
    if dir.exists() {
        if !dir.is_dir() {
            return r.fail(&format!(
                "sessions dir {}: exists but is not a directory",
                dir.display()
            ));
        }
        if writable(dir) {
            r.pass(&format!("sessions dir {}: writable", dir.display()))
        } else {
            r.fail(&format!("sessions dir {}: not writable", dir.display()))
        }
    } else {
        // Nearest existing ancestor decides whether the first save's
        // create_dir_all can succeed.
        let mut ancestor = dir.parent();
        while let Some(a) = ancestor {
            if a.as_os_str().is_empty() {
                break;
            }
            if a.exists() {
                return if a.is_dir() && writable(a) {
                    r.pass(&format!(
                        "sessions dir {}: absent, will be created on first save",
                        dir.display()
                    ))
                } else {
                    r.fail(&format!(
                        "sessions dir {}: cannot be created ({} is not a writable directory)",
                        dir.display(),
                        a.display()
                    ))
                };
            }
            ancestor = a.parent();
        }
        r.fail(&format!(
            "sessions dir {}: no existing ancestor to create it under",
            dir.display()
        ))
    }
}

/// access(2) with W_OK: a real permission answer (root squash, ACLs, ro
/// mounts) without creating anything.
fn writable(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(c) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    unsafe { libc::access(c.as_ptr(), libc::W_OK) == 0 }
}

/// Split a base_url into (https?, host, port). Hand-rolled: two schemes,
/// no dependency.
fn parse_base_url(url: &str) -> Result<(bool, String, u16), String> {
    let (https, rest) = if let Some(rest) = url.strip_prefix("https://") {
        (true, rest)
    } else if let Some(rest) = url.strip_prefix("http://") {
        (false, rest)
    } else {
        return Err(format!("unsupported scheme in {url:?} (expected http/https)"));
    };
    let authority = rest.split('/').next().unwrap_or("");
    if authority.is_empty() {
        return Err(format!("no host in {url:?}"));
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) if p.chars().all(|c| c.is_ascii_digit()) && !p.is_empty() => {
            let port: u16 = p
                .parse()
                .map_err(|_| format!("bad port {p:?} in {url:?}"))?;
            (h.to_string(), port)
        }
        _ => (
            authority.to_string(),
            if https { 443 } else { 80 },
        ),
    };
    if host.is_empty() {
        return Err(format!("no host in {url:?}"));
    }
    Ok((https, host, port))
}

/// TCP connect, plus a full TLS handshake for https. Returns a short
/// description of what was proven. Never sends an HTTP request.
fn probe(url: &str) -> Result<&'static str, String> {
    use std::net::ToSocketAddrs;
    let (https, host, port) = parse_base_url(url)?;
    let addrs: Vec<_> = (host.as_str(), port)
        .to_socket_addrs()
        .map_err(|e| format!("DNS resolution failed: {e}"))?
        .collect();
    let addr = addrs
        .first()
        .ok_or_else(|| "DNS resolved to no addresses".to_string())?;
    let timeout = std::time::Duration::from_secs(PROBE_TIMEOUT_SECS);
    let mut tcp = std::net::TcpStream::connect_timeout(addr, timeout)
        .map_err(|e| format!("TCP connect failed: {e}"))?;
    if !https {
        return Ok("TCP connect");
    }
    tcp.set_read_timeout(Some(timeout)).ok();
    tcp.set_write_timeout(Some(timeout)).ok();
    rustls::crypto::ring::default_provider().install_default().ok();
    let roots = rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    let tls_cfg = std::sync::Arc::new(
        rustls::ClientConfig::builder()
            .with_root_certificates(roots)
            .with_no_client_auth(),
    );
    let server_name = rustls::pki_types::ServerName::try_from(host.clone())
        .map_err(|e| format!("bad TLS server name {host:?}: {e}"))?;
    let mut conn = rustls::ClientConnection::new(tls_cfg, server_name)
        .map_err(|e| format!("TLS setup failed: {e}"))?;
    while conn.is_handshaking() {
        conn.complete_io(&mut tcp)
            .map_err(|e| format!("TLS handshake failed: {e}"))?;
    }
    Ok("TCP connect + TLS handshake")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_url_parsing_covers_schemes_ports_and_paths() {
        assert_eq!(
            parse_base_url("http://127.0.0.1:8080/v1").unwrap(),
            (false, "127.0.0.1".into(), 8080)
        );
        assert_eq!(
            parse_base_url("https://api.anthropic.com").unwrap(),
            (true, "api.anthropic.com".into(), 443)
        );
        assert_eq!(
            parse_base_url("https://api.openai.com/v1").unwrap(),
            (true, "api.openai.com".into(), 443)
        );
        assert_eq!(
            parse_base_url("http://10.0.0.2:11434/v1").unwrap(),
            (false, "10.0.0.2".into(), 11434)
        );
        assert!(parse_base_url("ftp://x").is_err());
        assert!(parse_base_url("https://").is_err());
    }

    // --------------------------------------- T15: model checks (hermetic)

    /// Canned HTTP server on 127.0.0.1 that answers every GET with `body`
    /// and tolerates request-less connections (the reachability probe is a
    /// bare TCP connect). The detached accept loop dies with the test
    /// process.
    fn canned_server(body: &'static str) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                use std::io::{Read, Write};
                let mut req = Vec::new();
                let mut buf = [0u8; 1024];
                loop {
                    match stream.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            req.extend_from_slice(&buf[..n]);
                            if req.windows(4).any(|w| w == b"\r\n\r\n") {
                                break;
                            }
                        }
                    }
                }
                if req.starts_with(b"GET ") {
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(response.as_bytes());
                }
            }
        });
        format!("http://127.0.0.1:{port}/v1")
    }

    /// Path-aware sibling of [`canned_server`] for the T22 context checks:
    /// `GET /props` answers `props_body`, every other GET answers `body`.
    fn canned_server_with_props(body: &'static str, props_body: &'static str) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                use std::io::{Read, Write};
                let mut req = Vec::new();
                let mut buf = [0u8; 1024];
                loop {
                    match stream.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            req.extend_from_slice(&buf[..n]);
                            if req.windows(4).any(|w| w == b"\r\n\r\n") {
                                break;
                            }
                        }
                    }
                }
                let head = String::from_utf8_lossy(&req);
                if head.starts_with("GET ") {
                    let picked = if head.starts_with("GET /props ") {
                        props_body
                    } else {
                        body
                    };
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{picked}",
                        picked.len()
                    );
                    let _ = stream.write_all(response.as_bytes());
                }
            }
        });
        format!("http://127.0.0.1:{port}/v1")
    }

    /// Path- and method-aware sibling for the T31 tools-drop probe: POST
    /// answers `with_tools` when the request body carries a tools array and
    /// `bare` when it does not, every GET answers `models_body`. Reads the
    /// whole declared body, since the tools array is the thing under test.
    fn canned_server_with_completions(
        models_body: &'static str,
        bare: &'static str,
        with_tools: &'static str,
    ) -> String {
        canned_server_with_completions_ex(models_body, bare, "HTTP/1.1 200 OK", with_tools).0
    }

    /// [`canned_server_with_completions`] with the two things the T34 arms
    /// need: a settable status line for the WITH-TOOLS response (the Hermes
    /// case is a 400 on that request alone, while the bare one succeeds),
    /// and a capture of every POST body, so a test can assert what temur
    /// actually put on the wire rather than only what came back.
    ///
    /// An EMPTY `with_tools_status` drops that connection without
    /// answering, which is what a probe running past its bound looks like
    /// from this side, without a test having to wait for the real one.
    fn canned_server_with_completions_ex(
        models_body: &'static str,
        bare: &'static str,
        with_tools_status: &'static str,
        with_tools: &'static str,
    ) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        canned_server_with_stream(models_body, bare, with_tools_status, with_tools, None)
    }

    /// [`canned_server_with_completions_ex`] plus the T69 tool-call probe's
    /// answer: a request with `"stream":true` gets `stream_body` (a status
    /// line and the body, SSE text on a 200) when one is given. With `None` a streamed request gets the
    /// with-tools JSON like any other request carrying tools, which the
    /// provider reads as an empty stream.
    fn canned_server_with_stream(
        models_body: &'static str,
        bare: &'static str,
        with_tools_status: &'static str,
        with_tools: &'static str,
        stream_body: Option<(&'static str, &'static str)>,
    ) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let posts = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = std::sync::Arc::clone(&posts);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                use std::io::{Read, Write};
                let mut req = Vec::new();
                let mut buf = [0u8; 1024];
                loop {
                    match stream.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            req.extend_from_slice(&buf[..n]);
                            let Some(h) = req.windows(4).position(|w| w == b"\r\n\r\n") else {
                                continue;
                            };
                            let head =
                                String::from_utf8_lossy(&req[..h]).to_ascii_lowercase();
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
                if text.is_empty() {
                    continue; // the reachability probe: a bare TCP connect
                }
                let (status, picked) = if text.starts_with("POST ") {
                    seen.lock().unwrap().push(text.clone());
                    if let (true, Some(answer)) = (text.contains("\"stream\":true"), stream_body) {
                        answer
                    } else if text.contains("\"tools\"") {
                        if with_tools_status.is_empty() {
                            continue; // answer nothing: the stream drops here
                        }
                        (with_tools_status, with_tools)
                    } else {
                        ("HTTP/1.1 200 OK", bare)
                    }
                } else {
                    ("HTTP/1.1 200 OK", models_body)
                };
                let response = format!(
                    "{status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{picked}",
                    picked.len()
                );
                let _ = stream.write_all(response.as_bytes());
            }
        });
        (format!("http://127.0.0.1:{port}/v1"), posts)
    }

    /// Run doctor over a literal config in a tempdir, capturing output.
    fn doctor_over(config: &str, no_network: bool) -> (bool, String) {
        let tmp = tempfile::tempdir().unwrap();
        let cfg_path = tmp.path().join("config.json");
        std::fs::write(&cfg_path, config).unwrap();
        let mut out: Vec<u8> = Vec::new();
        let healthy = run(&cfg_path, no_network, &mut out).unwrap();
        (healthy, String::from_utf8(out).unwrap())
    }

    /// A keyless openai-compat config aimed at `base`.
    fn keyless_config(base: &str, model: &str) -> String {
        format!(
            r#"{{"provider":"openai-compat","openai_compat":{{"base_url":"{base}","model":"{model}"}}}}"#
        )
    }

    /// A skills directory holding one skill. The `skill` tool is registered
    /// only when a skill is installed (D22), so a test that checks the
    /// probes carry it installs one here instead of relying on the machine.
    fn one_skill_dir() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        let s = d.path().join("demo");
        std::fs::create_dir_all(&s).unwrap();
        std::fs::write(s.join("SKILL.md"), "---\nname: demo\ndescription: d\n---\n# Demo\n")
            .unwrap();
        d
    }

    /// `config` with its `skills_dir` set to `dir`.
    fn with_skills_dir(config: &str, dir: &Path) -> String {
        let mut v: serde_json::Value = serde_json::from_str(config).unwrap();
        v["skills_dir"] = serde_json::Value::String(dir.display().to_string());
        v.to_string()
    }

    #[test]
    fn model_check_pass_when_served() {
        let base = canned_server(r#"{"data":[{"id":"served-a"},{"id":"served-b"}]}"#);
        let (healthy, out) = doctor_over(&keyless_config(&base, "served-b"), false);
        assert!(healthy, "{out}");
        assert!(
            out.contains(&format!("PASS: model \"served-b\" is in the server listing at {base}")),
            "{out}"
        );
    }

    /// T64 P1: the opt-out key is a real config field, so doctor's parse
    /// accepts it with no new check.
    #[test]
    fn doctor_accepts_the_unattended_nudge_key() {
        let base = canned_server(r#"{"data":[{"id":"served-b"}]}"#);
        let mut cfg = keyless_config(&base, "served-b");
        cfg.insert_str(1, r#""unattended_nudge":false,"#);
        let (healthy, out) = doctor_over(&cfg, false);
        assert!(healthy, "{out}");
        assert!(out.contains("PASS: config parsed:"), "{out}");
    }

    #[test]
    fn model_check_warn_when_absent_names_model_and_ids_but_stays_healthy() {
        let base = canned_server(r#"{"data":[{"id":"real-1"},{"id":"real-2"}]}"#);
        let (healthy, out) = doctor_over(&keyless_config(&base, "bogus-model"), false);
        assert!(healthy, "WARN must not affect the exit code: {out}");
        assert!(out.contains("WARN: model \"bogus-model\" is not in the server listing"), "{out}");
        assert!(out.contains("real-1, real-2"), "{out}");
        assert!(out.contains("advisory"), "{out}");
    }

    #[test]
    fn model_check_bad_json_is_a_note_not_a_fail() {
        let base = canned_server("<html>gateway</html>");
        let (healthy, out) = doctor_over(&keyless_config(&base, "m"), false);
        assert!(healthy, "{out}");
        assert!(out.contains("NOTE: model check at") && out.contains("bad JSON"), "{out}");
    }

    #[test]
    fn model_check_refused_listing_is_a_note_while_the_probe_fails() {
        // Dead port: the reachability probe FAILs (existing behavior), the
        // model check adds only a note.
        let port = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        let base = format!("http://127.0.0.1:{port}/v1");
        let (healthy, out) = doctor_over(&keyless_config(&base, "m"), false);
        assert!(!healthy, "unreachable endpoint is a probe FAIL: {out}");
        assert!(out.contains(&format!("FAIL: unreachable: {base}")), "{out}");
        assert!(out.contains("NOTE: model check at"), "{out}");
        assert!(!out.contains("WARN: model"), "no model WARN without a listing: {out}");
    }

    // ---- T56: the keyed model check -------------------------------------
    //
    // T15's `keyed_selection_gets_a_skip_line_and_no_listing_request` lived
    // here and asserted the SKIP line D24 was misled by. The amendment
    // removes that line, so the test it pinned is replaced by the suite
    // below rather than kept.

    /// [`canned_server`] that RECORDS each request head and can answer a
    /// non-2xx status. The T56 question is not only what doctor PRINTED
    /// but what it put on the wire, or did not: a listing carrying the key
    /// exactly once, or no request at all.
    fn recording_server(
        status: &'static str,
        body: &'static str,
    ) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let heads = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = std::sync::Arc::clone(&heads);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                use std::io::{Read, Write};
                let mut req = Vec::new();
                let mut buf = [0u8; 1024];
                loop {
                    match stream.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            req.extend_from_slice(&buf[..n]);
                            if req.windows(4).any(|w| w == b"\r\n\r\n") {
                                break;
                            }
                        }
                    }
                }
                if req.is_empty() {
                    continue; // the reachability probe: a bare TCP connect
                }
                seen.lock()
                    .unwrap()
                    .push(String::from_utf8_lossy(&req).into_owned());
                let response = format!(
                    "{status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
            }
        });
        (format!("http://127.0.0.1:{port}/v1"), heads)
    }

    /// What [`silent_listener`] records: how many connections it accepted,
    /// and every byte anyone sent it.
    type SilentLog = std::sync::Arc<std::sync::Mutex<(usize, Vec<u8>)>>;

    /// A listener that judges the NO KEY, NO REQUEST rule from its own
    /// side: it counts connections and keeps every byte anyone sends it.
    ///
    /// The reachability probe is a bare TCP connect that transmits nothing
    /// (doctor's probes send no HTTP at all, by construction), which is why
    /// the assertion is "connected, and not one byte arrived" rather than
    /// "never connected": the connection count is what proves the port was
    /// live and reached, so an empty byte log means the model check stayed
    /// silent, not that the test never ran.
    fn silent_listener() -> (String, SilentLog) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let log = std::sync::Arc::new(std::sync::Mutex::new((0usize, Vec::new())));
        let seen = std::sync::Arc::clone(&log);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                use std::io::Read;
                seen.lock().unwrap().0 += 1;
                let mut buf = [0u8; 1024];
                loop {
                    match stream.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => seen.lock().unwrap().1.extend_from_slice(&buf[..n]),
                    }
                }
            }
        });
        (format!("http://127.0.0.1:{port}/v1"), log)
    }

    /// Wait briefly for the listener thread to have accepted the
    /// reachability probe, then return its (connections, bytes) log. The
    /// accept runs on its own thread, so reading the log the instant
    /// doctor returns can race it.
    fn silent_listener_log(log: &SilentLog) -> (usize, Vec<u8>) {
        for _ in 0..100 {
            let seen = log.lock().unwrap();
            if seen.0 > 0 {
                return (seen.0, seen.1.clone());
            }
            drop(seen);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let seen = log.lock().unwrap();
        (seen.0, seen.1.clone())
    }

    /// A key file with a tight mode, so the key-file check is not the thing
    /// under test. An empty `body` is the empty-file case.
    fn staged_key(tmp: &tempfile::TempDir, body: &str) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = tmp.path().join("k");
        std::fs::write(&path, body).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        path
    }

    /// A KEYED openai-compat config aimed at `base`.
    fn keyed_compat_config(base: &str, model: &str, key: &std::path::Path) -> String {
        format!(
            r#"{{"provider":"openai-compat","openai_compat":{{"base_url":"{base}","model":"{model}","api_key_file":"{}"}}}}"#,
            key.display()
        )
    }

    #[test]
    fn keyed_model_check_passes_and_sends_the_key_exactly_once() {
        let (base, heads) =
            recording_server("HTTP/1.1 200 OK", r#"{"data":[{"id":"served-a"},{"id":"served-b"}]}"#);
        let tmp = tempfile::tempdir().unwrap();
        let key = staged_key(&tmp, "sentinel-key-3f9\n");
        let (healthy, out) = doctor_over(&keyed_compat_config(&base, "served-b", &key), false);
        assert!(healthy, "{out}");
        assert!(
            out.contains(&format!(
                "PASS: model \"served-b\" is in the listing at {base} (one authenticated GET)"
            )),
            "{out}"
        );
        let heads = heads.lock().unwrap();
        assert_eq!(heads.len(), 1, "exactly one listing request: {heads:?}");
        let head = heads[0].to_ascii_lowercase();
        assert!(head.starts_with("get /v1/models "), "{head}");
        assert!(
            head.contains("authorization: bearer sentinel-key-3f9"),
            "the key travels in the header the endpoint already gets: {head}"
        );
    }

    #[test]
    fn keyed_model_check_counts_a_dated_sibling_as_listed() {
        // Absent from a listing is NOT invalid: the anthropic wire lists
        // only dated ids, so the alias a key really can use is missing from
        // the very listing that serves it.
        let (base, _heads) = recording_server(
            "HTTP/1.1 200 OK",
            r#"{"data":[{"id":"claude-haiku-4-5-20251001"},{"id":"other-1"}]}"#,
        );
        let tmp = tempfile::tempdir().unwrap();
        let key = staged_key(&tmp, "k\n");
        let (healthy, out) = doctor_over(&keyed_compat_config(&base, "claude-haiku-4-5", &key), false);
        assert!(healthy, "{out}");
        assert!(
            out.contains(&format!(
                "PASS: model \"claude-haiku-4-5\" matches claude-haiku-4-5-20251001 in the listing at {base} (one authenticated GET)"
            )),
            "{out}"
        );
        assert!(!out.contains("WARN: model"), "{out}");
    }

    #[test]
    fn keyed_model_check_warns_when_absent_without_a_sibling_and_stays_healthy() {
        // D24's own case: an id the key cannot use, with nothing in the
        // listing that could be it.
        let (base, _heads) =
            recording_server("HTTP/1.1 200 OK", r#"{"data":[{"id":"real-1"},{"id":"real-2"}]}"#);
        let tmp = tempfile::tempdir().unwrap();
        let key = staged_key(&tmp, "k\n");
        let (healthy, out) = doctor_over(&keyed_compat_config(&base, "luna", &key), false);
        assert!(healthy, "an absent id is advisory, never a FAIL: {out}");
        assert!(
            out.contains(&format!("WARN: model \"luna\" is not in the listing at {base}")),
            "{out}"
        );
        assert!(out.contains("real-1, real-2"), "{out}");
        assert!(out.contains("advisory only"), "{out}");
        assert!(!out.contains("invalid"), "absent is not invalid: {out}");
    }

    #[test]
    fn keyed_model_check_strips_a_models_prefix_on_both_sides() {
        // S6: Gemini lists every id as `models/<id>` while the wire and
        // init use the bare id; the REPL strips the prefix since T64 P0.
        let (prefixed, _heads) = recording_server(
            "HTTP/1.1 200 OK",
            r#"{"data":[{"id":"models/gemini-3.1-pro-preview"},{"id":"models/other-1"}]}"#,
        );
        let (bare, _heads) =
            recording_server("HTTP/1.1 200 OK", r#"{"data":[{"id":"gemini-3.1-pro-preview"}]}"#);
        let tmp = tempfile::tempdir().unwrap();
        let key = staged_key(&tmp, "k\n");
        let (healthy, out) =
            doctor_over(&keyed_compat_config(&prefixed, "gemini-3.1-pro-preview", &key), false);
        assert!(healthy, "{out}");
        assert!(
            out.contains(&format!(
                "PASS: model \"gemini-3.1-pro-preview\" is in the listing at {prefixed} (one authenticated GET)"
            )),
            "{out}"
        );
        assert!(!out.contains("WARN: model"), "{out}");
        let (healthy, out) =
            doctor_over(&keyed_compat_config(&bare, "models/gemini-3.1-pro-preview", &key), false);
        assert!(healthy, "{out}");
        assert!(
            out.contains(&format!(
                "PASS: model \"models/gemini-3.1-pro-preview\" is in the listing at {bare} (one authenticated GET)"
            )),
            "{out}"
        );
        assert!(!out.contains("WARN: model"), "{out}");
        let (healthy, out) = doctor_over(&keyed_compat_config(&prefixed, "luna", &key), false);
        assert!(healthy, "{out}");
        assert!(
            out.contains(&format!("WARN: model \"luna\" is not in the listing at {prefixed}")),
            "{out}"
        );
        assert!(out.contains("(listed: gemini-3.1-pro-preview, other-1;"), "{out}");
        // T68 rider, item 4: a dated-alias PASS names the model as
        // configured, prefix and all; the dated id is the stripped one the
        // listing matched.
        let (dated, _heads) = recording_server(
            "HTTP/1.1 200 OK",
            r#"{"data":[{"id":"models/gemini-9-pro-20260101"}]}"#,
        );
        let (healthy, out) =
            doctor_over(&keyed_compat_config(&dated, "models/gemini-9-pro", &key), false);
        assert!(healthy, "{out}");
        assert!(
            out.contains(&format!(
                "PASS: model \"models/gemini-9-pro\" matches gemini-9-pro-20260101 in the listing at {dated} (one authenticated GET)"
            )),
            "{out}"
        );
    }

    #[test]
    fn keyed_model_check_401_is_a_note_and_never_echoes_the_key() {
        const SENTINEL: &str = "sentinel-key-never-printed-9a2c";
        let (base, _heads) =
            recording_server("HTTP/1.1 401 Unauthorized", r#"{"error":"unauthorized"}"#);
        let tmp = tempfile::tempdir().unwrap();
        let key = staged_key(&tmp, SENTINEL);
        let (healthy, out) = doctor_over(&keyed_compat_config(&base, "m", &key), false);
        assert!(healthy, "a refused listing is a NOTE, not a FAIL: {out}");
        assert!(
            out.contains(&format!("NOTE: model check at {base} skipped:")) && out.contains("401"),
            "{out}"
        );
        assert!(!out.contains(SENTINEL), "doctor output carried the key: {out}");
        assert!(!out.contains("authorization"), "{out}");
    }

    #[test]
    fn keyed_model_check_with_an_empty_key_file_sends_no_request_at_all() {
        // The rule the sandbox snapshots depend on: they configure a key
        // path holding an EMPTY file, and a build of one must make zero
        // egress. The listener, not the output, is the judge.
        let (base, log) = silent_listener();
        let tmp = tempfile::tempdir().unwrap();
        let key = staged_key(&tmp, "");
        let (_healthy, out) = doctor_over(&keyed_compat_config(&base, "m", &key), false);
        assert!(
            out.contains(&format!(
                "NOTE: model check at {base} skipped: the key file is empty (no request sent)"
            )),
            "{out}"
        );
        // The empty key file is still a startup blocker on its own line;
        // that FAIL is the key-file check's, not the model check's.
        assert!(out.contains("empty (by size)"), "{out}");
        assert!(out.contains(&format!("PASS: reachable: {base}")), "{out}");
        let (connections, bytes) = silent_listener_log(&log);
        assert!(connections > 0, "the probe never reached the listener");
        assert!(
            bytes.is_empty(),
            "the model check sent {} bytes it must never have sent: {:?}",
            bytes.len(),
            String::from_utf8_lossy(&bytes)
        );
    }

    #[test]
    fn keyed_model_check_with_a_missing_key_file_sends_no_request_at_all() {
        let (base, log) = silent_listener();
        let tmp = tempfile::tempdir().unwrap();
        let key = tmp.path().join("absent");
        let (_healthy, out) = doctor_over(&keyed_compat_config(&base, "m", &key), false);
        assert!(
            out.contains(&format!(
                "NOTE: model check at {base} skipped: the key file is missing (no request sent)"
            )),
            "{out}"
        );
        let (connections, bytes) = silent_listener_log(&log);
        assert!(connections > 0, "the probe never reached the listener");
        assert!(bytes.is_empty(), "{:?}", String::from_utf8_lossy(&bytes));
    }

    #[test]
    fn keyed_model_check_with_a_directory_for_a_key_file_sends_no_request_at_all() {
        let (base, log) = silent_listener();
        let tmp = tempfile::tempdir().unwrap();
        let key = tmp.path().join("dir");
        std::fs::create_dir(&key).unwrap();
        let (_healthy, out) = doctor_over(&keyed_compat_config(&base, "m", &key), false);
        assert!(
            out.contains(&format!(
                "NOTE: model check at {base} skipped: the key file is not a regular file (no request sent)"
            )),
            "{out}"
        );
        let (connections, bytes) = silent_listener_log(&log);
        assert!(connections > 0, "the probe never reached the listener");
        assert!(bytes.is_empty(), "{:?}", String::from_utf8_lossy(&bytes));
    }

    #[test]
    fn keyed_anthropic_profile_asks_its_own_endpoint_with_the_anthropic_header() {
        // The other half of the amendment, and D24's actual provider: the
        // anthropic wire, one authenticated GET, to the CONFIGURED base
        // rather than anywhere else.
        let (base, heads) =
            recording_server("HTTP/1.1 200 OK", r#"{"data":[{"id":"claude-sonnet-5-20260101"}]}"#);
        // The anthropic wire puts `/v1` on itself, so its configured base
        // is the bare root (as `https://api.anthropic.com` is).
        let base = base.trim_end_matches("/v1").to_string();
        let tmp = tempfile::tempdir().unwrap();
        let key = staged_key(&tmp, "hosted-sentinel-11b\n");
        let cfg = format!(
            r#"{{"profiles":{{"hosted":{{"provider":"anthropic","base_url":"{base}","model":"claude-sonnet-5","api_key_file":"{}"}}}},"profile":"hosted"}}"#,
            key.display()
        );
        let (healthy, out) = doctor_over(&cfg, false);
        assert!(healthy, "{out}");
        assert!(
            out.contains("PASS: model \"claude-sonnet-5\" matches claude-sonnet-5-20260101 in the listing at"),
            "{out}"
        );
        let heads = heads.lock().unwrap();
        assert_eq!(heads.len(), 1, "one authenticated GET: {heads:?}");
        let head = heads[0].to_ascii_lowercase();
        assert!(head.starts_with("get /v1/models "), "{head}");
        assert!(head.contains("x-api-key: hosted-sentinel-11b"), "{head}");
        assert!(head.contains("anthropic-version:"), "{head}");
    }

    #[test]
    fn no_network_keeps_both_skip_lines_for_a_keyed_selection() {
        // The amendment is network-gated: --no-network still says these two
        // things, in these bytes, and asks nothing.
        let (base, log) = silent_listener();
        let tmp = tempfile::tempdir().unwrap();
        let key = staged_key(&tmp, "k\n");
        let (_healthy, out) = doctor_over(&keyed_compat_config(&base, "m", &key), true);
        assert!(out.contains("SKIP: reachability probes (--no-network)"), "{out}");
        assert!(out.contains("SKIP: model checks (--no-network)"), "{out}");
        assert!(!out.contains("NOTE: model check at"), "{out}");
        assert!(!out.contains("one authenticated GET"), "{out}");
        let (connections, bytes) = silent_listener_log(&log);
        assert_eq!(connections, 0, "--no-network opened a connection");
        assert!(bytes.is_empty(), "{:?}", String::from_utf8_lossy(&bytes));
    }

    #[test]
    fn keyless_model_check_lines_are_unchanged_by_the_keyed_amendment() {
        // T15's strings, pinned: the keyless path gained no "authenticated"
        // wording and no alias rule.
        let base = canned_server(r#"{"data":[{"id":"served-a"},{"id":"served-a-20260101"}]}"#);
        let (healthy, out) = doctor_over(&keyless_config(&base, "served-a"), false);
        assert!(healthy, "{out}");
        assert!(
            out.contains(&format!(
                "PASS: model \"served-a\" is in the server listing at {base}"
            )),
            "{out}"
        );
        assert!(!out.contains("one authenticated GET"), "{out}");
        // The alias the keyed path would accept is not judged here.
        let (healthy, out) = doctor_over(&keyless_config(&base, "served-a-2026"), false);
        assert!(healthy, "{out}");
        assert!(
            out.contains(&format!(
                "WARN: model \"served-a-2026\" is not in the server listing at {base} (server lists: served-a, served-a-20260101; advisory only, servers may alias ids)"
            )),
            "{out}"
        );
    }

    #[test]
    fn keyless_model_check_strips_a_models_prefix_and_lists_each_id_once() {
        // T68 rider (S6 review, ruled option b): the strip runs on the
        // keyless path too, and the WARN excerpt shows the stripped ids.
        let base = canned_server(
            r#"{"data":[{"id":"models/served-a"},{"id":"models/served-a-20260101"}]}"#,
        );
        let (healthy, out) = doctor_over(&keyless_config(&base, "served-a"), false);
        assert!(healthy, "{out}");
        assert!(
            out.contains(&format!(
                "PASS: model \"served-a\" is in the server listing at {base}"
            )),
            "{out}"
        );
        let (healthy, out) = doctor_over(&keyless_config(&base, "served-x"), false);
        assert!(healthy, "{out}");
        assert!(
            out.contains(&format!(
                "WARN: model \"served-x\" is not in the server listing at {base} (server lists: served-a, served-a-20260101; advisory only, servers may alias ids)"
            )),
            "{out}"
        );
        assert!(!out.contains("models/served-a"), "{out}");
        // Item 5: one id listed with and without the prefix is shown once.
        let both = canned_server(
            r#"{"data":[{"id":"served-a"},{"id":"models/served-a"},{"id":"served-b"}]}"#,
        );
        let (healthy, out) = doctor_over(&keyless_config(&both, "served-x"), false);
        assert!(healthy, "{out}");
        assert!(
            out.contains("(server lists: served-a, served-b; advisory only"),
            "{out}"
        );
    }

    #[test]
    fn named_keyless_profile_is_checked_with_its_prefix_and_active_dedup_holds() {
        let base = canned_server(r#"{"data":[{"id":"good"}]}"#);
        // Active selection IS profile "loc" (startup profile): exactly one
        // check line for it, unprefixed; sibling profile "other" gets its
        // own prefixed WARN.
        let cfg = format!(
            r#"{{"profiles":{{
                "loc":{{"provider":"openai-compat","base_url":"{base}","model":"good"}},
                "other":{{"provider":"openai-compat","base_url":"{base}","model":"gone"}}}},
                "profile":"loc"}}"#
        );
        let (healthy, out) = doctor_over(&cfg, false);
        assert!(healthy, "{out}");
        assert_eq!(
            out.matches("model \"good\" is in the server listing").count(),
            1,
            "active profile checked exactly once: {out}"
        );
        assert!(
            out.contains("WARN: profile \"other\" model \"gone\" is not in the server listing"),
            "{out}"
        );
    }

    // ------------------------------------ T22: context-window checks (/props)

    /// A keyless openai-compat config with a context_window.
    fn keyless_config_with_window(base: &str, model: &str, window: u64) -> String {
        format!(
            r#"{{"provider":"openai-compat","openai_compat":{{"base_url":"{base}","model":"{model}","context_window":{window}}}}}"#
        )
    }

    const LLAMA_MODELS: &str = r#"{"data":[{"id":"served"}]}"#;
    const LLAMA_PROPS_8192: &str =
        r#"{"default_generation_settings":{"n_ctx":8192},"total_slots":1}"#;

    #[test]
    fn max_tokens_over_the_window_warns_with_both_numbers_and_the_fix() {
        // The v0.30.1 smoke (step 3e) shape: an openai-compat profile that
        // never named its own max_tokens, so the anthropic default rode
        // along against a 12,288-token local window.
        let base = canned_server_with_props(LLAMA_MODELS, LLAMA_PROPS_8192);
        let cfg = format!(
            r#"{{"provider":"openai-compat","max_tokens":32000,"openai_compat":{{"base_url":"{base}","model":"served","context_window":12288}}}}"#
        );
        let (healthy, out) = doctor_over(&cfg, false);
        assert!(healthy, "WARN must never affect the exit code: {out}");
        assert!(
            out.contains("WARN: max_tokens 32000 is larger than context_window 12288"),
            "{out}"
        );
        // T69 (C2): the advisory clause went with the reserve cap, which
        // made it false for a model that is not a reasoning model.
        assert!(!out.contains("fires from the first response"), "{out}");
        assert!(out.contains("reserves more output than the window can hold"), "{out}");
        assert!(
            out.contains("lower max_tokens below 12288 or raise context_window"),
            "{out}"
        );
    }

    #[test]
    fn max_tokens_within_the_window_says_nothing() {
        let base = canned_server_with_props(LLAMA_MODELS, LLAMA_PROPS_8192);
        let cfg = format!(
            r#"{{"provider":"openai-compat","max_tokens":3072,"openai_compat":{{"base_url":"{base}","model":"served","context_window":12288}}}}"#
        );
        let (healthy, out) = doctor_over(&cfg, false);
        assert!(healthy, "{out}");
        assert!(!out.contains("is larger than context_window"), "{out}");
        // Equal is fine too: the cap can use the whole window.
        let cfg = format!(
            r#"{{"provider":"openai-compat","max_tokens":12288,"openai_compat":{{"base_url":"{base}","model":"served","context_window":12288}}}}"#
        );
        let (_, out) = doctor_over(&cfg, false);
        assert!(!out.contains("is larger than context_window"), "{out}");
    }

    #[test]
    fn no_configured_window_means_no_max_tokens_comparison() {
        // Nothing to compare against. The context check above already
        // reports the missing window; a second line about it would be noise.
        let base = canned_server_with_props(LLAMA_MODELS, LLAMA_PROPS_8192);
        let cfg = format!(
            r#"{{"provider":"openai-compat","max_tokens":32000,"openai_compat":{{"base_url":"{base}","model":"served"}}}}"#
        );
        let (_, out) = doctor_over(&cfg, false);
        assert!(!out.contains("is larger than context_window"), "{out}");
    }

    // ---------------------------------- T66 P3: a reasoning model by its id

    /// An offline openai-compat config for the reasoning checks.
    fn reasoning_config(model: &str, max_tokens: u32, window: u64) -> String {
        format!(
            r#"{{"provider":"openai-compat","max_tokens":{max_tokens},"openai_compat":{{"base_url":"http://127.0.0.1:1/v1","model":"{model}","context_window":{window}}}}}"#
        )
    }

    #[test]
    fn reasoning_model_with_a_4096_cap_warns_to_raise_it() {
        let (healthy, out) =
            doctor_over(&reasoning_config("Qwen3-4B-Thinking-2507-Q4_K_M.gguf", 4096, 32768), true);
        assert!(healthy, "WARN must never affect the exit code: {out}");
        assert!(
            out.contains("WARN: model Qwen3-4B-Thinking-2507-Q4_K_M.gguf looks like a reasoning model and max_tokens is 4096: its thinking counts against that cap; set \"max_tokens\": 16384 in config.json\n"),
            "{out}"
        );
        assert!(!out.contains("the context window is"), "{out}");
        assert!(!out.contains("covers its thinking"), "{out}");
    }

    #[test]
    fn reasoning_model_in_an_8192_window_warns_about_the_window_and_not_the_cap() {
        // want = reasoning_max_tokens(8192) = 4096, which the cap already
        // meets, so only the window WARN fires.
        let (healthy, out) = doctor_over(&reasoning_config("deepseek-r1:8b", 4096, 8192), true);
        assert!(healthy, "{out}");
        assert!(
            out.contains("WARN: model deepseek-r1:8b looks like a reasoning model and the context window is 8192: start llama-server with -c 32768 or more, then set \"context_window\" and \"max_tokens\" to match\n"),
            "{out}"
        );
        assert!(!out.contains("its thinking counts against that cap"), "{out}");
        assert!(!out.contains("covers its thinking"), "{out}");
    }

    #[test]
    fn reasoning_model_with_room_to_think_passes() {
        let (healthy, out) = doctor_over(&reasoning_config("QwQ-32B", 16384, 32768), true);
        assert!(healthy, "{out}");
        assert!(
            out.contains("PASS: model QwQ-32B looks like a reasoning model; max_tokens 16384 covers its thinking\n"),
            "{out}"
        );
        assert!(!out.contains("looks like a reasoning model and"), "{out}");
    }

    #[test]
    fn an_anthropic_id_that_says_thinking_stays_silent() {
        // (e) control: an anthropic id with "thinking" in it says nothing;
        // its thinking has its own budget. The cap over the window makes
        // the T42 rule speak, which shows the check ran for this profile.
        let cfg = r#"{"profiles":{"hosted":{"provider":"anthropic","model":"claude-thinking-test","max_tokens":16000,"context_window":8192,"api_key_file":"/nonexistent/temur-test-key"}},"profile":"hosted"}"#;
        let (_, out) = doctor_over(cfg, true);
        assert!(out.contains("max_tokens 16000 is larger than context_window 8192"), "{out}");
        assert!(!out.contains("looks like a reasoning model"), "{out}");
    }

    /// T63 P4 (D25, Ruling T63-7): served comes from the listing's meta when
    /// it is there, and /props stays the fallback when it is not.
    #[test]
    fn context_check_prefers_listing_meta_and_falls_back_to_props() {
        let base = canned_server_with_props(
            r#"{"data":[{"id":"served","meta":{"n_ctx":8192,"n_ctx_train":262144}}]}"#,
            r#"{"default_generation_settings":{"n_ctx":4096}}"#,
        );
        let (_, out) = doctor_over(&keyless_config_with_window(&base, "served", 8192), false);
        assert!(
            out.contains("PASS: context_window 8192 matches the server context allocation (n_ctx 8192)"),
            "meta wins over /props: {out}"
        );
        let base = canned_server_with_props(
            r#"{"data":[{"id":"served"}]}"#,
            r#"{"default_generation_settings":{"n_ctx":4096}}"#,
        );
        let (_, out) = doctor_over(&keyless_config_with_window(&base, "served", 4096), false);
        assert!(
            out.contains("PASS: context_window 4096 matches the server context allocation (n_ctx 4096)"),
            "no meta falls back to /props: {out}"
        );
    }

    /// T63 P4 (D25): below the auto threshold a smaller configured window
    /// also costs the full profile and the larger tool-output cap.
    #[test]
    fn context_check_smaller_and_below_threshold_names_the_compact_cost() {
        let base = canned_server_with_props(
            r#"{"data":[{"id":"served","meta":{"n_ctx":32768,"n_ctx_train":262144}}]}"#,
            r#"{"default_generation_settings":{"n_ctx":32768}}"#,
        );
        let (_, out) = doctor_over(&keyless_config_with_window(&base, "served", 8192), false);
        assert!(
            out.contains("; below 20480 that also means the compact profile and the 8k tool-output cap"),
            "{out}"
        );
        let (_, out) = doctor_over(&keyless_config_with_window(&base, "served", 24576), false);
        assert!(out.contains("is smaller than the server context allocation (n_ctx 32768)"), "{out}");
        assert!(!out.contains("below 20480"), "at or above the threshold nothing is added: {out}");
    }

    /// T63 P4 (D26): a hosted openai-compat profile gets the cost NOTE and a
    /// local one does not. No network: the hosted base is never contacted.
    #[test]
    fn a_hosted_openai_compat_profile_gets_the_cost_note() {
        let (_, out) = doctor_over(&keyless_config("https://api.example.com/v1", "m"), true);
        assert!(
            out.contains("NOTE: this profile is hosted; requests cost money on the provider's terms"),
            "{out}"
        );
        let (_, out) = doctor_over(&keyless_config("http://127.0.0.1:8080/v1", "m"), true);
        assert!(!out.contains("this profile is hosted"), "{out}");
    }

    #[test]
    fn context_check_pass_on_exact_match() {
        let base = canned_server_with_props(LLAMA_MODELS, LLAMA_PROPS_8192);
        let (healthy, out) =
            doctor_over(&keyless_config_with_window(&base, "served", 8192), false);
        assert!(healthy, "{out}");
        assert!(
            out.contains(&format!(
                "PASS: context_window 8192 matches the server context allocation (n_ctx 8192) at {base}"
            )),
            "{out}"
        );
    }

    #[test]
    fn context_check_configured_larger_warns_with_the_consequence() {
        let base = canned_server_with_props(LLAMA_MODELS, LLAMA_PROPS_8192);
        let (healthy, out) =
            doctor_over(&keyless_config_with_window(&base, "served", 16384), false);
        assert!(healthy, "WARN must not affect the exit code: {out}");
        assert!(
            out.contains("WARN: context_window 16384 is larger than the server context allocation (n_ctx 8192)"),
            "{out}"
        );
        assert!(
            out.contains("advisory fires too late") && out.contains("requests can fail"),
            "{out}"
        );
    }

    #[test]
    fn context_check_configured_smaller_warns_safe_but_early() {
        let base = canned_server_with_props(LLAMA_MODELS, LLAMA_PROPS_8192);
        let (healthy, out) =
            doctor_over(&keyless_config_with_window(&base, "served", 4096), false);
        assert!(healthy, "{out}");
        assert!(
            out.contains("WARN: context_window 4096 is smaller than the server context allocation (n_ctx 8192)"),
            "{out}"
        );
        assert!(out.contains("safe, but the advisory fires earlier"), "{out}");
    }

    #[test]
    fn context_check_unset_warn_suggests_the_exact_config_line() {
        let base = canned_server_with_props(LLAMA_MODELS, LLAMA_PROPS_8192);
        let (healthy, out) = doctor_over(&keyless_config(&base, "served"), false);
        assert!(healthy, "{out}");
        assert!(
            out.contains("WARN: no context_window configured;")
                && out.contains("allocates n_ctx 8192")
                && out.contains("add \"context_window\": 8192 to the profile"),
            "{out}"
        );
        // The WARN replaces the offline NOTE; never both for one profile.
        assert!(!out.contains("NOTE: no context_window"), "{out}");
    }

    #[test]
    fn context_check_non_llamacpp_server_is_silent_when_set_note_when_unset() {
        // Plain canned server: /props answers the MODELS body, which does
        // not parse as props, exactly a non-llama.cpp server's behavior.
        let base = canned_server(r#"{"data":[{"id":"served"}]}"#);
        let (healthy, out) =
            doctor_over(&keyless_config_with_window(&base, "served", 8192), false);
        assert!(healthy, "{out}");
        assert!(
            !out.contains("server context allocation") && !out.contains("NOTE: no context_window"),
            "probe None + window set = silence: {out}"
        );
        let (healthy, out) = doctor_over(&keyless_config(&base, "served"), false);
        assert!(healthy, "{out}");
        assert!(
            out.contains("NOTE: no context_window configured: the context usage advisory"),
            "{out}"
        );
    }

    #[test]
    fn context_note_offline_is_per_profile_and_only_for_unset() {
        let cfg = r#"{"profiles":{
            "bare":{"provider":"openai-compat","base_url":"http://127.0.0.1:1/v1","model":"m"},
            "sized":{"provider":"openai-compat","base_url":"http://127.0.0.1:1/v1","model":"m","context_window":8192}},
            "profile":"sized"}"#;
        let (healthy, out) = doctor_over(cfg, true);
        assert!(healthy, "{out}");
        assert!(
            out.contains("NOTE: profile \"bare\" no context_window configured"),
            "{out}"
        );
        assert_eq!(
            out.matches("no context_window configured").count(),
            1,
            "one line per affected profile, none for the sized one: {out}"
        );
        assert!(!out.contains("server context allocation"), "no probe offline: {out}");
    }

    #[test]
    fn context_check_keyed_profile_is_never_probed() {
        // The canned server WOULD answer /props; a keyed profile must not
        // ask, so the only context line is the offline NOTE.
        let base = canned_server_with_props(LLAMA_MODELS, LLAMA_PROPS_8192);
        let tmp = tempfile::tempdir().unwrap();
        let key = tmp.path().join("k");
        std::fs::write(&key, "value\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600)).unwrap();
        let cfg = format!(
            r#"{{"provider":"openai-compat","openai_compat":{{"base_url":"{base}","model":"m","api_key_file":"{}"}}}}"#,
            key.display()
        );
        let (healthy, out) = doctor_over(&cfg, false);
        assert!(healthy, "{out}");
        assert!(!out.contains("server context allocation"), "{out}");
        assert!(out.contains("NOTE: no context_window configured"), "{out}");
    }

    // ------------------------- T31/T34: tools-drop probe (D-probe)

    const USAGE_10: &str = r#"{"choices":[],"usage":{"prompt_tokens":10,"completion_tokens":1}}"#;
    const USAGE_31: &str = r#"{"choices":[],"usage":{"prompt_tokens":31,"completion_tokens":1}}"#;

    /// The confirmed llama.cpp --jinja failure: identical prompt_tokens with
    /// and without a tools array means the template rendered nothing, and
    /// the server says so nowhere else.
    #[test]
    fn tools_drop_probe_warns_when_counts_are_identical() {
        let base = canned_server_with_completions(LLAMA_MODELS, USAGE_10, USAGE_10);
        let (healthy, out) = doctor_over(&keyless_config(&base, "m"), false);
        assert!(healthy, "a dropped tools array is a WARN, never a FAIL: {out}");
        assert!(
            out.contains(&format!(
                "WARN: the server at {base} appears to drop tool definitions for \"m\" (prompt_tokens 10 with and without temur's tools)"
            )),
            "{out}"
        );
        assert!(out.contains("tool calls can silently never happen"), "{out}");
    }

    #[test]
    fn tools_drop_probe_passes_when_counts_differ() {
        let base = canned_server_with_completions(LLAMA_MODELS, USAGE_10, USAGE_31);
        let (healthy, out) = doctor_over(&keyless_config(&base, "m"), false);
        assert!(healthy, "{out}");
        assert!(
            out.contains(&format!(
                "PASS: the server at {base} renders temur's tool definitions for \"m\" (prompt_tokens 10 without tools, 31 with)"
            )),
            "{out}"
        );
    }

    /// T34, the Hermes catch. The bare completion succeeds and the one
    /// carrying temur's real tool definitions is refused, which is exactly
    /// what a template that cannot render those schemas looks like. WARN,
    /// quoting the server, because doctor never FAILs on a degraded server
    /// and the server already said the useful thing.
    #[test]
    fn tools_drop_probe_warns_when_the_server_rejects_the_real_definitions() {
        let hermes = r#"{"error":{"code":500,"message":"Unable to generate parser for this template. Error: Object key of unhashable type: Array","type":"server_error"}}"#;
        let (base, _posts) = canned_server_with_completions_ex(
            LLAMA_MODELS,
            USAGE_10,
            "HTTP/1.1 400 Bad Request",
            hermes,
        );
        let (healthy, out) = doctor_over(&keyless_config(&base, "m"), false);
        assert!(healthy, "a rejecting server is a WARN, never a FAIL: {out}");
        assert!(
            out.contains(&format!(
                "WARN: the server at {base} rejected temur's tool definitions for \"m\" (HTTP 400:"
            )),
            "{out}"
        );
        // The server's own words, which are the whole diagnosis here.
        assert!(out.contains("Object key of unhashable type: Array"), "{out}");
        assert!(
            out.contains("every turn that sends tools will fail the same way"),
            "{out}"
        );
        // The pre-T34 probe reported PASS against exactly this server.
        assert!(!out.contains("renders temur's tool definitions"), "{out}");
    }

    /// T34: what goes out is what a session would send. Ties P1 to P2: with
    /// a skill installed the `skill` tool rides every request, and its
    /// "section" type is the schema that made a shipped template throw.
    #[test]
    fn tools_drop_probe_sends_the_real_registry_schemas() {
        let (base, posts) = canned_server_with_completions_ex(
            LLAMA_MODELS,
            USAGE_10,
            "HTTP/1.1 200 OK",
            USAGE_31,
        );
        let skills = one_skill_dir();
        let (healthy, out) =
            doctor_over(&with_skills_dir(&keyless_config(&base, "m"), skills.path()), false);
        assert!(healthy, "{out}");
        let bodies = posts.lock().unwrap().clone();
        // T41 put a THIRD POST on the wire (the prompt-floor probe), and
        // it carries tools too. The tools-drop pair is the one without a
        // system message; see `the_floor_probe_carries_the_real_system_prompt`.
        let with_tools = bodies
            .iter()
            .find(|b| b.contains("\"tools\"") && !b.contains("\"system\""))
            .expect("one tools-drop request carries tools and no system");
        let json_start = with_tools.find("{").expect("a JSON body");
        let v: serde_json::Value =
            serde_json::from_str(&with_tools[json_start..]).expect("parseable body");
        let tools = v["tools"].as_array().expect("a tools array");
        let expected = crate::tools::Registry::standard_with_skills(vec![]).with_memory("m".into()).definitions();
        assert_eq!(tools.len(), expected.len(), "the whole registry, not a probe tool");
        assert!(
            tools.iter().any(|t| t["function"]["name"] == "bash"),
            "{with_tools}"
        );
        let skill = tools
            .iter()
            .find(|t| t["function"]["name"] == "skill")
            .expect("the skill tool is registered when a skill is installed");
        assert_eq!(
            skill["function"]["parameters"]["properties"]["section"]["type"],
            "string",
            "T34 P1: a union type here is a 400 on servers that render schemas"
        );
        // The synthetic tool the pre-T34 probe sent is gone.
        assert!(!with_tools.contains("\"name\":\"probe\""), "{with_tools}");
    }

    #[test]
    fn tools_drop_probe_missing_usage_is_a_note() {
        let no_usage = r#"{"choices":[{"message":{"content":"hi"}}]}"#;
        let base = canned_server_with_completions(LLAMA_MODELS, no_usage, no_usage);
        let (healthy, out) = doctor_over(&keyless_config(&base, "m"), false);
        assert!(healthy, "{out}");
        assert!(
            out.contains(&format!(
                "NOTE: tools-drop probe at {base} skipped: the server reported no usable prompt_tokens"
            )),
            "{out}"
        );
        assert!(!out.contains("drop tool definitions"), "{out}");
    }

    /// A bare request that itself fails is the NOTE class, not the new
    /// rejection WARN: nothing was learned about the tool definitions.
    #[test]
    fn tools_drop_probe_failing_bare_request_is_a_note() {
        let (base, _posts) = canned_server_with_completions_ex(
            LLAMA_MODELS,
            "<html>gateway</html>",
            "HTTP/1.1 400 Bad Request",
            r#"{"error":{"message":"nope"}}"#,
        );
        let (healthy, out) = doctor_over(&keyless_config(&base, "m"), false);
        assert!(healthy, "{out}");
        assert!(
            out.contains(&format!(
                "NOTE: tools-drop probe at {base} skipped: the server reported no usable prompt_tokens"
            )),
            "{out}"
        );
        assert!(!out.contains("rejected temur's tool definitions"), "{out}");
    }

    /// T34: a bare request that answers and a with-tools request that never
    /// does is the shape a slow local server makes, and the shape doctor
    /// itself produced live on 2026-08-18 before the probe got its own
    /// timeout: the second request has to prefill every tool definition.
    /// Its NOTE says which request went unanswered, so it cannot be read as
    /// "the server said nothing useful".
    #[test]
    fn tools_drop_probe_unanswered_with_tools_request_names_itself() {
        let (base, _posts) =
            canned_server_with_completions_ex(LLAMA_MODELS, USAGE_10, "", USAGE_31);
        let (healthy, out) = doctor_over(&keyless_config(&base, "m"), false);
        assert!(healthy, "{out}");
        assert!(
            out.contains(&format!("NOTE: tools-drop probe at {base} inconclusive")),
            "{out}"
        );
        assert!(
            out.contains("answered a bare completion but not the one carrying temur's tools"),
            "{out}"
        );
    }

    /// The heads-up line: a check that can go quiet for minutes says so
    /// before it does, not after.
    #[test]
    fn tools_drop_probe_announces_what_it_is_about_to_send() {
        let base = canned_server_with_completions(LLAMA_MODELS, USAGE_10, USAGE_31);
        let skills = one_skill_dir();
        let (_healthy, out) =
            doctor_over(&with_skills_dir(&keyless_config(&base, "m"), skills.path()), false);
        let expected = crate::tools::Registry::standard_with_skills(vec![]).with_memory("m".into()).definitions();
        assert!(
            out.contains(&format!(
                "NOTE: tools-drop probe: sending {} tool definitions (~",
                expected.len()
            )),
            "{out}"
        );
        assert!(out.contains("can take minutes the first time"), "{out}");
    }

    #[test]
    fn tools_drop_probe_is_absent_under_no_network() {
        let base = canned_server_with_completions(LLAMA_MODELS, USAGE_10, USAGE_10);
        let (healthy, out) = doctor_over(&keyless_config(&base, "m"), true);
        assert!(healthy, "{out}");
        assert!(!out.contains("tools-drop probe"), "{out}");
        assert!(!out.contains("tool definitions"), "{out}");
    }

    // ----------------------------------------- T41: the prompt floor

    /// The window that puts the floor at exactly 39% and 40% of it, given
    /// a server that reports `tokens` for the floor probe. Chosen so the
    /// PASS/WARN boundary is asserted on the number, not on a real prompt
    /// whose size drifts with the cwd.
    const USAGE_3900: &str =
        r#"{"choices":[],"usage":{"prompt_tokens":3900,"completion_tokens":1}}"#;
    const USAGE_4000: &str =
        r#"{"choices":[],"usage":{"prompt_tokens":4000,"completion_tokens":1}}"#;

    /// A keyless openai-compat config with a window, and optionally an
    /// explicit prompt_profile.
    fn windowed_keyless(base: &str, window: u64, prompt_profile: Option<&str>) -> String {
        let pp = prompt_profile
            .map(|p| format!(r#""prompt_profile":"{p}","#))
            .unwrap_or_default();
        format!(
            r#"{{"provider":"openai-compat",{pp}"openai_compat":{{"base_url":"{base}","model":"m","context_window":{window}}}}}"#
        )
    }

    /// The measured half asks the server that will serve the session, with
    /// what the session would actually send: the real system prompt AND
    /// the real definitions, capped at one generated token.
    #[test]
    fn the_floor_probe_carries_the_real_system_prompt_and_the_real_definitions() {
        let (base, posts) = canned_server_with_completions_ex(
            LLAMA_MODELS,
            USAGE_10,
            "HTTP/1.1 200 OK",
            USAGE_3900,
        );
        let skills = one_skill_dir();
        let (healthy, out) = doctor_over(
            &with_skills_dir(&windowed_keyless(&base, 10000, None), skills.path()),
            false,
        );
        assert!(healthy, "{out}");
        let bodies = posts.lock().unwrap().clone();
        let floor = bodies
            .iter()
            .find(|b| b.contains("\"system\""))
            .expect("the floor probe carries a system message");
        let v: serde_json::Value =
            serde_json::from_str(&floor[floor.find('{').expect("a JSON body")..])
                .expect("parseable body");
        assert_eq!(v["messages"][0]["role"], "system");
        let sent = v["messages"][0]["content"].as_str().expect("a system string");
        // The compact template, because a 10000 window auto-selects it.
        assert!(sent.starts_with("You are temur, an agent in a terminal."), "{sent}");
        assert_eq!(v["max_tokens"], 1, "one generated token, like its siblings");
        // fold-head-p1: a 10000 window is compact, so the compact set rides.
        let expected = crate::tools::Registry::standard_with_skills(vec![])
            .with_memory("m".into())
            .with_profile(crate::tools::PromptProfile::Compact)
            .definitions();
        assert_eq!(
            v["tools"].as_array().expect("a tools array").len(),
            expected.len(),
            "the whole compact set rides the floor probe"
        );
        assert!(v["tools"].as_array().unwrap().iter().all(|t| t["function"]["name"] != "todowrite"));
    }

    // ------------------------------------------- T69 1e: tool-call probe

    const SSE_NATIVE: &str = include_str!("../tests/fixtures/openai/tool_fragmented.sse");
    const SSE_KEPT: &str = include_str!("../tests/fixtures/openai/peg_reject_one_call.sse");
    const SSE_REJECTED: &str = include_str!("../tests/fixtures/openai/peg_reject_no_call.sse");
    const SSE_TEXT_CALL: &str = "data: {\"choices\":[{\"finish_reason\":null,\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"{\\\"name\\\": \\\"read\\\", \\\"arguments\\\": {\\\"filePath\\\": \\\"a.txt\\\"}}\"}}],\"id\":\"c1\",\"model\":\"m\",\"object\":\"chat.completion.chunk\"}\n\ndata: {\"choices\":[{\"finish_reason\":\"stop\",\"index\":0,\"delta\":{}}],\"id\":\"c1\",\"model\":\"m\",\"object\":\"chat.completion.chunk\"}\n\ndata: [DONE]\n\n";
    const SSE_PROSE: &str = "data: {\"choices\":[{\"finish_reason\":null,\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"I cannot see those files.\"}}],\"id\":\"c1\",\"model\":\"m\",\"object\":\"chat.completion.chunk\"}\n\ndata: {\"choices\":[{\"finish_reason\":\"stop\",\"index\":0,\"delta\":{}}],\"id\":\"c1\",\"model\":\"m\",\"object\":\"chat.completion.chunk\"}\n\ndata: [DONE]\n\n";

    fn doctor_with_stream(
        sse: Option<&'static str>,
    ) -> (bool, String, String, Vec<String>) {
        let (base, posts) =
            canned_server_with_stream(
                LLAMA_MODELS,
                USAGE_10,
                "HTTP/1.1 200 OK",
                USAGE_31,
                sse.map(|s| ("HTTP/1.1 200 OK", s)),
            );
        let (healthy, out) = doctor_over(&keyless_config(&base, "m"), false);
        let bodies = posts.lock().unwrap().clone();
        (healthy, out, base, bodies)
    }

    #[test]
    fn tool_call_probe_passes_on_a_call_through_the_interface() {
        // `doctor_with_stream` inlined, with one skill installed so the
        // tools compared below include the `skill` tool (D22).
        let (base, posts) = canned_server_with_stream(
            LLAMA_MODELS,
            USAGE_10,
            "HTTP/1.1 200 OK",
            USAGE_31,
            Some(("HTTP/1.1 200 OK", SSE_NATIVE)),
        );
        let skills = one_skill_dir();
        let (healthy, out) =
            doctor_over(&with_skills_dir(&keyless_config(&base, "m"), skills.path()), false);
        let bodies = posts.lock().unwrap().clone();
        assert!(healthy, "{out}");
        assert!(
            out.contains(&format!(
                "PASS: \"m\" at {base} answered the tool-call probe with a call through the tool interface"
            )),
            "{out}"
        );
        // What went out: one streamed request, announced first, carrying
        // the system prompt, the probe prompt, the real tools and the cap,
        // and no credential header.
        assert!(
            out.contains(&format!(
                "NOTE: tool-call probe: asking \"m\" at {base} for a two-step answer (up to 256 generated tokens; waits up to 300s for the server)"
            )),
            "{out}"
        );
        let streamed: Vec<&String> =
            bodies.iter().filter(|b| b.contains("\"stream\":true")).collect();
        assert_eq!(streamed.len(), 1, "{bodies:?}");
        let raw = streamed[0];
        assert!(!raw.to_ascii_lowercase().contains("authorization"), "{raw}");
        let v: serde_json::Value =
            serde_json::from_str(&raw[raw.find("\r\n\r\n").unwrap() + 4..]).unwrap();
        assert_eq!(v["max_tokens"], 256);
        assert_eq!(v["messages"][0]["role"], "system");
        assert_eq!(
            v["messages"][1]["content"],
            "Read a.txt and b.txt in this directory, then tell me what each file says."
        );
        let expected = crate::tools::Registry::standard_with_skills(vec![]).with_memory("m".into()).definitions();
        assert_eq!(v["tools"].as_array().unwrap().len(), expected.len());
    }

    #[test]
    fn tool_call_probe_warns_when_the_server_rejects_the_rest_and_a_call_is_kept() {
        let (healthy, out, base, _) = doctor_with_stream(Some(SSE_KEPT));
        assert!(healthy, "a WARN, never a FAIL: {out}");
        assert!(
            out.contains(&format!(
                "WARN: the server at {base} rejected part of the tool-call output of \"m\" (several calls in one message): temur keeps the first call and goes on, and the calls after it are lost"
            )),
            "{out}"
        );
    }

    #[test]
    fn tool_call_probe_warns_when_the_server_rejects_and_delivers_no_call() {
        let (healthy, out, base, _) = doctor_with_stream(Some(SSE_REJECTED));
        assert!(healthy, "a WARN, never a FAIL: {out}");
        assert!(
            out.contains(&format!(
                "WARN: the server at {base} rejected the tool-call output of \"m\" and delivered no whole call: a turn that goes this way ends on the server's error"
            )),
            "{out}"
        );
    }

    #[test]
    fn tool_call_probe_warns_on_a_call_written_as_text() {
        let (healthy, out, base, _) = doctor_with_stream(Some(SSE_TEXT_CALL));
        assert!(healthy, "a WARN, never a FAIL: {out}");
        assert!(
            out.contains(&format!(
                "WARN: \"m\" at {base} answered the tool-call probe with a call written as text, not through the tool interface; temur's text-call recovery is on"
            )),
            "{out}"
        );
        // The same answer with the recovery switched off in the config.
        let (base, _posts) = canned_server_with_stream(
            LLAMA_MODELS,
            USAGE_10,
            "HTTP/1.1 200 OK",
            USAGE_31,
            Some(("HTTP/1.1 200 OK", SSE_TEXT_CALL)),
        );
        let config = keyless_config(&base, "m").replacen('{', "{\"prose_tool_calls\": false, ", 1);
        let (healthy, out) = doctor_over(&config, false);
        assert!(healthy, "{out}");
        assert!(
            out.contains(&format!(
                "WARN: \"m\" at {base} answered the tool-call probe with a call written as text, not through the tool interface; temur's text-call recovery is off (prose_tool_calls: false)"
            )),
            "{out}"
        );
    }

    /// A call with no arguments is not a PASS: the probe asks for a read,
    /// and a call cut right after its name looks exactly like this.
    #[test]
    fn tool_call_probe_with_an_argumentless_call_is_a_note() {
        const SSE_NO_ARGS: &str = "data: {\"choices\":[{\"finish_reason\":null,\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":null,\"tool_calls\":[{\"index\":0,\"id\":\"c1\",\"type\":\"function\",\"function\":{\"name\":\"read\",\"arguments\":\"\"}}]}}],\"id\":\"c1\",\"model\":\"m\",\"object\":\"chat.completion.chunk\"}\n\ndata: {\"choices\":[{\"finish_reason\":\"length\",\"index\":0,\"delta\":{}}],\"id\":\"c1\",\"model\":\"m\",\"object\":\"chat.completion.chunk\"}\n\ndata: [DONE]\n\n";
        let (healthy, out, base, _) = doctor_with_stream(Some(SSE_NO_ARGS));
        assert!(healthy, "{out}");
        assert!(
            out.contains(&format!(
                "NOTE: tool-call probe at {base} inconclusive: the answer held a tool call with no arguments"
            )),
            "{out}"
        );
        assert!(!out.contains("answered the tool-call probe"), "{out}");
    }

    /// T69 1e residual: a retryable failure that carries `Retry-After: 0`.
    /// The shared retry loop skips a zero wait, so it used to meet the
    /// probe's own cancel token at the top of the next attempt and answer
    /// "interrupted by user". The NOTE must quote the server, and the
    /// request is still sent once.
    #[test]
    fn tool_call_probe_quotes_the_server_when_retry_after_is_zero() {
        let (base, posts) = canned_server_with_stream(
            LLAMA_MODELS,
            USAGE_10,
            "HTTP/1.1 200 OK",
            USAGE_31,
            Some((
                "HTTP/1.1 503 Service Unavailable\r\nRetry-After: 0",
                r#"{"error":{"code":503,"message":"Loading model","type":"unavailable_error"}}"#,
            )),
        );
        let (healthy, out) = doctor_over(&keyless_config(&base, "m"), false);
        assert!(healthy, "{out}");
        assert!(
            out.contains(&format!(
                "NOTE: tool-call probe at {base} inconclusive: api error (HTTP 503) unavailable_error: Loading model"
            )),
            "{out}"
        );
        assert!(!out.contains("interrupted by user"), "{out}");
        let streamed = posts
            .lock()
            .unwrap()
            .iter()
            .filter(|b| b.contains("\"stream\":true"))
            .count();
        assert_eq!(streamed, 1, "sent once: {out}");
    }

    /// The probe asks once. A 503 is retryable under the shared policy,
    /// which would re-send the whole prompt twice more; the probe's
    /// transport stops that, and the NOTE still quotes the server.
    #[test]
    fn tool_call_probe_is_sent_once_even_when_the_failure_is_retryable() {
        let (base, posts) = canned_server_with_stream(
            LLAMA_MODELS,
            USAGE_10,
            "HTTP/1.1 200 OK",
            USAGE_31,
            Some((
                "HTTP/1.1 503 Service Unavailable",
                r#"{"error":{"code":503,"message":"Loading model","type":"unavailable_error"}}"#,
            )),
        );
        let (healthy, out) = doctor_over(&keyless_config(&base, "m"), false);
        assert!(healthy, "{out}");
        assert!(
            out.contains(&format!(
                "NOTE: tool-call probe at {base} inconclusive: api error (HTTP 503) unavailable_error: Loading model"
            )),
            "{out}"
        );
        let streamed = posts
            .lock()
            .unwrap()
            .iter()
            .filter(|b| b.contains("\"stream\":true"))
            .count();
        assert_eq!(streamed, 1, "one request, no re-send");
    }

    #[test]
    fn tool_call_probe_without_a_call_or_an_answer_is_a_note() {
        let (healthy, out, base, _) = doctor_with_stream(Some(SSE_PROSE));
        assert!(healthy, "{out}");
        assert!(
            out.contains(&format!(
                "NOTE: tool-call probe at {base} inconclusive: \"m\" answered without a tool call"
            )),
            "{out}"
        );
        // A server that answers the streamed request with no stream at all.
        let (healthy, out, base, _) = doctor_with_stream(None);
        assert!(healthy, "{out}");
        assert!(
            out.contains(&format!("NOTE: tool-call probe at {base} inconclusive: ")),
            "{out}"
        );
        assert!(!out.contains("answered the tool-call probe"), "{out}");
    }

    /// A call cut inside its arguments is not a PASS: nothing shows the
    /// server would have accepted the whole answer.
    #[test]
    fn tool_call_probe_with_a_cut_call_is_a_note() {
        const SSE_CUT: &str = include_str!("../tests/fixtures/openai/tool_truncated_args.sse");
        let (healthy, out, base, _) = doctor_with_stream(Some(SSE_CUT));
        assert!(healthy, "{out}");
        assert!(
            out.contains(&format!(
                "NOTE: tool-call probe at {base} inconclusive: the answer ended inside a tool call, before its arguments were complete"
            )),
            "{out}"
        );
        assert!(!out.contains("answered the tool-call probe"), "{out}");
    }

    /// The gate: no probe when the tools are dropped, and none offline.
    #[test]
    fn tool_call_probe_runs_only_where_the_tools_are_rendered() {
        let (base, posts) =
            canned_server_with_stream(LLAMA_MODELS, USAGE_10, "HTTP/1.1 200 OK", USAGE_10, Some(("HTTP/1.1 200 OK", SSE_NATIVE)));
        let (_healthy, out) = doctor_over(&keyless_config(&base, "m"), false);
        assert!(out.contains("appears to drop tool definitions"), "{out}");
        assert!(!out.contains("tool-call probe"), "{out}");
        assert!(
            !posts.lock().unwrap().iter().any(|b| b.contains("\"stream\":true")),
            "no streamed request went out"
        );
        let (base, posts) =
            canned_server_with_stream(LLAMA_MODELS, USAGE_10, "HTTP/1.1 200 OK", USAGE_31, Some(("HTTP/1.1 200 OK", SSE_NATIVE)));
        let (_healthy, out) = doctor_over(&keyless_config(&base, "m"), true);
        assert!(!out.contains("tool-call probe"), "{out}");
        assert!(posts.lock().unwrap().is_empty(), "no request at all under --no-network");
    }

    /// The T34 comparison baseline must not move: the two tools-drop
    /// bodies are byte-identical to their pre-T41 selves, which here means
    /// they carry no system message at all.
    #[test]
    fn the_two_tools_drop_bodies_carry_no_system_field() {
        let (base, posts) = canned_server_with_completions_ex(
            LLAMA_MODELS,
            USAGE_10,
            "HTTP/1.1 200 OK",
            USAGE_31,
        );
        let (_healthy, _out) = doctor_over(&windowed_keyless(&base, 10000, None), false);
        let bodies = posts.lock().unwrap().clone();
        assert_eq!(
            bodies.len(),
            4,
            "one floor probe, the tools-drop pair, and the T69 tool-call probe"
        );
        let without_system: Vec<&String> =
            bodies.iter().filter(|b| !b.contains("\"system\"")).collect();
        assert_eq!(without_system.len(), 2, "exactly the tools-drop pair: {bodies:?}");
        // And they are still the bare/with-tools pair, unchanged.
        let expected_bare = crate::provider::tools_drop_probe_body("m", None, None);
        assert!(
            without_system.iter().any(|b| b.ends_with(&expected_bare)),
            "the bare body is byte-identical: {without_system:?}"
        );
    }

    #[test]
    fn floor_passes_below_forty_percent_and_warns_at_it() {
        // 3900 of 10000 = 39%: PASS.
        let (base, _p) = canned_server_with_completions_ex(
            LLAMA_MODELS,
            USAGE_10,
            "HTTP/1.1 200 OK",
            USAGE_3900,
        );
        let (healthy, out) = doctor_over(&windowed_keyless(&base, 10000, None), false);
        assert!(healthy, "{out}");
        assert!(
            out.contains("PASS: prompt floor (measured): 3900 tokens; window 10000; 39% of the window"),
            "{out}"
        );
        assert!(!out.contains("(estimate)"), "a measurement wins: {out}");
        // No estimate caveat when nothing was estimated.
        assert!(!out.contains("is not tokenization"), "{out}");
        assert!(out.contains("moves with the length of the cwd path"), "{out}");

        // 4000 of 10000 = 40%: WARN, naming the fix.
        let (base, _p) = canned_server_with_completions_ex(
            LLAMA_MODELS,
            USAGE_10,
            "HTTP/1.1 200 OK",
            USAGE_4000,
        );
        let (healthy, out) = doctor_over(&windowed_keyless(&base, 10000, Some("full")), false);
        assert!(healthy, "a big floor is a WARN, never a FAIL: {out}");
        assert!(
            out.contains("WARN: prompt floor (measured): 4000 tokens; window 10000; 40% of the window is spent before the task starts; set prompt_profile to \"compact\" or raise context_window"),
            "{out}"
        );
    }

    /// Already compact and still over the line: the advice this check
    /// usually gives is spent, so it gives the other one instead.
    #[test]
    fn floor_warn_on_an_already_compact_profile_says_so_and_points_elsewhere() {
        let (base, _p) = canned_server_with_completions_ex(
            LLAMA_MODELS,
            USAGE_10,
            "HTTP/1.1 200 OK",
            USAGE_4000,
        );
        let (healthy, out) =
            doctor_over(&windowed_keyless(&base, 10000, Some("compact")), false);
        assert!(healthy, "{out}");
        assert!(out.contains("the compact profile is ALREADY active"), "{out}");
        assert!(
            out.contains("raise context_window, or serve a model with a larger window"),
            "{out}"
        );
        assert!(
            !out.contains("set prompt_profile to \"compact\""),
            "never advise what is already true: {out}"
        );
    }

    /// A server that answers nothing usable leaves the offline estimate,
    /// which says so in the word "estimate" and carries its own caveat.
    #[test]
    fn floor_falls_back_to_the_estimate_when_the_probe_says_nothing_usable() {
        let no_usage = r#"{"choices":[{"message":{"content":"hi"}}]}"#;
        let base = canned_server_with_completions(LLAMA_MODELS, no_usage, no_usage);
        let (healthy, out) = doctor_over(&windowed_keyless(&base, 100000, None), false);
        assert!(healthy, "{out}");
        assert!(out.contains("prompt floor (estimate): ~"), "{out}");
        assert!(out.contains("is not tokenization"), "the caveat rides it: {out}");
        assert!(
            out.contains("NOTE: prompt floor measurement inconclusive:"),
            "the announced measurement says it did not happen: {out}"
        );
    }

    /// v0.30.1 review R2: the probe announces itself and then, on a server
    /// that never answers, silently reported the estimate under a line
    /// promising a measurement. The announcement is now answered either
    /// way. The dropped connection is the case the announcement itself
    /// warns about: a server that cannot prefill the whole prompt in time.
    #[test]
    fn floor_measurement_that_never_answers_says_so_before_the_estimate() {
        let (base, _p) = canned_server_with_completions_ex(LLAMA_MODELS, USAGE_10, "", USAGE_31);
        let (healthy, out) = doctor_over(&windowed_keyless(&base, 100000, None), false);
        assert!(healthy, "{out}");
        let note = out
            .find("NOTE: prompt floor measurement inconclusive:")
            .expect("the inconclusive note");
        assert!(
            out[note..].starts_with(&format!(
                "NOTE: prompt floor measurement inconclusive: the server at {base} did not answer within {}s",
                crate::provider::TOOLS_DROP_PROBE_TIMEOUT_SECS
            )),
            "it names the outcome, not just that there was one: {out}"
        );
        assert!(out[note..].contains("the figure below is the estimate"), "{out}");
        let line = out.find("prompt floor (estimate): ~").expect("the estimate line");
        assert!(note < line, "the note comes before the figure it qualifies: {out}");
        assert!(!out.contains("prompt floor (measured)"), "{out}");
    }

    /// The Ok path is untouched: a server that answers gets a measured
    /// figure and no inconclusive line at all.
    #[test]
    fn a_measured_floor_carries_no_inconclusive_note() {
        let (base, _p) = canned_server_with_completions_ex(
            LLAMA_MODELS,
            USAGE_10,
            "HTTP/1.1 200 OK",
            USAGE_3900,
        );
        let (healthy, out) = doctor_over(&windowed_keyless(&base, 10000, None), false);
        assert!(healthy, "{out}");
        assert!(out.contains("prompt floor (measured):"), "{out}");
        assert!(!out.contains("prompt floor measurement inconclusive"), "{out}");
    }

    #[test]
    fn floor_under_no_network_is_the_estimate_with_a_skip_line() {
        let (healthy, out) = doctor_over(
            r#"{"provider":"openai-compat","openai_compat":{"model":"m","context_window":100000}}"#,
            true,
        );
        assert!(healthy, "{out}");
        assert!(out.contains("SKIP: prompt floor measurement (--no-network)"), "{out}");
        assert!(out.contains("PASS: prompt floor (estimate): ~"), "{out}");
        assert!(out.contains("window 100000"), "{out}");
        assert!(!out.contains("(measured)"), "{out}");
    }

    /// No window: the number is still worth printing, and a percentage of
    /// nothing is not. NOTE, so it cannot move the exit code either way.
    #[test]
    fn floor_without_a_window_is_a_note_with_no_verdict() {
        let (healthy, out) = doctor_over(
            r#"{"provider":"openai-compat","openai_compat":{"model":"m"}}"#,
            true,
        );
        assert!(healthy, "{out}");
        assert!(
            out.contains("NOTE: prompt floor (estimate): ~")
                && out.contains("no context_window is configured, so there is nothing to compare it against"),
            "{out}"
        );
        assert!(!out.contains("% of the window"), "no percentage of nothing: {out}");
    }

    /// The estimate follows the ACTIVE profile: the compact prompts really
    /// are the smaller number, which is the whole reason auto exists.
    #[test]
    fn the_estimate_is_smaller_on_the_compact_profile() {
        fn floor_of(profile: &str) -> u64 {
            let (_healthy, out) = doctor_over(
                &format!(
                    r#"{{"provider":"openai-compat","prompt_profile":"{profile}","openai_compat":{{"model":"m","context_window":100000}}}}"#
                ),
                true,
            );
            let at = out.find("prompt floor (estimate): ~").expect("a floor line");
            out[at..]
                .split('~')
                .nth(1)
                .and_then(|s| s.split(' ').next())
                .and_then(|s| s.parse().ok())
                .expect("a number")
        }
        assert!(floor_of("compact") < floor_of("full"));
    }

    /// The floor probe is gated exactly like the tools-drop probe: no
    /// network, no POST.
    #[test]
    fn floor_makes_no_request_under_no_network() {
        let (base, posts) = canned_server_with_completions_ex(
            LLAMA_MODELS,
            USAGE_10,
            "HTTP/1.1 200 OK",
            USAGE_31,
        );
        let (_healthy, _out) = doctor_over(&windowed_keyless(&base, 10000, None), true);
        assert!(posts.lock().unwrap().is_empty(), "no POST under --no-network");
    }

    /// The floor probe carries the system prompt AND every definition, so
    /// it is the largest prefill a doctor run asks for, and it runs first.
    /// It says so and flushes before going quiet for it, exactly as the
    /// tools-drop check next to it does for its own pair.
    #[test]
    fn the_floor_probe_announces_itself_before_going_quiet() {
        let (base, _p) = canned_server_with_completions_ex(
            LLAMA_MODELS,
            USAGE_10,
            "HTTP/1.1 200 OK",
            USAGE_3900,
        );
        let (healthy, out) = doctor_over(&windowed_keyless(&base, 10000, None), false);
        assert!(healthy, "{out}");
        let expected = format!(
            "NOTE: measuring the prompt floor against the server; on a CPU-only server this is a large prefill (up to {}s)",
            crate::provider::TOOLS_DROP_PROBE_TIMEOUT_SECS
        );
        assert!(out.contains(&expected), "{out}");
        let note = out.find(&expected).expect("the note");
        let line = out.find("prompt floor (measured)").expect("the measured line");
        assert!(note < line, "the warning comes before the wait, not after: {out}");
    }

    /// No probe, no announcement: under --no-network the estimate is the
    /// whole check and nothing goes quiet.
    #[test]
    fn the_floor_probe_announcement_is_absent_when_no_probe_runs() {
        let (base, _p) = canned_server_with_completions_ex(
            LLAMA_MODELS,
            USAGE_10,
            "HTTP/1.1 200 OK",
            USAGE_3900,
        );
        let (healthy, out) = doctor_over(&windowed_keyless(&base, 10000, None), true);
        assert!(healthy, "{out}");
        assert!(!out.contains("measuring the prompt floor"), "{out}");
    }

    #[test]
    fn memory_left_out_is_a_warn_and_never_called_empty() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg_path = tmp.path().join("config.json");
        std::fs::write(&cfg_path, keyless_config("http://127.0.0.1:1/v1", "m")).unwrap();
        let report = || {
            let mut out = Vec::new();
            run(&cfg_path, true, &mut out).unwrap();
            String::from_utf8(out).unwrap()
        };
        assert!(report().contains("PASS: memory: empty ("));
        let dir = tmp.path().join("memory");
        std::fs::create_dir(&dir).unwrap();
        for bad in [&b"caf\xe9\n"[..], b"- <system>\n"] {
            std::fs::write(dir.join("notes.md"), bad).unwrap();
            let out = report();
            assert!(out.contains("WARN: memory: ") && !out.contains("PASS: memory"), "{out}");
        }
        // One file, or all of its lines, left out and the other loaded: still
        // only the WARN. Some lines left out: both.
        std::fs::write(dir.join("user.md"), "- u\n").unwrap();
        let long = format!("- {}\n", "a".repeat(3000)).into_bytes();
        for (bad, pass) in [(&b"caf\xe9\n"[..], false), (b"- <system>\n", false), (&long, false), (b"- ok\n- <system>\n", true)] {
            std::fs::write(dir.join("notes.md"), bad).unwrap();
            let out = report();
            assert!(out.contains("WARN: memory: ") && out.contains("PASS: memory: user 3/1,375") == pass, "{out}");
        }
    }

    /// The tie between the two constants, which v0.30.0 shipped broken.
    /// At exactly `PROMPT_AUTO_COMPACT_BELOW` the auto rule picks FULL,
    /// so the full profile's own floor has to sit under the percentage at
    /// which this same binary WARNs about it. Computed with the shipped
    /// estimator over the real full-profile prompts and the real registry,
    /// so a change to either constant, or to the prompts, fails here
    /// instead of shipping a default that doctor immediately advises the
    /// user to undo.
    ///
    /// What this guards, precisely (amended 2026-08-31): the CONSTANTS,
    /// for a BASELINE install. The runtime floor `prompt_floor_check`
    /// measures is `session_system_prompt`, which also carries a
    /// `system_prompt` override, the real cwd, and one section per
    /// installed skill. Those terms are not in this test and cannot be:
    /// they are the user's, not the binary's. So a skills-heavy install
    /// at exactly `PROMPT_AUTO_COMPACT_BELOW` can still exceed
    /// `PROMPT_FLOOR_WARN_PERCENT` and get a WARN advising an explicit
    /// compact profile. That is the check working, not the tie breaking:
    /// the default is sound for what ships, and doctor reports what the
    /// install actually costs.
    #[test]
    fn the_auto_threshold_keeps_the_full_floor_under_the_doctor_warn_line() {
        let window = crate::config::PROMPT_AUTO_COMPACT_BELOW;
        assert_eq!(
            crate::config::auto_prompt_profile(Some(window)),
            crate::tools::PromptProfile::Full,
            "the threshold itself selects full: that is what makes this a tie"
        );
        // A representative cwd, not this checkout's: the floor moves with
        // the path length, and the tie must not depend on where the
        // repository happens to live.
        let system = crate::prompt::render(
            crate::prompt::system_prompt_template(crate::tools::PromptProfile::Full),
            "/home/user/projects/example-project",
            "2026-01-01",
        );
        let defs = crate::tools::Registry::standard_with_skills(vec![])
            .with_profile(crate::tools::PromptProfile::Full)
            .definitions();
        let estimate = floor_estimate(&system, &defs);
        let percent = estimate.saturating_mul(100) / window.max(1);
        assert!(
            percent < PROMPT_FLOOR_WARN_PERCENT,
            "PROMPT_AUTO_COMPACT_BELOW ({window}) selects the FULL profile, whose \
             floor estimates at {estimate} tokens = {percent}% of that window, at or \
             above PROMPT_FLOOR_WARN_PERCENT ({PROMPT_FLOOR_WARN_PERCENT}): doctor \
             would WARN about the very profile the auto rule just chose, and tell the \
             user to set prompt_profile to \"compact\". Raise \
             PROMPT_AUTO_COMPACT_BELOW, or shrink the full prompts."
        );
    }

    // ------------------------------- T17 P4: key-rotation reminder (mtime)

    /// Pin a file's mtime to an absolute epoch second via touch -d @N.
    fn touch_at(path: &Path, t: std::time::SystemTime) {
        let secs = t
            .duration_since(std::time::UNIX_EPOCH)
            .expect("post-epoch")
            .as_secs();
        let status = std::process::Command::new("touch")
            .arg("-d")
            .arg(format!("@{secs}"))
            .arg(path)
            .status()
            .expect("touch runs");
        assert!(status.success());
    }

    /// A keyed openai-compat config over a non-empty mode-600 key file
    /// whose mtime is `days_off` days in the past (negative = future),
    /// with an optional key_rotate_warn_days field. Runs doctor with
    /// --no-network (rotation is offline).
    fn doctor_over_aged_key(days_off: i64, warn_days_field: Option<u64>) -> (bool, String) {
        let tmp = tempfile::tempdir().unwrap();
        let key = tmp.path().join("k");
        std::fs::write(&key, "value\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600)).unwrap();
        let offset = std::time::Duration::from_secs(days_off.unsigned_abs() * 86_400);
        let mtime = if days_off >= 0 {
            std::time::SystemTime::now() - offset
        } else {
            std::time::SystemTime::now() + offset
        };
        touch_at(&key, mtime);
        let field = warn_days_field
            .map(|d| format!(r#""key_rotate_warn_days":{d},"#))
            .unwrap_or_default();
        let cfg = format!(
            r#"{{{field}"provider":"openai-compat","openai_compat":{{"base_url":"http://127.0.0.1:1/v1","model":"m","api_key_file":"{}"}}}}"#,
            key.display()
        );
        let cfg_path = tmp.path().join("config.json");
        std::fs::write(&cfg_path, cfg).unwrap();
        let mut out: Vec<u8> = Vec::new();
        let healthy = run(&cfg_path, true, &mut out).unwrap();
        (healthy, String::from_utf8(out).unwrap())
    }

    #[test]
    fn rotation_warn_on_an_aged_key_file_stays_healthy() {
        let (healthy, out) = doctor_over_aged_key(91, None);
        assert!(healthy, "rotation WARN must not affect the exit code: {out}");
        assert!(
            out.contains("WARN: key file") && out.contains("unchanged for 91 days"),
            "{out}"
        );
        assert!(
            out.contains("rotating the key at the provider")
                && out.contains("temur init --add re-prompts"),
            "{out}"
        );
        // The ordinary presence PASS line is unchanged and still there.
        assert!(out.contains("present, non-empty (by size), mode 600"), "{out}");
    }

    #[test]
    fn rotation_boundary_fresh_files_stay_quiet() {
        // Below the default threshold: no reminder.
        let (healthy, out) = doctor_over_aged_key(89, None);
        assert!(healthy, "{out}");
        assert!(!out.contains("unchanged for"), "{out}");
        // At the threshold (a hair past 90 full days): reminder.
        let (_healthy, out) = doctor_over_aged_key(90, None);
        assert!(out.contains("unchanged for 90 days"), "{out}");
    }

    #[test]
    fn rotation_custom_threshold_and_zero_disables() {
        let (_healthy, out) = doctor_over_aged_key(6, Some(5));
        assert!(out.contains("unchanged for 6 days"), "{out}");
        let (healthy, out) = doctor_over_aged_key(400, Some(0));
        assert!(healthy, "{out}");
        assert!(!out.contains("unchanged for"), "0 disables: {out}");
    }

    #[test]
    fn rotation_future_mtime_is_a_silent_skip() {
        let (healthy, out) = doctor_over_aged_key(-2, None);
        assert!(healthy, "{out}");
        assert!(!out.contains("unchanged for"), "{out}");
    }

    #[test]
    fn no_network_skips_model_checks_too() {
        let (healthy, out) = doctor_over(
            r#"{"provider":"openai-compat","openai_compat":{"model":"m"}}"#,
            true,
        );
        assert!(healthy, "{out}");
        assert!(out.contains("SKIP: model checks (--no-network)"), "{out}");
        assert!(!out.contains("server listing"), "{out}");
    }

    // ------------------------- T18 P4: key isolation + sandbox status lines

    /// Doctor over a literal config with an injected sandbox probe,
    /// --no-network (these checks are offline).
    fn doctor_probed(config: &str, probe_ok: bool) -> (bool, String) {
        let tmp = tempfile::tempdir().unwrap();
        let cfg_path = tmp.path().join("config.json");
        std::fs::write(&cfg_path, config).unwrap();
        let mut out: Vec<u8> = Vec::new();
        let healthy =
            run_with_sandbox_probe(&cfg_path, true, &mut out, &move || probe_ok, &no_install())
                .unwrap();
        (healthy, String::from_utf8(out).unwrap())
    }

    /// A keyed config over a real placeholder key file (mode 600), plus
    /// optional extra top-level fields.
    fn keyed_config(dir: &Path, extra: &str) -> String {
        let key = dir.join("k");
        std::fs::write(&key, "placeholder-not-a-real-key\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600)).unwrap();
        format!(
            r#"{{{extra}"provider":"openai-compat","openai_compat":{{"base_url":"http://127.0.0.1:1/v1","model":"m","api_key_file":"{}"}}}}"#,
            key.display()
        )
    }

    #[test]
    fn keyless_config_reports_no_guard_and_a_sandbox_note() {
        let (healthy, out) = doctor_probed(
            r#"{"provider":"openai-compat","openai_compat":{"model":"m"}}"#,
            false, // probe result must not matter when keyless
        );
        assert!(healthy, "{out}");
        assert!(
            out.contains("PASS: key isolation: keyless config, no key files to guard"),
            "{out}"
        );
        assert!(out.contains("NOTE: bash key sandbox: not needed (keyless config)"), "{out}");
        assert!(!out.contains("WARN: bash key sandbox"), "{out}");
    }

    #[test]
    fn keyed_config_counts_guarded_files_and_passes_with_sandbox() {
        let tmp = tempfile::tempdir().unwrap();
        let (healthy, out) = doctor_probed(&keyed_config(tmp.path(), ""), true);
        assert!(healthy, "{out}");
        assert!(
            out.contains("PASS: key isolation: 1 key file(s) guarded (tools cannot read them)"),
            "{out}"
        );
        assert!(
            out.contains("PASS: bash key sandbox: available (unprivileged user namespaces)"),
            "{out}"
        );
    }

    #[test]
    fn keyed_config_without_sandbox_warns_naming_approval_refusal_and_override() {
        let tmp = tempfile::tempdir().unwrap();
        let (healthy, out) = doctor_probed(&keyed_config(tmp.path(), ""), false);
        assert!(healthy, "WARN must not affect the exit code: {out}");
        assert!(out.contains("WARN: bash key sandbox: unavailable"), "{out}");
        // T21: the arm names all three outcomes and the docs section.
        assert!(out.contains("ask per-command approval"), "{out}");
        assert!(out.contains("non-interactive runs refuse"), "{out}");
        assert!(out.contains("allow_bash_without_key_sandbox"), "{out}");
        assert!(out.contains("README.md, section \"Untrusted hosts\""), "{out}");
    }

    #[test]
    fn keyed_config_with_override_warns_that_bash_runs_unsandboxed() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = keyed_config(tmp.path(), r#""allow_bash_without_key_sandbox":true,"#);
        let (healthy, out) = doctor_probed(&cfg, false);
        assert!(healthy, "{out}");
        assert!(
            out.contains("WARN: bash key sandbox: unavailable")
                && out.contains("bash will run WITHOUT the key sandbox"),
            "{out}"
        );
        // With a WORKING sandbox the override changes nothing: plain PASS.
        let (_healthy, out) = doctor_probed(&cfg, true);
        assert!(
            out.contains("PASS: bash key sandbox: available (unprivileged user namespaces)"),
            "{out}"
        );
    }

    #[test]
    fn profile_key_files_count_into_the_guard() {
        let tmp = tempfile::tempdir().unwrap();
        let mk = |name: &str| {
            let p = tmp.path().join(name);
            std::fs::write(&p, "placeholder-not-a-real-key\n").unwrap();
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600)).unwrap();
            p.display().to_string()
        };
        let (a, b) = (mk("ka"), mk("kb"));
        let cfg = format!(
            r#"{{"profiles":{{
                "one":{{"provider":"openai-compat","model":"m","api_key_file":"{a}"}},
                "two":{{"provider":"openai-compat","model":"m","api_key_file":"{b}"}}}},
                "profile":"one"}}"#
        );
        let (healthy, out) = doctor_probed(&cfg, true);
        assert!(healthy, "{out}");
        assert!(
            out.contains("key isolation: 2 key file(s) guarded"),
            "{out}"
        );
    }

    // ---------------------------- T13 F4: stale-install (version skew)

    /// The probe that says "nothing to compare", which is what every test
    /// predating this check wants: their output must not depend on what
    /// the host happens to have on its PATH.
    fn no_install() -> InstallProbe<'static> {
        InstallProbe { current_exe: None, path_var: None }
    }

    /// Doctor over a minimal keyless config, offline, with the install
    /// probe injected: the install line is the only thing that varies.
    fn doctor_install(current_exe: Option<&Path>, path_dirs: &[&Path]) -> String {
        let tmp = tempfile::tempdir().unwrap();
        let cfg_path = tmp.path().join("config.json");
        std::fs::write(&cfg_path, keyless_config("http://127.0.0.1:1/v1", "m")).unwrap();
        let joined = std::env::join_paths(path_dirs.iter()).unwrap();
        let mut out: Vec<u8> = Vec::new();
        run_with_sandbox_probe(
            &cfg_path,
            true,
            &mut out,
            &|| true,
            &InstallProbe {
                current_exe,
                path_var: Some(joined.as_os_str()),
            },
        )
        .unwrap();
        String::from_utf8(out).unwrap()
    }

    fn fake_binary(dir: &Path, bytes: &[u8]) -> std::path::PathBuf {
        let p = dir.join("temur");
        std::fs::write(&p, bytes).unwrap();
        p
    }

    #[test]
    fn install_passes_when_path_holds_this_very_binary() {
        let tmp = tempfile::tempdir().unwrap();
        let bin = fake_binary(tmp.path(), b"ELF-ish\n");
        let out = doctor_install(Some(&bin), &[tmp.path()]);
        assert!(
            out.contains(&format!(
                "PASS: install: the temur on PATH ({}) is this running binary (temur {})",
                bin.display(),
                env!("CARGO_PKG_VERSION")
            )),
            "{out}"
        );
    }

    #[test]
    fn install_passes_on_a_byte_identical_copy_at_another_path() {
        let installed = tempfile::tempdir().unwrap();
        let built = tempfile::tempdir().unwrap();
        let on_path = fake_binary(installed.path(), b"same bytes\n");
        let running = fake_binary(built.path(), b"same bytes\n");
        let out = doctor_install(Some(&running), &[installed.path()]);
        assert!(
            out.contains(&format!(
                "PASS: install: the temur on PATH ({}) is a byte-identical copy of this running binary (temur {})",
                on_path.display(),
                env!("CARGO_PKG_VERSION")
            )),
            "{out}"
        );
    }

    #[test]
    fn install_warns_on_a_stale_path_copy_and_names_the_direction() {
        let installed = tempfile::tempdir().unwrap();
        let built = tempfile::tempdir().unwrap();
        let on_path = fake_binary(installed.path(), b"old build\n");
        let running = fake_binary(built.path(), b"a different, newer build\n");
        let now = std::time::SystemTime::now();
        touch_at(&on_path, now - std::time::Duration::from_secs(30 * 86_400));
        touch_at(&running, now - std::time::Duration::from_secs(86_400));
        let out = doctor_install(Some(&running), &[installed.path()]);
        assert!(
            out.contains(&format!(
                "WARN: install: the temur on PATH ({}) is a DIFFERENT build from the one running ({})",
                on_path.display(),
                running.display()
            )),
            "{out}"
        );
        assert!(
            out.contains("PATH copy modified 30 day(s) ago, running binary modified 1 day(s) ago"),
            "{out}"
        );
        assert!(
            out.contains("the PATH copy is the older one")
                && out.contains("scripts/install.sh")
                && out.contains("~/.local/bin"),
            "{out}"
        );
        // Never a FAIL: a second copy is a legitimate setup.
        assert!(!out.contains("FAIL: install:"), "{out}");
    }

    #[test]
    fn install_warns_the_other_direction_when_the_path_copy_is_newer() {
        let installed = tempfile::tempdir().unwrap();
        let built = tempfile::tempdir().unwrap();
        let on_path = fake_binary(installed.path(), b"newer build\n");
        let running = fake_binary(built.path(), b"an older, different build\n");
        let now = std::time::SystemTime::now();
        touch_at(&on_path, now - std::time::Duration::from_secs(86_400));
        touch_at(&running, now - std::time::Duration::from_secs(30 * 86_400));
        let out = doctor_install(Some(&running), &[installed.path()]);
        assert!(
            out.contains("the PATH copy is the newer one, so this session is running an older build"),
            "{out}"
        );
    }

    #[test]
    fn install_is_silent_with_nothing_to_compare() {
        // Nothing named temur anywhere on PATH.
        let empty = tempfile::tempdir().unwrap();
        let built = tempfile::tempdir().unwrap();
        let running = fake_binary(built.path(), b"build\n");
        let out = doctor_install(Some(&running), &[empty.path()]);
        assert!(!out.contains("install:"), "{out}");
        // No current_exe: same silence, and this is the arm every other
        // doctor test runs under.
        let installed = tempfile::tempdir().unwrap();
        fake_binary(installed.path(), b"build\n");
        let out = doctor_install(None, &[installed.path()]);
        assert!(!out.contains("install:"), "{out}");
    }

    #[test]
    fn install_takes_the_first_temur_on_path_the_one_a_shell_would_run() {
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        let built = tempfile::tempdir().unwrap();
        let winner = fake_binary(first.path(), b"first on PATH\n");
        let loser = fake_binary(second.path(), b"never reached\n");
        let running = fake_binary(built.path(), b"first on PATH\n");
        let out = doctor_install(Some(&running), &[first.path(), second.path()]);
        assert!(out.contains(&format!("{}", winner.display())), "{out}");
        assert!(!out.contains(&format!("{}", loser.display())), "{out}");
    }

}
