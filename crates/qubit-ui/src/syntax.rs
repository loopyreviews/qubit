//! Syntax tokenizer for YAML manifests, Kubernetes pod logs, and `$ kubectl` commands,
//! using the exact `--code-*` color tokens from https://www.Qubit design system.

use crate::theme::{QubitTheme, alpha};
use gpui::{Hsla, SharedString, StyledText, HighlightStyle};
use std::ops::Range;

/// Tokenize one line of YAML into GPUI `StyledText` using Rex's exact obsidian code palette:
/// - Keys: `#8f9fff` (`--code-property`)
/// - Strings / quoted values: `#3dd68c` (`--ok`)
/// - Booleans / null / list markers: `#ff6e81` (`--code-keyword`)
/// - Numbers: `#ff8b5d` (`--code-function`)
/// - Comments: muted obsidian gray
/// - Punctuation (`:`, `-`): `#c0909c` (`--code-operator`)
/// Produce syntax highlight ranges for a single line of YAML, shifted by `offset`.
pub fn yaml_line_highlights_at(
    line: &str,
    offset: usize,
    t: &QubitTheme,
    out: &mut Vec<(Range<usize>, HighlightStyle)>,
) {
    let trimmed = line.trim_start();
    if trimmed.is_empty() {
        return;
    }

    let indent = line.len() - trimmed.len();
    if trimmed.starts_with('#') {
        out.push((
            (offset + indent)..(offset + line.len()),
            HighlightStyle {
                color: Some(t.obsidian_muted),
                ..Default::default()
            },
        ));
        return;
    }

    let mut local: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
    let mut pos = indent;
    let rest = &line[pos..];

    if let Some(after_dash) = rest.strip_prefix("- ") {
        local.push((
            pos..pos + 1,
            HighlightStyle {
                color: Some(t.code_op()),
                ..Default::default()
            },
        ));
        pos += 2;
        if let Some(colon_rel) = find_yaml_colon(after_dash) {
            push_key_value(&mut local, line, pos, pos + colon_rel, t);
        } else {
            push_value_highlight(&mut local, line, pos, line.len(), t);
        }
    } else if let Some(colon_rel) = find_yaml_colon(rest) {
        push_key_value(&mut local, line, pos, pos + colon_rel, t);
    } else {
        push_value_highlight(&mut local, line, pos, line.len(), t);
    }

    for (r, s) in local {
        out.push(((offset + r.start)..(offset + r.end), s));
    }
}

/// Build a full multi-line syntax-highlighted YAML document for drag-selectable display.
pub fn yaml_document_highlights(
    lines: &[String],
    t: &QubitTheme,
) -> (SharedString, Vec<(Range<usize>, HighlightStyle)>) {
    let mut doc = String::new();
    let mut highlights = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if i > 0 {
            doc.push('\n');
        }
        let offset = doc.len();
        doc.push_str(line);
        yaml_line_highlights_at(line, offset, t, &mut highlights);
    }
    (SharedString::from(doc), highlights)
}

pub fn highlight_yaml_line(line: &str, t: &QubitTheme) -> StyledText {
    let mut highlights = Vec::new();
    yaml_line_highlights_at(line, 0, t, &mut highlights);
    if highlights.is_empty() {
        StyledText::new(SharedString::from(line.to_string()))
    } else {
        StyledText::new(SharedString::from(line.to_string())).with_highlights(highlights)
    }
}

fn find_yaml_colon(s: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut in_single = false;
    let mut in_double = false;
    for i in 0..bytes.len() {
        match bytes[i] {
            b'\'' if !in_double => in_single = !in_single,
            b'"' if !in_single => in_double = !in_double,
            b':' if !in_single && !in_double => {
                if i + 1 == bytes.len() || bytes[i + 1] == b' ' || bytes[i + 1] == b'\t' {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

fn push_key_value(
    highlights: &mut Vec<(Range<usize>, HighlightStyle)>,
    line: &str,
    key_start: usize,
    colon_idx: usize,
    t: &QubitTheme,
) {
    if colon_idx > key_start {
        highlights.push((
            key_start..colon_idx,
            HighlightStyle {
                color: Some(t.code_prop()),
                ..Default::default()
            },
        ));
    }
    highlights.push((
        colon_idx..colon_idx + 1,
        HighlightStyle {
            color: Some(t.code_op()),
            ..Default::default()
        },
    ));
    let val_start = colon_idx + 1;
    if val_start < line.len() {
        let trimmed_start = line[val_start..]
            .find(|c: char| !c.is_whitespace())
            .map(|o| val_start + o);
        if let Some(vs) = trimmed_start {
            push_value_highlight(highlights, line, vs, line.len(), t);
        }
    }
}

fn push_value_highlight(
    highlights: &mut Vec<(Range<usize>, HighlightStyle)>,
    line: &str,
    start: usize,
    end: usize,
    t: &QubitTheme,
) {
    if start >= end {
        return;
    }
    let val = line[start..end].trim();
    let color: Hsla = if val == "true" || val == "false" || val == "null" || val == "~" {
        t.code_keyword()
    } else if val == "{}" || val == "[]" || val == "|" || val == ">" {
        t.code_op()
    } else if val.starts_with('"') || val.starts_with('\'') {
        t.code_ok()
    } else if val.chars().all(|c| c.is_ascii_digit() || c == '.' || c == '-')
        && val.chars().any(|c| c.is_ascii_digit())
    {
        t.code_fn()
    } else if val.starts_with("http://") || val.starts_with("https://") || val.contains('/') {
        t.code_var()
    } else {
        t.code_ok()
    };

    highlights.push((
        start..end,
        HighlightStyle {
            color: Some(color),
            ..Default::default()
        },
    ));
}

/// Highlight a single Kubernetes pod log line shifted by `offset`.
pub fn log_line_highlights_at(
    line: &str,
    offset: usize,
    t: &QubitTheme,
    out: &mut Vec<(Range<usize>, HighlightStyle)>,
) {
    let mut body_start = 0usize;

    // Detect leading ISO8601/RFC3339 timestamp (`2026-12-03T16:20:01.123456Z `)
    if line.len() > 20
        && line.as_bytes()[4] == b'-'
        && line.as_bytes()[7] == b'-'
        && (line.as_bytes()[10] == b'T' || line.as_bytes()[10] == b' ')
    {
        if let Some(sp) = line.find(' ') {
            out.push((
                offset..(offset + sp),
                HighlightStyle {
                    color: Some(t.obsidian_muted),
                    ..Default::default()
                },
            ));
            body_start = sp + 1;
        }
    }

    let body = &line[body_start..];
    let upper = body.to_ascii_uppercase();
    let line_color = if upper.contains("ERROR")
        || upper.contains("FATAL")
        || upper.contains("PANIC")
        || upper.contains("EXCEPTION")
        || upper.contains("FAIL")
    {
        Some(t.code_err())
    } else if upper.contains("WARN") {
        Some(t.code_fn())
    } else if upper.contains("INFO") {
        Some(t.obsidian_ink)
    } else if upper.contains("DEBUG") || upper.contains("TRACE") {
        Some(alpha(t.obsidian_ink, 0.6))
    } else {
        None
    };

    if let Some(color) = line_color {
        if body_start < line.len() {
            out.push((
                (offset + body_start)..(offset + line.len()),
                HighlightStyle {
                    color: Some(color),
                    ..Default::default()
                },
            ));
        }
    }
}

/// Build a full multi-line syntax-highlighted pod log document for drag-selectable display.
pub fn log_document_highlights(
    lines: &[String],
    t: &QubitTheme,
) -> (SharedString, Vec<(Range<usize>, HighlightStyle)>) {
    let mut doc = String::new();
    let mut highlights = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if i > 0 {
            doc.push('\n');
        }
        let offset = doc.len();
        doc.push_str(line);
        log_line_highlights_at(line, offset, t, &mut highlights);
    }
    (SharedString::from(doc), highlights)
}

/// Highlight a Kubernetes pod log line with severity detection (ERROR/WARN/INFO/DEBUG)
/// and muted RFC3339 timestamps.
pub fn highlight_log_line(line: &str, t: &QubitTheme) -> StyledText {
    let mut highlights = Vec::new();
    log_line_highlights_at(line, 0, t, &mut highlights);
    StyledText::new(SharedString::from(line.to_string())).with_highlights(highlights)
}

/// Highlight ranges for a `$ kubectl ...` command preview string.
pub fn cli_command_highlights(cmd: &str, t: &QubitTheme) -> Vec<(Range<usize>, HighlightStyle)> {
    let mut highlights: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
    let mut idx = 0usize;
    let mut word_i = 0usize;

    for part in cmd.split(' ') {
        let end = idx + part.len();
        if !part.is_empty() {
            let color = if part == "$" {
                Some(t.obsidian_muted)
            } else if word_i == 1 {
                Some(t.code_fn()) // kubectl
            } else if part.starts_with('-') {
                Some(t.code_prop()) // --namespace, -f, etc.
            } else if part.starts_with('\'') || part.starts_with('"') {
                Some(t.code_ok())
            } else if part == "|" || part == "&&" || part == ";" {
                Some(t.code_op())
            } else {
                Some(t.obsidian_ink)
            };
            if let Some(c) = color {
                highlights.push((
                    idx..end,
                    HighlightStyle {
                        color: Some(c),
                        ..Default::default()
                    },
                ));
            }
            word_i += 1;
        }
        idx = end + 1;
    }
    highlights
}

/// Highlight a `$ kubectl ...` command preview string just like Qubit's dark code blocks.
pub fn highlight_cli_command(cmd: &str, t: &QubitTheme) -> StyledText {
    StyledText::new(SharedString::from(cmd.to_string()))
        .with_highlights(cli_command_highlights(cmd, t))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Mode;

    #[test]
    fn yaml_colon_detection_handles_quoted_and_urls() {
        assert_eq!(find_yaml_colon("image: nginx:1.27"), Some(5));
        assert_eq!(find_yaml_colon("app.kubernetes.io/name: api"), Some(22));
        assert_eq!(find_yaml_colon("https://example.com"), None);
        assert_eq!(find_yaml_colon("metadata:"), Some(8));
    }

    #[test]
    fn highlights_produce_valid_styled_text() {
        let t = QubitTheme::new(Mode::Light);
        let _ = highlight_yaml_line("  replicas: 3", &t);
        let _ = highlight_yaml_line("  - name: api", &t);
        let _ = highlight_log_line("2026-12-03T16:20:01Z ERROR failed to dial", &t);
        let _ = highlight_cli_command("$ kubectl logs -f deploy/api -n prod", &t);
    }
}
