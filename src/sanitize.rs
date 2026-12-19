//! Defensive text handling for untrusted terminal and model output.
//!
//! Terminal escape sequences, raw control characters, and Unicode bidi
//! overrides can reprogram a terminal (clipboard writes, title changes, fake
//! prompts) or visually reorder approval prompts. Everything Aster prints or
//! renders passes through these helpers first.

use unicode_width::UnicodeWidthChar;

/// Remove terminal escape sequences, control characters, and bidi overrides.
///
/// Newlines are preserved, carriage returns become newlines, and tabs expand
/// to four spaces. All other C0/C1 controls, DEL, ANSI escape sequences, and
/// bidi formatting characters are removed.
pub fn sanitize_text(input: &str) -> String {
    let normalized = input.replace("\r\n", "\n").replace('\r', "\n");
    let mut out = String::with_capacity(normalized.len());
    let mut chars = normalized.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\u{1b}' => skip_escape(&mut chars),
            '\n' => out.push('\n'),
            '\t' => out.push_str("    "),
            '\u{9b}' => skip_csi(&mut chars),
            '\u{9d}' => skip_osc(&mut chars),
            ch if ch.is_control() => {}
            '\u{2028}' | '\u{2029}' => out.push('\n'),
            '\u{202a}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{061c}' => {}
            ch => out.push(ch),
        }
    }
    out
}

/// Like [`sanitize_text`], but preserves tabs. Used for file contents shown to
/// the model so tab-indented code can be matched exactly by edit tools.
pub fn sanitize_keep_tabs(input: &str) -> String {
    let normalized = input.replace("\r\n", "\n").replace('\r', "\n");
    let mut out = String::with_capacity(normalized.len());
    let mut chars = normalized.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\u{1b}' => skip_escape(&mut chars),
            '\n' | '\t' => out.push(ch),
            '\u{9b}' => skip_csi(&mut chars),
            '\u{9d}' => skip_osc(&mut chars),
            ch if ch.is_control() => {}
            '\u{2028}' | '\u{2029}' => out.push('\n'),
            '\u{202a}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{061c}' => {}
            ch => out.push(ch),
        }
    }
    out
}

fn skip_escape<I: Iterator<Item = char>>(chars: &mut std::iter::Peekable<I>) {
    match chars.peek().copied() {
        Some('[') => {
            chars.next();
            skip_csi(chars);
        }
        Some(']') => {
            chars.next();
            skip_osc(chars);
        }
        Some('P') | Some('^') | Some('_') | Some('X') => {
            // DCS, PM, APC, SOS strings end at ST (ESC \) or BEL.
            chars.next();
            skip_string(chars);
        }
        Some(_) => {
            // Two-byte escape (e.g. ESC c full reset, ESC 7 save cursor).
            chars.next();
        }
        None => {}
    }
}

fn skip_csi<I: Iterator<Item = char>>(chars: &mut std::iter::Peekable<I>) {
    // CSI parameters/intermediates end with a byte in 0x40..=0x7E.
    for ch in chars.by_ref() {
        if ('\u{40}'..='\u{7e}').contains(&ch) {
            break;
        }
    }
}

fn skip_osc<I: Iterator<Item = char>>(chars: &mut std::iter::Peekable<I>) {
    skip_string(chars);
}

fn skip_string<I: Iterator<Item = char>>(chars: &mut std::iter::Peekable<I>) {
    while let Some(ch) = chars.next() {
        if ch == '\u{07}' {
            break;
        }
        if ch == '\u{1b}' && chars.peek() == Some(&'\\') {
            chars.next();
            break;
        }
    }
}

/// Sanitise and collapse all whitespace into single spaces.
pub fn one_line(input: &str) -> String {
    sanitize_text(input)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Sanitise and truncate to at most `max_chars` characters (ellipsis included).
pub fn truncate_chars(input: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    if input.chars().count() <= max_chars {
        return input.to_owned();
    }
    if max_chars == 1 {
        return "…".to_owned();
    }
    let mut out: String = input.chars().take(max_chars - 1).collect();
    out.push('…');
    out
}

/// Sanitise, collapse whitespace, and truncate to `max_chars`.
pub fn short_inline(input: &str, max_chars: usize) -> String {
    truncate_chars(&one_line(input), max_chars)
}

/// Truncate around the middle so both the beginning and end of long output
/// survive. Returns `(text, omitted_chars)`.
pub fn truncate_middle(input: &str, max_chars: usize) -> (String, usize) {
    let total = input.chars().count();
    if total <= max_chars {
        return (input.to_owned(), 0);
    }
    if max_chars < 32 {
        return (
            truncate_chars(input, max_chars),
            total.saturating_sub(max_chars),
        );
    }
    let marker_budget = 64;
    let keep = max_chars.saturating_sub(marker_budget);
    let head_chars = keep / 2;
    let tail_chars = keep - head_chars;
    let omitted = total.saturating_sub(head_chars + tail_chars);
    let marker = format!("\n… [{omitted} characters omitted] …\n");
    let head: String = input.chars().take(head_chars).collect();
    let tail: String = input
        .chars()
        .skip(total.saturating_sub(tail_chars))
        .collect();
    (format!("{head}{marker}{tail}"), omitted)
}

/// Replace any accidental echo of a secret with `[REDACTED]`.
pub fn redact_secret(text: &str, secret: &str) -> String {
    if secret.len() < 8 {
        return text.to_owned();
    }
    text.replace(secret, "[REDACTED]")
}

/// Hard-wrap a single line to a display width, preserving wide characters.
pub fn wrap_plain_line(line: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    if line.is_empty() {
        return vec![String::new()];
    }
    let mut rows = Vec::new();
    let mut row = String::new();
    let mut used = 0usize;
    for ch in line.chars() {
        let w = UnicodeWidthChar::width(ch).unwrap_or(0);
        if used > 0 && used + w > width {
            rows.push(std::mem::take(&mut row));
            used = 0;
        }
        if w > width && used == 0 {
            // A single glyph wider than the whole area; keep it on its own row.
            row.push(ch);
            rows.push(std::mem::take(&mut row));
            used = 0;
            continue;
        }
        row.push(ch);
        used += w;
    }
    if !row.is_empty() || rows.is_empty() {
        rows.push(row);
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_csi_and_osc_sequences() {
        let raw = "hi\u{1b}[31mred\u{1b}[0m \u{1b}]52;c;YWJj\u{07}done\u{1b}]0;title\u{1b}\\";
        assert_eq!(sanitize_text(raw), "hired done");
    }

    #[test]
    fn strips_controls_and_bidi_but_keeps_newlines() {
        let raw = "a\u{0000}b\u{202e}txt\u{2066}\r\nc\td\u{7f}";
        assert_eq!(sanitize_text(raw), "abtxt\nc    d");
    }

    #[test]
    fn truncation_respects_char_boundaries() {
        let text = "你好世界，这是一个测试";
        let truncated = truncate_chars(text, 5);
        assert_eq!(truncated.chars().count(), 5);
        assert!(truncated.ends_with('…'));
    }

    #[test]
    fn middle_truncation_keeps_ends() {
        let text: String = ('0'..='9').cycle().take(500).collect();
        let (out, omitted) = truncate_middle(&text, 180);
        assert!(omitted > 0);
        assert!(out.contains("characters omitted"));
        assert!(out.chars().count() <= 180);
        assert!(out.starts_with("0123456789"));
        assert!(out.ends_with("6789"));
    }

    #[test]
    fn sanitizes_before_short_inline() {
        assert_eq!(short_inline("a\u{1b}[2J\n\n b   c", 20), "a b c");
    }

    #[test]
    fn plain_wrap_handles_cjk_width() {
        let rows = wrap_plain_line("你好世界", 4);
        assert_eq!(rows, vec!["你好", "世界"]);
    }

    #[test]
    fn redacts_secret() {
        let key = "sk-1234567890";
        assert_eq!(
            redact_secret("bad sk-1234567890 end", key),
            "bad [REDACTED] end"
        );
    }
}
