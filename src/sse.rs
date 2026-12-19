//! A bounded Server-Sent Events reader for streaming model responses.
//!
//! The reader is intentionally small and defensive: every line and the whole
//! stream are size-limited, comments/keep-alives are ignored, multiple `data:`
//! lines are joined according to the SSE specification, and `[DONE]` is
//! surfaced even when a server forgets the trailing blank line.

use std::io::BufRead;

pub const MAX_SSE_LINE_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_SSE_STREAM_BYTES: usize = 128 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SseEvent {
    pub event: Option<String>,
    pub data: String,
}

pub struct SseReader<R: BufRead> {
    reader: R,
    total_bytes: usize,
}

impl<R: BufRead> SseReader<R> {
    pub fn new(reader: R) -> Self {
        Self {
            reader,
            total_bytes: 0,
        }
    }

    /// Read the next event. Returns `Ok(None)` at end of stream.
    pub fn next_event(&mut self) -> Result<Option<SseEvent>, String> {
        let mut event_type: Option<String> = None;
        let mut data_lines: Vec<String> = Vec::new();
        let mut data_bytes = 0usize;

        loop {
            let Some(line) = self.read_line()? else {
                if data_lines.is_empty() {
                    return Ok(None);
                }
                return Ok(Some(SseEvent {
                    event: event_type,
                    data: data_lines.join("\n"),
                }));
            };

            if line.is_empty() {
                if data_lines.is_empty() {
                    event_type = None;
                    continue;
                }
                return Ok(Some(SseEvent {
                    event: event_type,
                    data: data_lines.join("\n"),
                }));
            }
            if line.starts_with(':') {
                continue;
            }

            let (field, value) = match line.split_once(':') {
                Some((field, value)) => (field, value.strip_prefix(' ').unwrap_or(value)),
                None => (line.as_str(), ""),
            };
            match field {
                "event" => event_type = Some(value.to_owned()),
                "data" => {
                    data_bytes += value.len();
                    if data_bytes > MAX_SSE_LINE_BYTES {
                        return Err("SSE event data is too large".to_owned());
                    }
                    let trimmed = value.trim();
                    data_lines.push(value.to_owned());
                    // `[DONE]` ends the stream; dispatch immediately even if
                    // the server omitted the terminating blank line.
                    if trimmed == "[DONE]" && data_lines.len() == 1 {
                        return Ok(Some(SseEvent {
                            event: event_type,
                            data: "[DONE]".to_owned(),
                        }));
                    }
                }
                _ => {}
            }
        }
    }

    fn read_line(&mut self) -> Result<Option<String>, String> {
        let mut buf: Vec<u8> = Vec::new();
        loop {
            let available = self
                .reader
                .fill_buf()
                .map_err(|error| format!("stream read failed: {error}"))?;
            if available.is_empty() {
                if buf.is_empty() {
                    return Ok(None);
                }
                break;
            }
            let newline = available.iter().position(|byte| *byte == b'\n');
            let take = newline.unwrap_or(available.len());
            if buf.len() + take > MAX_SSE_LINE_BYTES {
                return Err("SSE line is too large".to_owned());
            }
            buf.extend_from_slice(&available[..take]);
            self.reader.consume(take + usize::from(newline.is_some()));
            self.total_bytes += take + usize::from(newline.is_some());
            if self.total_bytes > MAX_SSE_STREAM_BYTES {
                return Err("streamed response is too large".to_owned());
            }
            if newline.is_some() {
                break;
            }
        }
        if buf.last() == Some(&b'\r') {
            buf.pop();
        }
        String::from_utf8(buf)
            .map(Some)
            .map_err(|_| "stream contained invalid UTF-8".to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn parses_comments_multiline_data_and_done() {
        let raw = b": keep-alive\r\n\r\nevent: message\ndata: {\"a\":\ndata: 1}\n\n: ping\ndata: [DONE]\n\n";
        let mut reader = SseReader::new(Cursor::new(&raw[..]));
        let first = reader.next_event().unwrap().unwrap();
        assert_eq!(first.event.as_deref(), Some("message"));
        assert_eq!(first.data, "{\"a\":\n1}");
        let second = reader.next_event().unwrap().unwrap();
        assert_eq!(second.data, "[DONE]");
        assert!(reader.next_event().unwrap().is_none());
    }

    #[test]
    fn handles_eof_without_trailing_blank_line() {
        let raw = b"data: {\"x\":1}\n";
        let mut reader = SseReader::new(Cursor::new(&raw[..]));
        let event = reader.next_event().unwrap().unwrap();
        assert_eq!(event.data, "{\"x\":1}");
        assert!(reader.next_event().unwrap().is_none());
    }

    #[test]
    fn rejects_oversized_lines() {
        let mut raw = b"data: ".to_vec();
        raw.extend(std::iter::repeat_n(b'x', MAX_SSE_LINE_BYTES + 10));
        let mut reader = SseReader::new(Cursor::new(raw));
        assert!(reader.next_event().unwrap_err().contains("too large"));
    }

    #[test]
    fn value_without_colon_is_treated_as_field() {
        let raw = b"data\n\n";
        let mut reader = SseReader::new(Cursor::new(&raw[..]));
        let event = reader.next_event().unwrap().unwrap();
        assert_eq!(event.data, "");
    }
}
