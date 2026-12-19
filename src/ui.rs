//! ratatui rendering for the terminal interface.

use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph};
use ratatui::Frame;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::agent::NoticeLevel;
use crate::app::{
    active_model_label, active_status_text, filtered_model_indices, format_tokens, provider_label,
    App, Block as TranscriptBlock, Overlay, ToastLevel, ToolCallView, ToolStatus,
};
use crate::auth::AuthStore;
use crate::config::Mode;
use crate::markdown::{render_markdown, render_plain, wrap_spans};
use crate::models::ModelChoice;
use crate::sanitize::{sanitize_keep_tabs, sanitize_text, short_inline, truncate_chars};
use crate::theme::Theme;

const MIN_WIDTH: u16 = 58;
const MIN_HEIGHT: u16 = 16;
const SIDEBAR_WIDTH: u16 = 31;
const SIDEBAR_MIN_WIDTH: u16 = 104;

/// Draw the whole interface for one frame.
pub fn render(frame: &mut Frame, app: &mut App) {
    let area = frame.area();
    let theme = app.theme.clone();
    frame.render_widget(
        Block::default().style(Style::default().bg(theme.bg).fg(theme.fg)),
        area,
    );
    if area.width < MIN_WIDTH || area.height < MIN_HEIGHT {
        render_too_small(frame, area, &theme);
        return;
    }

    let input_width = area.width.saturating_sub(4).max(1) as usize;
    let input_layout = app.input.layout(input_width);
    let available_for_input = area
        .height
        .saturating_sub(1 + 1 + 2 + 8) // header, footer, borders, minimum main
        .clamp(1, 8) as usize;
    let input_rows = input_layout.rows.len().clamp(1, available_for_input) as u16;
    let input_height = input_rows + 2;

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(6),
            Constraint::Length(input_height),
            Constraint::Length(1),
        ])
        .split(area);

    render_header(frame, chunks[0], app, &theme);
    render_main(frame, chunks[1], app, &theme);
    render_input(
        frame,
        chunks[2],
        app,
        &theme,
        &input_layout,
        input_rows,
        area,
    );
    render_footer(frame, chunks[3], app, &theme);

    if app.pending_approval.is_some() {
        render_approval(frame, area, app, &theme);
    } else if app.overlay.is_some() {
        render_overlay(frame, area, app, &theme);
    }
}

fn render_too_small(frame: &mut Frame, area: Rect, theme: &Theme) {
    let lines = vec![
        Line::from(Span::styled(
            "◆ aster",
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
        Line::from(Span::styled(
            "Terminal too small",
            Style::default().fg(theme.warn),
        )),
        Line::from(Span::styled(
            format!(
                "{}×{} — resize to at least {}×{}",
                area.width, area.height, MIN_WIDTH, MIN_HEIGHT
            ),
            Style::default().fg(theme.muted),
        )),
    ];
    let height = area.height.min(lines.len() as u16);
    let paragraph = Paragraph::new(lines)
        .style(Style::default().bg(theme.bg).fg(theme.fg))
        .alignment(ratatui::layout::Alignment::Center);
    let rect = Rect::new(
        area.x,
        area.y + area.height.saturating_sub(height) / 2,
        area.width,
        height,
    );
    frame.render_widget(paragraph, rect);
}

// ---------------------------------------------------------------------------
// Header
// ---------------------------------------------------------------------------

fn render_header(frame: &mut Frame, area: Rect, app: &App, theme: &Theme) {
    let base = Style::default().bg(theme.panel).fg(theme.fg);
    let provider = provider_label(app.config.provider, app.config.opencode_plan);
    let right_text = if let Some(cost) = app.session.usage.usage.cost_usd {
        format!("${cost:.4} · ctx {}% ", app.context_percent())
    } else {
        format!(
            "{} tok · ctx {}% ",
            format_tokens(app.session.usage.usage.total_tokens),
            app.context_percent()
        )
    };
    let right_width = UnicodeWidthStr::width(right_text.as_str());
    let left_budget = (area.width as usize).saturating_sub(right_width + 1);

    let mut left: Vec<Span<'static>> = vec![
        Span::styled(
            " ◆ aster ",
            base.fg(theme.accent).add_modifier(Modifier::BOLD),
        ),
        Span::styled("│ ", base.fg(theme.dim)),
        Span::styled(provider, base.fg(theme.fg)),
        Span::styled(" · ", base.fg(theme.dim)),
        Span::styled(
            short_inline(&app.config.model, 28),
            base.add_modifier(Modifier::BOLD),
        ),
        Span::raw("  "),
        Span::styled(
            format!(" {} ", app.config.mode.label()),
            badge_style(app.config.mode, theme),
        ),
        Span::styled("  ", base),
        Span::styled(
            format!("{} ", truncate_chars(&app.workspace_label, 30)),
            base.fg(theme.muted),
        ),
    ];
    left = truncate_spans(left, left_budget);
    let left_width: usize = left
        .iter()
        .map(|span| UnicodeWidthStr::width(span.content.as_ref()))
        .sum();
    let pad = (area.width as usize).saturating_sub(left_width + right_width);
    let mut spans = left;
    spans.push(Span::styled(" ".repeat(pad), base));
    spans.push(Span::styled(right_text, base.fg(theme.muted)));
    let line = Line::from(spans).style(base);
    frame.render_widget(Paragraph::new(line), area);
}

fn badge_style(mode: Mode, theme: &Theme) -> Style {
    if theme.minimal {
        Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD)
    } else {
        let color = match mode {
            Mode::Ask => theme.warn,
            Mode::Auto => theme.error,
            Mode::ReadOnly => theme.success,
        };
        Style::default()
            .fg(theme.bg)
            .bg(color)
            .add_modifier(Modifier::BOLD)
    }
}

// ---------------------------------------------------------------------------
// Main area: transcript + sidebar
// ---------------------------------------------------------------------------

fn render_main(frame: &mut Frame, area: Rect, app: &mut App, theme: &Theme) {
    let show_sidebar = app.sidebar_enabled && area.width >= SIDEBAR_MIN_WIDTH && area.height >= 16;
    let (chat_area, sidebar_area) = if show_sidebar {
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Min(40), Constraint::Length(SIDEBAR_WIDTH)])
            .split(area);
        (cols[0], Some(cols[1]))
    } else {
        (area, None)
    };
    render_transcript(frame, chat_area, app, theme);
    if let Some(sidebar) = sidebar_area {
        render_sidebar(frame, sidebar, app, theme);
    }
}

fn render_transcript(frame: &mut Frame, area: Rect, app: &mut App, theme: &Theme) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.border))
        .style(Style::default().bg(theme.bg));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width < 4 || inner.height == 0 {
        return;
    }
    let text_width = inner.width.saturating_sub(2) as usize;
    let lines = build_transcript_lines(app, text_width, theme);
    let view_height = inner.height as usize;
    app.chat_view_height = view_height;
    let total = lines.len();
    let max_scroll = total.saturating_sub(view_height);
    if !app.follow_bottom {
        app.scroll_from_bottom = app.scroll_from_bottom.min(max_scroll);
        if app.scroll_from_bottom == 0 {
            app.follow_bottom = true;
        }
    }
    let offset = if app.follow_bottom {
        0
    } else {
        app.scroll_from_bottom.min(max_scroll)
    };
    let end = total.saturating_sub(offset);
    let start = end.saturating_sub(view_height);
    let visible: Vec<Line<'static>> = lines.into_iter().skip(start).take(view_height).collect();
    let text_rect = Rect {
        x: inner.x + 1,
        y: inner.y,
        width: inner.width.saturating_sub(2),
        height: inner.height,
    };
    frame.render_widget(Paragraph::new(visible), text_rect);
}

fn render_sidebar(frame: &mut Frame, area: Rect, app: &App, theme: &Theme) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.border))
        .title(Span::styled(" session ", Style::default().fg(theme.muted)))
        .style(Style::default().bg(theme.bg));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width < 6 || inner.height < 4 {
        return;
    }
    let width = inner.width.saturating_sub(2) as usize;
    let height = inner.height as usize;
    let mut lines: Vec<Line<'static>> = Vec::new();
    let section = |title: &'static str| -> Line<'static> {
        Line::from(Span::styled(
            format!(" {title}"),
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        ))
    };
    let dim_rule = || -> Line<'static> {
        Line::from(Span::styled(
            format!(" {}", "─".repeat(width.saturating_sub(1).min(28))),
            Style::default().fg(theme.border),
        ))
    };
    let empty = |text: &'static str, theme: &Theme| -> Line<'static> {
        Line::from(Span::styled(
            format!("  {text}"),
            Style::default().fg(theme.dim),
        ))
    };

    // Plan section.
    lines.push(section("PLAN"));
    if app.session.plan.is_empty() {
        lines.push(empty("No plan yet.", theme));
    } else {
        let available = height.saturating_sub(12).max(3);
        let mut shown = 0usize;
        for step in &app.session.plan {
            if shown >= available {
                lines.push(empty("…", theme));
                break;
            }
            let (mark, color) = match step.status {
                crate::tools::PlanStatus::Pending => ("[ ]", theme.muted),
                crate::tools::PlanStatus::InProgress => ("[~]", theme.warn),
                crate::tools::PlanStatus::Completed => ("[x]", theme.success),
            };
            let style = if step.status == crate::tools::PlanStatus::Completed {
                Style::default().fg(theme.muted)
            } else {
                Style::default().fg(theme.fg)
            };
            let wrapped = wrap_spans(
                vec![Span::styled(step.step.clone(), style)],
                width,
                vec![
                    Span::raw("  "),
                    Span::styled(mark.to_owned(), Style::default().fg(color)),
                    Span::raw(" "),
                ],
                vec![Span::raw("      ")],
            );
            for line in wrapped {
                if lines.len() >= height.saturating_sub(8).max(6) {
                    break;
                }
                lines.push(line);
            }
            shown += 1;
        }
    }
    lines.push(Line::from(""));
    lines.push(dim_rule());

    // Changes section.
    lines.push(section("CHANGES"));
    if app.session.changes.is_empty() {
        lines.push(empty("No file changes yet.", theme));
    } else {
        let mut shown = 0usize;
        for change in &app.session.changes {
            if shown >= 5 || lines.len() > height.saturating_sub(10) {
                lines.push(empty("…", theme));
                break;
            }
            let path_line = wrap_spans(
                vec![Span::styled(
                    sanitize_text(&change.path),
                    Style::default().fg(theme.fg),
                )],
                width,
                vec![Span::raw("  ")],
                vec![Span::raw("    ")],
            );
            lines.extend(path_line.into_iter().take(2));
            lines.push(Line::from(vec![
                Span::raw("    "),
                Span::styled(
                    format!("+{}", change.added),
                    Style::default().fg(theme.diff_add),
                ),
                Span::raw(" "),
                Span::styled(
                    format!("-{}", change.removed),
                    Style::default().fg(theme.diff_del),
                ),
                Span::styled(format!("  {}", change.kind), Style::default().fg(theme.dim)),
            ]));
            shown += 1;
        }
    }
    lines.push(Line::from(""));
    lines.push(dim_rule());

    // Usage section.
    lines.push(section("USAGE"));
    let usage = &app.session.usage;
    let row = |label: &'static str, value: String, color: Color| -> Line<'static> {
        Line::from(vec![
            Span::styled(format!("  {label:<8} "), Style::default().fg(theme.muted)),
            Span::styled(value, Style::default().fg(color)),
        ])
    };
    lines.push(row("requests", usage.requests.to_string(), theme.fg));
    let input = if usage.usage.cached_tokens > 0 {
        format!(
            "{} ({} cached)",
            format_tokens(usage.usage.input_tokens),
            format_tokens(usage.usage.cached_tokens)
        )
    } else {
        format_tokens(usage.usage.input_tokens)
    };
    lines.push(row("input", input, theme.fg));
    let output = if usage.usage.reasoning_tokens > 0 {
        format!(
            "{} ({} reasoning)",
            format_tokens(usage.usage.output_tokens),
            format_tokens(usage.usage.reasoning_tokens)
        )
    } else {
        format_tokens(usage.usage.output_tokens)
    };
    lines.push(row("output", output, theme.fg));
    match usage.usage.cost_usd {
        Some(cost) => {
            let suffix = usage
                .usage
                .billing_source
                .as_deref()
                .map(short_billing_source)
                .map_or(String::new(), |source| format!(" · {source}"));
            lines.push(row("cost", format!("${cost:.4}{suffix}"), theme.success));
        }
        None => lines.push(row("cost", "—".to_owned(), theme.dim)),
    }
    let ctx_color = if app.context_percent() >= 75 {
        theme.warn
    } else {
        theme.muted
    };
    lines.push(row(
        "context",
        format!(
            "~{}k / {}k ({}%)",
            app.context_estimate / 1000,
            app.config.context_tokens / 1000,
            app.context_percent()
        ),
        ctx_color,
    ));
    let lines: Vec<Line<'static>> = lines
        .into_iter()
        .take(height)
        .map(|line| Line::from(truncate_spans(line.spans, width)))
        .collect();
    let text_rect = Rect {
        x: inner.x + 1,
        y: inner.y,
        width: inner.width.saturating_sub(2),
        height: inner.height,
    };
    frame.render_widget(Paragraph::new(lines), text_rect);
}

fn short_billing_source(source: &str) -> &str {
    match source {
        "balance" => "bal",
        "go-plus" => "go+",
        other => other,
    }
}

fn build_transcript_lines(app: &App, width: usize, theme: &Theme) -> Vec<Line<'static>> {
    let width = width.max(10);
    if app.blocks.is_empty() {
        return welcome_lines(app, width, theme);
    }
    let mut lines: Vec<Line<'static>> = Vec::new();
    for block in &app.blocks {
        match block {
            TranscriptBlock::User { text } => {
                push_blank_line(&mut lines);
                lines.push(Line::from(Span::styled(
                    truncate_chars(" You", width),
                    Style::default().fg(theme.user).add_modifier(Modifier::BOLD),
                )));
                lines.extend(render_plain(
                    text,
                    width,
                    Style::default().fg(theme.fg),
                    vec![Span::styled(
                        "▌ ".to_owned(),
                        Style::default().fg(theme.user),
                    )],
                    vec![Span::raw("  ")],
                ));
            }
            TranscriptBlock::Assistant(assistant) => {
                push_blank_line(&mut lines);
                let mut label = vec![Span::styled(
                    " ◆ aster",
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                )];
                if assistant.streaming {
                    label.push(Span::styled("  streaming…", Style::default().fg(theme.dim)));
                }
                lines.push(Line::from(label));
                if app.config.show_reasoning && !assistant.reasoning.trim().is_empty() {
                    lines.push(Line::from(Span::styled(
                        "   thinking",
                        Style::default()
                            .fg(theme.dim)
                            .add_modifier(Modifier::ITALIC),
                    )));
                    let reasoning_style = Style::default()
                        .fg(theme.dim)
                        .add_modifier(Modifier::ITALIC);
                    lines.extend(render_plain(
                        &assistant.reasoning,
                        width,
                        reasoning_style,
                        vec![Span::styled(
                            "  │ ".to_owned(),
                            Style::default().fg(theme.border),
                        )],
                        vec![Span::styled(
                            "  │ ".to_owned(),
                            Style::default().fg(theme.border),
                        )],
                    ));
                }
                if !assistant.content.trim().is_empty() {
                    lines.extend(render_markdown(&assistant.content, width, theme));
                }
                if assistant.tool_calls.is_empty()
                    && assistant.content.trim().is_empty()
                    && (assistant.reasoning.trim().is_empty() || !app.config.show_reasoning)
                    && assistant.streaming
                {
                    lines.push(Line::from(Span::styled(
                        format!("   {} thinking…", spinner_frame(app)),
                        Style::default().fg(theme.dim),
                    )));
                }
                for call in &assistant.tool_calls {
                    lines.extend(tool_call_lines(call, width, theme, app.spinner_tick));
                }
            }
            TranscriptBlock::Notice { level, text } => {
                push_blank_line(&mut lines);
                let color = match level {
                    NoticeLevel::Info => theme.accent,
                    NoticeLevel::Warn => theme.warn,
                };
                let spans = vec![Span::styled(
                    sanitize_text(text),
                    Style::default().fg(if *level == NoticeLevel::Info {
                        theme.muted
                    } else {
                        theme.warn
                    }),
                )];
                lines.extend(wrap_spans(
                    spans,
                    width,
                    vec![
                        Span::raw("  "),
                        Span::styled("• ".to_owned(), Style::default().fg(color)),
                    ],
                    vec![Span::raw("    ")],
                ));
            }
            TranscriptBlock::Error { text } => {
                push_blank_line(&mut lines);
                let spans = vec![Span::styled(
                    sanitize_text(text),
                    Style::default().fg(theme.error),
                )];
                lines.extend(wrap_spans(
                    spans,
                    width,
                    vec![
                        Span::raw("  "),
                        Span::styled("✗ ".to_owned(), Style::default().fg(theme.error)),
                    ],
                    vec![Span::raw("    ")],
                ));
            }
        }
    }
    // Keep a little breathing room at the bottom of the transcript.
    if !lines.last().is_some_and(|line| line.spans.is_empty()) {
        lines.push(Line::from(""));
    }
    lines
}

fn push_blank_line(lines: &mut Vec<Line<'static>>) {
    if !lines.is_empty() && !lines.last().is_some_and(|line| line.spans.is_empty()) {
        lines.push(Line::from(""));
    }
}

fn welcome_lines(app: &App, width: usize, theme: &Theme) -> Vec<Line<'static>> {
    let provider = provider_label(app.config.provider, app.config.opencode_plan);
    let model = active_model_label(&app.config);
    let auth = AuthStore::new(&app.paths.auth_file);
    let key = auth.resolve(app.config.provider);
    let key_line = if key.is_present() {
        format!(
            "API key ready · {}",
            key.source
                .map_or_else(String::new, |source| source.to_string())
        )
    } else {
        let other = match app.config.provider {
            crate::provider::ProviderKind::DeepSeek => crate::provider::ProviderKind::OpenCode,
            crate::provider::ProviderKind::OpenCode => crate::provider::ProviderKind::DeepSeek,
        };
        if auth.resolve(other).is_present() {
            format!(
                "No API key for {} yet, but a {} key is configured. Use `/model` to switch providers, or `/connect` to add a {} key.",
                app.config.provider, other, app.config.provider
            )
        } else {
            format!(
                "No API key for {} yet. Run `/connect` to paste one, or export `{}`.",
                app.config.provider,
                app.config.provider.env_var()
            )
        }
    };
    let key_line = short_inline(&key_line, 160);
    let markdown = format!(
        "# ◆ aster\n\n\
A calm, secure coding agent for your terminal.\n\n\
**Provider** {provider}  \n\
**Model** `{}`  \n\
**Workspace** `{}`  \n\
**Mode** {} · **Thinking** {}\n\n\
> {key_line}\n\n\
## Try asking\n\
- Explain this codebase and point me to the entry points\n\
- Find and fix the failing tests, then verify the fix\n\
- Add a small feature and update the documentation\n\n\
`/model` switch model · `/help` all commands · `Ctrl+J` newline · `PgUp`/`PgDn` scroll",
        app.config.model,
        truncate_chars(&app.workspace_label, 48),
        app.config.mode.label(),
        app.config.thinking,
    );
    let _ = model;
    render_markdown(&markdown, width, theme)
}

fn tool_call_lines(
    call: &ToolCallView,
    width: usize,
    theme: &Theme,
    tick: usize,
) -> Vec<Line<'static>> {
    let (icon, color) = match call.status {
        ToolStatus::Pending => ("◌", theme.muted),
        ToolStatus::Running => (spinner_frame_for(tick), theme.accent2),
        ToolStatus::Ok => ("✓", theme.success),
        ToolStatus::Error => ("✗", theme.error),
        ToolStatus::Denied => ("⊘", theme.warn),
        ToolStatus::Cancelled => ("■", theme.muted),
    };
    let mut spans = vec![
        Span::raw("   "),
        Span::styled(
            format!("{icon} "),
            Style::default().fg(color).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            short_inline(&call.name, 40),
            Style::default()
                .fg(theme.accent2)
                .add_modifier(Modifier::BOLD),
        ),
    ];
    if !call.summary.is_empty() {
        spans.push(Span::raw(" "));
        spans.push(Span::styled(
            short_inline(&call.summary, 72),
            Style::default().fg(theme.fg),
        ));
    }
    if call.status.is_finished() && call.duration_ms >= 50 {
        spans.push(Span::styled(
            format!("  {}", format_duration(call.duration_ms)),
            Style::default().fg(theme.dim),
        ));
    }
    let mut lines = vec![Line::from(truncate_spans(spans, width))];

    // Show a short, sanitised excerpt for failed or denied calls so the user
    // can see what went wrong without opening a separate view.
    if matches!(
        call.status,
        ToolStatus::Error | ToolStatus::Denied | ToolStatus::Cancelled
    ) {
        if let Some(detail) = &call.detail {
            let clean = sanitize_text(detail);
            let color = match call.status {
                ToolStatus::Error => theme.error,
                ToolStatus::Denied => theme.warn,
                _ => theme.muted,
            };
            let mut shown = 0usize;
            let style = Style::default().fg(if theme.minimal { theme.fg } else { color });
            for raw in clean.lines() {
                if raw.trim().is_empty() {
                    continue;
                }
                if shown >= 4 {
                    lines.push(Line::from(Span::styled(
                        "     …",
                        Style::default().fg(theme.dim),
                    )));
                    break;
                }
                let prefix = "     │ ";
                lines.extend(wrap_spans(
                    vec![Span::styled(truncate_chars(raw, 400), style)],
                    width,
                    vec![Span::styled(
                        prefix.to_owned(),
                        Style::default().fg(theme.dim),
                    )],
                    vec![Span::styled(
                        prefix.to_owned(),
                        Style::default().fg(theme.dim),
                    )],
                ));
                shown += 1;
            }
        }
    }
    lines
}

fn format_duration(ms: u64) -> String {
    if ms < 1000 {
        format!("{ms}ms")
    } else {
        format!("{:.1}s", ms as f64 / 1000.0)
    }
}

pub fn spinner_frame(app: &App) -> &'static str {
    spinner_frame_for(app.spinner_tick)
}

fn spinner_frame_for(tick: usize) -> &'static str {
    if std::env::var_os("NO_COLOR").is_some() {
        const FRAMES: [&str; 4] = ["|", "/", "-", "\\"];
        FRAMES[tick % FRAMES.len()]
    } else {
        const FRAMES: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
        FRAMES[tick % FRAMES.len()]
    }
}

// ---------------------------------------------------------------------------
// Input
// ---------------------------------------------------------------------------

fn render_input(
    frame: &mut Frame,
    area: Rect,
    app: &mut App,
    theme: &Theme,
    layout: &crate::input::InputLayout,
    visible_rows: u16,
    full_area: Rect,
) {
    let dimmed = app.overlay.is_some() || app.pending_approval.is_some();
    let border_color = if dimmed {
        theme.border
    } else {
        theme.border_focus
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(border_color))
        .style(Style::default().bg(theme.input_bg));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width < 3 || inner.height == 0 {
        return;
    }
    let width = inner.width.saturating_sub(2) as usize;
    let x = inner.x + 1;
    let rows_visible = visible_rows as usize;
    let start_row = layout
        .cursor_row
        .saturating_sub(rows_visible.saturating_sub(1));
    let empty = app.input.is_empty();

    if empty {
        let placeholder = "Ask Aster to build, fix, or explain…   (/help for commands)";
        let max_chars = width.saturating_sub(1);
        let text = truncate_chars(placeholder, max_chars.max(1));
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                text,
                Style::default()
                    .fg(theme.dim)
                    .add_modifier(Modifier::ITALIC),
            ))),
            Rect::new(x, inner.y, width as u16, 1),
        );
    } else {
        for (offset, row) in layout
            .rows
            .iter()
            .skip(start_row)
            .take(rows_visible)
            .enumerate()
        {
            let y = inner.y + offset as u16;
            if y >= inner.y + inner.height {
                break;
            }
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    row.clone(),
                    Style::default().fg(if dimmed { theme.muted } else { theme.fg }),
                ))),
                Rect::new(x, y, width as u16, 1),
            );
        }
    }

    if !dimmed {
        let cursor_row = layout.cursor_row;
        let cursor_col = layout.cursor_col.min(width.saturating_sub(1));
        if cursor_row >= start_row && cursor_row < start_row + rows_visible {
            let cx = x + cursor_col as u16;
            let cy = inner.y + (cursor_row - start_row) as u16;
            if cx < full_area.x + full_area.width && cy < full_area.y + full_area.height {
                frame.set_cursor_position((cx, cy));
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Footer
// ---------------------------------------------------------------------------

fn render_footer(frame: &mut Frame, area: Rect, app: &App, theme: &Theme) {
    let width = area.width as usize;
    let base = Style::default().bg(theme.bg).fg(theme.muted);
    let spans: Vec<Span<'static>> = if app.pending_approval.is_some() {
        vec![
            Span::styled(" ", base),
            Span::styled(
                "⏸ ",
                Style::default().fg(theme.warn).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                "Waiting for your approval — review the preview above",
                Style::default().fg(theme.fg),
            ),
            Span::styled("  ·  Ctrl+C cancels the whole turn", base),
        ]
    } else if let Some(overlay) = &app.overlay {
        let hint = match overlay {
            Overlay::Help | Overlay::Info { .. } => " ↑↓ scroll · PgUp/PgDn page · Esc / q close",
            Overlay::Models { .. } => {
                " ↑↓ move · Enter select · type to filter · Esc clear / close"
            }
            Overlay::Sessions { .. } => " ↑↓ move · Enter resume · Esc close",
            Overlay::KeyInput { .. } => " Enter save · Esc cancel",
        };
        vec![Span::styled(hint, base)]
    } else if let Some(active) = &app.active {
        if let Some(toast) = &app.toast {
            let color = toast_color(toast.level, theme);
            vec![Span::styled(
                format!(" ● {}", toast.text),
                Style::default().fg(color),
            )]
        } else {
            let spinner = spinner_frame(app);
            let text = active_status_text(app);
            let mut spans = vec![
                Span::raw(" "),
                Span::styled(
                    format!("{spinner} "),
                    Style::default()
                        .fg(if active.cancelling {
                            theme.warn
                        } else {
                            theme.accent
                        })
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(text, Style::default().fg(theme.fg)),
                Span::styled("  ·  Esc cancel", base),
            ];
            if !app.follow_bottom {
                spans.push(Span::styled(
                    "  ·  ↑ scrolled (Ctrl+End bottom)",
                    base.fg(theme.warn),
                ));
            }
            spans
        }
    } else if let Some(toast) = &app.toast {
        let color = toast_color(toast.level, theme);
        let mut spans = vec![Span::styled(
            format!(" ● {}", toast.text),
            Style::default().fg(color),
        )];
        if !app.follow_bottom {
            spans.push(Span::styled(
                "   ↑ scrolled · Ctrl+End bottom",
                base.fg(theme.warn),
            ));
        }
        spans
    } else {
        let mut spans = vec![Span::styled(
            " Enter send · Ctrl+J newline · PgUp/PgDn scroll · /model · /help · Ctrl+B sidebar",
            base,
        )];
        if !app.follow_bottom {
            spans = vec![Span::styled(
                " ↑ scrolled · PgDn or Ctrl+End to return to the latest output",
                base.fg(theme.warn),
            )];
        }
        spans
    };
    let line = Line::from(truncate_spans(spans, width));
    frame.render_widget(Paragraph::new(line).style(base), area);
}

fn toast_color(level: ToastLevel, theme: &Theme) -> Color {
    match level {
        ToastLevel::Info => theme.accent,
        ToastLevel::Warn => theme.warn,
        ToastLevel::Error => theme.error,
    }
}

// ---------------------------------------------------------------------------
// Overlays
// ---------------------------------------------------------------------------

fn centered_rect(area: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(area.width.saturating_sub(2)).max(1);
    let height = height.min(area.height.saturating_sub(2)).max(1);
    let x = area.x + area.width.saturating_sub(width) / 2;
    let y = area.y + area.height.saturating_sub(height) / 2;
    Rect::new(x, y, width, height)
}

fn modal_block(title: Vec<Span<'static>>, theme: &Theme, border_color: Color) -> Block<'static> {
    Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(border_color))
        .title(Line::from(title))
        .style(Style::default().bg(theme.panel).fg(theme.fg))
}

fn render_approval(frame: &mut Frame, area: Rect, app: &mut App, theme: &Theme) {
    let Some(pending) = app.pending_approval.as_mut() else {
        return;
    };
    let width = area
        .width
        .saturating_sub(8)
        .clamp(40, 98)
        .min(area.width.saturating_sub(2));
    let height = area
        .height
        .saturating_sub(4)
        .clamp(12, 30)
        .min(area.height.saturating_sub(2));
    let rect = centered_rect(area, width, height);
    frame.render_widget(Clear, rect);
    let title = vec![
        Span::styled(
            " Approve tool call ",
            Style::default().fg(theme.warn).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("· {} ", pending.request.tool.name()),
            Style::default().fg(theme.muted),
        ),
    ];
    let block = modal_block(title, theme, theme.warn);
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    if inner.width < 10 || inner.height < 5 {
        return;
    }
    let text_width = inner.width.saturating_sub(4) as usize;
    let inner = Rect {
        x: inner.x + 2,
        y: inner.y + 1,
        width: inner.width.saturating_sub(4),
        height: inner.height.saturating_sub(1),
    };
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(3), Constraint::Length(2)])
        .split(inner);
    let top = chunks[0];
    let hints = chunks[1];

    // Header lines: summary and warning.
    let mut header_lines: Vec<Line<'static>> = Vec::new();
    header_lines.extend(wrap_spans(
        vec![Span::styled(
            sanitize_text(&pending.request.summary),
            Style::default().fg(theme.fg).add_modifier(Modifier::BOLD),
        )],
        text_width,
        Vec::new(),
        Vec::new(),
    ));
    if let Some(warning) = &pending.request.warning {
        header_lines.extend(wrap_spans(
            vec![Span::styled(
                format!("⚠ {}", sanitize_text(warning)),
                Style::default().fg(theme.warn),
            )],
            text_width,
            Vec::new(),
            Vec::new(),
        ));
    }
    header_lines.push(Line::from(""));
    let detail_lines = detail_preview_lines(&pending.request.detail, text_width, theme);
    let mut all_lines = header_lines;
    let header_len = all_lines.len();
    all_lines.extend(detail_lines);
    let visible = top.height as usize;
    let max_scroll = all_lines.len().saturating_sub(visible);
    if pending.scroll > max_scroll {
        pending.scroll = max_scroll;
    }
    let _ = header_len;
    let shown: Vec<Line<'static>> = all_lines
        .into_iter()
        .skip(pending.scroll)
        .take(visible)
        .collect();
    frame.render_widget(Paragraph::new(shown), top);

    let mut hint_lines: Vec<Line<'static>> = Vec::new();
    hint_lines.extend(wrap_spans(
        vec![
            Span::styled(
                "y",
                Style::default()
                    .fg(theme.success)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(" allow once   ", Style::default().fg(theme.fg)),
            Span::styled(
                "a",
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                " allow this tool for this turn   ",
                Style::default().fg(theme.fg),
            ),
            Span::styled(
                "n / Esc",
                Style::default()
                    .fg(theme.error)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(" deny", Style::default().fg(theme.fg)),
        ],
        text_width,
        Vec::new(),
        Vec::new(),
    ));
    let hint_lines = hint_lines.into_iter().take(1).collect::<Vec<_>>();
    frame.render_widget(Paragraph::new(hint_lines), Rect { height: 1, ..hints });
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            format!(
                "↑↓ scroll details ({}/{}) · Ctrl+C cancels the whole turn",
                pending.scroll + 1,
                max_scroll + 1
            ),
            Style::default().fg(theme.dim),
        ))),
        Rect {
            y: hints.y + 1,
            height: 1,
            ..hints
        },
    );
}

fn detail_preview_lines(detail: &str, width: usize, theme: &Theme) -> Vec<Line<'static>> {
    let clean = sanitize_keep_tabs(detail);
    let mut lines = Vec::new();
    for raw in clean.lines() {
        // Expand tabs for display without losing the diff prefix checks.
        let expanded = raw.replace('\t', "    ");
        let style = if expanded.starts_with('+') {
            Style::default().fg(theme.diff_add)
        } else if expanded.starts_with('-') {
            Style::default().fg(theme.diff_del)
        } else if expanded.starts_with("@@") {
            Style::default().fg(theme.accent2)
        } else if expanded.starts_with('$')
            || expanded.starts_with("Path:")
            || expanded.starts_with("Mode:")
        {
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD)
        } else if expanded.starts_with("cwd:")
            || expanded.starts_with("timeout:")
            || expanded.starts_with("sandbox:")
            || expanded.starts_with("environment:")
        {
            Style::default().fg(theme.muted)
        } else {
            Style::default().fg(theme.fg)
        };
        lines.extend(wrap_spans(
            vec![Span::styled(expanded, style)],
            width,
            Vec::new(),
            Vec::new(),
        ));
    }
    if lines.is_empty() {
        lines.push(Line::from(Span::styled(
            "(no details)",
            Style::default().fg(theme.dim),
        )));
    }
    lines
}

fn render_overlay(frame: &mut Frame, area: Rect, app: &mut App, theme: &Theme) {
    let active = (
        app.config.provider,
        app.config.opencode_plan,
        app.config.model.clone(),
    );
    let auth_path = app.paths.auth_file.display().to_string();
    match app.overlay.as_mut() {
        Some(Overlay::Help) => {
            let mut scroll = 0usize;
            render_info_modal(
                frame,
                area,
                theme,
                " Help ",
                crate::app::help_markdown(),
                &mut scroll,
            );
        }
        Some(Overlay::Info {
            title,
            body,
            scroll,
        }) => {
            let title = format!(" {title} ");
            render_info_modal(frame, area, theme, &title, body, scroll);
        }
        Some(Overlay::Models {
            choices,
            selected,
            filter,
        }) => render_model_picker(frame, area, theme, choices, selected, filter, &active),
        Some(Overlay::Sessions { sessions, selected }) => {
            render_session_picker(frame, area, theme, sessions, selected)
        }
        Some(Overlay::KeyInput {
            provider,
            value,
            error,
        }) => {
            render_key_input(
                frame,
                area,
                theme,
                *provider,
                active.1,
                value,
                error.as_deref(),
                &auth_path,
            );
        }
        None => {}
    }
}

fn render_info_modal(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    title: &str,
    body: &str,
    scroll: &mut usize,
) {
    let width = area
        .width
        .saturating_sub(8)
        .clamp(48, 96)
        .min(area.width.saturating_sub(2));
    let height = area
        .height
        .saturating_sub(4)
        .clamp(12, 30)
        .min(area.height.saturating_sub(2));
    let rect = centered_rect(area, width, height);
    frame.render_widget(Clear, rect);
    let block = modal_block(
        vec![Span::styled(
            title.to_owned(),
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        )],
        theme,
        theme.border_focus,
    );
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    if inner.width < 8 || inner.height < 3 {
        return;
    }
    let text_width = inner.width.saturating_sub(4) as usize;
    let body_area = Rect {
        x: inner.x + 2,
        y: inner.y + 1,
        width: inner.width.saturating_sub(4),
        height: inner.height.saturating_sub(2),
    };
    let hint_y = inner.y + inner.height.saturating_sub(1);
    let _ = hint_y;
    let lines: Vec<Line<'static>> = render_markdown(body, text_width, theme);
    let visible = body_area.height as usize;
    let max_scroll = lines.len().saturating_sub(visible);
    if *scroll > max_scroll {
        *scroll = max_scroll;
    }
    let shown: Vec<Line<'static>> = lines.into_iter().skip(*scroll).take(visible).collect();
    frame.render_widget(Paragraph::new(shown), body_area);

    // Scroll hint at the bottom-right inside the modal.
    let hint = if max_scroll > 0 {
        format!("↑↓ scroll · {}/{} · Esc close", *scroll + 1, max_scroll + 1)
    } else {
        "Esc close".to_owned()
    };
    let hint_width = UnicodeWidthStr::width(hint.as_str()) as u16;
    if hint_width + 2 <= inner.width {
        let hint_rect = Rect {
            x: inner.x + inner.width - hint_width - 2,
            y: inner.y + inner.height - 1,
            width: hint_width,
            height: 1,
        };
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                hint,
                Style::default().fg(theme.dim),
            ))),
            hint_rect,
        );
    }
}

fn render_model_picker(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    choices: &[ModelChoice],
    selected: &mut usize,
    filter: &str,
    active: &(
        crate::provider::ProviderKind,
        crate::provider::OpenCodePlan,
        String,
    ),
) {
    let width = area
        .width
        .saturating_sub(8)
        .clamp(52, 90)
        .min(area.width.saturating_sub(2));
    let height = area
        .height
        .saturating_sub(4)
        .clamp(14, 27)
        .min(area.height.saturating_sub(2));
    let rect = centered_rect(area, width, height);
    frame.render_widget(Clear, rect);
    let block = modal_block(
        vec![Span::styled(
            " Select model ",
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        )],
        theme,
        theme.border_focus,
    );
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    if inner.width < 12 || inner.height < 6 {
        return;
    }
    let inner = Rect {
        x: inner.x + 2,
        y: inner.y + 1,
        width: inner.width.saturating_sub(4),
        height: inner.height.saturating_sub(1),
    };
    let text_width = inner.width as usize;
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(3),
            Constraint::Length(1),
        ])
        .split(inner);

    // Filter line.
    let filter_spans = if filter.is_empty() {
        vec![
            Span::styled("Filter  ", Style::default().fg(theme.muted)),
            Span::styled(
                "type to filter models…",
                Style::default()
                    .fg(theme.dim)
                    .add_modifier(Modifier::ITALIC),
            ),
        ]
    } else {
        vec![
            Span::styled("Filter  ", Style::default().fg(theme.muted)),
            Span::styled(sanitize_text(filter), Style::default().fg(theme.fg)),
        ]
    };
    frame.render_widget(Paragraph::new(Line::from(filter_spans)), chunks[0]);
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            "─".repeat(text_width),
            Style::default().fg(theme.border),
        ))),
        chunks[1],
    );

    let visible_indices = filtered_model_indices(choices, filter);
    let list_height = chunks[2].height as usize;
    let visible_items = (list_height / 2).max(1);
    let list_rect = chunks[2];
    if visible_indices.is_empty() {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "No models match your filter.",
                Style::default().fg(theme.muted),
            ))),
            list_rect,
        );
    } else {
        if *selected >= visible_indices.len() {
            *selected = visible_indices.len() - 1;
        }
        let start = if *selected >= visible_items {
            *selected + 1 - visible_items
        } else {
            0
        };
        let mut lines: Vec<Line<'static>> = Vec::new();
        for position in start..visible_indices.len().min(start + visible_items) {
            let index = visible_indices[position];
            let choice = &choices[index];
            let is_selected = position == *selected;
            let is_active = choice.provider == active.0
                && choice.id == active.2
                && (choice.provider == crate::provider::ProviderKind::DeepSeek
                    || choice.plan == active.1);
            let row_style = if is_selected {
                if theme.minimal {
                    Style::default().add_modifier(Modifier::REVERSED)
                } else {
                    Style::default()
                        .bg(theme.selection_bg)
                        .fg(theme.selection_fg)
                }
            } else {
                Style::default()
            };
            let marker = if is_active { "● " } else { "○ " };
            let marker_color = if theme.minimal {
                row_style
            } else if is_active {
                row_style.fg(theme.success)
            } else {
                row_style.fg(theme.dim)
            };
            let name_color = if theme.minimal {
                row_style
            } else {
                row_style.fg(theme.fg)
            };
            let id_color = if theme.minimal {
                row_style
            } else {
                row_style.fg(theme.dim)
            };
            let group_color = if theme.minimal {
                row_style.add_modifier(Modifier::BOLD)
            } else {
                match choice.provider {
                    crate::provider::ProviderKind::DeepSeek => row_style.fg(theme.accent2),
                    crate::provider::ProviderKind::OpenCode => match choice.plan {
                        crate::provider::OpenCodePlan::Go => row_style.fg(theme.accent),
                        crate::provider::OpenCodePlan::Payg => row_style.fg(theme.success),
                    },
                }
            };
            let mut first_line = vec![
                Span::styled(format!("  {marker}"), marker_color),
                Span::styled(choice.name.clone(), name_color.add_modifier(Modifier::BOLD)),
            ];
            if choice.name != choice.id {
                first_line.push(Span::styled(format!("  {}", choice.id), id_color));
            }
            first_line.push(Span::styled(format!("  ·  {}", choice.group), group_color));
            lines.push(Line::from(
                truncate_spans(first_line, text_width)
                    .into_iter()
                    .map(|mut span| {
                        if is_selected {
                            span.style = span.style.patch(row_style);
                        }
                        span
                    })
                    .collect::<Vec<_>>(),
            ));
            let note_spans = truncate_spans(
                vec![Span::styled(
                    format!("      {}", truncate_chars(&choice.note, 90)),
                    if theme.minimal {
                        row_style
                    } else {
                        row_style.fg(theme.muted)
                    },
                )],
                text_width,
            );
            lines.push(Line::from(
                note_spans
                    .into_iter()
                    .map(|mut span| {
                        if is_selected {
                            span.style = span.style.patch(row_style);
                        }
                        span
                    })
                    .collect::<Vec<_>>(),
            ));
        }
        frame.render_widget(Paragraph::new(lines), list_rect);
    }
    let hint = format!(
        "{} of {} models · ↑↓ move · Enter select · Esc close",
        visible_indices.len(),
        choices.len()
    );
    frame.render_widget(
        Paragraph::new(Line::from(truncate_spans(
            vec![Span::styled(hint, Style::default().fg(theme.dim))],
            text_width,
        ))),
        chunks[3],
    );
}

fn render_session_picker(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    sessions: &[crate::session::SessionSummary],
    selected: &mut usize,
) {
    let width = area
        .width
        .saturating_sub(8)
        .clamp(52, 88)
        .min(area.width.saturating_sub(2));
    let height = area
        .height
        .saturating_sub(4)
        .clamp(14, 24)
        .min(area.height.saturating_sub(2));
    let rect = centered_rect(area, width, height);
    frame.render_widget(Clear, rect);
    let block = modal_block(
        vec![Span::styled(
            " Resume session ",
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        )],
        theme,
        theme.border_focus,
    );
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    if inner.width < 12 || inner.height < 5 {
        return;
    }
    let inner = Rect {
        x: inner.x + 2,
        y: inner.y + 1,
        width: inner.width.saturating_sub(4),
        height: inner.height.saturating_sub(2),
    };
    let text_width = inner.width as usize;
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(3), Constraint::Length(1)])
        .split(inner);
    let list_rect = chunks[0];
    let hint_rect = chunks[1];
    if sessions.is_empty() {
        frame.render_widget(
            Paragraph::new(vec![Line::from(Span::styled(
                "No saved sessions yet. Start chatting and Aster will save it automatically.",
                Style::default().fg(theme.muted),
            ))]),
            list_rect,
        );
    } else {
        if *selected >= sessions.len() {
            *selected = sessions.len() - 1;
        }
        let visible_items = (list_rect.height as usize / 2).max(1);
        let start = if *selected >= visible_items {
            *selected + 1 - visible_items
        } else {
            0
        };
        let mut lines: Vec<Line<'static>> = Vec::new();
        for position in start..sessions.len().min(start + visible_items) {
            let summary = &sessions[position];
            let is_selected = position == *selected;
            let row_style = if is_selected {
                if theme.minimal {
                    Style::default().add_modifier(Modifier::REVERSED)
                } else {
                    Style::default()
                        .bg(theme.selection_bg)
                        .fg(theme.selection_fg)
                }
            } else {
                Style::default()
            };
            let marker = if is_selected { "› " } else { "  " };
            let title_style = if theme.minimal {
                row_style
            } else {
                row_style.fg(theme.fg)
            };
            let meta_style = if theme.minimal {
                row_style
            } else {
                row_style.fg(theme.muted)
            };
            lines.push(Line::from(truncate_spans(
                vec![
                    Span::styled(marker.to_owned(), meta_style),
                    Span::styled(
                        truncate_chars(&summary.title, 90),
                        title_style.add_modifier(Modifier::BOLD),
                    ),
                ],
                text_width,
            )));
            let meta = format!(
                "    {} · {} · {} msgs · {}",
                summary.id,
                summary.model,
                summary.messages,
                crate::app::age_label(summary.updated_at)
            );
            lines.push(Line::from(truncate_spans(
                vec![Span::styled(meta, meta_style)],
                text_width,
            )));
        }
        frame.render_widget(Paragraph::new(lines), list_rect);
    }
    let hint = format!(
        "{} session(s) · ↑↓ move · Enter resume · Esc close",
        sessions.len()
    );
    frame.render_widget(
        Paragraph::new(Line::from(truncate_spans(
            vec![Span::styled(hint, Style::default().fg(theme.dim))],
            text_width,
        ))),
        hint_rect,
    );
}

fn render_key_input(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    provider: crate::provider::ProviderKind,
    plan: crate::provider::OpenCodePlan,
    value: &str,
    error: Option<&str>,
    auth_path: &str,
) {
    let width = area
        .width
        .saturating_sub(8)
        .clamp(46, 72)
        .min(area.width.saturating_sub(2));
    let height = 11u16.min(area.height.saturating_sub(2));
    let rect = centered_rect(area, width, height);
    frame.render_widget(Clear, rect);
    let provider_label = provider_label(provider, plan);
    let block = modal_block(
        vec![Span::styled(
            format!(" Connect · {provider_label} "),
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        )],
        theme,
        theme.border_focus,
    );
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    if inner.width < 12 || inner.height < 5 {
        return;
    }
    let text_width = inner.width.saturating_sub(4) as usize;
    let x = inner.x + 2;
    let mut y = inner.y + 1;
    let explain = format!(
        "Paste the API key for {provider_label}. It is stored in {auth_path} with mode 0600; environment variables take precedence."
    );
    let explain_lines = wrap_spans(
        vec![Span::styled(explain, Style::default().fg(theme.muted))],
        text_width,
        Vec::new(),
        Vec::new(),
    );
    for line in explain_lines.into_iter().take(3) {
        frame.render_widget(Paragraph::new(line), Rect::new(x, y, text_width as u16, 1));
        y += 1;
    }
    y += 1;

    // Masked input row.
    let masked_count = value.chars().count();
    let mask_width = text_width.saturating_sub(2);
    let shown = masked_count.min(mask_width.saturating_sub(1));
    let input_rect = Rect::new(x, y, text_width as u16, 1);
    let input_line = if value.is_empty() {
        Line::from(vec![
            Span::raw(" "),
            Span::styled(
                "paste API key here".to_owned(),
                Style::default()
                    .fg(theme.dim)
                    .bg(theme.input_bg)
                    .add_modifier(Modifier::ITALIC),
            ),
        ])
    } else {
        let masked = "•".repeat(shown);
        Line::from(vec![
            Span::raw(" "),
            Span::styled(masked, Style::default().fg(theme.accent).bg(theme.input_bg)),
        ])
    };
    frame.render_widget(
        Paragraph::new(input_line).style(Style::default().bg(theme.input_bg)),
        input_rect,
    );
    let cursor_x = x + 1 + shown.min(mask_width.saturating_sub(1)) as u16;
    frame.set_cursor_position((cursor_x.min(x + text_width as u16 - 1), y));
    y += 1;
    if let Some(error) = error {
        let error_lines = wrap_spans(
            vec![Span::styled(
                format!("✗ {}", sanitize_text(error)),
                Style::default().fg(theme.error),
            )],
            text_width,
            Vec::new(),
            Vec::new(),
        );
        for line in error_lines.into_iter().take(2) {
            if y < inner.y + inner.height {
                frame.render_widget(Paragraph::new(line), Rect::new(x, y, text_width as u16, 1));
                y += 1;
            }
        }
    }
    let hint_y = inner.y + inner.height.saturating_sub(1);
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            "Enter save · Esc cancel · input is hidden",
            Style::default().fg(theme.dim),
        ))),
        Rect::new(x, hint_y, text_width as u16, 1),
    );
}

/// Truncate styled spans to `max_width` display columns, appending an ellipsis
/// when anything was cut.
pub fn truncate_spans(spans: Vec<Span<'static>>, max_width: usize) -> Vec<Span<'static>> {
    if max_width == 0 {
        return Vec::new();
    }
    let mut out: Vec<Span<'static>> = Vec::new();
    let mut used = 0usize;
    let mut truncated = false;
    'outer: for span in spans {
        let mut piece = String::new();
        for ch in span.content.chars() {
            let w = UnicodeWidthChar::width(ch).unwrap_or(0);
            if used + w > max_width {
                truncated = true;
                if !piece.is_empty() {
                    out.push(Span::styled(piece, span.style));
                }
                break 'outer;
            }
            piece.push(ch);
            used += w;
        }
        if !piece.is_empty() {
            out.push(Span::styled(piece, span.style));
        }
    }
    if truncated {
        // Make room for the ellipsis (width 1).
        while used + 1 > max_width {
            let Some(last) = out.last_mut() else {
                break;
            };
            let mut chars = last.content.chars();
            let _ = chars.next_back();
            let remaining: String = chars.collect();
            used = used.saturating_sub(
                last.content
                    .chars()
                    .next_back()
                    .map_or(0, |ch| UnicodeWidthChar::width(ch).unwrap_or(0)),
            );
            if remaining.is_empty() {
                out.pop();
            } else {
                last.content = remaining.into();
            }
        }
        let style = out.last().map_or(Style::default(), |span| span.style);
        out.push(Span::styled("…".to_owned(), style));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    use crate::app::{ActiveTurn, PendingApproval};

    fn test_app() -> (tempfile::TempDir, App) {
        let dir = tempfile::tempdir().unwrap();
        let paths = crate::config::Paths::from_root(dir.path().join("home"));
        let ws_dir = dir.path().join("ws");
        std::fs::create_dir_all(&ws_dir).unwrap();
        let ws = std::fs::canonicalize(&ws_dir).unwrap();
        let app = App::new(crate::config::Config::default(), paths, ws, None);
        (dir, app)
    }

    fn draw(app: &mut App, width: u16, height: u16) -> String {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| render(frame, app)).unwrap();
        let buffer = terminal.backend().buffer();
        let mut out = String::new();
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                out.push_str(buffer[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    #[test]
    fn renders_welcome_header_input_and_sidebar_without_panicking() {
        let (_dir, mut app) = test_app();
        let output = draw(&mut app, 120, 34);
        assert!(output.contains("aster"));
        assert!(output.contains("OpenCode Go"));
        assert!(output.contains("PLAN"));
        assert!(output.contains("CHANGES"));
        assert!(output.contains("USAGE"));
        assert!(output.contains("Ask Aster"));
        assert!(!output.contains('\u{1b}'));
    }

    #[test]
    fn renders_at_many_terminal_sizes() {
        let (_dir, mut app) = test_app();
        app.blocks.push(TranscriptBlock::User {
            text: "hello 世界".repeat(20),
        });
        app.blocks.push(TranscriptBlock::Assistant(crate::app::AssistantBlock {
            content: "## Title\n\nSome **bold** text and `code` with a very long line that wraps.\n\n```\nlet x = 1;\n```".to_owned(),
            reasoning: "thinking about it".to_owned(),
            streaming: false,
            tool_calls: vec![ToolCallView {
                id: "c1".to_owned(),
                name: "read_file".to_owned(),
                summary: "src/main.rs".to_owned(),
                status: ToolStatus::Ok,
                detail: None,
                duration_ms: 42,
                change: None,
            }],
        }));
        app.blocks.push(TranscriptBlock::Notice {
            level: NoticeLevel::Info,
            text: "Compacted earlier turns into a summary.".to_owned(),
        });
        app.blocks.push(TranscriptBlock::Error {
            text: "Something went wrong".to_owned(),
        });
        for (w, h) in [
            (20, 8),
            (57, 15),
            (58, 16),
            (60, 18),
            (80, 24),
            (100, 30),
            (104, 20),
            (140, 40),
        ] {
            let output = draw(&mut app, w, h);
            assert!(!output.is_empty());
        }
    }

    #[test]
    fn long_toast_is_truncated_to_one_footer_row() {
        let (_dir, mut app) = test_app();
        app.toast = Some(crate::app::Toast {
            text: "Saved deepseek key to /private/var/folders/24/21kdjx752nnbl3q7dvn788qc0000gn/T/aster-onboard-y11v7dk4/ah/auth.toml (mode 0600).".to_owned(),
            level: ToastLevel::Info,
            since: std::time::Instant::now(),
        });
        let output = draw(&mut app, 100, 30);
        let last = output.lines().last().unwrap_or("");
        assert!(last.contains("Saved deepseek key"), "footer: {last:?}");
        assert!(last.contains('…'), "footer: {last:?}");
    }

    #[test]
    fn renders_in_truecolor_indexed_and_monochrome_themes() {
        let (_dir, mut app) = test_app();
        app.blocks.push(TranscriptBlock::User {
            text: "hello 世界".to_owned(),
        });
        app.blocks
            .push(TranscriptBlock::Assistant(crate::app::AssistantBlock {
                content:
                    "## Title\n\n- item with `code` and **bold**\n\n```rust\nfn main() {}\n```"
                        .to_owned(),
                reasoning: "reasoning text".to_owned(),
                streaming: false,
                tool_calls: vec![ToolCallView {
                    id: "c".to_owned(),
                    name: "run_command".to_owned(),
                    summary: "cargo test · exit 1 · 0.4s".to_owned(),
                    status: ToolStatus::Error,
                    detail: Some("stderr:\nfailed".to_owned()),
                    duration_ms: 400,
                    change: None,
                }],
            }));
        for theme in [Theme::truecolor(), Theme::indexed256(), Theme::minimal()] {
            app.theme = theme;
            let output = draw(&mut app, 96, 28);
            assert!(output.contains("Title"));
            assert!(output.contains("run_command"));
            app.overlay = Some(Overlay::Models {
                choices: crate::models::bundled_choices(),
                selected: 1,
                filter: String::new(),
            });
            let output = draw(&mut app, 96, 28);
            assert!(output.contains("Select model"));
            app.overlay = None;
        }
    }

    #[test]
    fn renders_busy_footer_toast_and_scrolled_indicator() {
        let (_dir, mut app) = test_app();
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (_tx, rx) = std::sync::mpsc::channel();
        app.active = Some(ActiveTurn {
            rx,
            cancel,
            started: std::time::Instant::now(),
            last_activity: std::time::Instant::now(),
            step: 2,
            kind: crate::agent::TurnKind::Chat,
            cancelling: false,
            worker: None,
            notices: Vec::new(),
            input_backup: None,
        });
        app.blocks.push(TranscriptBlock::User {
            text: "hello".to_owned(),
        });
        app.blocks
            .push(TranscriptBlock::Assistant(crate::app::AssistantBlock {
                content: (0..80)
                    .map(|i| format!("line {i}"))
                    .collect::<Vec<_>>()
                    .join("\n\n"),
                ..crate::app::AssistantBlock::default()
            }));
        let output = draw(&mut app, 110, 26);
        assert!(output.contains("Esc cancel"));
        app.follow_bottom = false;
        app.scroll_from_bottom = 2;
        let output = draw(&mut app, 110, 26);
        assert!(output.contains("scrolled"));
    }

    #[test]
    fn renders_model_and_session_and_key_overlays() {
        let (_dir, mut app) = test_app();
        app.overlay = Some(Overlay::Models {
            choices: crate::models::bundled_choices(),
            selected: 0,
            filter: String::new(),
        });
        let output = draw(&mut app, 110, 30);
        assert!(output.contains("Select model"));
        assert!(output.contains("DeepSeek API"));
        app.overlay = Some(Overlay::Sessions {
            sessions: Vec::new(),
            selected: 0,
        });
        let output = draw(&mut app, 110, 30);
        assert!(output.contains("Resume session"));
        assert!(output.contains("No saved sessions"));
        app.overlay = Some(Overlay::KeyInput {
            provider: crate::provider::ProviderKind::DeepSeek,
            value: "secret-token".to_owned(),
            error: Some("test error".to_owned()),
        });
        let output = draw(&mut app, 110, 30);
        assert!(output.contains("Connect"));
        assert!(!output.contains("secret-token"));
        assert!(output.contains("test error"));
        app.overlay = Some(Overlay::Info {
            title: "Test".to_owned(),
            body: "# Hello\n\n- item".to_owned(),
            scroll: 0,
        });
        let output = draw(&mut app, 100, 28);
        assert!(output.contains("Hello"));
    }

    #[test]
    fn renders_approval_modal_with_diff_and_warning() {
        let (_dir, mut app) = test_app();
        let (tx, _rx) = std::sync::mpsc::sync_channel(1);
        app.pending_approval = Some(PendingApproval {
            request: crate::tools::ApprovalRequest {
                tool: crate::tools::ToolKind::EditFile,
                summary: "Edit src/lib.rs (+1 -1)".to_owned(),
                detail: "Path: src/lib.rs\n\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1 +1 @@\n-old\n+new".to_owned(),
                warning: Some("Be careful".to_owned()),
            },
            responder: tx,
            scroll: 0,
        });
        let output = draw(&mut app, 110, 30);
        assert!(output.contains("Approve tool call"));
        assert!(output.contains("Edit src/lib.rs"));
        assert!(output.contains("-old"));
        assert!(output.contains("+new"));
        assert!(output.contains("allow once"));
        assert!(output.contains("Be careful"));
    }

    #[test]
    fn truncate_spans_never_exceeds_width() {
        let spans = vec![
            Span::raw("hello "),
            Span::styled("世界世界世界", Style::default().fg(Color::Red)),
        ];
        for width in 0..20 {
            let out = truncate_spans(spans.clone(), width);
            let used: usize = out
                .iter()
                .map(|span| UnicodeWidthStr::width(span.content.as_ref()))
                .sum();
            assert!(used <= width, "width {width}, used {used}");
        }
        let out = truncate_spans(spans, 10);
        let text: String = out.iter().map(|span| span.content.as_ref()).collect();
        assert_eq!(text, "hello 世…");
        let out = truncate_spans(vec![Span::raw("abcdefghijklmnopqrstuvwxyz")], 10);
        let text: String = out.iter().map(|span| span.content.as_ref()).collect();
        assert_eq!(text, "abcdefghi…");
    }
}
