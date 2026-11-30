//! Tracks open document contents so the server can report line counts.

use std::collections::HashMap;

use ropey::Rope;
use tower_lsp::lsp_types::{Position, TextDocumentContentChangeEvent, Url};

#[derive(Default)]
pub struct Documents {
    docs: HashMap<Url, Rope>,
}

/// Length of a line in chars, excluding its line break.
fn line_content_len(rope: &Rope, line: usize) -> usize {
    let slice = rope.line(line);
    let mut len = slice.len_chars();
    while len > 0 {
        let c = slice.char(len - 1);
        if matches!(c, '\n' | '\r') {
            len -= 1;
        } else {
            break;
        }
    }
    len
}

/// Converts an LSP position (UTF-16 units) to a char index, clamping.
fn to_char_idx(rope: &Rope, pos: Position) -> usize {
    let last = rope.len_lines().saturating_sub(1);
    let line = (pos.line as usize).min(last);
    let start = rope.line_to_char(line);
    let content = line_content_len(rope, line);
    let mut units = 0u32;
    let mut chars = 0usize;
    for c in rope.line(line).chars().take(content) {
        if units >= pos.character {
            break;
        }
        units += c.len_utf16() as u32;
        chars += 1;
    }
    start + chars
}

impl Documents {
    pub fn open(&mut self, uri: &Url, text: &str) {
        self.docs.insert(uri.clone(), Rope::from_str(text));
    }

    /// Applies LSP incremental changes in order; a change without range replaces the whole text.
    /// Positions are UTF-16 code units; out-of-range positions are clamped (never panic).
    /// Unknown uri: ignored.
    pub fn apply(&mut self, uri: &Url, changes: &[TextDocumentContentChangeEvent]) {
        let Some(rope) = self.docs.get_mut(uri) else {
            return;
        };
        for change in changes {
            match change.range {
                None => *rope = Rope::from_str(&change.text),
                Some(range) => {
                    let a = to_char_idx(rope, range.start);
                    let b = to_char_idx(rope, range.end);
                    let (a, b) = if a <= b { (a, b) } else { (b, a) };
                    rope.remove(a..b);
                    rope.insert(a, &change.text);
                }
            }
        }
    }

    pub fn close(&mut self, uri: &Url) {
        self.docs.remove(uri);
    }

    /// Lines as the editor gutter shows them ("a\nb\n" → 3, "" → 1).
    pub fn line_count(&self, uri: &Url) -> Option<u32> {
        self.docs.get(uri).map(|r| r.len_lines() as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tower_lsp::lsp_types::Range;

    fn uri() -> Url {
        Url::parse("file:///a.rs").unwrap()
    }
    fn change(sl: u32, sc: u32, el: u32, ec: u32, text: &str) -> TextDocumentContentChangeEvent {
        TextDocumentContentChangeEvent {
            range: Some(Range::new(Position::new(sl, sc), Position::new(el, ec))),
            range_length: None,
            text: text.into(),
        }
    }
    fn doc(text: &str) -> Documents {
        let mut d = Documents::default();
        d.open(&uri(), text);
        d
    }

    #[test]
    fn open_counts_lines() {
        assert_eq!(doc("a\nb\n").line_count(&uri()), Some(3));
        assert_eq!(doc("a").line_count(&uri()), Some(1));
        assert_eq!(doc("").line_count(&uri()), Some(1));
    }

    #[test]
    fn insert_newline_incremental() {
        let mut d = doc("ab");
        d.apply(&uri(), &[change(0, 1, 0, 1, "\n")]);
        assert_eq!(d.line_count(&uri()), Some(2));
    }

    #[test]
    fn delete_range_across_lines() {
        let mut d = doc("a\nb\nc");
        d.apply(&uri(), &[change(0, 1, 2, 0, "")]);
        assert_eq!(d.line_count(&uri()), Some(1));
    }

    #[test]
    fn full_replace_without_range() {
        let mut d = doc("a");
        d.apply(
            &uri(),
            &[TextDocumentContentChangeEvent {
                range: None,
                range_length: None,
                text: "1\n2\n3\n4".into(),
            }],
        );
        assert_eq!(d.line_count(&uri()), Some(4));
    }

    #[test]
    fn utf16_positions() {
        let mut d = doc("ğ😀x\n");
        d.apply(&uri(), &[change(0, 3, 0, 3, "\n")]);
        assert_eq!(d.docs[&uri()].to_string(), "ğ😀\nx\n");
    }

    #[test]
    fn out_of_range_is_clamped() {
        let mut d = doc("a\nb");
        d.apply(&uri(), &[change(99, 99, 99, 99, "z")]);
        assert_eq!(d.docs[&uri()].to_string(), "a\nbz");
    }

    #[test]
    fn crlf_counts_once() {
        assert_eq!(doc("a\r\nb").line_count(&uri()), Some(2));
    }

    #[test]
    fn unicode_separator_is_not_a_line_break() {
        let mut d = doc("a\u{2028}b\nc");
        assert_eq!(d.line_count(&uri()), Some(2));
        d.apply(&uri(), &[change(1, 0, 1, 0, "X")]);
        assert_eq!(d.docs[&uri()].to_string(), "a\u{2028}b\nXc");
    }

    #[test]
    fn close_forgets() {
        let mut d = doc("a");
        d.close(&uri());
        assert_eq!(d.line_count(&uri()), None);
    }

    #[test]
    fn unknown_uri_ignored() {
        let mut d = Documents::default();
        d.apply(&uri(), &[change(0, 0, 0, 0, "x")]);
        assert_eq!(d.line_count(&uri()), None);
    }
}
