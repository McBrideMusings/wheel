use std::{char, ops::Range};

use gpui::{Context, Window};
use ropey::Rope;
use sum_tree::Bias;

use crate::{input::InputState, RopeExt as _};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CharType {
    /// a-z, A-Z, 0-9, _
    Word,
    /// '\t', ' ', '\u{00A0}' etc.
    Whitespace,
    /// \n, \r
    Newline,
    /// . , ; : ( ) [ ] { } ... or CJK characters: `汉`, `🎉` etc.
    Other,
}

impl From<char> for CharType {
    fn from(c: char) -> Self {
        match c {
            '_' => CharType::Word,
            c if c.is_ascii_alphanumeric() => CharType::Word,
            c if c == '\n' || c == '\r' => CharType::Newline,
            c if c.is_whitespace() => CharType::Whitespace,
            _ => CharType::Other,
        }
    }
}

impl CharType {
    /// Check if two CharTypes are connectable
    fn is_connectable(self, c: char) -> bool {
        let other = CharType::from(c);
        match (self, other) {
            (CharType::Word, CharType::Word) => true,
            (CharType::Whitespace, CharType::Whitespace) => true,
            _ => false,
        }
    }
}

impl InputState {
    /// Select the word at the given offset on double-click.
    ///
    /// The offset is the UTF-8 offset.
    pub(super) fn select_word(&mut self, offset: usize, _: &mut Window, cx: &mut Context<Self>) {
        let Some(range) = TextSelector::word_range(&self.text, offset) else {
            return;
        };

        self.selected_range = (range.start..range.end).into();
        self.selected_word_range = Some(self.selected_range);
        self.selecting_paragraphs = false;
        cx.notify()
    }

    /// Select the paragraph holding `offset` and its line break, on triple-click.
    pub(super) fn select_paragraph(&mut self, offset: usize, cx: &mut Context<Self>) {
        let range = TextSelector::paragraph_range(&self.text, offset);
        self.selected_range = range.into();
        self.selection_reversed = false;
        // Held like a double-click's word, so a drag before mouse-up extends it instead of shrinking it.
        self.selected_word_range = Some(self.selected_range);
        self.selecting_paragraphs = true;
        cx.notify()
    }

    /// Widen the selection to the whole paragraphs it touches, as a triple-click's drag does.
    pub(super) fn extend_to_paragraphs(&mut self) {
        let start = TextSelector::paragraph_range(&self.text, self.selected_range.start).start;
        // The paragraph holding the last selected character, so an end just past a line break
        // stays there.
        let last = self.previous_boundary(self.selected_range.end).max(start);
        let end = TextSelector::paragraph_range(&self.text, last).end.max(self.selected_range.end);
        self.selected_range = (start..end).into();
    }
}

struct TextSelector;
impl TextSelector {
    /// The paragraph at `offset`, with the line break that ends it when there is one.
    pub fn paragraph_range(text: &Rope, offset: usize) -> Range<usize> {
        let offset = text.clip_offset(offset, Bias::Left);
        let row = text.offset_to_point(offset).row;
        let start = text.line_start_offset(row);
        let end = text.line_end_offset(row);
        let end = if end < text.len() { end + text.char_at(end).map_or(0, char::len_utf8) } else { end };
        start..end
    }

    /// Select a word in the given text at the specified offset.
    ///
    /// The offset is the UTF-8 offset.
    ///
    /// Returns the start and end offsets of the selected word.
    pub fn word_range(text: &Rope, offset: usize) -> Option<Range<usize>> {
        let offset = text.clip_offset(offset, Bias::Left);
        let Some(char) = text.char_at(offset) else {
            return None;
        };

        let char_type = CharType::from(char);
        let mut start = offset;
        let mut end = offset + char.len_utf8();
        let prev_chars = text.chars_at(start).reversed().take(128);
        let next_chars = text.chars_at(end).take(128);

        for ch in prev_chars {
            if char_type.is_connectable(ch) {
                start -= ch.len_utf8();
            } else {
                break;
            }
        }

        for ch in next_chars {
            if char_type.is_connectable(ch) {
                end += ch.len_utf8();
            } else {
                break;
            }
        }

        Some(start..end)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ropey::Rope;

    #[test]
    fn test_char_type_from_char() {
        assert_eq!(CharType::from('a'), CharType::Word);
        assert_eq!(CharType::from('Z'), CharType::Word);
        assert_eq!(CharType::from('0'), CharType::Word);
        assert_eq!(CharType::from('_'), CharType::Word);
        assert_eq!(CharType::from('.'), CharType::Other);
        assert_eq!(CharType::from(','), CharType::Other);
        assert_eq!(CharType::from(';'), CharType::Other);
        assert_eq!(CharType::from('!'), CharType::Other);
        assert_eq!(CharType::from('?'), CharType::Other);
        assert_eq!(CharType::from('['), CharType::Other);
        assert_eq!(CharType::from('{'), CharType::Other);
        assert_eq!(CharType::from(' '), CharType::Whitespace);
        assert_eq!(CharType::from('\t'), CharType::Whitespace);
        assert_eq!(CharType::from('\u{00A0}'), CharType::Whitespace);
        assert_eq!(CharType::from('\n'), CharType::Newline);
        assert_eq!(CharType::from('\r'), CharType::Newline);
        assert_eq!(CharType::from('汉'), CharType::Other);
        assert_eq!(CharType::from('é'), CharType::Other);
    }

    #[test]
    fn test_paragraph_range() {
        let rope = Rope::from("one two\nthree\nfour");
        assert_eq!(TextSelector::paragraph_range(&rope, 4), 0..8);
        assert_eq!(TextSelector::paragraph_range(&rope, 10), 8..14);
        assert_eq!(TextSelector::paragraph_range(&rope, 16), 14..18);
        assert_eq!(TextSelector::paragraph_range(&rope, 18), 14..18);
    }

    #[gpui::test]
    fn test_drag_after_triple_click_keeps_the_paragraph(cx: &mut gpui::TestAppContext) {
        cx.update(crate::init);
        let (state, cx) = cx.add_window_view(|window, cx| {
            let mut state = InputState::new(window, cx).multi_line(true);
            state.set_value("hello world\nnext", window, cx);
            state
        });
        state.update(cx, |state, cx| {
            state.select_paragraph(3, cx);
            // A drag while the button is still down calls select_to with the pointer's offset.
            state.select_to(3, cx);
            assert_eq!((state.selected_range.start, state.selected_range.end), (0, 12));
        });
    }

    #[gpui::test]
    fn test_drag_after_triple_click_extends_by_paragraph(cx: &mut gpui::TestAppContext) {
        cx.update(crate::init);
        let (state, cx) = cx.add_window_view(|window, cx| {
            let mut state = InputState::new(window, cx).multi_line(true);
            state.set_value("hello world\nnext\nlast", window, cx);
            state
        });
        state.update(cx, |state, cx| {
            state.select_paragraph(3, cx);
            state.select_to(14, cx);
            assert_eq!((state.selected_range.start, state.selected_range.end), (0, 17));
            // Back to the first paragraph, the second leaves the selection.
            state.select_to(5, cx);
            assert_eq!((state.selected_range.start, state.selected_range.end), (0, 12));
        });
        state.update(cx, |state, cx| {
            state.select_paragraph(13, cx);
            state.select_to(3, cx);
            assert_eq!((state.selected_range.start, state.selected_range.end), (0, 17));
        });
    }

    #[gpui::test]
    fn test_scrolling_to_the_ends_leaves_the_caret(cx: &mut gpui::TestAppContext) {
        use gpui::{point, px};
        cx.update(crate::init);
        let text = (0..300).map(|i| format!("line {i}")).collect::<Vec<_>>().join("\n");
        let (state, cx) = cx.add_window_view(|window, cx| {
            let mut state = InputState::new(window, cx).multi_line(true);
            state.set_value(text.clone(), window, cx);
            state
        });
        cx.update(|window, cx| window.draw(cx).clear());
        state.update_in(cx, |state, window, cx| {
            state.move_to(40, None, cx);
            state.update_scroll_offset(Some(point(px(0.), px(-500.))), cx);
            assert_eq!(state.scroll_handle.offset().y, px(-500.), "the text does not overflow the window");
            state.scroll_to_end_of_document(&crate::input::ScrollToEndOfDocument, window, cx);
            let bottom = state.scroll_handle.offset().y;
            assert!(bottom < px(-500.), "End did not scroll down: {bottom:?}");
            assert_eq!(bottom, (state.input_bounds.size.height - state.scroll_size.height).min(px(0.)));
            state.scroll_to_beginning_of_document(&crate::input::ScrollToBeginningOfDocument, window, cx);
            assert_eq!(state.scroll_handle.offset().y, px(0.));
            assert_eq!((state.selected_range.start, state.selected_range.end), (40, 40), "the caret moved");
        });
    }

    #[test]
    fn test_word_range() {
        use indoc::indoc;

        let rope = Rope::from(indoc! {
            r#"
            test text:
            abcde 中文🎉 test
            hello[()]
            test_connector ____
            Rope
            "#
        });

        let tests = vec![
            (0, 0, Some("test")),
            (0, 4, Some(" ")),
            (1, 0, Some("abcde")),
            (1, 4, Some("abcde")),
            (1, 5, Some(" ")),
            (1, 6, Some("中")),
            (1, 9, Some("文")),
            (1, 13, Some("🎉")),
            (1, 20, Some("test")),
            (2, 5, Some("[")),
            (2, 6, Some("(")),
            (2, 7, Some(")")),
            (2, 8, Some("]")),
            (3, 5, Some("test_connector")),
            (3, 14, Some(" ")),
            (3, 16, Some("____")),
            (4, 0, Some("Rope")),
        ];

        for (line, column, expected) in tests {
            let line_start_offset = rope.line_start_offset(line);
            let offset = line_start_offset + column;
            let range = TextSelector::word_range(&rope, offset);

            let actual = range.map(|r| rope.slice(r).to_string());
            let expect = expected.map(|s| s.to_string());
            assert_eq!(actual, expect, "line {}, column {}", line, column);
        }
    }
}
