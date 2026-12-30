//! Frame rendering: App state → ratatui buffer. A behavioral port of
//! OpenCode's session view (header band / scrollback / prompt / status /
//! footer), monochrome-adapted. The accent contract (T8-P2, formalized):
//! default terminal colors with DIM/BOLD/ITALIC/UNDERLINED modifiers, plus
//! exactly three named accents — Red (tool errors), Yellow
//! (notices/warnings), Cyan (accents: the turn-tail mark, inline code in
//! markdown). No themes, no backgrounds, no borders, no other colors.
//! Pure function of `App` + area, so TestBackend snapshots are
//! deterministic.

use super::app::{ApprovalPrompt, App, Cell};
use super::wrap::{display_width, truncate_width, wrap};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

const BAR: &str = "▌";

fn dim() -> Style {
    Style::default().add_modifier(Modifier::DIM)
}

pub fn draw(app: &mut App, frame: &mut Frame) {
    let [header, transcript, input, status, footer] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(approval_height(app, frame.area())),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .horizontal_margin(1)
    .areas(frame.area());

    draw_header(app, frame, header);
    draw_transcript(app, frame, transcript);
    draw_input(app, frame, input);
    draw_status(app, frame, status);
    draw_footer(app, frame, footer);
}

fn draw_header(app: &App, frame: &mut Frame, area: Rect) {
    let right = header_right(app, area.width as usize);
    let title = app.title.as_deref().unwrap_or("new session");
    let left_budget = (area.width as usize).saturating_sub(display_width(&right) + 3);
    let title = truncate_width(title, left_budget);
    let pad = (area.width as usize)
        .saturating_sub(display_width(&title) + 2 + display_width(&right));
    let line = Line::from(vec![
        Span::styled("# ", Style::default().add_modifier(Modifier::BOLD)),
        Span::styled(title, Style::default().add_modifier(Modifier::BOLD)),
        Span::raw(" ".repeat(pad)),
        Span::styled(right, dim()),
    ]);
    frame.render_widget(Paragraph::new(line), area);
}

/// Build every transcript line at `width` columns. Separate from drawing so
/// scrolling works on exact totals.
fn transcript_lines(app: &App, width: usize) -> Vec<Line<'static>> {
    let mut out: Vec<Line> = Vec::new();
    let mut prev_inline_tool = false;
    for cell in &app.cells {
        let inline_tool = matches!(cell, Cell::Tool(t) if !t.is_block());
        // OpenCode groups consecutive one-liner tools; everything else gets
        // a blank separator line.
        if !out.is_empty() && !(inline_tool && prev_inline_tool) {
            out.push(Line::default());
        }
        prev_inline_tool = inline_tool;
        match cell {
            Cell::User(text) => {
                for l in wrap(text, width.saturating_sub(2)) {
                    out.push(Line::from(vec![
                        Span::styled(format!("{BAR} "), dim()),
                        Span::styled(l, Style::default().add_modifier(Modifier::BOLD)),
                    ]));
                }
            }
            // Assistant prose is the ONLY markdown surface: user echoes,
            // notices, commands, and tool titles stay verbatim.
            Cell::AssistantText(text) => {
                out.extend(super::markdown::render(text, width));
            }
            Cell::Thinking => {
                out.push(Line::from(Span::styled("   ~ thinking…", dim())));
            }
            Cell::Tool(t) => {
                let title_budget = width.saturating_sub(6);
                match (&t.title, t.is_block()) {
                    // Still running: dim, like the thinking indicator and
                    // the ⚙ of a completed inline tool.
                    (None, _) => {
                        out.push(Line::from(Span::styled(format!("   ~ {}…", t.name), dim())))
                    }
                    (Some(title), false) => {
                        let (mark, style) = if t.is_error {
                            ("✗", Style::default().fg(Color::Red))
                        } else {
                            ("⚙", dim())
                        };
                        // Replay cells (T10) carry a name but no real title:
                        // render `⚙ name` (or `✗ name`) alone, the REPL
                        // backscroll shape.
                        let text = if t.replay {
                            format!("   {mark} {}", t.name)
                        } else {
                            format!("   {mark} {}: {}", t.name, truncate_width(title, title_budget))
                        };
                        out.push(Line::from(Span::styled(text, style)));
                    }
                    (Some(title), true) => {
                        let style = if t.is_error {
                            Style::default().fg(Color::Red)
                        } else {
                            dim()
                        };
                        let mark = if t.is_error { " ✗" } else { "" };
                        out.push(Line::from(vec![
                            Span::styled(format!("{BAR} "), dim()),
                            Span::styled(format!("# {}{mark}", t.name), style),
                        ]));
                        for l in wrap(title, width.saturating_sub(4)) {
                            out.push(Line::from(vec![
                                Span::styled(format!("{BAR} "), dim()),
                                Span::styled(format!("  {l}"), style),
                            ]));
                        }
                    }
                }
            }
            Cell::Command(text) => {
                for l in wrap(text, width.saturating_sub(3)) {
                    out.push(Line::from(Span::styled(format!("   {l}"), dim())));
                }
            }
            Cell::Notice(n) => {
                for l in wrap(&format!("[!] {n}"), width.saturating_sub(2)) {
                    out.push(Line::from(vec![
                        Span::styled(format!("{BAR} "), Style::default().fg(Color::Yellow)),
                        Span::styled(l, Style::default().fg(Color::Yellow)),
                    ]));
                }
            }
            // T9 `/models` listing: the notice block pattern (yellow bar +
            // text) minus the [!] — informational, not a warning. Ids are
            // indented after wrapping (wrap trims leading whitespace).
            Cell::Models(ids) => {
                let yellow = Style::default().fg(Color::Yellow);
                let count = format!("{} model id(s) from the provider:", ids.len());
                for l in wrap(&count, width.saturating_sub(2)) {
                    out.push(Line::from(vec![
                        Span::styled(format!("{BAR} "), yellow),
                        Span::styled(l, yellow),
                    ]));
                }
                for id in ids {
                    for l in wrap(id, width.saturating_sub(4)) {
                        out.push(Line::from(vec![
                            Span::styled(format!("{BAR} "), yellow),
                            Span::styled(format!("  {l}"), yellow),
                        ]));
                    }
                }
            }
            // T10 `/sessions` listing: same notice-style block as `Models`.
            Cell::Sessions(lines) => {
                let yellow = Style::default().fg(Color::Yellow);
                let count = format!("{} session(s):", lines.len());
                for l in wrap(&count, width.saturating_sub(2)) {
                    out.push(Line::from(vec![
                        Span::styled(format!("{BAR} "), yellow),
                        Span::styled(l, yellow),
                    ]));
                }
                for line in lines {
                    for l in wrap(line, width.saturating_sub(4)) {
                        out.push(Line::from(vec![
                            Span::styled(format!("{BAR} "), yellow),
                            Span::styled(format!("  {l}"), yellow),
                        ]));
                    }
                }
            }
            Cell::TurnTail { secs, usage, model } => {
                out.push(Line::from(vec![
                    Span::raw("   "),
                    Span::styled("▣ ", Style::default().fg(Color::Cyan)),
                    Span::styled(
                        format!(
                            "temur · {} · {}s · {} in / {} out · cache r{} w{}",
                            model,
                            secs,
                            crate::ui::fmt_tokens(usage.input_tokens),
                            crate::ui::fmt_tokens(usage.output_tokens),
                            crate::ui::fmt_tokens(usage.cache_read_input_tokens),
                            crate::ui::fmt_tokens(usage.cache_creation_input_tokens),
                        ),
                        dim(),
                    ),
                ]));
            }
        }
    }
    out
}

fn draw_transcript(app: &mut App, frame: &mut Frame, area: Rect) {
    let lines = transcript_lines(app, area.width as usize);
    let total = lines.len();
    let viewport = area.height as usize;
    app.last_total_lines = total;
    app.last_viewport_h = viewport;

    let max_offset = total.saturating_sub(viewport);
    let offset = if app.stick_bottom {
        max_offset
    } else {
        app.scroll_offset.min(max_offset)
    };
    app.scroll_offset = offset;

    let visible: Vec<Line> = lines.into_iter().skip(offset).take(viewport).collect();
    frame.render_widget(Paragraph::new(visible), area);
}

/// Rows the input area needs (T21): 1 normally; question line + the exact
/// wrapped command while an approval prompt is open, capped so a giant
/// command cannot squeeze the transcript out. The memory tool's question is
/// the whole entry that goes and the new one, so it may take all but one row
/// of the transcript.
fn approval_height(app: &App, screen: Rect) -> u16 {
    match &app.approval {
        None => 1,
        Some(prompt) => {
            let margin = if prompt.tool == "memory" { 2 } else { 0 };
            let budget = (screen.width as usize).saturating_sub(2 + 4 + margin);
            let mut rows: usize = 1;
            for raw in prompt.summary.lines() {
                rows += wrap(raw, budget.max(1)).len();
            }
            if let Some(rule) = &prompt.rule {
                rows += wrap(&asked_by(rule), budget.max(1)).len();
            }
            let max = if prompt.tool == "memory" { screen.height.saturating_sub(4).max(8) } else { 8 };
            (rows as u16).clamp(2, max)
        }
    }
}

fn asked_by(rule: &str) -> String {
    format!("asked by {rule}")
}

/// The modal approval prompt (T21, generalized by T46): question line, then
/// the exact command or summary indented, all in the warning color. No
/// cursor: the answer is a single keypress, not an edited line.
///
/// The COMPOSED question line is the T21 line byte-identical, with T46's
/// facts on the lines around it. Composing rather than rewording is what
/// keeps the pinned T21 wording intact, and the composed form offers y/N
/// only: no session allow on the highest-risk combination in the product.
///
/// Emphasis is text and layout only, never color beyond the warning style
/// the modal already had: the monochrome contract is untouched.
fn draw_approval(prompt: &ApprovalPrompt, frame: &mut Frame, area: Rect) {
    let yellow = Style::default().fg(Color::Yellow);
    let question = if prompt.no_key_sandbox {
        "? no key sandbox on this host: run this bash command WITHOUT it? [y/N]".to_string()
    } else if prompt.rule.is_some() {
        format!("? {} needs your approval: allow this once? [y/N]", prompt.tool)
    } else {
        format!("? {} wants to change your system: allow? [y/a/N]", prompt.tool)
    };
    let mut lines: Vec<Line> = vec![Line::from(Span::styled(
        question,
        yellow.add_modifier(Modifier::BOLD),
    ))];
    if let Some(d) = prompt.danger {
        lines.push(Line::from(Span::styled(
            format!("  !! {d}"),
            yellow.add_modifier(Modifier::BOLD),
        )));
    }
    let budget = (area.width as usize).saturating_sub(2 + 4);
    // Before the summary, so a long command cannot push it off the modal.
    if let Some(rule) = &prompt.rule {
        for l in wrap(&asked_by(rule), budget.max(1)) {
            lines.push(Line::from(Span::styled(format!("  {l}"), yellow)));
        }
    }
    'outer: for raw in prompt.summary.lines() {
        for l in wrap(raw, budget.max(1)) {
            if lines.len() >= area.height as usize {
                if prompt.tool == "memory" {
                    lines.pop();
                    lines.push(Line::from(Span::styled("    [cut: enlarge the window or answer n]", yellow)));
                }
                break 'outer;
            }
            lines.push(Line::from(Span::styled(format!("    {l}"), yellow)));
        }
    }
    frame.render_widget(Paragraph::new(lines), area);
}

/// T43/P4: a pasted newline is drawn as this one-column glyph, so a
/// multi-line prompt stays legible on the single-line input row. A full
/// multi-line editor is deliberately out of scope; this only has to SHOW
/// that the break is there.
const RETURN_GLYPH: char = '\u{21b5}';

/// How wide a character is ON THE INPUT LINE. Newlines render as the return
/// glyph, so they measure one column rather than the zero that a raw control
/// character would; everything else measures as itself. The horizontal
/// scroll window and the cursor both go through this, so they cannot
/// disagree with what is drawn.
fn input_char_width(c: char) -> usize {
    if c == '\n' {
        1
    } else {
        display_width(&c.to_string())
    }
}

fn input_width(s: &str) -> usize {
    s.chars().map(input_char_width).sum()
}

fn draw_input(app: &App, frame: &mut Frame, area: Rect) {
    if let Some(prompt) = &app.approval {
        draw_approval(prompt, frame, area);
        return;
    }
    let prefix = format!("{BAR} > ");
    let budget = (area.width as usize).saturating_sub(display_width(&prefix) + 1);

    if app.input.is_empty() && !app.busy {
        let line = Line::from(vec![
            Span::styled(prefix.clone(), dim()),
            Span::styled("ask anything… (exit to quit)", dim()),
        ]);
        frame.render_widget(Paragraph::new(line), area);
        frame.set_cursor_position((area.x + display_width(&prefix) as u16, area.y));
        return;
    }

    // Horizontal scroll: keep the cursor visible by showing the tail window
    // that contains it.
    let before = &app.input[..app.cursor];
    let mut start = 0usize;
    while input_width(&before[start..]) > budget {
        let c = before[start..].chars().next().unwrap();
        start += c.len_utf8();
    }
    let visible: String = app.input[start..]
        .chars()
        .scan(0usize, |w, c| {
            *w += input_char_width(c);
            if *w > budget {
                None
            } else {
                Some(c)
            }
        })
        .collect();

    // T9: command-space input reads cyan (the accent color), applied to the
    // WINDOWED slice — the `/` decides, even when scrolled out of view.
    // Deleting the `/` reverts to default; the placeholder branch above and
    // the width-computed cursor position are untouched by the style.
    let text_style = if App::is_command_line(&app.input) {
        Style::default().fg(Color::Cyan)
    } else {
        Style::default()
    };
    // T43/P4: draw the newlines as dim return glyphs between the text runs,
    // so a pasted block reads as a block instead of running together.
    let mut spans = vec![Span::styled(prefix.clone(), dim())];
    for (i, seg) in visible.split('\n').enumerate() {
        if i > 0 {
            spans.push(Span::styled(RETURN_GLYPH.to_string(), dim()));
        }
        if !seg.is_empty() {
            spans.push(Span::styled(seg.to_string(), text_style));
        }
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
    let cursor_x =
        area.x + (display_width(&prefix) + input_width(&app.input[start..app.cursor])) as u16;
    frame.set_cursor_position((cursor_x.min(area.x + area.width.saturating_sub(1)), area.y));
}

fn draw_status(app: &App, frame: &mut Frame, area: Rect) {
    let left: Vec<Span> = if let Some(prompt) = &app.approval {
        // The T21 hint is byte-identical on the composed prompt, which is
        // the only one those tests render; the mutation-only prompt names
        // the session answer it actually offers.
        let hint = if prompt.no_key_sandbox {
            "  y approve this one command · n or esc deny".to_string()
        } else if !prompt.offers_session() {
            "  y allow once · n or esc deny".to_string()
        } else {
            format!(
                "  y allow once · a allow every {} this session · n or esc deny",
                prompt.tool
            )
        };
        vec![Span::styled(hint, Style::default().fg(Color::Yellow))]
    } else if app.busy {
        // T66 P4: a provider-calling command names its work (the
        // `commands::COMPACTING` label) where a turn says "working".
        let verb = app.busy_label.unwrap_or("working\u{2026}");
        if app.force_quit_armed() {
            vec![
                Span::raw(format!("  {} {verb} ", app.spinner())),
                Span::styled(
                    "ctrl+c again to force-quit",
                    Style::default().fg(Color::Yellow),
                ),
            ]
        } else if app.interrupting {
            vec![
                Span::raw(format!("  {} {verb} ", app.spinner())),
                Span::styled("interrupting…", Style::default().fg(Color::Yellow)),
            ]
        } else {
            vec![
                Span::raw(format!("  {} {verb} ", app.spinner())),
                Span::styled(
                    format!(
                        "esc interrupt \u{b7} (enter disabled {})",
                        // T66 P5: a provider-calling command is not a turn.
                        if app.busy_label.is_some() { "while compacting" } else { "during turn" }
                    ),
                    dim(),
                ),
            ]
        }
    } else if App::is_command_line(&app.input) {
        // T9: live command hint while typing a `/`-line (idle only; the
        // empty and non-command states keep the standard hint).
        vec![Span::styled(format!("  {}", command_hint(&app.input)), dim())]
    } else {
        vec![Span::styled(
            "  enter send · ↑↓ history · pgup/pgdn scroll · ctrl+c quit",
            dim(),
        )]
    };
    if app.stick_bottom {
        frame.render_widget(Paragraph::new(Line::from(left)), area);
    } else {
        // The scroll indicator owns the right edge; the hint text clips.
        let indicator = format!(
            "[scroll {}/{}]",
            app.scroll_offset.saturating_add(app.last_viewport_h).min(app.last_total_lines),
            app.last_total_lines
        );
        let [hint_area, ind_area] = Layout::horizontal([
            Constraint::Min(0),
            Constraint::Length(display_width(&indicator) as u16),
        ])
        .areas(area);
        frame.render_widget(Paragraph::new(Line::from(left)), hint_area);
        frame.render_widget(Paragraph::new(Span::styled(indicator, dim())), ind_area);
    }
}

/// The status-row hint for a `/`-line (T9), from the head word against
/// [`crate::commands::COMMANDS`]: an exact or unique prefix match shows
/// that command's `name arg-hint — help` row; several matches list the
/// candidate names; none is a nudge to /help. (Exact wins so `/model`
/// isn't drowned out by `/models`.)
fn command_hint(input: &str) -> String {
    let head = input.split_whitespace().next().unwrap_or("/");
    let matches: Vec<&(&str, &str, &str)> = crate::commands::COMMANDS
        .iter()
        .filter(|(name, ..)| name.starts_with(head))
        .collect();
    let unique = match matches[..] {
        [one] => Some(one),
        _ => matches.iter().copied().find(|(name, ..)| *name == head),
    };
    match unique {
        Some((name, arg, help)) => {
            if arg.is_empty() {
                format!("{name} — {help}")
            } else {
                format!("{name} {arg} — {help}")
            }
        }
        None if matches.is_empty() => "unknown command — /help".into(),
        None => matches
            .iter()
            .map(|(name, ..)| *name)
            .collect::<Vec<_>>()
            .join(" · "),
    }
}

fn draw_footer(app: &App, frame: &mut Frame, area: Rect) {
    let session = format!(
        "session {} in / {} out",
        crate::ui::fmt_tokens(app.session_usage.input_tokens),
        crate::ui::fmt_tokens(app.session_usage.output_tokens)
    );
    // Most→least verbose; pick the first that leaves the cwd some room.
    let candidates = [
        format!(
            "{} · thinking {} · {session} · cache r{} w{}",
            app.model,
            if app.thinking { "on" } else { "off" },
            crate::ui::fmt_tokens(app.session_usage.cache_read_input_tokens),
            crate::ui::fmt_tokens(app.session_usage.cache_creation_input_tokens),
        ),
        format!("{} · {session}", app.model),
        session.clone(),
    ];
    let cwd_room = display_width(&app.cwd).min(15) + 2;
    let right = candidates
        .iter()
        .find(|c| display_width(c) + cwd_room <= area.width as usize)
        .unwrap_or(&candidates[2])
        .clone();
    let cwd_budget = (area.width as usize).saturating_sub(display_width(&right) + 2);
    let cwd = truncate_width(&app.cwd, cwd_budget);
    let pad = (area.width as usize).saturating_sub(display_width(&cwd) + display_width(&right));
    let line = Line::from(vec![
        Span::styled(cwd, dim()),
        Span::raw(" ".repeat(pad)),
        Span::styled(right, dim()),
    ]);
    frame.render_widget(Paragraph::new(line), area);
}

/// T63 P4 (D26): the header's right side. For an openai-compat selection it
/// names where the model runs, `local host:port` or `hosted host`, between
/// the model and the version. When that would crowd the session title at
/// this width, the host is shortened first and dropped last; the model is
/// never cut.
fn header_right(app: &App, width: usize) -> String {
    let plain = format!("{} \u{b7} temur {}", app.model, app.version);
    let Some(host) = app.host.as_deref() else {
        return plain;
    };
    // Columns the title keeps, plus the separator and draw_header's padding.
    const TITLE_MIN: usize = 12;
    let frame = display_width(&plain) + display_width(" \u{b7} ") + 3 + TITLE_MIN;
    let budget = width.saturating_sub(frame);
    let host = if display_width(host) <= budget {
        host.to_string()
    } else if budget >= 8 {
        truncate_width(host, budget).to_string()
    } else {
        return plain;
    };
    format!("{} \u{b7} {host} \u{b7} temur {}", app.model, app.version)
}
