//! ratatui rendering for the terminal interface.

use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph};
use ratatui::Frame;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::agent::{ApprovalDecision, NoticeLevel};
use crate::app::{
    active_status_text, context_bar_permille, filtered_model_indices, format_context_amount,
    format_tokens, provider_label, App, Block as TranscriptBlock, HitRegions, Overlay, SidebarHit,
    SlashPopup, ToastLevel, ToolCallView, ToolStatus, TranscriptHit,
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
    app.hit_regions = HitRegions::default();
    if area.width < MIN_WIDTH || area.height < MIN_HEIGHT {
        render_too_small(frame, area, &theme);
        return;
    }

    let input_width = area.width.saturating_sub(4).max(1) as usize;
    let input_layout = app.input.layout(input_width);
    let available_for_input = area
        .height
        .saturating_sub(1 + 1 + 1 + 2 + 8) // tab bar, header, footer, input borders, minimum main
        .clamp(1, 8) as usize;
    let input_rows = input_layout.rows.len().clamp(1, available_for_input) as u16;
    let input_height = input_rows + 2;

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(5),
            Constraint::Length(input_height),
            Constraint::Length(1),
        ])
        .split(area);

    render_tab_bar(frame, chunks[0], app, &theme);
    render_header(frame, chunks[1], app, &theme);
    render_main(frame, chunks[2], app, &theme);
    render_input(
        frame,
        chunks[3],
        app,
        &theme,
        &input_layout,
        input_rows,
        area,
    );
    render_footer(frame, chunks[4], app, &theme);

    if app.pending_approval.is_some() {
        render_approval(frame, area, app, &theme);
    } else if app.overlay.is_some() {
        render_overlay(frame, area, app, &theme);
    } else if let Some(popup) = app.slash_popup() {
        let (popup_rect, popup_rows) = render_slash_popup(frame, area, &theme, &popup, chunks[3].y);
        app.hit_regions.popup_rect = Some(popup_rect);
        app.hit_regions.popup_rows = popup_rows;
    }
}

/// Truncate text to a maximum character count and return its display width.
fn tab_label(app: &App, index: usize, max_chars: usize) -> (String, usize) {
    let raw = app.display_tab_title(index);
    let title = truncate_chars(&raw, max_chars);
    let width =
        5 + index.saturating_add(1).to_string().len() + UnicodeWidthStr::width(title.as_str());
    (title, width)
}

/// Top bar showing every open session tab, close buttons, scroll arrows, and a
/// `+ New` button. All targets are recorded in `hit_regions`.
fn render_tab_bar(frame: &mut Frame, area: Rect, app: &mut App, theme: &Theme) {
    let width = area.width as usize;
    let base = Style::default().bg(theme.panel).fg(theme.muted);
    if width < 24 {
        frame.render_widget(Paragraph::new(Line::from("").style(base)), area);
        return;
    }
    let count = app.tabs.len();
    let new_label = " + New ";
    let new_width = UnicodeWidthStr::width(new_label);
    let available = width.saturating_sub(new_width);
    let mut max_chars = if count <= 3 {
        22
    } else if count <= 5 {
        16
    } else {
        11
    };
    let mut labels: Vec<(String, usize)> = (0..count)
        .map(|index| tab_label(app, index, max_chars))
        .collect();
    let mut start;
    let mut end;
    let mut need_left;
    let mut need_right;
    loop {
        let total: usize = labels.iter().map(|(_, w)| *w).sum();
        if total <= available {
            start = 0;
            end = count;
            need_left = false;
            need_right = false;
            break;
        }
        let budget = available.saturating_sub(4);
        start = app.active_tab.min(count.saturating_sub(1));
        end = start + 1;
        let mut used = labels.get(start).map_or(0, |(_, w)| *w);
        loop {
            let mut expanded = false;
            if start > 0 && used + labels[start - 1].1 <= budget {
                start -= 1;
                used += labels[start].1;
                expanded = true;
            }
            if end < count && used + labels[end].1 <= budget {
                used += labels[end].1;
                end += 1;
                expanded = true;
            }
            if !expanded {
                break;
            }
        }
        need_left = start > 0;
        need_right = end < count;
        let arrows = usize::from(need_left) * 2 + usize::from(need_right) * 2;
        if used + arrows <= available || max_chars <= 4 {
            break;
        }
        max_chars = (max_chars * 3 / 4).max(4);
        labels = (0..count)
            .map(|index| tab_label(app, index, max_chars))
            .collect();
    }

    let y = area.y;
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut x = 0usize;
    if need_left && x + 2 <= width {
        let rect = Rect::new(area.x.saturating_add(x as u16), y, 2, 1);
        app.hit_regions.tab_nav.push((rect, -1));
        spans.push(Span::styled(
            "‹ ",
            base.fg(theme.accent).add_modifier(Modifier::BOLD),
        ));
        x += 2;
    }
    for index in start..end {
        let (title, tab_width) = labels[index].clone();
        let active = index == app.active_tab;
        let tab_bg = if active { theme.bg } else { theme.panel };
        let number = (index + 1).to_string();
        let tab_x = area.x.saturating_add(x as u16);
        let title_style = Style::default()
            .bg(tab_bg)
            .fg(if active { theme.fg } else { theme.muted })
            .add_modifier(if active {
                Modifier::BOLD
            } else {
                Modifier::empty()
            });
        let index_style = Style::default()
            .bg(tab_bg)
            .fg(if active { theme.accent } else { theme.dim })
            .add_modifier(Modifier::BOLD);
        let close_style =
            Style::default()
                .bg(tab_bg)
                .fg(if active { theme.muted } else { theme.dim });
        let space_style = Style::default().bg(tab_bg);
        spans.extend([
            Span::styled(" ", space_style),
            Span::styled(number, index_style),
            Span::styled(" ", space_style),
            Span::styled(title, title_style),
            Span::styled(" ", space_style),
            Span::styled("×", close_style),
            Span::styled(" ", space_style),
        ]);
        let hit_width = (tab_width.saturating_sub(2)) as u16;
        if hit_width > 0 {
            app.hit_regions
                .tab_hits
                .push((Rect::new(tab_x, y, hit_width, 1), index));
        }
        let close_x = tab_x.saturating_add(tab_width.saturating_sub(2) as u16);
        app.hit_regions
            .tab_close_hits
            .push((Rect::new(close_x, y, 1, 1), index));
        x += tab_width;
    }
    if need_right && x + 2 <= width {
        let rect = Rect::new(area.x.saturating_add(x as u16), y, 2, 1);
        app.hit_regions.tab_nav.push((rect, 1));
        spans.push(Span::styled(
            " ›",
            base.fg(theme.accent).add_modifier(Modifier::BOLD),
        ));
        x += 2;
    }
    let new_x = width.saturating_sub(new_width);
    if x < new_x {
        spans.push(Span::styled(" ".repeat(new_x - x), base));
    }
    spans.push(Span::styled(
        new_label,
        Style::default()
            .bg(theme.panel_alt)
            .fg(theme.accent)
            .add_modifier(Modifier::BOLD),
    ));
    app.hit_regions.tab_new = Some(Rect::new(
        area.x.saturating_add(new_x as u16),
        y,
        new_width as u16,
        1,
    ));
    frame.render_widget(
        Paragraph::new(Line::from(truncate_spans(spans, width))).style(base),
        area,
    );
}

/// Mode accent used for badges, the input border, and mode labels.
fn mode_color(mode: Mode, theme: &Theme) -> Color {
    match mode {
        Mode::Build => theme.success,
        Mode::Plan => theme.accent2,
        Mode::Ask => theme.warn,
    }
}

fn mode_pill(mode: Mode) -> String {
    format!(" {} ", mode.label())
}

/// Warning colour based on usage of the auto-compaction budget: warm at 80%,
/// critical near the 95% trigger.
fn context_color(budget_percent: usize, theme: &Theme) -> Color {
    if budget_percent >= 95 {
        theme.error
    } else if budget_percent >= 80 {
        theme.warn
    } else if budget_percent >= 55 {
        theme.accent
    } else {
        theme.success
    }
}

/// Colored bar spans from permille usage (0..=1000) with a filled part and a
/// dim track.
fn context_bar_spans(
    permille: usize,
    width: usize,
    color: Color,
    theme: &Theme,
) -> Vec<Span<'static>> {
    let ascii = theme.minimal;
    let bar = context_bar_permille(permille, width, ascii);
    let (full, _) = if ascii { ('#', '-') } else { ('█', '░') };
    let filled: String = bar.chars().take_while(|ch| *ch == full).collect();
    let empty: String = bar.chars().skip_while(|ch| *ch == full).collect();
    vec![
        Span::styled(
            filled,
            Style::default().fg(color).add_modifier(Modifier::BOLD),
        ),
        Span::styled(empty, Style::default().fg(theme.border)),
    ]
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

fn render_header(frame: &mut Frame, area: Rect, app: &mut App, theme: &Theme) {
    let base = Style::default().bg(theme.panel).fg(theme.fg);
    let provider = provider_label(app.config.provider, app.config.opencode_plan);
    let right = header_right_spans(app, theme, base);
    let right_width = spans_width(&right);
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
    ];
    let badge_start = spans_width(&left);
    let badge = Span::styled(
        mode_pill(app.config.mode),
        badge_style(app.config.mode, theme),
    );
    let badge_width = spans_width(std::slice::from_ref(&badge));
    left.push(badge);
    left.push(Span::styled("  ", base));
    left.push(Span::styled(
        truncate_chars(&app.workspace_label, 30),
        base.fg(theme.muted),
    ));
    if badge_start + badge_width <= left_budget {
        app.hit_regions.header_mode = Some(Rect::new(
            area.x + badge_start as u16,
            area.y,
            badge_width as u16,
            1,
        ));
    }
    left = truncate_spans(left, left_budget);
    let left_width = spans_width(&left);
    let pad = (area.width as usize).saturating_sub(left_width + right_width);
    let mut spans = left;
    spans.push(Span::styled(" ".repeat(pad), base));
    spans.extend(right);
    let line = Line::from(spans).style(base);
    frame.render_widget(Paragraph::new(line), area);
}

fn spans_width(spans: &[Span<'static>]) -> usize {
    spans
        .iter()
        .map(|span| UnicodeWidthStr::width(span.content.as_ref()))
        .sum()
}

fn header_right_spans(app: &App, theme: &Theme, base: Style) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    if let Some(cost) = app.session.usage.usage.cost_usd {
        spans.push(Span::styled(
            format!("${cost:.4}"),
            base.fg(theme.success).add_modifier(Modifier::BOLD),
        ));
    } else {
        spans.push(Span::styled(
            format!(
                "{} tok",
                format_tokens(app.session.usage.usage.total_tokens)
            ),
            base.fg(theme.muted),
        ));
    }
    let budget_percent = app.context_budget_percent();
    let color = context_color(budget_percent, theme);
    spans.push(Span::styled("  ·  ctx ", base.fg(theme.dim)));
    spans.extend(context_bar_spans(app.context_permille(), 6, color, theme));
    spans.push(Span::styled(
        format!(" {} ", app.context_percent_label()),
        base.fg(color).add_modifier(Modifier::BOLD),
    ));
    spans.push(Span::styled(
        format!(
            "{}/{} ",
            format_context_amount(app.context_estimate),
            format_context_amount(app.context_window())
        ),
        base.fg(theme.muted),
    ));
    spans
}

fn badge_style(mode: Mode, theme: &Theme) -> Style {
    if theme.minimal {
        Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD)
    } else {
        let color = match mode {
            Mode::Ask => theme.warn,
            Mode::Build => theme.success,
            Mode::Plan => theme.accent2,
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
    let show_sidebar = app.sidebar_enabled && area.width >= SIDEBAR_MIN_WIDTH && area.height >= 19;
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
    let (lines, hits) = build_transcript_lines(app, text_width, theme);
    let view_height = inner.height as usize;
    app.chat_view_height = view_height;
    let total = lines.len();
    app.chat_total_lines = total;
    let max_top = total.saturating_sub(view_height);
    let start = if app.follow_bottom {
        app.scroll_top = max_top;
        max_top
    } else {
        // Keep the absolute top line anchored: appending streamed output grows
        // `total`/`max_top`, not the viewport start. Only reaching the bottom
        // (explicitly via scroll/jump, or because the transcript shrank)
        // resumes auto-follow.
        let top = app.scroll_top.min(max_top);
        app.scroll_top = top;
        if top >= max_top {
            app.follow_bottom = true;
        }
        top
    };
    let visible: Vec<Line<'static>> = lines.into_iter().skip(start).take(view_height).collect();
    let text_rect = Rect {
        x: inner.x + 1,
        y: inner.y,
        width: inner.width.saturating_sub(2),
        height: inner.height,
    };
    frame.render_widget(Paragraph::new(visible), text_rect);
    for (line_index, hit) in hits {
        if line_index >= start && line_index < start + view_height {
            let y = text_rect.y + (line_index - start) as u16;
            let rect = Rect::new(text_rect.x, y, text_rect.width, 1);
            app.hit_regions.transcript_hits.push((rect, hit));
        }
    }

    // Floating clickable "Jump to latest" pill shown whenever the user has
    // scrolled away from the live output. Rendered last so it sits above the
    // transcript text in the bottom-right corner.
    if !app.follow_bottom && total > view_height && text_rect.height > 0 {
        let available = text_rect.width as usize;
        let full_label = " ↓ Jump to latest ";
        let short_label = " ↓ Latest ";
        let label = if UnicodeWidthStr::width(full_label) <= available {
            Some(full_label)
        } else if UnicodeWidthStr::width(short_label) <= available {
            Some(short_label)
        } else {
            None
        };
        if let Some(label) = label {
            let button_width = UnicodeWidthStr::width(label) as u16;
            let rect = Rect::new(
                text_rect
                    .x
                    .saturating_add(text_rect.width.saturating_sub(button_width)),
                text_rect
                    .y
                    .saturating_add(text_rect.height.saturating_sub(1)),
                button_width,
                1,
            );
            let style = if theme.minimal {
                Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD)
            } else {
                Style::default()
                    .fg(theme.bg)
                    .bg(theme.accent)
                    .add_modifier(Modifier::BOLD)
            };
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(label, style))).style(style),
                rect,
            );
            app.hit_regions.jump_bottom = Some(rect);
        }
    }
}

fn render_sidebar(frame: &mut Frame, area: Rect, app: &mut App, theme: &Theme) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.border))
        .title(Span::styled(" session ", Style::default().fg(theme.muted)))
        .style(Style::default().bg(theme.bg));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width < 8 || inner.height < 6 {
        return;
    }
    let width = inner.width.saturating_sub(2) as usize;
    let height = inner.height as usize;
    let base = Style::default().fg(theme.fg);
    let section = |title: &'static str| -> Line<'static> {
        Line::from(Span::styled(
            format!(" {title}"),
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        ))
    };
    let divider = |width: usize| -> Line<'static> {
        Line::from(Span::styled(
            format!(" {}", "─".repeat(width.saturating_sub(1).min(29))),
            Style::default().fg(theme.border),
        ))
    };
    let empty = |text: &str| -> Line<'static> {
        Line::from(Span::styled(
            format!("  {text}"),
            Style::default().fg(theme.dim),
        ))
    };

    // Fixed chrome: 4 section headers, 2 blanks, 2 dividers. Core sections:
    // CONTEXT (3 lines) + USAGE (4 lines). The remainder is shared by PLAN
    // and CHANGES.
    const FIXED_LINES: usize = 8;
    const CORE_LINES: usize = 7;
    let content_budget = height.saturating_sub(FIXED_LINES + CORE_LINES);
    let plan_want = if app.session.plan.is_empty() {
        1
    } else {
        app.session.plan.len().min(6)
    };
    let changes_want = if app.session.changes.is_empty() {
        1
    } else {
        app.session.changes.len().min(4) * 2
    };
    let (plan_alloc, changes_alloc) = if plan_want + changes_want <= content_budget {
        (plan_want, changes_want)
    } else {
        let plan = (content_budget / 3).clamp(1, plan_want);
        (plan, content_budget.saturating_sub(plan).max(1))
    };

    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut header_hits: Vec<(usize, SidebarHit)> = Vec::new();

    // ---- PLAN -------------------------------------------------------------
    header_hits.push((lines.len(), SidebarHit::Plan));
    lines.push(section("PLAN"));
    if app.session.plan.is_empty() {
        lines.push(empty("No plan yet."));
    } else {
        for (index, step) in app.session.plan.iter().take(plan_alloc).enumerate() {
            if index + 1 == plan_alloc && app.session.plan.len() > plan_alloc {
                lines.push(empty(&format!(
                    "… {} more step(s)",
                    app.session.plan.len() - plan_alloc + 1
                )));
                break;
            }
            let (mark, mark_color, text_color) = match step.status {
                crate::tools::PlanStatus::Pending => ("[ ]", theme.dim, theme.muted),
                crate::tools::PlanStatus::InProgress => ("[~]", theme.warn, theme.fg),
                crate::tools::PlanStatus::Completed => ("[x]", theme.success, theme.muted),
            };
            let spans = vec![
                Span::raw("  "),
                Span::styled(
                    format!("{mark} "),
                    Style::default().fg(mark_color).add_modifier(Modifier::BOLD),
                ),
                Span::styled(step.step.clone(), Style::default().fg(text_color)),
            ];
            lines.push(Line::from(truncate_spans(spans, width)));
        }
    }
    lines.push(Line::from(""));
    lines.push(divider(width));

    // ---- CHANGES ----------------------------------------------------------
    header_hits.push((lines.len(), SidebarHit::Changes));
    lines.push(section("CHANGES"));
    if app.session.changes.is_empty() {
        lines.push(empty("No file changes yet."));
    } else {
        let mut used_lines = 0usize;
        let mut shown = 0usize;
        for change in &app.session.changes {
            let remaining = changes_alloc.saturating_sub(used_lines);
            if remaining == 0 || shown >= 4 {
                break;
            }
            lines.push(Line::from(truncate_spans(
                vec![
                    Span::raw("  "),
                    Span::styled(sanitize_text(&change.path), base),
                ],
                width,
            )));
            used_lines += 1;
            if remaining >= 2 {
                lines.push(Line::from(truncate_spans(
                    vec![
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
                    ],
                    width,
                )));
                used_lines += 1;
            }
            shown += 1;
        }
        let more = app.session.changes.len().saturating_sub(shown);
        if more > 0 && used_lines < changes_alloc {
            lines.push(empty(&format!("… {more} more file(s)")));
        }
    }
    lines.push(Line::from(""));
    lines.push(divider(width));

    // ---- CONTEXT ----------------------------------------------------------
    header_hits.push((lines.len(), SidebarHit::Context));
    lines.push(section("CONTEXT"));
    let color = context_color(app.context_budget_percent(), theme);
    let bar = context_bar_permille(app.context_permille(), 8, theme.minimal);
    lines.push(Line::from(truncate_spans(
        vec![
            Span::raw("  "),
            Span::styled(bar, Style::default().fg(color).add_modifier(Modifier::BOLD)),
            Span::styled(
                format!(" {:>6}", app.context_percent_label()),
                Style::default().fg(color).add_modifier(Modifier::BOLD),
            ),
        ],
        width,
    )));
    lines.push(Line::from(truncate_spans(
        vec![Span::styled(
            format!(
                "  {}/{} tokens",
                format_context_amount(app.context_estimate),
                format_context_amount(app.context_window())
            ),
            Style::default().fg(theme.fg),
        )],
        width,
    )));
    let actual_line = if app.session.last_prompt_tokens > 0 {
        format!(
            "  last reply {} actual",
            format_context_amount(app.session.last_prompt_tokens as usize)
        )
    } else {
        "  awaiting first reply".to_owned()
    };
    lines.push(Line::from(truncate_spans(
        vec![Span::styled(actual_line, Style::default().fg(theme.dim))],
        width,
    )));

    // ---- USAGE ------------------------------------------------------------
    header_hits.push((lines.len(), SidebarHit::Usage));
    lines.push(section("USAGE"));
    let usage = &app.session.usage;
    let row = |label: &'static str, value: String, color: Color| -> Line<'static> {
        Line::from(truncate_spans(
            vec![
                Span::styled(format!("  {label:<8} "), Style::default().fg(theme.muted)),
                Span::styled(value, Style::default().fg(color)),
            ],
            width,
        ))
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

    for (line_index, hit) in header_hits {
        if line_index < height {
            app.hit_regions.sidebar_hits.push((
                Rect::new(
                    inner.x,
                    inner.y + line_index as u16,
                    inner.width.saturating_sub(1),
                    1,
                ),
                hit,
            ));
        }
    }
    let lines: Vec<Line<'static>> = lines.into_iter().take(height).collect();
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

fn build_transcript_lines(
    app: &App,
    width: usize,
    theme: &Theme,
) -> (Vec<Line<'static>>, Vec<(usize, TranscriptHit)>) {
    let width = width.max(10);
    if app.blocks.is_empty() {
        return (welcome_lines(app, width, theme), Vec::new());
    }
    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut hits: Vec<(usize, TranscriptHit)> = Vec::new();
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
                    let collapsed = app.collapsed_reasoning.contains(&assistant.key);
                    let line_count = assistant.reasoning.lines().count().max(1);
                    let label_text = if collapsed {
                        format!("   ▸ thinking · {line_count} line(s) · click to expand")
                    } else {
                        "   ▾ thinking · click to collapse".to_owned()
                    };
                    hits.push((
                        lines.len(),
                        TranscriptHit::ToggleReasoning(assistant.key.clone()),
                    ));
                    lines.push(Line::from(Span::styled(
                        label_text,
                        Style::default()
                            .fg(theme.dim)
                            .add_modifier(Modifier::ITALIC),
                    )));
                    if !collapsed {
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
                    let has_detail = call
                        .detail
                        .as_ref()
                        .is_some_and(|detail| !detail.trim().is_empty());
                    let default_open = matches!(
                        call.status,
                        ToolStatus::Error | ToolStatus::Denied | ToolStatus::Cancelled
                    );
                    let key = format!("{}:{}", app.session.id, call.id);
                    let expanded = has_detail
                        && app
                            .tool_detail_overrides
                            .get(&key)
                            .copied()
                            .unwrap_or(default_open);
                    if has_detail {
                        hits.push((lines.len(), TranscriptHit::ToggleTool { key, default_open }));
                    }
                    lines.extend(tool_call_lines(
                        call,
                        width,
                        theme,
                        app.spinner_tick,
                        expanded,
                    ));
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
    (lines, hits)
}

fn push_blank_line(lines: &mut Vec<Line<'static>>) {
    if !lines.is_empty() && !lines.last().is_some_and(|line| line.spans.is_empty()) {
        lines.push(Line::from(""));
    }
}

fn welcome_lines(app: &App, width: usize, theme: &Theme) -> Vec<Line<'static>> {
    let provider = provider_label(app.config.provider, app.config.opencode_plan);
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
    let key_line = short_inline(&key_line, 180);
    let model_name = crate::models::display_name(
        app.config.provider,
        app.config.opencode_plan,
        &app.config.model,
    );
    let model_text = if model_name != app.config.model {
        format!("`{}` ({model_name})", app.config.model)
    } else {
        format!("`{}`", app.config.model)
    };
    let mode_hint = match app.config.mode {
        Mode::Build => "**BUILD** — tools auto-approved, sandboxed · press `Tab` for **PLAN**",
        Mode::Plan => "**PLAN** — read-only planning · press `Tab` for **BUILD**",
        Mode::Ask => "**ASK** — approval before edits and commands · press `Tab` for **PLAN**",
    };
    let markdown = format!(
        "# ◆ aster\n\n\
A calm, secure coding agent for your terminal.\n\n\
- **Provider** {provider} · **Model** {model_text}\n\
- **Workspace** `{}`\n\
- **Mode** {mode_hint}\n\
- **Theme** {} · **Context window** {}\n\n\
> {key_line}\n\n\
## Try asking\n\
- Explain this codebase and point me to the entry points\n\
- Find and fix the failing tests, then verify the fix\n\
- Add a small feature, update the docs, and verify everything\n\n\
## Quick keys\n\
- Type `/` for command guidance and completion · `Tab` toggles **BUILD** ↔ **PLAN**\n\
- `/context` monitors tokens · `/theme` changes colours · `/fork` branches this session\n\
- `Ctrl+J` newline · `PgUp`/`PgDn` scroll · `/help` shows everything else",
        truncate_chars(&app.workspace_label, 52),
        app.theme.display_name,
        format_context_amount(app.context_window()),
    );
    render_markdown(&markdown, width, theme)
}

fn tool_call_lines(
    call: &ToolCallView,
    width: usize,
    theme: &Theme,
    tick: usize,
    expanded: bool,
) -> Vec<Line<'static>> {
    let (icon, color) = match call.status {
        ToolStatus::Pending => ("◌", theme.muted),
        ToolStatus::Running => (spinner_frame_for(tick), theme.accent2),
        ToolStatus::Ok => ("✓", theme.success),
        ToolStatus::Error => ("✗", theme.error),
        ToolStatus::Denied => ("⊘", theme.warn),
        ToolStatus::Cancelled => ("■", theme.muted),
    };
    let has_detail = call
        .detail
        .as_ref()
        .is_some_and(|detail| !detail.trim().is_empty());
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
    if has_detail {
        spans.push(Span::styled(
            format!("  {}", if expanded { "▾" } else { "▸" }),
            Style::default().fg(theme.dim),
        ));
    }
    let mut lines = vec![Line::from(truncate_spans(spans, width))];

    // Show a sanitised excerpt when expanded, or by default for failed/denied
    // calls so problems are immediately visible.
    if expanded && has_detail {
        if let Some(detail) = &call.detail {
            let clean = sanitize_text(detail);
            let color = match call.status {
                ToolStatus::Error => theme.error,
                ToolStatus::Denied => theme.warn,
                _ => theme.muted,
            };
            let mut shown = 0usize;
            let max_lines = 14usize;
            let style = Style::default().fg(if theme.minimal { theme.fg } else { color });
            for raw in clean.lines() {
                if raw.trim().is_empty() {
                    continue;
                }
                if shown >= max_lines {
                    lines.push(Line::from(Span::styled(
                        "     … click to collapse",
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
    let mode = app.config.mode;
    let border_color = if dimmed {
        theme.border
    } else {
        mode_color(mode, theme)
    };
    let mode_style = if dimmed {
        Style::default().fg(theme.muted)
    } else {
        Style::default()
            .fg(mode_color(mode, theme))
            .add_modifier(Modifier::BOLD)
    };
    let mode_desc = match mode {
        Mode::Build => "auto tools · sandboxed",
        Mode::Plan => "read-only planning",
        Mode::Ask => "ask before changes",
    };
    let title_label = format!(" {} ", mode.label());
    let mut title_spans: Vec<Span<'static>> = vec![Span::styled(title_label, mode_style)];
    if let Some(badge) = app.config.profile.badge() {
        let badge_color = match app.config.profile {
            crate::config::TokenProfile::Economy => theme.warn,
            crate::config::TokenProfile::Quality => theme.accent2,
            crate::config::TokenProfile::Normal => theme.muted,
        };
        title_spans.push(Span::styled(
            format!("· {badge} "),
            Style::default()
                .fg(if dimmed { theme.muted } else { badge_color })
                .add_modifier(Modifier::BOLD),
        ));
    }
    title_spans.push(Span::styled(
        format!("· think {} ", app.config.think_display_label()),
        Style::default().fg(if dimmed { theme.dim } else { theme.muted }),
    ));
    title_spans.push(Span::styled(
        format!("· {mode_desc} "),
        Style::default().fg(theme.muted),
    ));
    let title_width: usize = title_spans
        .iter()
        .map(|span| UnicodeWidthStr::width(span.content.as_ref()))
        .sum();
    if !dimmed && area.width > 2 {
        let visible_width = title_width.min(area.width.saturating_sub(2) as usize);
        if visible_width > 0 {
            app.hit_regions.input_title =
                Some(Rect::new(area.x + 1, area.y, visible_width as u16, 1));
        }
    }
    let title = Line::from(title_spans);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(border_color))
        .title(title)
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
        let placeholder = match mode {
            Mode::Plan => "Plan mode — inspect, explain, or design…   type / for commands",
            Mode::Build | Mode::Ask => "Ask Aster to build, fix, or explain…   type / for commands",
        };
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

/// Floating slash-command guidance above the input box.
fn render_slash_popup(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    popup: &SlashPopup,
    input_top: u16,
) -> (Rect, Vec<(Rect, usize)>) {
    let max_popup_height = input_top.saturating_sub(area.y + 2) as usize;
    let max_rows = max_popup_height.saturating_sub(2).min(8);
    if max_rows == 0 || popup.matches.is_empty() {
        return (Rect::new(area.x, area.y, 0, 0), Vec::new());
    }
    let visible_rows = popup.matches.len().min(max_rows).max(1);
    let height = (visible_rows + 2) as u16;
    let width = area.width.saturating_sub(2).max(24);
    let rect = Rect::new(area.x + 1, input_top.saturating_sub(height), width, height);
    frame.render_widget(Clear, rect);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.border_focus))
        .title(Line::from(vec![
            Span::styled(
                " Commands ",
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("{} commands · type to filter ", popup.matches.len()),
                Style::default().fg(theme.muted),
            ),
        ]))
        .style(Style::default().bg(theme.panel).fg(theme.fg));
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    if inner.width < 12 || inner.height == 0 {
        return (rect, Vec::new());
    }
    let text_width = inner.width as usize;
    let rows = inner.height as usize;
    let selected = popup.selected.min(popup.matches.len() - 1);
    let start = if selected >= rows {
        selected + 1 - rows
    } else {
        0
    };
    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut row_hits: Vec<(Rect, usize)> = Vec::new();
    for position in start..popup.matches.len().min(start + rows) {
        row_hits.push((
            Rect::new(inner.x, inner.y + (position - start) as u16, inner.width, 1),
            position,
        ));
        let spec = popup.matches[position];
        let is_selected = position == selected;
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
        let marker_style = if theme.minimal {
            row_style
        } else if is_selected {
            row_style.fg(theme.accent).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.dim)
        };
        let name_style = if theme.minimal {
            row_style.add_modifier(Modifier::BOLD)
        } else if is_selected {
            row_style.add_modifier(Modifier::BOLD)
        } else {
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD)
        };
        let args_style = if theme.minimal {
            row_style
        } else if is_selected {
            row_style.add_modifier(Modifier::ITALIC)
        } else {
            Style::default().fg(theme.muted)
        };
        let desc_style = if theme.minimal {
            row_style
        } else if is_selected {
            row_style
        } else {
            Style::default().fg(theme.muted)
        };
        let mut spans = vec![
            Span::styled(if is_selected { " › " } else { "   " }, marker_style),
            Span::styled(format!("/{}", spec.name), name_style),
        ];
        if !spec.args.is_empty() {
            spans.push(Span::styled(format!(" {}", spec.args), args_style));
        }
        spans.push(Span::styled(
            "  ",
            if is_selected {
                row_style
            } else {
                Style::default()
            },
        ));
        spans.push(Span::styled(spec.description.to_owned(), desc_style));
        let mut line_spans = truncate_spans(spans, text_width);
        let used = spans_width(&line_spans);
        if used < text_width {
            line_spans.push(Span::styled(" ".repeat(text_width - used), row_style));
        }
        lines.push(Line::from(line_spans));
    }
    frame.render_widget(Paragraph::new(lines), inner);
    (rect, row_hits)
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
                "Waiting for your approval — review and click a button below",
                Style::default().fg(theme.fg),
            ),
            Span::styled("  ·  Ctrl+C cancels the whole turn", base),
        ]
    } else if let Some(overlay) = &app.overlay {
        let hint = match overlay {
            Overlay::Help | Overlay::Info { .. } => " ↑↓ scroll · PgUp/PgDn page · Esc / q close",
            Overlay::Models { .. } => {
                " ↑↓ move · Enter / click select · type to filter · Esc clear / close"
            }
            Overlay::Sessions { .. } => " ↑↓ move · Enter / click resume · Esc close",
            Overlay::Themes { .. } => {
                " ↑↓ live preview · Enter apply · click previews, click again applies · Esc cancel"
            }
            Overlay::KeyInput { .. } => " Enter save · Esc cancel",
        };
        vec![Span::styled(hint, base)]
    } else if app.slash_popup().is_some() {
        vec![Span::styled(
            " ↑↓ select · Tab complete · Enter / click run · Esc dismiss · type to filter",
            base.fg(theme.fg),
        )]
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
                    "  ·  ↑ scrolled · ↓ Jump to latest / Ctrl+End",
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
                "   ↑ scrolled · ↓ Jump to latest / Ctrl+End",
                base.fg(theme.warn),
            ));
        }
        spans
    } else {
        let mut spans = vec![Span::styled(
            " Enter send · Tab Build/Plan · / commands · Ctrl+T new tab · PgUp/PgDn scroll · /help",
            base,
        )];
        if !app.follow_bottom {
            spans = vec![Span::styled(
                " ↑ scrolled · click ↓ Jump to latest or press PgDn / Ctrl+End",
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

    // Clickable action buttons; the keyboard shortcuts still work too.
    let mut button_spans: Vec<Span<'static>> = Vec::new();
    let mut button_x = 0usize;
    for (label, decision, color) in [
        (
            " y  Allow once ",
            ApprovalDecision::AllowOnce,
            theme.success,
        ),
        (
            " a  Allow for turn ",
            ApprovalDecision::AllowSession,
            theme.accent,
        ),
        (" n  Deny ", ApprovalDecision::Deny, theme.error),
    ] {
        let button_width = UnicodeWidthStr::width(label);
        let gap = usize::from(button_x > 0);
        if button_x + gap + button_width > text_width {
            break;
        }
        if gap == 1 {
            button_spans.push(Span::raw(" "));
            button_x += 1;
        }
        button_spans.push(Span::styled(
            label,
            Style::default()
                .fg(color)
                .bg(theme.panel_alt)
                .add_modifier(Modifier::BOLD),
        ));
        app.hit_regions.approval_buttons.push((
            Rect::new(hints.x + button_x as u16, hints.y, button_width as u16, 1),
            decision,
        ));
        button_x += button_width;
    }
    frame.render_widget(
        Paragraph::new(Line::from(truncate_spans(button_spans, text_width))),
        Rect { height: 1, ..hints },
    );
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            format!(
                "↑↓ scroll details ({}/{}) · click a button or press y / a / n · Ctrl+C cancels",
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
    let truecolor = theme.truecolor;
    let mut overlay_rect: Option<Rect> = None;
    let mut overlay_rows: Vec<(Rect, usize)> = Vec::new();
    match app.overlay.as_mut() {
        Some(Overlay::Help) => {
            let mut scroll = 0usize;
            overlay_rect = Some(render_info_modal(
                frame,
                area,
                theme,
                " Help ",
                crate::app::help_markdown(),
                &mut scroll,
            ));
        }
        Some(Overlay::Info {
            title,
            body,
            scroll,
        }) => {
            let title = format!(" {title} ");
            overlay_rect = Some(render_info_modal(frame, area, theme, &title, body, scroll));
        }
        Some(Overlay::Models {
            choices,
            selected,
            filter,
        }) => {
            let (rect, rows) =
                render_model_picker(frame, area, theme, choices, selected, filter, &active);
            overlay_rect = Some(rect);
            overlay_rows = rows;
        }
        Some(Overlay::Sessions { sessions, selected }) => {
            let (rect, rows) = render_session_picker(frame, area, theme, sessions, selected);
            overlay_rect = Some(rect);
            overlay_rows = rows;
        }
        Some(Overlay::Themes { selected, .. }) => {
            let (rect, rows) = render_theme_picker(frame, area, theme, *selected, truecolor);
            overlay_rect = Some(rect);
            overlay_rows = rows;
        }
        Some(Overlay::KeyInput {
            provider,
            value,
            error,
        }) => {
            overlay_rect = Some(render_key_input(
                frame,
                area,
                theme,
                *provider,
                active.1,
                value,
                error.as_deref(),
                &auth_path,
            ));
        }
        None => {}
    }
    app.hit_regions.overlay_rect = overlay_rect;
    app.hit_regions.overlay_rows = overlay_rows;
}

fn render_info_modal(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    title: &str,
    body: &str,
    scroll: &mut usize,
) -> Rect {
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
        return rect;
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
    rect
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
) -> (Rect, Vec<(Rect, usize)>) {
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
        return (rect, Vec::new());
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
    let mut row_hits: Vec<(Rect, usize)> = Vec::new();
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
            let row_offset = (position - start) as u16 * 2;
            let row_height = 2u16.min(list_rect.height.saturating_sub(row_offset));
            if row_height > 0 {
                row_hits.push((
                    Rect::new(
                        list_rect.x,
                        list_rect.y + row_offset,
                        list_rect.width,
                        row_height,
                    ),
                    index,
                ));
            }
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
    (rect, row_hits)
}

fn render_session_picker(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    sessions: &[crate::session::SessionSummary],
    selected: &mut usize,
) -> (Rect, Vec<(Rect, usize)>) {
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
        return (rect, Vec::new());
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
    let mut row_hits: Vec<(Rect, usize)> = Vec::new();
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
            let row_offset = (position - start) as u16 * 2;
            let row_height = 2u16.min(list_rect.height.saturating_sub(row_offset));
            if row_height > 0 {
                row_hits.push((
                    Rect::new(
                        list_rect.x,
                        list_rect.y + row_offset,
                        list_rect.width,
                        row_height,
                    ),
                    position,
                ));
            }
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
    (rect, row_hits)
}

fn render_theme_picker(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    selected: usize,
    truecolor: bool,
) -> (Rect, Vec<(Rect, usize)>) {
    let width = area
        .width
        .saturating_sub(8)
        .clamp(54, 86)
        .min(area.width.saturating_sub(2));
    let wanted = (crate::theme::THEMES.len() as u16 + 6).clamp(15, 24);
    let height = wanted
        .min(area.height.saturating_sub(4).max(10))
        .min(area.height.saturating_sub(2));
    let rect = centered_rect(area, width, height);
    frame.render_widget(Clear, rect);
    let block = modal_block(
        vec![Span::styled(
            " Theme ",
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        )],
        theme,
        theme.border_focus,
    );
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    if inner.width < 16 || inner.height < 4 {
        return (rect, Vec::new());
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

    let rows = list_rect.height as usize;
    let selected = selected.min(crate::theme::THEMES.len() - 1);
    let start = if selected >= rows {
        selected + 1 - rows
    } else {
        0
    };
    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut row_hits: Vec<(Rect, usize)> = Vec::new();
    for (position, spec) in crate::theme::THEMES
        .iter()
        .enumerate()
        .skip(start)
        .take(rows)
    {
        row_hits.push((
            Rect::new(
                list_rect.x,
                list_rect.y + (position - start) as u16,
                list_rect.width,
                1,
            ),
            position,
        ));
        let is_selected = position == selected;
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
        let marker_style = if theme.minimal {
            row_style
        } else if is_selected {
            row_style.fg(theme.accent).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.dim)
        };
        let name_style = if theme.minimal {
            row_style.add_modifier(Modifier::BOLD)
        } else if is_selected {
            row_style.add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.fg).add_modifier(Modifier::BOLD)
        };
        let desc_style = if theme.minimal {
            row_style
        } else if is_selected {
            row_style
        } else {
            Style::default().fg(theme.muted)
        };
        let mut spans = vec![Span::styled(
            if is_selected { " › " } else { "   " },
            marker_style,
        )];
        if !theme.minimal {
            for color in spec.swatches(truecolor) {
                spans.push(Span::styled(
                    "●",
                    Style::default().fg(color).bg(if is_selected {
                        theme.selection_bg
                    } else {
                        theme.bg
                    }),
                ));
            }
        }
        spans.push(Span::raw(" "));
        spans.push(Span::styled(format!("{:<17}", spec.name), name_style));
        spans.push(Span::styled(spec.description.to_owned(), desc_style));
        let mut line_spans = truncate_spans(spans, text_width);
        let used = spans_width(&line_spans);
        if used < text_width {
            line_spans.push(Span::styled(" ".repeat(text_width - used), row_style));
        }
        lines.push(Line::from(line_spans));
    }
    frame.render_widget(Paragraph::new(lines), list_rect);
    let selected_id = crate::theme::THEMES[selected].id;
    let hint = format!(
        "{} · {} theme(s) · ↑↓ live preview · Enter apply · click twice to apply · Esc cancel",
        selected_id,
        crate::theme::THEMES.len()
    );
    frame.render_widget(
        Paragraph::new(Line::from(truncate_spans(
            vec![Span::styled(hint, Style::default().fg(theme.dim))],
            text_width,
        ))),
        hint_rect,
    );
    (rect, row_hits)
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
) -> Rect {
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
        return rect;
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
    rect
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
            key: "test:1".to_owned(),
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
            assert_ne!(output, "");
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
                key: "test:2".to_owned(),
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
    fn renders_slash_popup_theme_picker_build_badge_and_context_monitor() {
        let (_dir, mut app) = test_app();
        app.input.set_text("/co");
        let output = draw(&mut app, 110, 30);
        assert!(output.contains("Commands"), "{output}");
        assert!(output.contains("/context"));
        assert!(output.contains("/compact"));
        assert!(output.contains("/connect"));
        assert!(output.contains("Tab complete"));
        // Top bar shows open session tabs; the header below shows BUILD by default.
        let top: Vec<&str> = output.lines().take(3).collect();
        assert!(top[0].contains("New session"), "tab bar: {:?}", top[0]);
        assert!(top[0].contains("+ New"), "tab bar: {:?}", top[0]);
        assert!(top[1].contains("BUILD"), "header: {:?}", top[1]);
        assert!(output.contains("auto tools"));

        app.input.set_text("/theme");
        app.start_turn();
        let output = draw(&mut app, 110, 30);
        assert!(output.contains("Theme"));
        assert!(output.contains("One Atom Dark"));
        assert!(output.contains("One Light"));
        assert!(output.contains("Dracula"));
        assert!(output.contains("live preview"));
        app.overlay = None;

        app.session.add_user("hello");
        app.session.record_response_context(250_000, 0);
        app.update_context_estimate();
        app.blocks = crate::app::blocks_from_session(&app.session);
        app.input.set_text("/context");
        app.start_turn();
        let output = draw(&mut app, 110, 32);
        assert!(output.contains("Context monitor"));
        assert!(output.contains("Provider-reported last reply"));
        assert!(output.contains("Local breakdown"));
        assert!(output.contains("25%"));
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
        app.scroll_up(2);
        assert!(!app.follow_bottom);
        let output = draw(&mut app, 110, 26);
        assert!(output.contains("scrolled"));
        assert!(output.contains("Jump to latest"));
        assert!(app.hit_regions.jump_bottom.is_some());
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
        assert!(output.contains("Allow once"));
        assert!(output.contains("Allow for turn"));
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

    fn click(app: &mut App, column: u16, row: u16) {
        app.handle_mouse(crossterm::event::MouseEvent {
            kind: crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left),
            column,
            row,
            modifiers: crossterm::event::KeyModifiers::NONE,
        });
    }

    fn wheel(app: &mut App, up: bool) {
        app.handle_mouse(crossterm::event::MouseEvent {
            kind: if up {
                crossterm::event::MouseEventKind::ScrollUp
            } else {
                crossterm::event::MouseEventKind::ScrollDown
            },
            column: 20,
            row: 12,
            modifiers: crossterm::event::KeyModifiers::NONE,
        });
    }

    #[test]
    fn mouse_clicks_tabs_close_and_new() {
        let (_dir, mut app) = test_app();
        app.blocks.push(TranscriptBlock::User {
            text: "first message".to_owned(),
        });
        app.session.add_user("first message");
        app.sync_active_to_tabs();
        app.new_tab(Some("Second"));
        app.blocks.push(TranscriptBlock::User {
            text: "second message".to_owned(),
        });
        app.session.add_user("second message");

        let output = draw(&mut app, 120, 34);
        let top = output.lines().next().unwrap_or("");
        assert!(top.contains("first message"), "tab bar: {top:?}");
        assert!(top.contains("Second"), "tab bar: {top:?}");
        assert!(top.contains("+ New"), "tab bar: {top:?}");
        assert_eq!(app.hit_regions.tab_hits.len(), 2);

        let (x, y) = {
            let (rect, _) = app
                .hit_regions
                .tab_hits
                .iter()
                .find(|(_, index)| *index == 0)
                .unwrap();
            (rect.x + 2, rect.y)
        };
        click(&mut app, x, y);
        assert_eq!(app.active_tab, 0);
        let output = draw(&mut app, 120, 34);
        assert!(output.contains("first message"));

        // Close the active tab via its × hitbox.
        let (x, y) = {
            let (rect, _) = app
                .hit_regions
                .tab_close_hits
                .iter()
                .find(|(_, index)| *index == 0)
                .unwrap();
            (rect.x, rect.y)
        };
        click(&mut app, x, y);
        assert_eq!(app.tabs.len(), 1);
        assert_eq!(app.active_tab, 0);
        assert_eq!(
            app.session.messages[0].content.as_deref(),
            Some("second message")
        );

        // The + New button opens another tab.
        let output = draw(&mut app, 120, 34);
        assert!(output.contains("+ New"));
        let rect = app.hit_regions.tab_new.expect("new tab hitbox");
        click(&mut app, rect.x + 1, rect.y);
        assert_eq!(app.tabs.len(), 2);
        assert_eq!(app.active_tab, 1);
    }

    #[test]
    fn tab_bar_handles_overflow_with_navigation() {
        let (_dir, mut app) = test_app();
        for index in 1..=7 {
            app.new_tab(Some(&format!("Long session title number {index}")));
        }
        let output = draw(&mut app, 82, 24);
        let top = output.lines().next().unwrap_or("");
        assert!(top.contains('‹') || top.contains('›'), "tab bar: {top:?}");
        let nav = app
            .hit_regions
            .tab_nav
            .iter()
            .find(|(_, dir)| *dir < 0)
            .or_else(|| app.hit_regions.tab_nav.iter().find(|(_, dir)| *dir > 0))
            .map(|(rect, dir)| (rect.x, rect.y, *dir))
            .expect("overflow nav arrow");
        let before = app.active_tab;
        click(&mut app, nav.0, nav.1);
        assert_ne!(app.active_tab, before);
        let _ = draw(&mut app, 82, 24);
    }

    #[test]
    fn mouse_click_toggles_reasoning_tools_mode_and_sidebar() {
        let (_dir, mut app) = test_app();
        app.blocks.push(TranscriptBlock::User {
            text: "question".to_owned(),
        });
        app.blocks
            .push(TranscriptBlock::Assistant(crate::app::AssistantBlock {
                key: "sess:msg:1".to_owned(),
                content: "final answer".to_owned(),
                reasoning: "secret chain of thought".to_owned(),
                streaming: false,
                tool_calls: vec![ToolCallView {
                    id: "call_1".to_owned(),
                    name: "read_file".to_owned(),
                    summary: "src/lib.rs".to_owned(),
                    status: ToolStatus::Ok,
                    detail: Some("file body line".to_owned()),
                    duration_ms: 12,
                    change: None,
                }],
            }));
        let output = draw(&mut app, 124, 38);
        assert!(output.contains("secret chain of thought"));
        assert!(output.contains("BUILD"));
        assert!(!output.contains("file body line"));

        // Click the thinking label to collapse and expand.
        let key = match &app.blocks[1] {
            TranscriptBlock::Assistant(block) => block.key.clone(),
            _ => unreachable!(),
        };
        let (x, y) = {
            let (rect, _) = app
                .hit_regions
                .transcript_hits
                .iter()
                .find(|(_, hit)| matches!(hit, TranscriptHit::ToggleReasoning(k) if k == &key))
                .expect("reasoning hitbox");
            (rect.x + 4, rect.y)
        };
        click(&mut app, x, y);
        assert!(app.collapsed_reasoning.contains(&key));
        let output = draw(&mut app, 124, 38);
        assert!(!output.contains("secret chain of thought"));
        assert!(output.contains("click to expand"));
        let (x, y) = {
            let (rect, _) = app
                .hit_regions
                .transcript_hits
                .iter()
                .find(|(_, hit)| matches!(hit, TranscriptHit::ToggleReasoning(k) if k == &key))
                .expect("reasoning hitbox");
            (rect.x + 4, rect.y)
        };
        click(&mut app, x, y);
        let output = draw(&mut app, 124, 38);
        assert!(output.contains("secret chain of thought"));

        // Click the tool row to reveal and hide its sanitised detail.
        let tool_key = format!("{}:{}", app.session.id, "call_1");
        let (x, y) = {
            let (rect, _) = app
                .hit_regions
                .transcript_hits
                .iter()
                .find(|(_, hit)| matches!(hit, TranscriptHit::ToggleTool { key, .. } if key == &tool_key))
                .expect("tool hitbox");
            (rect.x + 4, rect.y)
        };
        click(&mut app, x, y);
        assert_eq!(app.tool_detail_overrides.get(&tool_key), Some(&true));
        let output = draw(&mut app, 124, 38);
        assert!(output.contains("file body line"));
        let (x, y) = {
            let (rect, _) = app
                .hit_regions
                .transcript_hits
                .iter()
                .find(|(_, hit)| matches!(hit, TranscriptHit::ToggleTool { key, .. } if key == &tool_key))
                .expect("tool hitbox");
            (rect.x + 4, rect.y)
        };
        click(&mut app, x, y);
        let output = draw(&mut app, 124, 38);
        assert!(!output.contains("file body line"));
        assert_eq!(app.tool_detail_overrides.get(&tool_key), Some(&false));

        // Mode badge and input title are clickable toggles.
        let rect = app.hit_regions.header_mode.expect("mode badge hitbox");
        click(&mut app, rect.x + 1, rect.y);
        assert_eq!(app.config.mode, Mode::Plan);
        let output = draw(&mut app, 124, 38);
        assert!(output.contains("PLAN"));
        let rect = app.hit_regions.input_title.expect("input title hitbox");
        click(&mut app, rect.x + 1, rect.y);
        assert_eq!(app.config.mode, Mode::Build);

        // Sidebar section headers open their corresponding overlay.
        let _ = draw(&mut app, 124, 38);
        let (x, y) = {
            let (rect, _) = app
                .hit_regions
                .sidebar_hits
                .iter()
                .find(|(_, hit)| *hit == SidebarHit::Context)
                .expect("context sidebar hitbox");
            (rect.x + 1, rect.y)
        };
        click(&mut app, x, y);
        match &app.overlay {
            Some(Overlay::Info { title, body, .. }) => {
                assert_eq!(title, "Context monitor");
                assert!(body.contains("1M"));
            }
            _ => panic!("expected context overlay"),
        }
        let output = draw(&mut app, 124, 38);
        assert!(output.contains("Context monitor"));
        // Clicking outside the modal closes it.
        click(&mut app, 0, 0);
        assert!(app.overlay.is_none());
    }

    #[test]
    fn mouse_wheel_scrolls_transcript_overlay_and_approval() {
        let (_dir, mut app) = test_app();
        for index in 0..24 {
            app.blocks.push(TranscriptBlock::User {
                text: format!("message {index} with enough words to wrap around the panel width"),
            });
        }
        let _ = draw(&mut app, 100, 24);
        assert!(app.chat_view_height > 0);
        wheel(&mut app, true);
        assert!(!app.follow_bottom);
        assert!(app.scroll_top < app.chat_total_lines);
        let output = draw(&mut app, 100, 24);
        assert!(output.contains("scrolled"));
        assert!(output.contains("Jump to latest"));
        for _ in 0..500 {
            wheel(&mut app, false);
        }
        assert!(app.follow_bottom);
        assert_eq!(
            app.scroll_top,
            app.chat_total_lines.saturating_sub(app.chat_view_height)
        );

        // Wheel scrolls info overlays.
        let body = (0..60)
            .map(|index| format!("line {index}"))
            .collect::<Vec<_>>()
            .join("\n\n");
        app.overlay = Some(Overlay::Info {
            title: "Long info".to_owned(),
            body,
            scroll: 0,
        });
        let _ = draw(&mut app, 100, 28);
        wheel(&mut app, false);
        match &app.overlay {
            Some(Overlay::Info { scroll, .. }) => assert!(*scroll > 0),
            _ => panic!("expected info overlay"),
        }
        wheel(&mut app, true);
        match &app.overlay {
            Some(Overlay::Info { scroll, .. }) => assert_eq!(*scroll, 0),
            _ => panic!("expected info overlay"),
        }
        app.overlay = None;

        // Wheel scrolls approval details.
        let (tx, _rx) = std::sync::mpsc::sync_channel(1);
        let detail = (0..80)
            .map(|index| format!("+added line {index}"))
            .collect::<Vec<_>>()
            .join("\n");
        app.pending_approval = Some(PendingApproval {
            request: crate::tools::ApprovalRequest {
                tool: crate::tools::ToolKind::EditFile,
                summary: "Edit src/lib.rs".to_owned(),
                detail,
                warning: None,
            },
            responder: tx,
            scroll: 0,
        });
        let _ = draw(&mut app, 100, 28);
        wheel(&mut app, false);
        assert!(app.pending_approval.as_ref().unwrap().scroll > 0);
        wheel(&mut app, true);
        assert_eq!(app.pending_approval.as_ref().unwrap().scroll, 0);
    }

    #[test]
    fn mouse_click_runs_slash_popup_picker_rows_and_approval_buttons() {
        let (_dir, mut app) = test_app();
        // Slash palette: clicking the row runs the highlighted command.
        app.input.set_text("/he");
        let output = draw(&mut app, 110, 30);
        assert!(output.contains("/help"));
        let (rect, index) = *app.hit_regions.popup_rows.first().expect("popup row");
        assert_eq!(index, 0);
        click(&mut app, rect.x + 2, rect.y);
        assert!(matches!(app.overlay, Some(Overlay::Help)));
        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Esc,
            crossterm::event::KeyModifiers::NONE,
        ));
        assert!(app.overlay.is_none());

        // Theme picker: first click previews, clicking the selected row applies.
        app.overlay = Some(Overlay::Themes {
            selected: 0,
            original: "one-atom-dark".to_owned(),
        });
        let _ = draw(&mut app, 110, 30);
        let (rect, _) = *app
            .hit_regions
            .overlay_rows
            .iter()
            .find(|(_, index)| *index == 1)
            .expect("theme row 1");
        click(&mut app, rect.x + 2, rect.y);
        assert_eq!(app.theme.id, crate::theme::THEMES[1].id);
        assert!(matches!(
            app.overlay,
            Some(Overlay::Themes { selected: 1, .. })
        ));
        let _ = draw(&mut app, 110, 30);
        let (rect, _) = *app
            .hit_regions
            .overlay_rows
            .iter()
            .find(|(_, index)| *index == 1)
            .expect("theme row 1 again");
        click(&mut app, rect.x + 2, rect.y);
        assert!(app.overlay.is_none());
        assert_eq!(app.config.theme, crate::theme::THEMES[1].id);

        // Model picker: clicking a row selects it immediately.
        let choices = crate::models::bundled_choices();
        let target = choices
            .iter()
            .position(|choice| choice.id != app.config.model)
            .expect("another model choice");
        app.overlay = Some(Overlay::Models {
            choices: choices.clone(),
            selected: 0,
            filter: String::new(),
        });
        let _ = draw(&mut app, 110, 30);
        if let Some((rect, _)) = app
            .hit_regions
            .overlay_rows
            .iter()
            .find(|(_, index)| *index == target)
        {
            // Rows beyond the modal viewport are scrolled into view with ↓,
            // so only click when the row is visible.
            let (x, y) = (rect.x + 2, rect.y);
            click(&mut app, x, y);
            assert!(app.overlay.is_none());
            assert_eq!(app.config.model, choices[target].id);
        } else {
            app.overlay = None;
        }

        // Clicking outside a modal picker closes it (and reverts theme preview).
        app.overlay = Some(Overlay::Themes {
            selected: 2,
            original: "one-atom-dark".to_owned(),
        });
        app.theme = Theme::for_config(app.config.truecolor, crate::theme::THEMES[2].id);
        let _ = draw(&mut app, 110, 30);
        click(&mut app, 0, 0);
        assert!(app.overlay.is_none());
        assert_eq!(app.theme.id, "one-atom-dark");

        // Approval buttons are clickable and resolve the pending decision.
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        app.pending_approval = Some(PendingApproval {
            request: crate::tools::ApprovalRequest {
                tool: crate::tools::ToolKind::EditFile,
                summary: "Edit src/lib.rs".to_owned(),
                detail: "Path: src/lib.rs".to_owned(),
                warning: None,
            },
            responder: tx,
            scroll: 0,
        });
        let _ = draw(&mut app, 110, 30);
        let (rect, _) = *app
            .hit_regions
            .approval_buttons
            .iter()
            .find(|(_, decision)| *decision == ApprovalDecision::AllowOnce)
            .expect("allow once button");
        click(&mut app, rect.x + 1, rect.y);
        assert!(app.pending_approval.is_none());
        assert_eq!(
            rx.try_recv().expect("approval decision"),
            ApprovalDecision::AllowOnce
        );
    }

    #[test]
    fn renders_token_profile_badges_only_when_non_normal_and_always_shows_think() {
        let (_dir, mut app) = test_app();
        let output = draw(&mut app, 120, 30);
        assert!(output.contains("think auto"), "{output}");
        assert!(!output.contains("SAVE TOKENS"), "{output}");
        assert!(!output.contains("HIGH QUALITY"), "{output}");

        app.config.profile = crate::config::TokenProfile::Economy;
        let output = draw(&mut app, 120, 30);
        assert!(output.contains("SAVE TOKENS"), "{output}");
        assert!(output.contains("think low"), "{output}");
        assert!(!output.contains("HIGH QUALITY"), "{output}");

        app.config.profile = crate::config::TokenProfile::Quality;
        let output = draw(&mut app, 120, 30);
        assert!(output.contains("HIGH QUALITY"), "{output}");
        assert!(output.contains("think max"), "{output}");
        assert!(!output.contains("SAVE TOKENS"), "{output}");

        app.config.profile = crate::config::TokenProfile::Normal;
        app.config.set_think("high").unwrap();
        let output = draw(&mut app, 120, 30);
        assert!(output.contains("think high"), "{output}");
        assert!(!output.contains("SAVE TOKENS"), "{output}");

        app.config.set_think("auto").unwrap();
        app.config.opencode_plan = crate::provider::OpenCodePlan::Payg;
        app.config.model = "big-pickle".to_owned();
        let output = draw(&mut app, 120, 30);
        assert!(output.contains("think on"), "{output}");
    }

    #[test]
    fn model_picker_lists_free_models_with_thinking_strengths_and_click_selects() {
        let (_dir, mut app) = test_app();
        app.overlay = Some(Overlay::Models {
            choices: crate::models::bundled_choices(),
            selected: 0,
            filter: "free".to_owned(),
        });
        let output = draw(&mut app, 120, 36);
        assert!(output.contains("OpenCode Free"), "{output}");
        assert!(output.contains("Big Pickle"), "{output}");
        assert!(output.contains("DeepSeek V4.1 Flash Free"), "{output}");
        assert!(output.contains("think auto/off/low/high/max"), "{output}");
        assert!(output.contains("think auto (fixed on)"), "{output}");
        assert!(output.contains("Hy4 flash Free"), "{output}");

        // Clicking the free DeepSeek row applies it and switches to payg.
        app.overlay = Some(Overlay::Models {
            choices: crate::models::bundled_choices(),
            selected: 0,
            filter: "deepseek-v4.1-flash-free".to_owned(),
        });
        let output = draw(&mut app, 120, 36);
        assert!(output.contains("DeepSeek V4.1 Flash Free"), "{output}");
        let (rect, index) = *app
            .hit_regions
            .overlay_rows
            .first()
            .expect("free model row");
        let choice = crate::models::bundled_choices()[index].clone();
        assert_eq!(choice.id, "deepseek-v4.1-flash-free");
        click(&mut app, rect.x + 2, rect.y);
        assert!(app.overlay.is_none());
        assert_eq!(app.config.model, "deepseek-v4.1-flash-free");
        assert_eq!(
            app.config.opencode_plan,
            crate::provider::OpenCodePlan::Payg
        );
        let output = draw(&mut app, 120, 30);
        assert!(output.contains("think auto"), "{output}");
        assert!(output.contains("2.1k/200k"), "{output}");
    }

    #[test]
    fn streaming_does_not_scroll_a_scrolled_up_view_and_jump_button_follows_latest() {
        let (_dir, mut app) = test_app();
        for index in 0..20 {
            app.blocks.push(TranscriptBlock::User {
                text: format!("history message number {index}"),
            });
        }
        let output = draw(&mut app, 100, 24);
        assert!(app.follow_bottom);
        assert!(output.contains("history message number 19"));
        assert!(app.hit_regions.jump_bottom.is_none());
        assert!(!output.contains("Jump to latest"));

        // Scroll up with the wheel: the button appears and the top line is anchored.
        wheel(&mut app, true);
        assert!(!app.follow_bottom);
        let output = draw(&mut app, 100, 24);
        assert!(output.contains("Jump to latest"));
        let button = app.hit_regions.jump_bottom.expect("jump button hitbox");
        let anchor = app.scroll_top;
        assert!(anchor < app.chat_total_lines.saturating_sub(app.chat_view_height));

        // Agent streams new content below the viewport: the viewport must not move.
        app.blocks
            .push(TranscriptBlock::Assistant(crate::app::AssistantBlock {
                key: "stream:1".to_owned(),
                content: (0..40)
                    .map(|index| format!("STREAMED NEW LINE {index}"))
                    .collect::<Vec<_>>()
                    .join("\n\n"),
                streaming: true,
                ..crate::app::AssistantBlock::default()
            }));
        let output = draw(&mut app, 100, 24);
        assert_eq!(app.scroll_top, anchor, "viewport top must stay anchored");
        assert!(!app.follow_bottom);
        assert!(!output.contains("STREAMED NEW LINE 0"));
        assert!(!output.contains("STREAMED NEW LINE 39"));
        assert!(output.contains("Jump to latest"));

        // Clicking the floating button jumps to the live output and resumes following.
        click(&mut app, button.x + 2, button.y);
        assert!(app.follow_bottom);
        let output = draw(&mut app, 100, 24);
        assert!(output.contains("STREAMED NEW LINE 39"));
        assert!(!output.contains("Jump to latest"));
        assert!(app.hit_regions.jump_bottom.is_none());

        // Further streaming keeps the viewport at the bottom while following.
        if let Some(TranscriptBlock::Assistant(block)) = app.blocks.last_mut() {
            block.content.push_str("\n\nSTREAMED FINAL TAIL");
        }
        let output = draw(&mut app, 100, 24);
        assert!(output.contains("STREAMED FINAL TAIL"));

        // Scroll up again and stream more: still pinned to the old content until
        // the user scrolls all the way down.
        wheel(&mut app, true);
        let output = draw(&mut app, 100, 24);
        assert!(output.contains("Jump to latest"));
        let anchor = app.scroll_top;
        let button = app.hit_regions.jump_bottom.expect("jump button hitbox");
        if let Some(TranscriptBlock::Assistant(block)) = app.blocks.last_mut() {
            block.content.push_str("\n\nSTREAMED AFTER SCROLL UP");
        }
        let output = draw(&mut app, 100, 24);
        assert_eq!(app.scroll_top, anchor);
        assert!(!output.contains("STREAMED AFTER SCROLL UP"));
        // Scrolling down part way does not jump to the live tail yet.
        wheel(&mut app, false);
        let _ = draw(&mut app, 100, 24);
        assert!(!app.follow_bottom);
        // Scrolling down to the bottom resumes follow and shows the latest line.
        for _ in 0..200 {
            wheel(&mut app, false);
        }
        assert!(app.follow_bottom);
        let output = draw(&mut app, 100, 24);
        assert!(output.contains("STREAMED AFTER SCROLL UP"));
        assert!(app.hit_regions.jump_bottom.is_none());
        assert!(!output.contains("Jump to latest"));
        let _ = button;
    }
}
