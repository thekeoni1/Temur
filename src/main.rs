use temur::agent::{Session, SessionConfig};
use temur::provider::anthropic::AnthropicProvider;
use temur::provider::openai_compat::OpenAiCompatProvider;
use temur::provider::transport::ReplayTransport;
use temur::provider::Provider;
use temur::tools::Registry;
use temur::agent::events::AgentEvent;
use temur::ui::tui::{SessionInfo, TuiUi};
use temur::ui::{repl::ReplUi, Ui};
use temur::{config, error, secret};
use std::io::IsTerminal;
use std::process::ExitCode;

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn main() -> ExitCode {
    env_logger::init();
    match run() {
        Ok(code) => code,
        Err(e) => {
            eprintln!("temur: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<ExitCode, error::Error> {
    use lexopt::prelude::*;
    let mut parser = lexopt::Parser::from_env();
    let mut cmd: Option<String> = None;
    let mut mock: Option<String> = None;
    let mut capture: Option<String> = None;
    // --continue (`continue` is a keyword, hence the variable name): resume
    // this directory's saved session instead of starting fresh.
    let mut resume = false;
    // --resume <key> (T10): resume a session by name / file-name prefix,
    // resolved over ALL saved sessions. Distinct from --continue, which
    // takes no key and always means this directory's default session.
    let mut resume_key: Option<String> = None;
    // UI selection: --tui / --plain force it; default is TUI on a real
    // terminal, plain line REPL otherwise (so piped/scripted use — the mock
    // e2e, operator scripts — is unchanged without any flag).
    let mut force_tui = false;
    let mut force_plain = false;
    // -p/--prompt (T14): one-shot mode. Run exactly one full agentic turn
    // over this prompt on the plain path, then exit by outcome.
    let mut oneshot: Option<String> = None;
    // --force (T14): only meaningful for `init` (overwrite an existing
    // config); rejected anywhere else so a typo cannot look accepted.
    let mut force = false;
    // --no-network (T14): only meaningful for `doctor` (skip probes).
    let mut no_network = false;
    // --add <template> (T17): only meaningful for `init` (merge a template
    // into an existing config as profiles, instead of writing a fresh one).
    let mut add: Option<String> = None;
    // --allow-mutations (T46): the flag form of `"approve_mutations":
    // "allow"`. Interactive sessions stop asking; one-shot -p stops
    // refusing. It answers the mutation question only: an `ask` or `deny`
    // permission rule from the config still applies.
    let mut allow_mutations = false;
    // T55: refuse a repository's TEMUR.md / AGENTS.md for this run. The
    // flag WINS over the config key, in both directions of the config.
    let mut no_project_instructions = false;
    while let Some(arg) = parser.next()? {
        match arg {
            // T49. Beside --version and for the same reason: a requested
            // output, printed before config load and before any subcommand
            // validation, so it works on a machine with no config at all.
            Long("help") | Short('h') => {
                print!("{}", usage_text());
                return Ok(ExitCode::SUCCESS);
            }
            Long("version") | Short('V') => {
                println!("temur {VERSION}");
                return Ok(ExitCode::SUCCESS);
            }
            Long("mock") => mock = Some(parser.value()?.string()?),
            Long("capture-sse") => capture = Some(parser.value()?.string()?),
            Long("continue") => resume = true,
            Long("resume") => resume_key = Some(parser.value()?.string()?),
            Long("tui") => force_tui = true,
            Long("plain") => force_plain = true,
            Short('p') | Long("prompt") => oneshot = Some(parser.value()?.string()?),
            Long("force") => force = true,
            Long("no-network") => no_network = true,
            Long("add") => add = Some(parser.value()?.string()?),
            Long("allow-mutations") => allow_mutations = true,
            Long("no-project-instructions") => no_project_instructions = true,
            // `help` is a known command, answered here rather than in the
            // dispatch below so it shares --help's exact path. Every other
            // value still falls through to "unknown command".
            Value(v) if cmd.is_none() && v == "help" => {
                print!("{}", usage_text());
                return Ok(ExitCode::SUCCESS);
            }
            Value(v) if cmd.is_none() => cmd = Some(v.string()?),
            arg => return Err(arg.unexpected().into()),
        }
    }
    if force && cmd.as_deref() != Some("init") {
        return Err(error::Error::Usage(
            "--force is only valid with the init subcommand".into(),
        ));
    }
    if no_network && cmd.as_deref() != Some("doctor") {
        return Err(error::Error::Usage(
            "--no-network is only valid with the doctor subcommand".into(),
        ));
    }
    if add.is_some() && cmd.as_deref() != Some("init") {
        return Err(error::Error::Usage(
            "--add is only valid with the init subcommand".into(),
        ));
    }
    // Contradictory by construction: --force overwrites the whole config,
    // --add merges into it.
    if add.is_some() && force {
        return Err(error::Error::Usage(
            "--force does not combine with --add (init --add merges into the existing config)"
                .into(),
        ));
    }
    // A session flag, not a subcommand one: init/doctor/tls-probe run no
    // tools at all, so accepting it there would let a typo look accepted.
    if allow_mutations && cmd.is_some() {
        return Err(error::Error::Usage(
            "--allow-mutations is only valid for a session, not a subcommand".into(),
        ));
    }
    // Same rule, same reason: a subcommand builds no system prompt, so
    // accepting the flag there would let a typo look accepted.
    if no_project_instructions && cmd.is_some() {
        return Err(error::Error::Usage(
            "--no-project-instructions is only valid for a session, not a subcommand".into(),
        ));
    }
    if force_tui && force_plain {
        return Err(error::Error::Usage("--tui and --plain are mutually exclusive".into()));
    }
    // One-shot is plain by definition: there is nothing interactive to draw.
    if oneshot.is_some() && force_tui {
        return Err(error::Error::Usage(
            "-p/--prompt and --tui are mutually exclusive".into(),
        ));
    }
    if oneshot.is_some() && cmd.is_some() {
        return Err(error::Error::Usage(
            "-p/--prompt does not combine with a subcommand".into(),
        ));
    }
    // One resume flag at a time: they disagree about WHICH file to load.
    if resume && resume_key.is_some() {
        return Err(error::Error::Usage(
            "--continue and --resume are mutually exclusive".into(),
        ));
    }
    // Persistence is disabled under --mock (fixtures must never touch real
    // state), so a --continue/--resume there could only ever mislead.
    if resume && mock.is_some() {
        return Err(error::Error::Usage("--continue is unavailable with --mock".into()));
    }
    if resume_key.is_some() && mock.is_some() {
        return Err(error::Error::Usage("--resume is unavailable with --mock".into()));
    }
    let use_tui = if oneshot.is_some() || force_plain {
        false
    } else if force_tui {
        true
    } else {
        std::io::stdin().is_terminal() && std::io::stdout().is_terminal()
    };
    // T13 F13(a). Reachable only through --tui, since auto-select above
    // already requires both terminals. The TUI's event source needs a real
    // terminal on both ends; given a pipe it draws a prompt it can never
    // read from and spins on redraws indefinitely. Refuse up front, naming
    // the two ways to get work done without a terminal.
    if use_tui && !(std::io::stdin().is_terminal() && std::io::stdout().is_terminal()) {
        return Err(error::Error::Usage(
            "the TUI needs a terminal on stdin and stdout: use -p \"...\" for piped one-shot input, or --plain for the line REPL".into(),
        ));
    }

    match cmd.as_deref() {
        Some("init") => {
            let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
            // T15+T22: the wizard's ONLY network capabilities, the two
            // keyless, unauthenticated GETs (listing + /props context
            // probe), both on the short timeout.
            let list = |base: &str| {
                temur::provider::list_models_keyless(
                    base,
                    std::time::Duration::from_secs(
                        temur::provider::KEYLESS_LISTING_TIMEOUT_SECS,
                    ),
                )
            };
            let probe = |base: &str| {
                temur::provider::probe_props_context(
                    base,
                    std::time::Duration::from_secs(
                        temur::provider::KEYLESS_LISTING_TIMEOUT_SECS,
                    ),
                )
            };
            // T17 P3: the hidden key prompt's terminal seam, real termios
            // over stdin here.
            let mut term = temur::init::StdinKeyTerminal::new();
            match &add {
                Some(template) => temur::init::run_add(
                    &config::config_path(),
                    home.as_deref(),
                    template,
                    &mut std::io::stdin().lock(),
                    &mut std::io::stdout(),
                    &list,
                    &probe,
                    &mut term,
                )?,
                None => temur::init::run(
                    &config::config_path(),
                    home.as_deref(),
                    force,
                    &mut std::io::stdin().lock(),
                    &mut std::io::stdout(),
                    &list,
                    &probe,
                    &mut term,
                )?,
            }
            Ok(ExitCode::SUCCESS)
        }
        Some("doctor") => {
            let healthy = temur::doctor::run(
                &config::config_path(),
                no_network,
                &mut std::io::stdout(),
            )?;
            Ok(if healthy {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            })
        }
        Some("tls-probe") => {
            tls_probe()?;
            Ok(ExitCode::SUCCESS)
        }
        Some("tui-probe") => {
            temur::ui::tui::probe()?;
            Ok(ExitCode::SUCCESS)
        }
        Some(other) => Err(error::Error::Usage(format!("unknown command: {other}"))),
        None => repl(
            mock,
            capture,
            use_tui,
            resume,
            resume_key,
            oneshot,
            allow_mutations,
            no_project_instructions,
        ),
    }
}

fn repl(
    mock: Option<String>,
    capture: Option<String>,
    use_tui: bool,
    resume: bool,
    resume_key: Option<String>,
    oneshot: Option<String>,
    allow_mutations: bool,
    no_project_instructions: bool,
) -> Result<ExitCode, error::Error> {
    let (cfg, cfg_existed) = config::Config::load_reporting()?;
    // Validated up front: an unknown GLOBAL prompt_profile is a startup
    // error even when every named profile overrides it (per-profile values
    // are validated inside resolved_profiles below).
    cfg.prompt_profile_spec()?;
    let cwd = std::env::current_dir()?;
    // T63: the date the prompt carries, resolved once here while `mock` is
    // still borrowable. A /model profile swap reuses it, so the prompt prefix
    // stays byte-stable for the session even across midnight.
    let now_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let (prompt_date, prompt_date_note) = temur::prompt::prompt_date(
        mock.is_some(),
        std::env::var("TEMUR_TODAY").ok().as_deref(),
        now_secs,
    );

    // Session persistence (T5), resolved up front so a bad cap is a startup
    // error, not a mid-session surprise. Default-on for live runs; disabled
    // under --mock — fixtures must never touch real state. --capture-sse
    // runs keep it on. Nothing is written here: a fresh run only overwrites
    // this directory's file on its FIRST SAVE, so launching and quitting
    // without a turn never destroys a resumable session.
    let session_max_bytes = cfg.session_max_bytes()?;
    // T10: resolved once; /sessions, /resume, /new, and --resume all work
    // over this directory. `persist_path` is mutable now — /resume and /new
    // redirect where the driver loop saves.
    let sessions_dir = temur::session_store::sessions_dir(cfg.sessions_dir.as_deref());
    let mut persist_path = if mock.is_none() {
        Some(temur::session_store::session_path(&sessions_dir, &cwd))
    } else {
        None
    };
    // Why `persist_path` is None when it is not `--mock` (T66 P0b): set
    // only when a plain start could not archive the previous session.
    let mut persist_off_reason: Option<&'static str> = None;
    // The live session's name (None = default), recorded by every save.
    let mut session_name: Option<String> = None;

    // Resolve the skill search path and enumerate installed skills once at
    // startup. Env override wins over config; both fall back to the always-included
    // `.temur/skills` defaults resolved inside skill_dirs().
    let skill_override = std::env::var("TEMUR_SKILLS_DIR")
        .or_else(|_| std::env::var("OPENCODE_SKILLS_DIR")) // pre-rename name, one release
        .ok()
        .or_else(|| cfg.skills_dir.clone());
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    let skill_dirs =
        temur::skills::skill_dirs(skill_override.as_deref(), &cwd, home.as_deref());
    let installed_skills = temur::skills::enumerate(&skill_dirs);

    // Provider selection (T2; named profiles T8). The default stays
    // anthropic — selecting anything else is a config change, never
    // inferred. Every named profile is validated eagerly here, so a later
    // `/model` switch can only fail on credential/IO problems; with no
    // startup profile the base fields resolve through the pre-T8 path,
    // byte-identical behavior (and error strings) included. --mock replays
    // fixtures through the SELECTED provider, so the selection path itself
    // is exercised offline.
    let profiles = cfg.resolved_profiles()?;
    let (mut active_profile, mut resolved) = cfg.startup_selection(&profiles)?;
    // T14 first-run quickstart: a genuinely missing config file on a live
    // run (--mock replays never need credentials) whose selection would need
    // a key that is not there means the very next step is the raw
    // "secret: APP_SECRET_FILE is not set" error. Replace that with
    // guidance. Any EXISTING config file, and any run with a usable
    // credential path (the appsvc launcher sets APP_SECRET_FILE with no
    // config file at all), behaves byte-identically to before.
    if !cfg_existed
        && mock.is_none()
        && resolved.provider == "anthropic"
        && resolved.api_key_file.is_none()
        && std::env::var_os("APP_SECRET_FILE").is_none()
    {
        eprint!("{}", quickstart_text());
        return Ok(ExitCode::FAILURE);
    }
    // T42 P4: a keyless local endpoint that never said how big its window
    // is. Before T42 that meant the whole session ran blind: no context
    // advisory, no auto-compaction, and the unscaled tool-output ceiling,
    // which is the combination desktop experiment 5 watched fill a 12,288
    // window in one tool result. llama.cpp will simply tell us, so ask.
    //
    // The T22 probe, unchanged and under its own amendment contract: a
    // keyless GET taking a base URL and nothing else, so it cannot attach
    // an auth header or touch a key file by construction. A miss (server
    // down, not llama.cpp, --no-network shape) is silent and behavior is
    // exactly what it was; doctor is the surface that DIAGNOSES a missing
    // window, and it still recommends the explicit config line.
    //
    // Declared here rather than below because this notice must land before
    // the T41 auto-profile line it can cause.
    let mut pending_notices: Vec<String> = Vec::new();
    if let Some(note) = prompt_date_note {
        pending_notices.push(note);
    }
    // T63 P4 (D25, Rulings T63-7 and T63-8): one keyless GET of the listing
    // reads served and trained, with /props as the fallback for served. With
    // no window configured the probe fills it (case 1). With a configured
    // window below the auto threshold on an auto profile it only learns the
    // trained size (case 2): the configured window stays authoritative and is
    // never replaced or compared here, and the only effect is the wording of
    // the compact notice below.
    let mut probed_trained: Option<u64> = None;
    let mut window_probed = false;
    if temur::config::wants_startup_context_probe(&resolved, mock.is_some()) {
        let fills_window = resolved.context_window.is_none();
        // T65 P3 (review finding 8): case 2 already has its window and only
        // wants the trained size for the notice's wording, so it asks for
        // one request and never /props, which can only supply served.
        let want = if fills_window {
            temur::provider::Wanted::ServedAndTrained
        } else {
            temur::provider::Wanted::TrainedOnly
        };
        let server = temur::provider::probe_server_context(
            &resolved.base_url,
            &resolved.model,
            want,
            std::time::Duration::from_secs(temur::provider::KEYLESS_LISTING_TIMEOUT_SECS),
        );
        probed_trained = server.trained;
        if let (true, Some(n)) = (fills_window, server.served) {
            pending_notices.push(temur::config::apply_probed_context_window_from(
                &mut resolved,
                n,
                server.served_from,
            ));
            window_probed = true;
        }
    }
    let is_compat = resolved.provider == "openai-compat";
    let model = resolved.model.clone();
    // T63 P4 (D26): where an openai-compat selection points, for the banner
    // and the TUI header. Other providers show exactly what they did.
    let host_label = (resolved.provider == "openai-compat")
        .then(|| temur::provider::endpoint_locality(&resolved.base_url));
    let cwd_display = cwd.display().to_string();
    // T9: the ACTIVE prompt profile — starts as the startup selection's
    // (profile's own > global > full), then tracks `/model` switches.
    let mut current_prompt_profile = resolved.prompt_profile;
    // T9: the FULL active selection, tracked for `/models` and raw-id
    // `/model` switches (both derive endpoint/credentials/limits from it).
    let mut active_resolved = resolved.clone();

    // --continue: load BEFORE provider construction — "you have no session
    // to resume" should not hide behind a credential error — and FAIL FAST
    // on a missing, corrupt, or wrong-version file: never silently start a
    // fresh session over the very file the user asked to resume. The replay
    // event and notices are collected here but emitted only after UI
    // construction (the TUI swallows pre-alt-screen printlns).
    //
    // T10: the seeded history is also flattened into a SessionLoaded event,
    // so BOTH UIs render the resumed backscroll; advisory notices (provider/
    // model/cwd mismatches, the dropped-prompt rule) follow it, surviving
    // the TUI's transcript rebuild.
    // T41: the auto rule picked compact for this selection, so say so once.
    // A user who never wrote "compact" anywhere should not have to guess why
    // the tool descriptions look short, and the line names the override.
    // Nothing is printed when auto chose full: that is the shape every
    // config had before T41.
    if let (
        temur::config::PromptProfileSource::Auto,
        temur::tools::PromptProfile::Compact,
        Some(w),
    ) = (
        resolved.prompt_profile_source,
        resolved.prompt_profile,
        resolved.context_window,
    ) {
        pending_notices.push(temur::config::auto_compact_notice_with(
            w,
            probed_trained,
            window_probed,
        ));
    }
    let mut pending_loaded: Option<AgentEvent> = None;
    let seed = if resume || resume_key.is_some() {
        // Which file: --continue = this directory's default session;
        // --resume <key> = resolved over the full listing, exactly like
        // /resume (and the resumed file becomes the save target).
        let path: std::path::PathBuf = match &resume_key {
            None => persist_path
                .clone()
                .expect("--continue with --mock is rejected at argument parsing"),
            Some(key) => {
                let entries = temur::session_store::list_sessions(&sessions_dir);
                if entries.is_empty() {
                    return Err(error::Error::Session(format!(
                        "no saved sessions in {} — sessions are created by a first turn, so \
                         there is nothing to --resume yet",
                        sessions_dir.display()
                    )));
                }
                match temur::session_store::resolve_session_key(&entries, &cwd_display, key) {
                    Ok(e) => sessions_dir.join(&e.file_name),
                    Err(msg) => return Err(error::Error::Session(msg)),
                }
            }
        };
        let file = match temur::session_store::load(&path) {
            Ok(f) => f,
            Err(e @ temur::session_store::StoreError::Missing { .. })
                if resume_key.is_none() =>
            {
                return Err(error::Error::Session(format!(
                    "{e} — run without --continue to start one"
                )))
            }
            Err(e) => return Err(e.into()),
        };
        session_name = file.name.clone();
        persist_path = Some(path);
        pending_notices.extend(temur::session_store::mismatch_notices(
            &file,
            &resolved.provider,
            &model,
            &cwd_display,
        ));
        let (seed, mut notices) = temur::session_store::prepare_seed(file);
        // prepare_seed's contract: notices end with the resume summary; any
        // drop notice precedes it. The summary rides inside SessionLoaded.
        let summary = notices
            .pop()
            .expect("prepare_seed always appends the resume summary");
        pending_notices.extend(notices);
        pending_loaded = Some(AgentEvent::SessionLoaded {
            items: temur::session_store::replay_items(&seed.history),
            notice: summary,
        });
        Some(seed)
    } else {
        // T66 P0b: a plain start saves a fresh session over the directory's
        // default file on its first turn, which used to destroy whatever was
        // there. Archive it first. Not for one-shot -p: it is scripted, and
        // archiving on every call would litter (USAGE says so). --mock has
        // no persist_path. A file that exists but cannot be read is left
        // alone: this run goes unsaved rather than overwrite it.
        if oneshot.is_none() {
            if let Some(path) = persist_path.clone() {
                match temur::session_store::archive_existing(
                    &sessions_dir,
                    &cwd,
                    &path,
                    std::time::SystemTime::now(),
                ) {
                    Ok(Some(a)) => {
                        // T66 P5b: empty the file just copied, the way /clear
                        // saves its emptied session, so a start that runs no
                        // turn does not leave it to be archived again by the
                        // next one. On failure the archive is already safe:
                        // say so and go on, and the first turn's save
                        // overwrites the file as before.
                        let empty = temur::session_store::SessionFileRef {
                            version: temur::session_store::FORMAT_VERSION,
                            provider: &resolved.provider,
                            model: &model,
                            cwd: &cwd_display,
                            history: &[],
                            session_usage: Default::default(),
                            todos: &[],
                            last_context_used: None,
                            name: None,
                            errors: &[],
                        };
                        if let Err(e) =
                            temur::session_store::save(&path, &empty, session_max_bytes, &mut |_| {})
                        {
                            pending_notices.insert(
                                0,
                                format!(
                                    "could not empty the archived session file: {e}; its \
                                     contents stay there until this run's first turn saves"
                                ),
                            );
                        }
                        pending_notices.insert(
                            0,
                            format!(
                                "previous session archived as {a} (/resume {a} brings it back); \
                                 starting fresh"
                            ),
                        );
                    }
                    Ok(None) => {}
                    Err(e) => {
                        pending_notices.insert(
                            0,
                            format!(
                                "could not archive the previous session: {e}; this run is not \
                                 saved, so that file is left as it is"
                            ),
                        );
                        persist_path = None;
                        persist_off_reason = Some(
                            "the previous session file could not be archived; see the startup notice",
                        );
                    }
                }
            }
        }
        None
    };

    // Plain-mode banners keep their exact v1 wording; in TUI mode the same
    // facts live in the header/footer (a pre-alt-screen println would be
    // swallowed anyway). One-shot mode (T14) prints no banner at all:
    // stdout is reserved for the assistant's prose.
    let banner = !use_tui && oneshot.is_none();
    // T18: the credential the startup construction read (None = keyless or
    // mock), registered below for tool-output redaction. Never an extra
    // read: each arm hands over the very string it loaded anyway.
    let mut startup_key: Option<String> = None;
    let provider: Box<dyn Provider> = match &mock {
        Some(paths) => {
            let files: Vec<std::path::PathBuf> =
                paths.split(',').map(std::path::PathBuf::from).collect();
            if banner {
                println!("temur {VERSION} [MOCK replay: {} response(s)]", files.len());
            }
            let replay = Box::new(ReplayTransport::new(files));
            if is_compat {
                Box::new(OpenAiCompatProvider::new(
                    resolved.base_url.clone(),
                    None,
                    resolved.effective_max_tokens_parameter(),
                    replay,
                ))
            } else {
                Box::new(AnthropicProvider::new(
                    "https://mock.invalid",
                    "mock-key".into(),
                    replay,
                ))
            }
        }
        None => {
            if banner {
                match &host_label {
                    Some(host) => println!(
                        "temur {VERSION} (model={model}, thinking={}) \u{b7} {host}",
                        cfg.thinking
                    ),
                    None => println!("temur {VERSION} (model={model}, thinking={})", cfg.thinking),
                }
            }
            match &capture {
                // Tee raw SSE bodies to <base>.<n>.sse for the golden
                // conformance fixtures (operator-run, one-time). Credentials
                // here follow the same by-path rule as build_live.
                Some(base) => {
                    // In one-shot mode this status line moves to stderr with
                    // the rest of the chrome.
                    if oneshot.is_some() {
                        eprintln!("[capture-sse: writing raw streams to {base}.<n>.sse]");
                    } else {
                        println!("[capture-sse: writing raw streams to {base}.<n>.sse]");
                    }
                    if is_compat {
                        let key = match &resolved.api_key_file {
                            Some(p) => Some(secret::load_api_key_from(std::path::Path::new(p))?),
                            None => None,
                        };
                        startup_key = key.clone();
                        Box::new(OpenAiCompatProvider::new(
                            resolved.base_url.clone(),
                            key,
                            resolved.effective_max_tokens_parameter(),
                            Box::new(temur::provider::transport::CaptureTransport::new(
                                temur::provider::openai_compat::transport::HttpTransport::new(),
                                std::path::PathBuf::from(base),
                            )),
                        ))
                    } else {
                        let key = match &resolved.api_key_file {
                            Some(p) => secret::load_api_key_from(std::path::Path::new(p))?,
                            None => secret::load_api_key()?,
                        };
                        startup_key = Some(key.clone());
                        Box::new(AnthropicProvider::new(
                            resolved.base_url.clone(),
                            key,
                            Box::new(temur::provider::transport::CaptureTransport::new(
                                temur::provider::anthropic::transport::HttpTransport::new(),
                                std::path::PathBuf::from(base),
                            )),
                        ))
                    }
                }
                // The one live construction path, shared with `/model` (T8).
                None => {
                    let (provider, key) = temur::provider::build_live_with_key(&resolved)?;
                    startup_key = key;
                    provider
                }
            }
        }
    };

    // T9: ONE place assembles the system prompt for a given prompt profile —
    // startup and `/model` prompt-profile swaps both call it. The config
    // override wins in EITHER profile; the skills section (advertising
    // installed skills so the model knows the skill tool is worth calling)
    // and {cwd} and {date} are captured here. Infallible, so a switch can call it after
    // its provider build already succeeded.
    // T18: built here rather than at set_key_guard below, because T55 has
    // to consult the SAME guard before it opens a project file. One rule,
    // one construction, cloned into the session unchanged.
    let key_guard = temur::tools::KeyGuard::from_selection(&resolved, &profiles);

    // T55: read ONCE, here. The flag wins over the config key in both
    // directions, and the cap is context-scaled exactly like tool output.
    let project = temur::project::load(
        &cwd,
        &key_guard,
        temur::project::cap_chars(resolved.context_window),
        cfg.project_instructions && !no_project_instructions,
    );
    // Visible when it loaded, silent when it did not: absence is the
    // common case. Routed through the notices so the TUI, the plain REPL
    // and one-shot stderr all say the same thing in the same place.
    if let Some(line) = &project.summary {
        pending_notices.push(line.clone());
    }

    // Off under --mock: a fixture must never touch the user's files.
    let memory_dir = (cfg.memory && mock.is_none()).then(|| temur::memory::dir(&temur::config::config_path()));
    let read_memory = || {
        memory_dir
            .as_deref()
            .map(|d| temur::memory::load(d, &key_guard))
            .unwrap_or_default()
    };
    // The snapshot: read here, and again only where a command starts another
    // session (the driver loop below).
    let memory = std::cell::RefCell::new(read_memory());
    pending_notices.extend(memory.borrow().notices());

    let rebuild_system = |profile: temur::tools::PromptProfile| -> String {
        let base_system = cfg.system_prompt.clone().unwrap_or_else(|| {
            temur::prompt::render(
                temur::prompt::system_prompt_template(profile),
                &cwd_display,
                &prompt_date,
            )
        });
        // After the template and the skills section, from the text
        // captured above: a /model profile swap never re-reads disk, so
        // the prompt prefix stays byte-stable across a session (T28).
        temur::prompt::assemble(
            &base_system,
            temur::skills::system_prompt_section(&installed_skills).as_deref(),
            &format!("{}{}", project.block, memory.borrow().block),
        )
    };
    let system = rebuild_system(current_prompt_profile);

    let mut session_cfg = SessionConfig::from_config(&cfg, cwd.clone());
    session_cfg.model = model.clone();
    // Profile overrides (T8): identical to the global values when no profile
    // is active — resolve_base copies them through.
    session_cfg.max_tokens = resolved.max_tokens;
    // T16: the truncation notice names where the limit came from.
    session_cfg.max_tokens_source = active_profile.clone();
    // Advisory context awareness: the window is a property of the served
    // model, so it comes from the selection that knows the server.
    session_cfg.context_window = resolved.context_window;
    // T26: the same rates `/status` estimates at, from the same gate, so the
    // mid-session advisory can only fire where the estimate is real. The
    // step is validated HERE, at startup, so a nonsense value is an error
    // before the first prompt rather than an advisory that never fires.
    session_cfg.cost_rates = temur::cost::CostRates::for_profile(&resolved);
    session_cfg.cost_advisory_step_usd = cfg.cost_advisory_step_usd()?;
    // T46: validated HERE, at startup, for the same reason the cost step is:
    // a nonsense approval mode should be an error before the first prompt,
    // not a silent fallback the user never learns about.
    cfg.validate_approve_mutations()
        .map_err(temur::error::Error::Config)?;
    // T46 PRECEDENCE, recorded here because it is the only place both
    // signals meet: either the flag or `"approve_mutations": "allow"`
    // permits mutations, and where they disagree the FLAG wins, being the
    // per-invocation signal against the standing one. The disagreement is
    // one-sided by construction: neither ever asks for MORE restriction
    // than the default, so nothing here can tighten. Only an `ask`
    // permission rule does, and it asks whatever this says.
    let approve_ask = cfg.approve_mutations_ask() && !allow_mutations;
    // Validated here for the same reason: a bad rule is a startup error.
    let permissions = cfg.permissions(&cwd, home.as_deref())?;
    let rules_ask = permissions.any_ask();
    // T40: resolved HERE because the default depends on the invocation mode,
    // which only main.rs knows. One-shot -p has nobody to act on a context
    // advisory, so it compacts itself; the REPL and TUI keep the advisory.
    session_cfg.auto_compact = cfg.auto_compact_enabled(oneshot.is_some());
    // T61: resolved HERE for the same reason as the line above, and it is
    // the same question asked once further: does anybody see this session?
    // One-shot -p has no reader by construction. The plain REPL usually has
    // one, but not when its prompts arrive down a pipe, which is how the
    // eval drives it and how a script drives it. The TUI always has a
    // reader, and `use_tui` is already false in both unattended shapes, so
    // the stdin test is what separates a piped REPL from a typed one.
    session_cfg.unattended =
        oneshot.is_some() || (!use_tui && !std::io::stdin().is_terminal());
    // T64 P1: the config can turn the nudge off. `unattended` above stays
    // the plain fact; only the nudge reads this.
    session_cfg.unattended_nudge = cfg.unattended_nudge_enabled();
    session_cfg.system = Some(system);
    let mut registry =
        Registry::for_session(skill_dirs, &installed_skills).with_profile(current_prompt_profile);
    if let Some(d) = &memory_dir {
        registry = registry.with_memory(d.clone());
    }
    let mut session = match seed {
        Some(seed) => Session::resume(provider, registry, session_cfg, seed),
        None => Session::new(provider, registry, session_cfg),
    };
    // T18: the key-file guard, from the ONE construction rule (active
    // selection + every profile + APP_SECRET_FILE). Empty when the config
    // is keyless, and an empty guard checks nothing. The bash escape hatch
    // travels with it.
    session.set_key_guard(key_guard.clone(), cfg.allow_bash_without_key_sandbox);
    session.set_permissions(permissions, !approve_ask);
    // T18 layer 3: the startup credential (already read above, or None)
    // registers for tool-output redaction.
    session.set_redaction_key(startup_key);
    // safety-copy-p1: the read-time safety copy of documents, and the
    // startup prune of copies older than 7 days. Never under --mock
    // (fixtures must never touch real state), and not when the config turns
    // it off; with no absolute state dir there is nowhere to keep them.
    if mock.is_none() && cfg.document_copies_enabled() {
        let xdg = std::env::var_os("XDG_STATE_HOME").map(std::path::PathBuf::from);
        if let Some(root) = temur::tools::originals_root(xdg.as_deref(), home.as_deref()) {
            let now = std::time::SystemTime::now();
            let id = format!("{}-{}", temur::session_store::archive_stamp(now), std::process::id());
            temur::tools::prune_originals(&root, &id, now);
            session.set_originals(root, id);
        }
    }
    // T69 1d: on a keyless openai-compat endpoint, ask the server what
    // doctor asks (does it drop the tool definitions?) while the UI comes
    // up. Never in replay or capture mode, never with a key, never on the
    // Anthropic transport; `Watch::start` applies the last two itself.
    let probe_live = mock.is_none() && capture.is_none();
    let mut tools_watch = if probe_live {
        temur::tools_drop::Watch::start(&resolved)
    } else {
        temur::tools_drop::Watch::idle()
    };

    let mut ui: Box<dyn Ui> = if use_tui {
        let tui = TuiUi::new(
            SessionInfo {
                model: model.clone(),
                thinking: cfg.thinking,
                cwd: cwd_display.clone(),
                version: VERSION.to_string(),
                // T9: profile names feed `/model` Tab completion.
                profiles: profiles.keys().cloned().collect(),
                // T16: the clear-on-provider-change baseline for cached ids.
                provider: resolved.provider.clone(),
                // T63 P4 (D26): the header's locality label.
                host: host_label.clone(),
            },
            // T6: the render thread holds the session's cancel token so
            // Esc can interrupt a running turn.
            session.cancel_token(),
            // T66 P5: the same test as `replay_mode` below; a replay run's
            // /compact makes no call, so the TUI does not show it working.
            mock.is_some() || capture.is_some(),
        )?;
        // T21/T46: the TUI is interactive by construction, so it can ask.
        // T46 flips the DEFAULT here rather than in ToolCtx: an interactive
        // session installs the approver unless it was told not to ask
        // (config "allow", or --allow-mutations), which leaves every
        // non-interactive construction (and every MockProvider test)
        // permissive and byte-identical. An `ask` permission rule needs the
        // approver even then; `set_permissions` above keeps it to the rule.
        if approve_ask || rules_ask {
            session.set_approver(tui.approver());
        }
        Box::new(tui)
    } else if oneshot.is_some() {
        // T21: one-shot -p NEVER installs an approver; its Ask arm stays a
        // refusal, terminal or not.
        //
        // T46: and since it cannot ask, it REFUSES. The first mutating call
        // fails loud naming --allow-mutations and the config key, which is
        // the operator's decision recorded as such: a run with nobody to ask
        // denies rather than assumes. This refusal does not touch read-only
        // calls; an `ask` permission rule can still refuse one.
        if approve_ask {
            session.set_refuse_mutations(true);
        }
        Box::new(temur::ui::oneshot::OneShotUi::stdio())
    } else {
        // T21/T46: the plain REPL is interactive only on a real terminal.
        //
        // T65 P0: and when it is not, it now REFUSES rather than running
        // mutating tools as if --allow-mutations had been given. A piped
        // plain REPL has nobody to ask, which is the same fact -p acts on
        // one branch above, so it gets the same answer and the same text.
        // The three arms are decided by a pure function in the lib, where
        // the whole table is a unit test; the acting is here, because the
        // approver and the refusal flag are main's to install.
        match temur::ui::repl::plain_repl_mutation_policy(
            std::io::stdin().is_terminal(),
            std::io::stdout().is_terminal(),
            approve_ask,
        ) {
            temur::ui::repl::MutationPolicy::Ask => {
                session.set_approver(temur::ui::repl::stdin_approver());
            }
            temur::ui::repl::MutationPolicy::Refuse => {
                session.set_refuse_mutations(true);
            }
            // Mutations run without a question, but an `ask` permission
            // rule still needs somebody to ask, if there is anybody.
            temur::ui::repl::MutationPolicy::Permit => {
                if rules_ask && std::io::stdin().is_terminal() && std::io::stdout().is_terminal() {
                    session.set_approver(temur::ui::repl::stdin_approver());
                }
            }
        }
        Box::new(ReplUi::new())
    };
    // Resume output surfaces through the same seam as everything else, after
    // the UI exists: the replay event first (it rebuilds the TUI transcript),
    // then the advisory notices so they land in the fresh backscroll.
    if let Some(ev) = &pending_loaded {
        ui.event(ev);
    }
    for n in &pending_notices {
        ui.event(&AgentEvent::Notice(n.clone()));
    }
    // T20 resume-time context action: when the RESTORED estimate already
    // crosses the threshold, act now. Resume is the zero-waste moment to
    // compact, and this one call site covers the plain REPL, the TUI, and
    // one-shot -p with --continue/--resume (whose UI routes it to stderr).
    // T40 rider: what "act" means (advise, or compact and continue) is the
    // session's decision, not main.rs's.
    if pending_loaded.is_some() {
        // T69 1d: with auto-compaction on, the resume seam can send a
        // summary request, which is a chat request, so the probe is
        // collected first.
        if cfg.auto_compact_enabled(oneshot.is_some()) {
            warn_if_tools_dropped(&mut tools_watch, None, &mut session, ui.as_mut());
        }
        session.resume_seam_context_action(&mut |ev| ui.event(&ev));
    }
    // T69 1d: an interactive start gives the probe a moment, so the
    // warning lands with the startup notices when the server is quick. A
    // one-shot run waits for it before its turn, below.
    if oneshot.is_none() {
        warn_if_tools_dropped(
            &mut tools_watch,
            Some(std::time::Duration::from_millis(
                temur::tools_drop::SESSION_PROBE_START_GRACE_MS,
            )),
            &mut session,
            ui.as_mut(),
        );
    }

    // F4: plain-REPL SIGINT — the first Ctrl+C interrupts the running turn
    // through the same cooperative token as a TUI Esc; the second (while
    // the flag is still set) force-quits with exit 130. Installed ONLY in
    // plain mode: TUI raw mode never generates SIGINT and its Ctrl+C
    // semantics are unchanged.
    if !use_tui {
        temur::signal::install_plain_repl_handler()?;
    }
    // F7: the cancel token is cleared at SUBMISSION by whichever component
    // serializes input. In TUI mode that is the render thread's Submit arm
    // (same thread as Esc — race-free); here it is the plain REPL, right
    // after read_input returns and before the turn is dispatched (the
    // clear also resets the SIGINT flag — F4).
    let plain_cancel = session.cancel_token();
    // T8 command state: what the NEXT save records — a /model switch
    // updates these, so a session saved after switching describes what is
    // actually active (the advisory mismatch notice on a later resume under
    // different config is then correct behavior).
    let mut provider_name = resolved.provider.clone();
    let mut current_model = model.clone();

    // T14 one-shot: exactly ONE full agentic turn (all tool rounds run to
    // completion inside session.turn), through the same session, event, and
    // save seams as the loop below; then exit by outcome. Session saving
    // stays on for live runs, so `temur -p` chains with
    // `temur --continue -p`.
    if let Some(prompt) = &oneshot {
        plain_cancel.clear();
        // T40 P2: the session persists itself mid-turn now, so the target is
        // installed BEFORE the turn rather than passed to the save after it.
        session.set_persist_target(persist_target(
            persist_path.as_ref(),
            &provider_name,
            &current_model,
            &cwd_display,
            session_name.as_deref(),
            session_max_bytes,
        ));
        warn_if_tools_dropped(&mut tools_watch, None, &mut session, ui.as_mut());
        let result = session.turn(prompt, &mut |ev| ui.event(&ev));
        // Read the token right after the turn, before anything else can
        // touch it: set means a Ctrl+C landed THIS turn (T6 semantics), and
        // the exit code must say so (130) even if an error raced the cancel.
        let interrupted = plain_cancel.is_set();
        if let Err(e) = &result {
            ui.event(&AgentEvent::Notice(temur::agent::report_turn_error(
                &mut session,
                e,
                &current_model,
            )));
        }
        save_after_turn(&mut session, ui.as_mut());
        ui.finish();
        return Ok(ExitCode::from(temur::ui::oneshot::exit_code(
            result.is_ok(),
            interrupted,
        )));
    }

    let replay_mode = mock.is_some() || capture.is_some();
    // T18: each successful in-loop provider build deposits the key it read
    // here; the loop re-registers it for redaction after the command runs.
    // Written ONLY on success, so a failed switch (which leaves the session
    // unchanged) also leaves the registered key unchanged. `Some(None)`
    // means "switched to a keyless selection: clear".
    let switched_key: std::cell::RefCell<Option<Option<String>>> =
        std::cell::RefCell::new(None);
    let build = |p: &temur::config::ResolvedProfile| {
        let (provider, key) = temur::provider::build_live_with_key(p)?;
        *switched_key.borrow_mut() = Some(key);
        Ok(provider)
    };
    let list_models = |p: &temur::config::ResolvedProfile| temur::provider::list_models_live(p);
    // T15: the file `/model --save` edits — the exact path startup loaded.
    let cfg_path = config::config_path();
    // T16: the driver-loop mirror of the UI's `/models` id cache — the
    // command layer reads it for the raw-id advisory, and (T22) it carries
    // the wire-reported windows too, refreshed by the command layer itself
    // on every listing. Same drop rule as the TUI cache: cleared on a
    // provider change.
    let mut cached_models: Vec<temur::provider::ModelEntry> = Vec::new();
    let mut cached_ids_provider = resolved.provider.clone();
    while let Some(line) = ui.read_input() {
        if !use_tui {
            plain_cancel.clear();
        }
        // T8: any `/`-line is command-space — it never reaches the model or
        // the history. Commands run here, between turns, by construction.
        if line.starts_with('/') {
            let cmd = temur::commands::parse(&line);
            // T66 P4: a provider-calling command can take as long as a turn;
            // the plain REPL says so first, on stdout like its notices. (The
            // TUI shows a busy row instead, set on its render thread.) Not
            // in replay/capture mode, where /compact makes no call at all.
            // T69 1d: such a command sends a chat request of its own, so a
            // probe still running is collected before it, as before a turn.
            // `/resume` is one of them when auto-compaction is on: its
            // resume seam can send a summary request.
            let resume_may_compact = matches!(cmd, temur::commands::Command::Resume(_))
                && cfg.auto_compact_enabled(false);
            if temur::commands::calls_the_provider(&cmd) || resume_may_compact {
                warn_if_tools_dropped(&mut tools_watch, None, &mut session, ui.as_mut());
            }
            if !use_tui && !replay_mode && temur::commands::calls_the_provider(&cmd) {
                println!("  {}", temur::commands::COMPACTING);
            }
            let memory_line = memory.borrow().summary.clone();
            let mut events = {
                let mut cctx = temur::commands::CommandCtx {
                    session: &mut session,
                    profiles: &profiles,
                    active_profile: &mut active_profile,
                    provider_name: &mut provider_name,
                    model: &mut current_model,
                    persist_path: &mut persist_path,
                    persist_off_reason,
                    session_max_bytes,
                    sessions_dir: &sessions_dir,
                    cwd: &cwd,
                    cwd_display: &cwd_display,
                    project_instructions: project.summary.as_deref(),
                    memory: memory_line.as_deref(),
                    session_name: &mut session_name,
                    replay_mode,
                    now: std::time::SystemTime::now(),
                    prompt_profile: &mut current_prompt_profile,
                    active_resolved: &mut active_resolved,
                    config_path: &cfg_path,
                    cached_models: &mut cached_models,
                    build_provider: &build,
                    list_models: &list_models,
                    rebuild_system: &rebuild_system,
                };
                temur::commands::run(cmd, &mut cctx)
            };
            // /new, /clear and /resume start another session, so it gets its
            // own snapshot; the history the old prompt was cached with is gone.
            if memory_dir.is_some()
                && events.iter().any(|e| {
                    matches!(e, AgentEvent::SessionCleared | AgentEvent::SessionLoaded { .. })
                })
            {
                let fresh = read_memory();
                let lines = fresh.notices();
                let same = fresh.block == memory.borrow().block && lines == memory.borrow().notices();
                if !same {
                    events.extend(lines.into_iter().map(AgentEvent::Notice));
                    memory.replace(fresh);
                    session.set_prompt(rebuild_system(current_prompt_profile), current_prompt_profile);
                }
            }
            // T18: a switch that built a provider re-registers that build's
            // key (the LAST build wins, which is the one now active; the
            // T16 hop builds twice and the second, when it succeeds, is the
            // active override).
            if let Some(key) = switched_key.borrow_mut().take() {
                session.set_redaction_key(key);
            }
            let mut switched = false;
            for ev in &events {
                // The listing cache itself is refreshed inside the command
                // layer (T22); the loop only enforces the drop rule.
                if let AgentEvent::ModelSwitched { provider, .. } = ev {
                    switched = true;
                    if *provider != cached_ids_provider {
                        cached_models.clear();
                        cached_ids_provider = provider.clone();
                    }
                }
                ui.event(ev);
            }
            // T69 1d: a `/model` switch is a new selection, so the question
            // is asked again of the server now active. A probe still
            // running for the selection just left is dropped unheard.
            if switched && probe_live {
                tools_watch = temur::tools_drop::Watch::start(&active_resolved);
                warn_if_tools_dropped(
                    &mut tools_watch,
                    Some(std::time::Duration::from_millis(
                        temur::tools_drop::SESSION_PROBE_START_GRACE_MS,
                    )),
                    &mut session,
                    ui.as_mut(),
                );
            }
            continue;
        }
        // T40 P2: refreshed every turn, so a `/model`, `/resume`, or `/new`
        // between turns is reflected in what the mid-turn writes record.
        session.set_persist_target(persist_target(
            persist_path.as_ref(),
            &provider_name,
            &current_model,
            &cwd_display,
            session_name.as_deref(),
            session_max_bytes,
        ));
        // T69 1d: a probe the start (or a switch) did not wait out is
        // collected here, before the chat request it is about.
        warn_if_tools_dropped(&mut tools_watch, None, &mut session, ui.as_mut());
        if let Err(e) = session.turn(&line, &mut |ev| ui.event(&ev)) {
            // Provider-level failure: surface through the UI seam and keep
            // the session alive. (Behavior note, docs/TUI.md: in the plain
            // REPL this line moved from stderr to stdout with M-B.)
            ui.event(&AgentEvent::Notice(temur::agent::report_turn_error(
                &mut session,
                &e,
                &current_model,
            )));
        }
        // Save in BOTH arms — power-cut philosophy: a provider-error turn's
        // dangling user message is real history, and the resume seam is what
        // handles it (prepare_seed drops a trailing unanswered prompt).
        save_after_turn(&mut session, ui.as_mut());
    }
    drop(ui); // TUI: joins the render thread and restores the terminal
    if !use_tui {
        println!("bye");
    }
    Ok(ExitCode::SUCCESS)
}

/// T69 1d: show the session-start tools-drop warning when the probe has
/// one, and write it into the session's errors list the way a kept-call
/// notice is written. `wait` is how long to wait for a probe that is still
/// running. `None` waits for what is left of the probe's deadline
/// (`SESSION_PROBE_DEADLINE_MS` from its start), or until the session's
/// cancel token is set (Esc, Ctrl+C): the wait is taken in short slices
/// so an interrupt is not held behind it, and a probe left running that
/// way is collected before the next turn if its deadline has not passed.
fn warn_if_tools_dropped(
    watch: &mut temur::tools_drop::Watch,
    wait: Option<std::time::Duration>,
    session: &mut Session,
    ui: &mut dyn Ui,
) {
    let line = match wait {
        Some(d) => watch.take(Some(d)),
        None => {
            let cancel = session.cancel_token();
            let mut line = None;
            while watch.pending() && line.is_none() && !cancel.is_set() {
                line = watch.take(Some(std::time::Duration::from_millis(200)));
            }
            line
        }
    };
    if let Some(line) = line {
        session.record_notice(line.clone());
        ui.event(&AgentEvent::Notice(line));
    }
}

/// T40 P2: the persist target for the NEXT turn, from the state main.rs
/// owns and mutates between turns (`/model`, `/resume`, `/new`). `None`
/// whenever there is no session file, which is what `--mock` gets.
#[allow(clippy::too_many_arguments)]
fn persist_target(
    persist_path: Option<&std::path::PathBuf>,
    provider_name: &str,
    model: &str,
    cwd_display: &str,
    session_name: Option<&str>,
    session_max_bytes: u64,
) -> Option<temur::agent::PersistTarget> {
    persist_path.map(|path| temur::agent::PersistTarget {
        path: path.clone(),
        provider: provider_name.to_string(),
        model: model.to_string(),
        cwd_display: cwd_display.to_string(),
        name: session_name.map(str::to_string),
        max_bytes: session_max_bytes,
    })
}

/// Post-turn session save, shared by the REPL loop and one-shot mode (T14).
/// Never fatal: the in-memory conversation is intact and every later turn
/// retries. The failure is noticed once per process so a full disk doesn't
/// shout on every turn.
///
/// T40 P2: the write itself moved into the session, which now also writes
/// mid-turn. This stays as the FINAL save and shares the session's
/// once-per-process failure latch rather than keeping a second one.
/// v057 W1: the session skips it when the turn's own last write already
/// holds the final state (see `Session::persist_after_turn`).
fn save_after_turn(session: &mut Session, ui: &mut dyn temur::ui::Ui) {
    session.persist_after_turn(&mut |ev| ui.event(&ev));
}

/// The `--help` / `-h` / `help` text (T49), written for the first ten
/// seconds of use: what temur is, how to invoke it, the subcommands, then
/// the flags grouped by what owns them. Every flag the parser accepts and
/// every subcommand `run` dispatches appears here, with the ones only a
/// developer wants in their own group rather than left out. The pointers
/// are quickstart_text()'s targets (init, doctor, README "Configure"), not
/// a second copy of its prose.
fn usage_text() -> &'static str {
    r#"temur - a single static binary AI agent. Bring your own model.

Usage: temur [options]              start a session
       temur [options] <command>    run a subcommand

  -h, --help            print this text and exit
  -V, --version         print the version and exit

Commands:
  init                  create a starter config (local llama.cpp/Ollama,
                        Anthropic, OpenAI, Gemini, or xAI)
  doctor                check the config and environment
  help                  print this text

Session options:
  -p, --prompt <text>   run one agentic turn over <text>, then exit
      --continue        resume this directory's saved session
      --resume <key>    resume a saved session by name or file prefix
      --allow-mutations run mutating tools (write, edit, bash) without
                        asking, unless a permission rule asks or denies;
                        -p refuses them without it
      --no-project-instructions
                        ignore this project's TEMUR.md / AGENTS.md
      --tui             force the full-screen TUI (default on a terminal)
      --plain           force the plain line REPL

Subcommand options:
      --force           init: overwrite an existing config
      --add <template>  init: merge a template into an existing config
      --no-network      doctor: skip the network probes

Diagnostics and development:
  tls-probe             a real TLS handshake against a neutral endpoint
  tui-probe             enter the alternate screen and restore it
      --mock <files>    replay recorded SSE responses instead of calling
                        a provider (comma-separated, served in order)
      --capture-sse <base>
                        tee raw response streams to <base>.<n>.sse

With no command temur starts a session, using the full-screen TUI on a
terminal and the plain line REPL otherwise. Inside a session, /help
lists the commands that session understands.

First run: temur init creates a config, temur doctor checks it.
Config format and recipes: README.md, section "Configure".
"#
}

/// First-run guidance (T14), printed to stderr instead of the raw credential
/// error when no config file exists. Short by design: the path that was
/// looked for, the command that creates a starter config, and where the
/// docs are.
fn quickstart_text() -> String {
    format!(
        "temur: no config file found\n\
         \n\
         Looked for: {}\n\
         \n\
         The default provider (anthropic) needs an API key file, so a first\n\
         run has nothing to talk to yet. To get started:\n\
         \n\
           temur init      create a starter config (local llama.cpp/Ollama,\n\
                           Anthropic, OpenAI, Gemini, or xAI)\n\
           temur doctor    check the config and environment\n\
         \n\
         Config format and recipes: README.md, section \"Configure\".\n\
         Local model picks: docs/OFFLINE.md, section \"Recommended small models\".\n\
         Conversations are saved automatically per working directory;\n\
         temur --continue resumes the last one.\n",
        config::config_path().display()
    )
}

/// M0 prove-it gate: a real rustls(ring)+webpki-roots TLS handshake on the
/// i686 target, against a neutral endpoint. Never the Anthropic API from the
/// build environment.
fn tls_probe() -> Result<(), error::Error> {
    rustls::crypto::ring::default_provider()
        .install_default()
        .map_err(|_| error::Error::Tls("failed to install ring CryptoProvider".into()))?;
    let url = "https://crates.io/";
    let status = match ureq::get(url).call() {
        Ok(res) => res.status().as_u16(),
        Err(ureq::Error::StatusCode(code)) => code,
        Err(e) => {
            return Err(error::Error::Tls(format!(
                "handshake/request to {url} failed: {e}"
            )))
        }
    };
    println!("tls-probe OK: GET {url} -> HTTP {status} (rustls/ring + webpki-roots)");
    Ok(())
}
