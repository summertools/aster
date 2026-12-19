//! Implementations of the filesystem tools: read, write, edit, list, find, and
//! text search. Every path has already been resolved and confined by
//! [`crate::tools::workspace::Workspace`] before these helpers run.

use std::fs;
use std::path::{Path, PathBuf};

use globset::GlobMatcher;
use regex::Regex;
use similar::{ChangeTag, TextDiff};

use crate::sanitize::{sanitize_keep_tabs, truncate_chars};

pub const MAX_READ_FILE_BYTES: u64 = 2 * 1024 * 1024;
pub const MAX_EDIT_FILE_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_WRITE_BYTES: usize = 1024 * 1024;
pub const READ_DEFAULT_LINES: usize = 200;
pub const READ_MAX_LINES: usize = 400;
pub const SEARCH_MAX_FILE_BYTES: u64 = 1024 * 1024;
pub const WALK_MAX_ENTRIES: usize = 30_000;
pub const WALK_MAX_DEPTH: usize = 32;

/// Directories that are never descended into during find/search/list recursion.
pub const HEAVY_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    "dist",
    "build",
    ".next",
    ".nuxt",
    ".output",
    ".venv",
    "venv",
    "__pycache__",
    "vendor",
    ".turbo",
    ".cache",
    ".idea",
    ".gradle",
    "Pods",
    "DerivedData",
];

/// Diff statistics and a bounded, sanitised unified diff preview.
#[derive(Clone, Debug)]
pub struct DiffInfo {
    pub added: usize,
    pub removed: usize,
    pub preview: String,
}

/// Produce a unified diff preview and line-change statistics.
pub fn diff_text(old: &str, new: &str, rel: &str) -> DiffInfo {
    let diff = TextDiff::from_lines(old, new);
    let mut added = 0usize;
    let mut removed = 0usize;
    for change in diff.iter_all_changes() {
        match change.tag() {
            ChangeTag::Insert => added += 1,
            ChangeTag::Delete => removed += 1,
            ChangeTag::Equal => {}
        }
    }
    let old_label = if old.is_empty() {
        "/dev/null".to_owned()
    } else {
        format!("a/{rel}")
    };
    let new_label = format!("b/{rel}");
    let unified = diff
        .unified_diff()
        .context_radius(3)
        .header(&old_label, &new_label)
        .to_string();
    let sanitised = sanitize_keep_tabs(&unified);
    let lines: Vec<&str> = sanitised.lines().collect();
    const PREVIEW_LINES: usize = 240;
    const PREVIEW_CHARS: usize = 24_000;
    let mut preview = if lines.len() > PREVIEW_LINES {
        let mut text = lines[..PREVIEW_LINES].join("\n");
        text.push_str(&format!(
            "\n… diff truncated ({} more lines) …",
            lines.len() - PREVIEW_LINES
        ));
        text
    } else {
        sanitised
    };
    if preview.chars().count() > PREVIEW_CHARS {
        preview = truncate_chars(&preview, PREVIEW_CHARS);
    }
    DiffInfo {
        added,
        removed,
        preview,
    }
}

/// Read a regular UTF-8 text file up to `max_bytes`.
pub fn read_text_file(path: &Path, max_bytes: usize) -> Result<String, String> {
    let meta =
        fs::metadata(path).map_err(|error| format!("cannot read '{}': {error}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("'{}' is not a regular file", path.display()));
    }
    if meta.len() > max_bytes as u64 {
        return Err(format!(
            "file is too large to edit safely ({} bytes; limit {max_bytes} bytes)",
            meta.len()
        ));
    }
    let bytes =
        fs::read(path).map_err(|error| format!("cannot read '{}': {error}", path.display()))?;
    if bytes.iter().take(8192).any(|byte| *byte == 0) {
        return Err("file appears to be binary (contains NUL bytes)".to_owned());
    }
    String::from_utf8(bytes).map_err(|_| "file is not valid UTF-8 text".to_owned())
}

/// Read a window of lines and produce numbered output plus a summary.
pub fn read_window(
    path: &Path,
    rel: &str,
    start_line: usize,
    end_line: Option<usize>,
) -> Result<(String, String), String> {
    let meta = fs::metadata(path).map_err(|_| format!("file '{rel}' does not exist"))?;
    if !meta.is_file() {
        return Err(format!("'{rel}' is not a regular file"));
    }
    if meta.len() > MAX_READ_FILE_BYTES {
        return Err(format!(
            "file '{rel}' is too large ({} bytes; limit {} bytes). Use search_text to locate the relevant section.",
            meta.len(),
            MAX_READ_FILE_BYTES
        ));
    }
    let bytes = fs::read(path).map_err(|error| format!("cannot read '{rel}': {error}"))?;
    if bytes.iter().take(8192).any(|byte| *byte == 0) {
        return Err(format!(
            "file '{rel}' appears to be binary; read_file only shows UTF-8 text"
        ));
    }
    let content =
        String::from_utf8(bytes).map_err(|_| format!("file '{rel}' is not valid UTF-8"))?;
    let content = sanitize_keep_tabs(&content);
    let lines: Vec<&str> = content.lines().collect();
    let total = lines.len();
    if total == 0 {
        return Ok(("(empty file)".to_owned(), format!("Read 0 lines · {rel}")));
    }
    if start_line == 0 {
        return Err("start_line is 1-based and must be at least 1".to_owned());
    }
    if start_line > total {
        return Ok((
            format!(
                "(start_line {start_line} is beyond the end of the file; file has {total} lines)"
            ),
            format!("Read 0 lines · {rel}"),
        ));
    }
    let mut capped = false;
    let mut end = end_line.unwrap_or_else(|| start_line.saturating_add(READ_DEFAULT_LINES - 1));
    if end < start_line {
        return Err("end_line must be greater than or equal to start_line".to_owned());
    }
    if end.saturating_sub(start_line) + 1 > READ_MAX_LINES {
        end = start_line + READ_MAX_LINES - 1;
        capped = true;
    }
    let end = end.min(total);
    let width = end.to_string().len().max(2);
    let mut out = String::new();
    for (offset, line) in lines[start_line - 1..end].iter().enumerate() {
        let number = start_line + offset;
        let line = truncate_chars(line, 2000);
        out.push_str(&format!("{number:>width$}: {line}\n"));
    }
    let count = end - start_line + 1;
    if end < total {
        out.push_str(&format!(
            "\n[showing lines {start_line}-{end} of {total}; {} more line(s) below]",
            total - end
        ));
    }
    if capped {
        out.push_str("\n[window capped at 400 lines; request another range to continue]");
    }
    Ok((out, format!("Read {count} line(s) · {rel}")))
}

/// One sorted directory entry.
struct DirEntryInfo {
    name: String,
    path: PathBuf,
    is_dir: bool,
    is_symlink: bool,
}

fn sorted_entries(dir: &Path) -> Result<Vec<DirEntryInfo>, String> {
    let read_dir = fs::read_dir(dir).map_err(|error| format!("cannot list directory: {error}"))?;
    let mut entries = Vec::new();
    for entry in read_dir.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == ".DS_Store" {
            continue;
        }
        let path = entry.path();
        let file_type = match entry.file_type() {
            Ok(file_type) => file_type,
            Err(_) => continue,
        };
        entries.push(DirEntryInfo {
            name,
            path,
            is_dir: file_type.is_dir(),
            is_symlink: file_type.is_symlink(),
        });
    }
    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| {
                a.name
                    .to_ascii_lowercase()
                    .cmp(&b.name.to_ascii_lowercase())
            })
            .then_with(|| a.name.cmp(&b.name))
    });
    Ok(entries)
}

/// List a bounded directory tree.
pub fn list_directory(
    start: &Path,
    depth: usize,
    limit: usize,
) -> Result<(String, usize, bool), String> {
    let mut lines = Vec::new();
    let mut truncated = false;
    walk_list(start, depth, 0, limit, &mut lines, &mut truncated)?;
    let count = lines.len();
    let mut output = if lines.is_empty() {
        "(empty directory)".to_owned()
    } else {
        lines.join("\n")
    };
    if truncated {
        output.push_str(&format!("\n[listing truncated at {limit} entries]"));
    }
    Ok((output, count, truncated))
}

fn walk_list(
    dir: &Path,
    remaining_depth: usize,
    indent: usize,
    limit: usize,
    lines: &mut Vec<String>,
    truncated: &mut bool,
) -> Result<(), String> {
    for entry in sorted_entries(dir)? {
        if lines.len() >= limit {
            *truncated = true;
            return Ok(());
        }
        let pad = "  ".repeat(indent);
        if entry.is_symlink {
            lines.push(format!("{pad}{}@", entry.name));
        } else if entry.is_dir {
            let heavy = HEAVY_DIRS.contains(&entry.name.as_str());
            if remaining_depth <= 1 || heavy {
                let reason = if heavy { " (not descended)" } else { "" };
                lines.push(format!("{pad}{}/{reason}", entry.name));
            } else {
                lines.push(format!("{pad}{}/", entry.name));
                walk_list(
                    &entry.path,
                    remaining_depth - 1,
                    indent + 1,
                    limit,
                    lines,
                    truncated,
                )?;
            }
        } else {
            lines.push(format!("{pad}{}", entry.name));
        }
    }
    Ok(())
}

/// Collected files for find/search.
pub struct CollectedFiles {
    pub files: Vec<PathBuf>,
    pub truncated: bool,
}

fn collect_files(root: &Path) -> Result<CollectedFiles, String> {
    let mut files = Vec::new();
    let mut visited = 0usize;
    let mut truncated = false;
    collect_files_inner(root, 0, &mut visited, &mut files, &mut truncated)?;
    Ok(CollectedFiles { files, truncated })
}

fn collect_files_inner(
    dir: &Path,
    depth: usize,
    visited: &mut usize,
    files: &mut Vec<PathBuf>,
    truncated: &mut bool,
) -> Result<(), String> {
    if depth > WALK_MAX_DEPTH {
        *truncated = true;
        return Ok(());
    }
    let entries = sorted_entries(dir)?;
    for entry in entries {
        if *visited >= WALK_MAX_ENTRIES {
            *truncated = true;
            return Ok(());
        }
        *visited += 1;
        if entry.is_symlink {
            continue;
        }
        if entry.is_dir {
            if HEAVY_DIRS.contains(&entry.name.as_str()) {
                continue;
            }
            collect_files_inner(&entry.path, depth + 1, visited, files, truncated)?;
        } else {
            files.push(entry.path);
        }
    }
    Ok(())
}

/// Find files matching a prepared glob matcher.
pub fn find_files(
    root: &Path,
    search_dir: &Path,
    matcher: &GlobMatcher,
    name_only: bool,
) -> Result<(String, usize, bool), String> {
    let collected = collect_files(search_dir)?;
    let mut results = Vec::new();
    let mut truncated = collected.truncated;
    for file in collected.files {
        let candidate = if name_only {
            file.file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default()
        } else {
            file.strip_prefix(search_dir)
                .unwrap_or(&file)
                .to_string_lossy()
                .replace('\\', "/")
        };
        if matcher.is_match(&candidate) {
            let display = file
                .strip_prefix(root)
                .unwrap_or(&file)
                .to_string_lossy()
                .replace('\\', "/");
            results.push(display);
            if results.len() >= 200 {
                truncated = true;
                break;
            }
        }
    }
    if results.is_empty() {
        return Ok(("(no files matched)".to_owned(), 0, truncated));
    }
    let count = results.len();
    let mut output = results.join("\n");
    if truncated {
        output.push_str("\n[results truncated]");
    }
    Ok((output, count, truncated))
}

/// Search UTF-8 text files line by line.
pub fn search_text(
    root: &Path,
    search_dir: &Path,
    regex: &Regex,
    glob: Option<&GlobMatcher>,
    glob_name_only: bool,
    max_results: usize,
) -> Result<(String, usize, bool), String> {
    let collected = collect_files(search_dir)?;
    let mut truncated = collected.truncated;
    let mut results = Vec::new();
    'outer: for file in collected.files {
        if let Some(matcher) = glob {
            let candidate = if glob_name_only {
                file.file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default()
            } else {
                file.strip_prefix(search_dir)
                    .unwrap_or(&file)
                    .to_string_lossy()
                    .replace('\\', "/")
            };
            if !matcher.is_match(&candidate) {
                continue;
            }
        }
        let Ok(meta) = fs::metadata(&file) else {
            continue;
        };
        if !meta.is_file() || meta.len() > SEARCH_MAX_FILE_BYTES {
            continue;
        }
        let Ok(bytes) = fs::read(&file) else {
            continue;
        };
        if bytes.iter().take(4096).any(|byte| *byte == 0) {
            continue;
        }
        let content = String::from_utf8_lossy(&bytes);
        let display = file
            .strip_prefix(root)
            .unwrap_or(&file)
            .to_string_lossy()
            .replace('\\', "/");
        for (index, line) in content.lines().enumerate() {
            if regex.is_match(line) {
                let snippet = truncate_chars(&sanitize_keep_tabs(line.trim()), 300);
                results.push(format!("{display}:{}: {snippet}", index + 1));
                if results.len() >= max_results {
                    truncated = true;
                    break 'outer;
                }
            }
        }
    }
    if results.is_empty() {
        return Ok(("(no matches found)".to_owned(), 0, truncated));
    }
    let count = results.len();
    let mut output = results.join("\n");
    if truncated {
        output.push_str("\n[results truncated]");
    }
    Ok((output, count, truncated))
}

/// Build a matcher for a glob pattern. Patterns without `/` match file names
/// at any depth; patterns with `/` match relative paths.
pub fn compile_glob(pattern: &str) -> Result<(GlobMatcher, bool), String> {
    if pattern.trim().is_empty() {
        return Err("pattern must not be empty".to_owned());
    }
    if pattern.len() > 256 {
        return Err("pattern is too long".to_owned());
    }
    let name_only = !pattern.contains('/');
    let glob = globset::GlobBuilder::new(pattern)
        .literal_separator(true)
        .backslash_escape(true)
        .build()
        .map_err(|error| format!("invalid glob pattern: {error}"))?;
    Ok((glob.compile_matcher(), name_only))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diff_counts_changes_and_handles_new_files() {
        let info = diff_text("a\nb\nc\n", "a\nB\nc\nd\n", "src/lib.rs");
        assert_eq!(info.added, 2);
        assert_eq!(info.removed, 1);
        assert!(info.preview.contains("--- a/src/lib.rs"));
        assert!(info.preview.contains("+++ b/src/lib.rs"));
        let new = diff_text("", "hello\n", "new.txt");
        assert_eq!(new.added, 1);
        assert!(new.preview.contains("--- /dev/null"));
    }

    #[test]
    fn diff_preview_strips_escape_sequences_and_bounds_size() {
        let old = "safe\n";
        let new = format!("safe\n\u{1b}]52;c;evil\u{07}{}\n", "x".repeat(30_000));
        let info = diff_text(old, &new, "a.txt");
        assert!(!info.preview.contains('\u{1b}'));
        assert!(info.preview.chars().count() <= 24_000);
    }

    #[test]
    fn read_window_numbers_lines_and_notes_truncation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        fs::write(&path, "one\ntwo\nthree\nfour\n").unwrap();
        let (out, summary) = read_window(&path, "a.txt", 2, Some(3)).unwrap();
        assert!(out.contains("2: two"));
        assert!(out.contains("3: three"));
        assert!(!out.contains("one"));
        assert!(out.contains("1 more line(s) below"));
        assert_eq!(summary, "Read 2 line(s) · a.txt");
    }

    #[test]
    fn read_window_preserves_tabs_and_strips_escapes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tab.rs");
        fs::write(
            &path,
            "fn main() {\n\tprintln!(\"\u{1b}[31mhi\u{1b}[0m\");\n}\n",
        )
        .unwrap();
        let (out, _) = read_window(&path, "tab.rs", 1, None).unwrap();
        assert!(out.contains("\tprintln!"));
        assert!(!out.contains('\u{1b}'));
    }

    #[test]
    fn read_window_caps_large_ranges_and_handles_empty_or_binary() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("many.txt");
        let content: String = (0..500)
            .map(|i| format!("line {i}"))
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        fs::write(&path, content).unwrap();
        let (out, _) = read_window(&path, "many.txt", 1, Some(500)).unwrap();
        assert!(out.contains("400: line 399"));
        assert!(!out.contains("401: line 400"));
        assert!(out.contains("window capped at 400 lines"));
        let empty = dir.path().join("empty.txt");
        fs::write(&empty, "").unwrap();
        assert_eq!(
            read_window(&empty, "empty.txt", 1, None).unwrap().0,
            "(empty file)"
        );
        let binary = dir.path().join("bin");
        fs::write(&binary, [0u8, 1, 2, 3]).unwrap();
        assert!(read_window(&binary, "bin", 1, None)
            .unwrap_err()
            .contains("binary"));
    }

    #[test]
    fn glob_compilation_semantics() {
        let (m, name_only) = compile_glob("*.rs").unwrap();
        assert!(name_only);
        assert!(m.is_match("main.rs"));
        let (m, name_only) = compile_glob("src/**/*.rs").unwrap();
        assert!(!name_only);
        assert!(m.is_match("src/main.rs"));
        assert!(m.is_match("src/nested/lib.rs"));
        assert!(compile_glob("").is_err());
        assert!(compile_glob("[unclosed").is_err());
    }

    #[test]
    fn list_find_and_search_skip_heavy_dirs_and_respect_limits() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("src/nested")).unwrap();
        fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
        fs::create_dir_all(root.join("target")).unwrap();
        fs::write(root.join("src/main.rs"), "fn main() { let needle = 1; }\n").unwrap();
        fs::write(root.join("src/nested/lib.rs"), "pub fn needle() {}\n").unwrap();
        fs::write(root.join("node_modules/pkg/index.js"), "needle\n").unwrap();
        fs::write(root.join("target/out.rs"), "needle\n").unwrap();
        fs::write(root.join("README.md"), "needle in docs\n").unwrap();

        let (listing, count, _) = list_directory(root, 2, 100).unwrap();
        assert!(count > 0);
        assert!(listing.contains("src/"));
        assert!(listing.contains("main.rs"));
        assert!(listing.contains("target/ (not descended)"));
        assert!(!listing.contains("node_modules/pkg/index.js"));

        let (matcher, name_only) = compile_glob("*.rs").unwrap();
        let (found, count, _) = find_files(root, root, &matcher, name_only).unwrap();
        assert_eq!(count, 2);
        assert!(found.contains("src/main.rs"));
        assert!(found.contains("src/nested/lib.rs"));
        assert!(!found.contains("target/out.rs"));

        let regex = Regex::new("needle").unwrap();
        let (hits, count, _) = search_text(root, root, &regex, None, false, 100).unwrap();
        assert_eq!(count, 3);
        assert!(hits.contains("src/main.rs:1:"));
        assert!(hits.contains("README.md:1:"));
        assert!(!hits.contains("node_modules"));

        let (glob, name_only) = compile_glob("*.rs").unwrap();
        let (hits, count, _) = search_text(root, root, &regex, Some(&glob), name_only, 1).unwrap();
        assert_eq!(count, 1);
        assert!(hits.contains("results truncated"));
    }
}
