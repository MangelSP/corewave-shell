//! Small text helpers for the transcript: wrapping and rough token counts.

use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// Splits `text` into lines no wider than `width` terminal columns.
///
/// Breaks at the last space when it can and inside a word when it must.
/// Blank lines and indentation survive, so code blocks stay readable.
pub fn wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut out = Vec::new();
    for raw in text.lines() {
        wrap_line(&raw.replace('\t', "    "), width, &mut out);
    }
    if out.is_empty() {
        out.push(String::new());
    }
    out
}

fn wrap_line(line: &str, width: usize, out: &mut Vec<String>) {
    let mut current = String::new();
    let mut current_width = 0;
    // Byte offset just after the last space in `current`.
    let mut last_break: Option<usize> = None;

    for ch in line.chars() {
        let char_width = ch.width().unwrap_or(0);
        if current_width + char_width > width && !current.is_empty() {
            if ch == ' ' {
                out.push(current.trim_end().to_owned());
                current.clear();
                current_width = 0;
                last_break = None;
                continue;
            }
            if let Some(index) = last_break {
                let tail = current.split_off(index);
                out.push(current.trim_end().to_owned());
                current = tail;
                current_width = current.width();
            } else {
                out.push(std::mem::take(&mut current));
                current_width = 0;
            }
            last_break = None;
        }
        current.push(ch);
        current_width += char_width;
        if ch == ' ' {
            last_break = Some(current.len());
        }
    }
    out.push(current);
}

/// Rough token estimate (about four characters per token). Good enough for
/// `/context`; the providers report the real numbers for `/cost`.
pub fn approx_tokens(chars: usize) -> usize {
    chars.div_ceil(4)
}

/// Shortens `text` to at most `max` characters, ending in an ellipsis.
pub fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let keep = max.saturating_sub(1);
    let mut shortened: String = text.chars().take(keep).collect();
    shortened.push('…');
    shortened
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_text_is_untouched() {
        assert_eq!(wrap("hello world", 20), ["hello world"]);
    }

    #[test]
    fn breaks_at_the_last_space() {
        assert_eq!(wrap("hello world foo", 11), ["hello world", "foo"]);
    }

    #[test]
    fn breaks_inside_a_word_that_does_not_fit() {
        assert_eq!(wrap("abcdefghij", 4), ["abcd", "efgh", "ij"]);
    }

    #[test]
    fn keeps_blank_lines_and_indentation() {
        assert_eq!(
            wrap("fn main() {\n\n    run();\n}", 40),
            ["fn main() {", "", "    run();", "}"]
        );
    }

    #[test]
    fn counts_wide_characters_by_columns() {
        // Each of these takes two columns.
        assert_eq!(wrap("日本語日本語", 6), ["日本語", "日本語"]);
    }

    #[test]
    fn never_returns_zero_lines() {
        assert_eq!(wrap("", 10), [""]);
    }

    #[test]
    fn a_zero_width_does_not_hang() {
        assert_eq!(wrap("ab", 0), ["a", "b"]);
    }

    #[test]
    fn tokens_round_up() {
        assert_eq!(approx_tokens(0), 0);
        assert_eq!(approx_tokens(1), 1);
        assert_eq!(approx_tokens(9), 3);
    }

    #[test]
    fn truncate_marks_the_cut() {
        assert_eq!(truncate("abcdef", 4), "abc…");
        assert_eq!(truncate("abc", 4), "abc");
    }
}
