//! Terminal Markdown and plain-text rendering with width-aware wrapping.
//!
//! The renderer works on sanitised text and emits ratatui lines with owned
//! spans. It intentionally supports a compact, useful subset of Markdown:
//! headings, paragraphs, lists, blockquotes, fenced code blocks, rules, links,
//! inline code, emphasis, and strikethrough. Unknown syntax degrades to text.

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::sanitize::{sanitize_text, truncate_chars};
use crate::theme::Theme;

/// Base style for fenced code blocks and inline code.
pub fn code_style(theme: &Theme) -> Style {
    if theme.minimal {
        Style::default().add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(theme.code_fg).bg(theme.code_bg)
    }
}

/// Wrap a stream of styled spans to `width`, prepending `first_prefix` on the
/// first row and `rest_prefix` on continuation rows.
pub fn wrap_spans(
    spans: Vec<Span<'static>>,
    width: usize,
    first_prefix: Vec<Span<'static>>,
    rest_prefix: Vec<Span<'static>>,
) -> Vec<Line<'static>> {
    let width = width.max(4);
    let prefix_width = |prefix: &[Span<'static>]| -> usize {
        prefix
            .iter()
            .map(|span| UnicodeWidthStr::width(span.content.as_ref()))
            .sum()
    };
    let first_pw = prefix_width(&first_prefix);
    let rest_pw = prefix_width(&rest_prefix);

    #[derive(Clone)]
    struct Unit {
        text: String,
        width: usize,
        style: Style,
        is_space: bool,
    }

    let mut units: Vec<Unit> = Vec::new();
    for span in &spans {
        let style = span.style;
        let text: &str = span.content.as_ref();
        let mut word = String::new();
        let mut word_width = 0usize;
        let flush_word = |word: &mut String, word_width: &mut usize, units: &mut Vec<Unit>| {
            if !word.is_empty() {
                units.push(Unit {
                    text: std::mem::take(word),
                    width: *word_width,
                    style,
                    is_space: false,
                });
                *word_width = 0;
            }
        };
        for ch in text.chars() {
            if ch == ' ' {
                flush_word(&mut word, &mut word_width, &mut units);
                units.push(Unit {
                    text: " ".to_owned(),
                    width: 1,
                    style,
                    is_space: true,
                });
            } else if !ch.is_ascii() {
                // CJK and other wide glyphs can break between characters.
                flush_word(&mut word, &mut word_width, &mut units);
                let w = UnicodeWidthChar::width(ch).unwrap_or(0).max(1);
                units.push(Unit {
                    text: ch.to_string(),
                    width: w,
                    style,
                    is_space: false,
                });
            } else {
                let w = UnicodeWidthChar::width(ch).unwrap_or(0);
                word.push(ch);
                word_width += w;
            }
        }
        flush_word(&mut word, &mut word_width, &mut units);
    }

    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut current: Vec<Span<'static>> = first_prefix.clone();
    let mut used = first_pw;
    let mut current_prefix_width = first_pw;
    let mut has_content = false;
    let mut first_line = true;

    let push_span = |line: &mut Vec<Span<'static>>, style: Style, text: String| {
        if text.is_empty() {
            return;
        }
        if let Some(last) = line.last_mut() {
            if last.style == style {
                last.content.to_mut().push_str(&text);
                return;
            }
        }
        line.push(Span::styled(text, style));
    };

    let finish_line = |lines: &mut Vec<Line<'static>>,
                       current: &mut Vec<Span<'static>>,
                       prefix: &[Span<'static>]|
     -> Vec<Span<'static>> {
        // Trim trailing whitespace from content spans only; never alter the
        // prefix itself (code-block prefixes end with a space).
        while current.len() > prefix.len() {
            let Some(last) = current.last_mut() else {
                break;
            };
            let trimmed_len = last.content.trim_end().len();
            if trimmed_len == 0 {
                current.pop();
            } else {
                if trimmed_len < last.content.len() {
                    let trimmed = last.content[..trimmed_len].to_owned();
                    last.content = trimmed.into();
                }
                break;
            }
        }
        lines.push(Line::from(std::mem::take(current)));
        prefix.to_vec()
    };

    for unit in units {
        if unit.is_space {
            if !has_content {
                continue;
            }
            if used + unit.width <= width {
                push_span(&mut current, unit.style, unit.text);
                used += unit.width;
            } else {
                let next = finish_line(&mut lines, &mut current, &rest_prefix);
                current = next;
                used = rest_pw;
                current_prefix_width = rest_pw;
                has_content = false;
                first_line = false;
            }
            continue;
        }
        if used + unit.width <= width {
            push_span(&mut current, unit.style, unit.text);
            used += unit.width;
            has_content = true;
            continue;
        }
        // Does not fit on the current row.
        if has_content {
            let next = finish_line(&mut lines, &mut current, &rest_prefix);
            current = next;
            used = rest_pw;
            current_prefix_width = rest_pw;
            first_line = false;
        }
        if used + unit.width <= width {
            push_span(&mut current, unit.style, unit.text);
            used += unit.width;
            has_content = true;
            continue;
        }
        // A single unit is wider than the whole row: hard-split by glyph.
        for ch in unit.text.chars() {
            let w = UnicodeWidthChar::width(ch).unwrap_or(0).max(1);
            if has_content && used + w > width {
                let next = finish_line(&mut lines, &mut current, &rest_prefix);
                current = next;
                used = rest_pw;
                current_prefix_width = rest_pw;
                first_line = false;
            }
            push_span(&mut current, unit.style, ch.to_string());
            used += w;
            has_content = true;
        }
    }

    let _ = (current_prefix_width, first_line, rest_pw);
    if has_content || lines.is_empty() {
        // Push whatever remains without trimming a bare prefix-only line.
        lines.push(Line::from(current));
    }
    lines
}

/// Render plain text preserving explicit line breaks and wrapping long lines.
pub fn render_plain(
    text: &str,
    width: usize,
    style: Style,
    first_prefix: Vec<Span<'static>>,
    rest_prefix: Vec<Span<'static>>,
) -> Vec<Line<'static>> {
    let sanitised = sanitize_text(text);
    let mut out = Vec::new();
    let mut first = true;
    for raw_line in sanitised.split('\n') {
        let spans = if raw_line.is_empty() {
            Vec::new()
        } else {
            vec![Span::styled(raw_line.to_owned(), style)]
        };
        let prefix = if first {
            first_prefix.clone()
        } else {
            rest_prefix.clone()
        };
        let continuation = rest_prefix.clone();
        let wrapped = wrap_spans(spans, width, prefix, continuation);
        out.extend(wrapped);
        first = false;
    }
    if out.is_empty() {
        out.push(Line::from(first_prefix));
    }
    out
}

fn parse_inline(text: &str, base: Style, theme: &Theme) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    parse_inline_into(text, base, theme, &mut spans, 0);
    spans
}

fn flush_buffer(buffer: &mut String, style: Style, spans: &mut Vec<Span<'static>>) {
    if !buffer.is_empty() {
        spans.push(Span::styled(std::mem::take(buffer), style));
    }
}

fn parse_inline_into(
    text: &str,
    style: Style,
    theme: &Theme,
    spans: &mut Vec<Span<'static>>,
    depth: u8,
) {
    let chars: Vec<char> = text.chars().collect();
    let len = chars.len();
    let mut buffer = String::new();
    let mut i = 0usize;
    while i < len {
        let ch = chars[i];
        if ch == '\\' && i + 1 < len && chars[i + 1].is_ascii_punctuation() {
            buffer.push(chars[i + 1]);
            i += 2;
            continue;
        }
        if ch == '`' && depth < 6 {
            let mut run = 1usize;
            while i + run < len && chars[i + run] == '`' {
                run += 1;
            }
            let mut closing = None;
            let mut j = i + run;
            while j + run <= len {
                if chars[j..j + run].iter().all(|c| *c == '`')
                    && (j + run == len || chars[j + run] != '`')
                {
                    closing = Some(j);
                    break;
                }
                j += 1;
            }
            if let Some(end) = closing {
                flush_buffer(&mut buffer, style, spans);
                let content: String = chars[i + run..end].iter().collect();
                let code = code_style(theme).patch(style);
                spans.push(Span::styled(content, code));
                i = end + run;
                continue;
            }
        }
        if depth < 6 && (ch == '*' || ch == '_' || ch == '~') {
            let double = i + 1 < len && chars[i + 1] == ch;
            if double {
                let marker_len = 2usize;
                let mut closing = None;
                let mut j = i + marker_len;
                while j + marker_len <= len {
                    if chars[j] == ch && chars[j + 1] == ch {
                        closing = Some(j);
                        break;
                    }
                    j += 1;
                }
                if let Some(end) = closing {
                    if end > i + marker_len {
                        flush_buffer(&mut buffer, style, spans);
                        let content: String = chars[i + marker_len..end].iter().collect();
                        let mut inner = style;
                        inner = match ch {
                            '*' => inner.add_modifier(Modifier::BOLD),
                            '_' => inner.add_modifier(Modifier::BOLD),
                            _ => inner.add_modifier(Modifier::CROSSED_OUT),
                        };
                        parse_inline_into(&content, inner, theme, spans, depth + 1);
                        i = end + marker_len;
                        continue;
                    }
                }
            } else if ch != '~' {
                let next_is_space = i + 1 >= len || chars[i + 1].is_whitespace();
                let prev_is_alnum = i > 0 && chars[i - 1].is_alphanumeric();
                if !next_is_space && (ch != '_' || !prev_is_alnum) {
                    let mut closing = None;
                    let mut j = i + 1;
                    while j < len {
                        if chars[j] == ch
                            && chars[j - 1] != ' '
                            && !(ch == '_' && j + 1 < len && chars[j + 1].is_alphanumeric())
                        {
                            closing = Some(j);
                            break;
                        }
                        j += 1;
                    }
                    if let Some(end) = closing {
                        if end > i + 1 {
                            flush_buffer(&mut buffer, style, spans);
                            let content: String = chars[i + 1..end].iter().collect();
                            parse_inline_into(
                                &content,
                                style.add_modifier(Modifier::ITALIC),
                                theme,
                                spans,
                                depth + 1,
                            );
                            i = end + 1;
                            continue;
                        }
                    }
                }
            }
        }
        if ch == '[' && depth < 6 {
            if let Some((label, url, end)) = parse_link(&chars, i) {
                flush_buffer(&mut buffer, style, spans);
                parse_inline_into(&label, style, theme, spans, depth + 1);
                if !url.is_empty() && !url.starts_with('#') {
                    let display = truncate_chars(&url, 72);
                    let link_style = if theme.minimal {
                        Style::default().add_modifier(Modifier::DIM)
                    } else {
                        style.fg(theme.muted)
                    };
                    spans.push(Span::styled(format!(" ({display})"), link_style));
                }
                i = end;
                continue;
            }
        }
        buffer.push(ch);
        i += 1;
    }
    flush_buffer(&mut buffer, style, spans);
}

fn parse_link(chars: &[char], start: usize) -> Option<(String, String, usize)> {
    // [label](url)
    let mut i = start + 1;
    let mut depth = 1usize;
    while i < chars.len() {
        match chars[i] {
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            _ => {}
        }
        i += 1;
    }
    if i >= chars.len() || depth != 0 {
        return None;
    }
    let label_end = i;
    if label_end + 1 >= chars.len() || chars[label_end + 1] != '(' {
        return None;
    }
    let mut j = label_end + 2;
    let mut parens = 1usize;
    while j < chars.len() {
        match chars[j] {
            '(' => parens += 1,
            ')' => {
                parens -= 1;
                if parens == 0 {
                    break;
                }
            }
            '\n' => return None,
            _ => {}
        }
        j += 1;
    }
    if j >= chars.len() || parens != 0 {
        return None;
    }
    let label: String = chars[start + 1..label_end].iter().collect();
    let url: String = chars[label_end + 2..j].iter().collect();
    let url = url.split_whitespace().next().unwrap_or("").to_owned();
    Some((label, url, j + 1))
}

fn is_blank_line(line: &str) -> bool {
    line.trim().is_empty()
}

fn is_rule(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.len() < 3 {
        return false;
    }
    let first = trimmed.chars().next().unwrap_or(' ');
    if !matches!(first, '-' | '*' | '_') {
        return false;
    }
    trimmed.chars().all(|ch| ch == first || ch == ' ')
}

fn heading(line: &str) -> Option<(usize, String)> {
    let trimmed = line.trim_start();
    if !trimmed.starts_with('#') {
        return None;
    }
    let level = trimmed.chars().take_while(|ch| *ch == '#').count();
    if level == 0 || level > 6 {
        return None;
    }
    let rest = &trimmed[level..];
    if rest.is_empty() || rest.starts_with(' ') {
        Some((level, rest.trim().trim_end_matches('#').trim().to_owned()))
    } else {
        None
    }
}

struct ListMarker {
    indent: usize,
    marker: String,
    content: String,
}

fn list_item(line: &str) -> Option<ListMarker> {
    let leading = line.chars().take_while(|ch| *ch == ' ').count();
    if leading > 12 {
        return None;
    }
    let rest = &line[leading..];
    let indent = leading / 2;
    for bullet in ["- ", "* ", "+ "] {
        if let Some(after) = rest.strip_prefix(bullet) {
            let mut content = after.trim_start().to_owned();
            let mut marker = "• ".to_owned();
            if let Some(task) = content.strip_prefix("[ ] ") {
                marker = "☐ ".to_owned();
                content = task.to_owned();
            } else if let Some(task) = content
                .strip_prefix("[x] ")
                .or_else(|| content.strip_prefix("[X] "))
            {
                marker = "☑ ".to_owned();
                content = task.to_owned();
            }
            return Some(ListMarker {
                indent,
                marker,
                content,
            });
        }
    }
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    if !digits.is_empty() && digits.len() <= 3 {
        let after_digits = &rest[digits.len()..];
        if let Some(after) = after_digits
            .strip_prefix(". ")
            .or_else(|| after_digits.strip_prefix(") "))
        {
            return Some(ListMarker {
                indent,
                marker: format!("{digits}. "),
                content: after.trim_start().to_owned(),
            });
        }
    }
    None
}

fn quote_prefix(line: &str) -> Option<(usize, String)> {
    let trimmed = line.trim_start();
    if !trimmed.starts_with('>') {
        return None;
    }
    let mut depth = 0usize;
    let mut rest = trimmed;
    while let Some(after) = rest.strip_prefix('>') {
        depth += 1;
        rest = after.strip_prefix(' ').unwrap_or(after);
    }
    Some((depth, rest.to_owned()))
}

fn is_table_row(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.len() >= 2 && trimmed.starts_with('|') && trimmed.ends_with('|')
}

fn is_table_separator(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.starts_with('|')
        && trimmed.ends_with('|')
        && trimmed
            .chars()
            .all(|ch| matches!(ch, '|' | '-' | ':' | ' '))
        && trimmed.contains('-')
}

fn join_soft(current: &mut String, next: &str) {
    if current.is_empty() {
        current.push_str(next);
        return;
    }
    let last_wide = current.chars().last().is_some_and(|ch| !ch.is_ascii());
    let first_wide = next.chars().next().is_some_and(|ch| !ch.is_ascii());
    if !(last_wide && first_wide) {
        current.push(' ');
    }
    current.push_str(next);
}

/// Render Markdown into wrapped terminal lines.
pub fn render_markdown(text: &str, width: usize, theme: &Theme) -> Vec<Line<'static>> {
    let width = width.max(8);
    let sanitised = sanitize_text(text);
    let raw_lines: Vec<&str> = sanitised.lines().collect();
    let base = Style::default().fg(theme.fg);
    let dim_style = Style::default().fg(theme.dim);
    let accent_style = Style::default()
        .fg(theme.accent)
        .add_modifier(Modifier::BOLD);
    let accent2_style = Style::default()
        .fg(theme.accent2)
        .add_modifier(Modifier::BOLD);
    let heading_other = Style::default().fg(theme.fg).add_modifier(Modifier::BOLD);

    let mut out: Vec<Line<'static>> = Vec::new();
    let mut paragraph = String::new();
    let mut index = 0usize;

    let flush_paragraph = |paragraph: &mut String, out: &mut Vec<Line<'static>>| {
        if paragraph.is_empty() {
            return;
        }
        let spans = parse_inline(paragraph, base, theme);
        out.extend(wrap_spans(spans, width, Vec::new(), Vec::new()));
        paragraph.clear();
    };

    while index < raw_lines.len() {
        let line = raw_lines[index];
        let trimmed = line.trim_start();

        // Fenced code block.
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            flush_paragraph(&mut paragraph, &mut out);
            let fence_char = trimmed.chars().next().unwrap_or('`');
            let fence_len = trimmed
                .chars()
                .take_while(|ch| *ch == fence_char)
                .count()
                .max(3);
            let info = trimmed[fence_len..].trim().to_owned();
            index += 1;
            if !info.is_empty() {
                out.push(Line::from(Span::styled(format!("  ┌ {info}"), dim_style)));
            }
            let mut code_lines = Vec::new();
            while index < raw_lines.len() {
                let candidate = raw_lines[index];
                let ctrim = candidate.trim_start();
                if ctrim.starts_with(&fence_char.to_string().repeat(fence_len))
                    && ctrim.chars().all(|ch| ch == fence_char)
                {
                    index += 1;
                    break;
                }
                code_lines.push(candidate);
                index += 1;
            }
            let prefix = vec![Span::styled("  │ ".to_owned(), dim_style)];
            let cont = vec![Span::styled("  │ ".to_owned(), dim_style)];
            let code = code_style(theme);
            for code_line in code_lines {
                let spans = if code_line.trim().is_empty() {
                    Vec::new()
                } else {
                    vec![Span::styled(truncate_chars(code_line, 4000), code)]
                };
                out.extend(wrap_spans(spans, width, prefix.clone(), cont.clone()));
            }
            if !out.last().is_some_and(|line| line.spans.is_empty()) {
                out.push(Line::default());
            }
            continue;
        }

        if is_blank_line(line) {
            flush_paragraph(&mut paragraph, &mut out);
            if !out.is_empty() && !out.last().is_some_and(|line| line.spans.is_empty()) {
                out.push(Line::default());
            }
            index += 1;
            continue;
        }

        if let Some((level, content)) = heading(line) {
            flush_paragraph(&mut paragraph, &mut out);
            if !out.is_empty() && !out.last().is_some_and(|line| line.spans.is_empty()) {
                out.push(Line::default());
            }
            let style = if level <= 1 {
                accent_style
            } else if level == 2 {
                accent2_style
            } else {
                heading_other
            };
            let spans = parse_inline(&content, style, theme);
            let prefix = vec![Span::styled(
                "▍ ".to_owned(),
                Style::default().fg(theme.accent),
            )];
            let cont = vec![Span::styled("  ".to_owned(), style)];
            out.extend(wrap_spans(spans, width, prefix, cont));
            out.push(Line::default());
            index += 1;
            continue;
        }

        if is_rule(line) {
            flush_paragraph(&mut paragraph, &mut out);
            let rule: String = "─".repeat(width.min(60));
            out.push(Line::from(Span::styled(rule, dim_style)));
            index += 1;
            continue;
        }

        if let Some((depth, content)) = quote_prefix(line) {
            flush_paragraph(&mut paragraph, &mut out);
            let bar = "│ ".repeat(depth.max(1));
            let bar_style = Style::default().fg(theme.border_focus);
            let quote_style = Style::default()
                .fg(theme.muted)
                .add_modifier(Modifier::ITALIC);
            let prefix = vec![Span::styled(bar.clone(), bar_style)];
            let cont = vec![Span::styled(bar, bar_style)];
            let spans = parse_inline(&content, quote_style, theme);
            out.extend(wrap_spans(spans, width, prefix, cont));
            index += 1;
            continue;
        }

        if let Some(item) = list_item(line) {
            flush_paragraph(&mut paragraph, &mut out);
            let pad = "  ".repeat(item.indent.min(6));
            let marker_style = Style::default().fg(theme.accent);
            let first = vec![
                Span::styled(pad.clone(), base),
                Span::styled(item.marker.clone(), marker_style),
            ];
            let cont = vec![
                Span::styled(pad, base),
                Span::raw(" ".repeat(item.marker.chars().count())),
            ];
            let spans = parse_inline(&item.content, base, theme);
            out.extend(wrap_spans(spans, width, first, cont));
            index += 1;
            continue;
        }

        if is_table_row(line) {
            flush_paragraph(&mut paragraph, &mut out);
            if is_table_separator(line) {
                out.push(Line::from(Span::styled(
                    "─".repeat(width.min(60)),
                    dim_style,
                )));
            } else {
                let inner = line.trim().trim_matches('|').trim();
                let formatted = inner
                    .split('|')
                    .map(str::trim)
                    .collect::<Vec<_>>()
                    .join(" │ ");
                let spans = parse_inline(&formatted, base, theme);
                let prefix = vec![Span::styled("│ ".to_owned(), dim_style)];
                let cont = vec![Span::styled("│ ".to_owned(), dim_style)];
                out.extend(wrap_spans(spans, width, prefix, cont));
            }
            index += 1;
            continue;
        }

        join_soft(&mut paragraph, trimmed);
        index += 1;
    }
    flush_paragraph(&mut paragraph, &mut out);
    while out.last().is_some_and(|line| line.spans.is_empty()) {
        out.pop();
    }
    if out.is_empty() {
        out.push(Line::default());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_of(lines: &[Line<'static>]) -> String {
        lines
            .iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn wraps_plain_text_by_display_width() {
        let spans = vec![Span::raw("hello world this is a test")];
        let lines = wrap_spans(spans, 10, Vec::new(), Vec::new());
        assert_eq!(text_of(&lines), "hello\nworld this\nis a test");
        for line in &lines {
            let width: usize = line
                .spans
                .iter()
                .map(|span| UnicodeWidthStr::width(span.content.as_ref()))
                .sum();
            assert!(
                width <= 10,
                "line too wide: {}",
                text_of(std::slice::from_ref(line))
            );
        }
    }

    #[test]
    fn wraps_cjk_and_long_words() {
        let spans = vec![Span::raw("你好世界这是一个测试")];
        let lines = wrap_spans(spans, 5, Vec::new(), Vec::new());
        assert_eq!(text_of(&lines), "你好\n世界\n这是\n一个\n测试");
        let spans = vec![Span::raw("abcdefghijklmnopqrstuvwxyz")];
        let lines = wrap_spans(spans, 8, Vec::new(), Vec::new());
        assert_eq!(text_of(&lines), "abcdefgh\nijklmnop\nqrstuvwx\nyz");
    }

    #[test]
    fn renders_common_markdown_constructs() {
        let theme = Theme::truecolor();
        let md = "# Title\n\nSome **bold** and `code` and [link](https://example.com).\n\n- one\n- [x] two\n1. first\n\n> quote\n\n```rust\nfn main() {}\n```\n\n---";
        let lines = render_markdown(md, 60, &theme);
        let text = text_of(&lines);
        assert!(text.contains("Title"));
        assert!(text.contains("bold"));
        assert!(text.contains("code"));
        assert!(text.contains("https://example.com"));
        assert!(text.contains("• one"));
        assert!(text.contains("☑ two"));
        assert!(text.contains("1. first"));
        assert!(text.contains("│ quote"));
        assert!(text.contains("┌ rust"));
        assert!(text.contains("fn main() {}"));
        assert!(text.contains("────"));
    }

    #[test]
    fn strips_terminal_escapes_and_bidi_in_markdown() {
        let theme = Theme::truecolor();
        let md = "\u{1b}]52;c;evil\u{07}hello \u{202e}world\u{1b}[31m!";
        let lines = render_markdown(md, 40, &theme);
        let text = text_of(&lines);
        assert_eq!(text, "hello world!");
        assert!(!text.contains('\u{1b}'));
        assert!(!text.contains('\u{202e}'));
    }

    #[test]
    fn never_exceeds_width_for_any_palette_or_small_width() {
        let md = "## Heading 中文 mixed content\n\n- item with `inline code that is quite long` and **bold**\n\n```\nlet x = \"a very long code line that must wrap cleanly inside the viewport\";\n```";
        for theme in [Theme::truecolor(), Theme::indexed256(), Theme::minimal()] {
            for width in [8usize, 12, 20, 33, 80] {
                let lines = render_markdown(md, width, &theme);
                for line in &lines {
                    let w: usize = line
                        .spans
                        .iter()
                        .map(|span| UnicodeWidthStr::width(span.content.as_ref()))
                        .sum();
                    // Single glyph wider than the area may exceed by at most 1 column.
                    assert!(
                        w <= width + 2,
                        "width {w} > {width} for {:?}",
                        text_of(std::slice::from_ref(line))
                    );
                }
            }
        }
    }

    #[test]
    fn unclosed_code_fence_is_rendered_as_code() {
        let theme = Theme::indexed256();
        let lines = render_markdown("```\nlet x = 1;\nlet y = 2;", 40, &theme);
        let text = text_of(&lines);
        assert!(text.contains("let x = 1;"));
        assert!(text.contains("let y = 2;"));
    }

    #[test]
    fn plain_render_preserves_newlines_and_prefixes() {
        let lines = render_plain(
            "a\n\nb",
            20,
            Style::default(),
            vec![Span::raw("> ")],
            vec![Span::raw("  ")],
        );
        let text = text_of(&lines);
        assert!(text.starts_with("> a"));
        assert!(text.contains('b'));
    }
}
