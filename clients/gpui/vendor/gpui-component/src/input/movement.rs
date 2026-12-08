use gpui::{Context, Point, Window, point, px};

use crate::input::{
    InputState, MoveDown, MoveEnd, MoveHome, MoveLeft, MovePageDown, MovePageUp, MoveRight,
    MoveToBeginningOfParagraph, MoveToEnd, MoveToEndOfParagraph, MoveToNextWord,
    MoveToPreviousWord, MoveToStart, MoveUp, RopeExt as _, ScrollToBeginningOfDocument,
    ScrollToEndOfDocument, SelectPageDown, SelectPageUp, SelectToBeginningOfParagraph,
    SelectToEndOfParagraph,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum MoveDirection {
    Up,
    Down,
}

impl MoveDirection {
    /// The direction of a move by `lines` (negative for up).
    fn of(lines: isize) -> Self {
        if lines < 0 { Self::Up } else { Self::Down }
    }
}

impl InputState {
    /// Called after moving the cursor. Updates preferred_column if we know where the cursor now is.
    pub(super) fn update_preferred_column(&mut self) {
        let Some(last_layout) = &self.last_layout else {
            self.preferred_column = None;
            return;
        };

        let point = self.text.offset_to_point(self.cursor());
        let row = point.row.saturating_sub(last_layout.visible_range.start);
        let Some(line) = last_layout.lines.get(row) else {
            self.preferred_column = None;
            return;
        };

        let Some(pos) = line.position_for_index(point.column, last_layout.line_height) else {
            self.preferred_column = None;
            return;
        };

        self.preferred_column = Some((pos.x, point.column));
    }

    /// Move the cursor to the given offset.
    ///
    /// The offset is the UTF-8 offset.
    ///
    /// Ensure the offset use self.next_boundary or self.previous_boundary to get the correct offset.
    pub(crate) fn move_to(
        &mut self,
        offset: usize,
        direction: Option<MoveDirection>,
        cx: &mut Context<Self>,
    ) {
        let offset = offset.clamp(0, self.text.len());
        self.selected_range = (offset..offset).into();
        self.scroll_to(offset, direction, cx);
        self.pause_blink_cursor(cx);
        self.update_preferred_column();
        self.hide_context_menu(cx);
        self.clear_inline_completion(cx);
        cx.notify()
    }

    /// The offset `move_lines` display lines from the cursor (negative for up), keeping the
    /// preferred column where it can; None in a single-line input or before the first layout.
    fn vertical_target(&self, move_lines: isize) -> Option<usize> {
        if self.mode.is_single_line() {
            return None;
        }
        let last_layout = self.last_layout.as_ref()?;

        let offset = self.cursor();
        let mut display_point = self.text_wrapper.offset_to_display_point(offset);
        display_point.row = display_point.row.saturating_add_signed(move_lines);
        display_point.column = 0;
        let mut new_offset = self.text_wrapper.display_point_to_offset(display_point);

        if let Some((preferred_x, column)) = self.preferred_column {
            // Get display point again to update local_row.
            let mut next_display_point = self.text_wrapper.offset_to_display_point(new_offset);
            next_display_point.column = 0;
            let next_point = self.text_wrapper.display_point_to_point(next_display_point);
            let line_start_offset = self.text.line_start_offset(next_point.row);

            // If in visible range, prefer to use position to get column.
            if let Some(line) = last_layout.line(next_point.row) {
                if let Some(x) = line.closest_index_for_position(
                    Point {
                        x: preferred_x,
                        y: next_display_point.local_row * last_layout.line_height,
                    },
                    last_layout.line_height,
                ) {
                    new_offset = line_start_offset + x;
                }
            } else {
                // Not in visible range, use column directly.
                let max_line_len = self.text.slice_line(next_point.row).len();
                new_offset = line_start_offset + column.min(max_line_len);
            }
        }
        Some(new_offset)
    }

    /// Move the cursor vertically by one line (up or down) while preserving the column if possible.
    ///
    /// move_lines: Number of lines to move vertically (positive for down, negative for up).
    pub(super) fn move_vertical(
        &mut self,
        move_lines: isize,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(new_offset) = self.vertical_target(move_lines) else {
            return;
        };
        let was_preferred_column = self.preferred_column;
        self.pause_blink_cursor(cx);
        self.move_to(new_offset, Some(MoveDirection::of(move_lines)), cx);
        // Set back the preferred_column
        self.preferred_column = was_preferred_column;
        cx.notify();
    }

    /// Extend the selection `move_lines` display lines, as `move_vertical` moves the cursor.
    fn select_vertical(&mut self, move_lines: isize, cx: &mut Context<Self>) {
        let Some(new_offset) = self.vertical_target(move_lines) else {
            return;
        };
        let was_preferred_column = self.preferred_column;
        self.pause_blink_cursor(cx);
        self.select_to(new_offset, cx);
        self.scroll_to(new_offset, Some(MoveDirection::of(move_lines)), cx);
        self.preferred_column = was_preferred_column;
    }

    /// How many display lines one page moves.
    fn page_lines(&self) -> Option<isize> {
        let line_height = self.last_layout.as_ref()?.line_height;
        Some((self.input_bounds.size.height / line_height) as isize)
    }

    pub(super) fn left(&mut self, _: &MoveLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.pause_blink_cursor(cx);
        if self.selected_range.is_empty() {
            self.move_to(self.previous_boundary(self.cursor()), None, cx);
        } else {
            self.move_to(self.selected_range.start, None, cx)
        }
    }

    pub(super) fn right(&mut self, _: &MoveRight, _: &mut Window, cx: &mut Context<Self>) {
        self.pause_blink_cursor(cx);
        if self.selected_range.is_empty() {
            self.move_to(self.next_boundary(self.selected_range.end), None, cx);
        } else {
            self.move_to(self.selected_range.end, None, cx)
        }
    }

    pub(super) fn up(&mut self, action: &MoveUp, window: &mut Window, cx: &mut Context<Self>) {
        if self.handle_action_for_context_menu(Box::new(action.clone()), window, cx) {
            return;
        }

        if self.mode.is_single_line() {
            return;
        }

        if !self.selected_range.is_empty() {
            self.move_to(
                self.previous_boundary(self.selected_range.start.saturating_sub(1)),
                Some(MoveDirection::Up),
                cx,
            );
        }
        self.pause_blink_cursor(cx);
        self.move_vertical(-1, window, cx);
    }

    pub(super) fn down(&mut self, action: &MoveDown, window: &mut Window, cx: &mut Context<Self>) {
        if self.handle_action_for_context_menu(Box::new(action.clone()), window, cx) {
            return;
        }

        if self.mode.is_single_line() {
            return;
        }

        if !self.selected_range.is_empty() {
            self.move_to(
                self.next_boundary(self.selected_range.end.saturating_sub(1)),
                Some(MoveDirection::Down),
                cx,
            );
        }

        self.pause_blink_cursor(cx);
        self.move_vertical(1, window, cx);
    }

    pub(super) fn page_up(&mut self, _: &MovePageUp, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(lines) = self.page_lines() {
            self.move_vertical(-lines, window, cx);
        }
    }

    pub(super) fn page_down(
        &mut self,
        _: &MovePageDown,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(lines) = self.page_lines() {
            self.move_vertical(lines, window, cx);
        }
    }

    pub(super) fn select_page_up(&mut self, _: &SelectPageUp, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(lines) = self.page_lines() {
            self.select_vertical(-lines, cx);
        }
    }

    pub(super) fn select_page_down(
        &mut self,
        _: &SelectPageDown,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(lines) = self.page_lines() {
            self.select_vertical(lines, cx);
        }
    }

    /// Scroll to the top, leaving the caret and the selection where they are.
    pub(super) fn scroll_to_beginning_of_document(
        &mut self,
        _: &ScrollToBeginningOfDocument,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let x = self.scroll_handle.offset().x;
        self.update_scroll_offset(Some(point(x, px(0.))), cx);
    }

    /// Scroll to the bottom, leaving the caret and the selection where they are.
    pub(super) fn scroll_to_end_of_document(
        &mut self,
        _: &ScrollToEndOfDocument,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let x = self.scroll_handle.offset().x;
        // update_scroll_offset clamps this to the last page.
        self.update_scroll_offset(Some(point(x, -self.scroll_size.height)), cx);
    }

    /// AppKit's moveBackward: then moveToBeginningOfParagraph:, so a caret already at a
    /// paragraph's start goes to the start of the one before.
    fn beginning_of_paragraph_before_cursor(&self) -> usize {
        let offset = self.previous_boundary(self.cursor());
        self.text.line_start_offset(self.text.offset_to_point(offset).row)
    }

    /// AppKit's moveForward: then moveToEndOfParagraph:, so a caret already at a paragraph's
    /// end goes to the end of the one after.
    fn end_of_paragraph_after_cursor(&self) -> usize {
        let offset = self.next_boundary(self.cursor());
        self.text.line_end_offset(self.text.offset_to_point(offset).row)
    }

    pub(super) fn move_to_beginning_of_paragraph(
        &mut self,
        _: &MoveToBeginningOfParagraph,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let offset = self.beginning_of_paragraph_before_cursor();
        self.move_to(offset, Some(MoveDirection::Up), cx);
    }

    pub(super) fn move_to_end_of_paragraph(
        &mut self,
        _: &MoveToEndOfParagraph,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let offset = self.end_of_paragraph_after_cursor();
        self.move_to(offset, Some(MoveDirection::Down), cx);
    }

    pub(super) fn select_to_beginning_of_paragraph(
        &mut self,
        _: &SelectToBeginningOfParagraph,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let offset = self.beginning_of_paragraph_before_cursor();
        self.select_to(offset, cx);
        self.scroll_to(offset, Some(MoveDirection::Up), cx);
    }

    pub(super) fn select_to_end_of_paragraph(
        &mut self,
        _: &SelectToEndOfParagraph,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let offset = self.end_of_paragraph_after_cursor();
        self.select_to(offset, cx);
        self.scroll_to(offset, Some(MoveDirection::Down), cx);
    }

    pub(super) fn home(&mut self, _: &MoveHome, _: &mut Window, cx: &mut Context<Self>) {
        self.pause_blink_cursor(cx);
        let offset = self.start_of_line();
        self.move_to(offset, Some(MoveDirection::Up), cx);
    }

    pub(super) fn end(&mut self, _: &MoveEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.pause_blink_cursor(cx);
        let offset = self.end_of_line();
        self.move_to(offset, Some(MoveDirection::Down), cx);
    }

    pub(super) fn move_to_start(
        &mut self,
        _: &MoveToStart,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_to(0, None, cx);
    }

    pub(super) fn move_to_end(&mut self, _: &MoveToEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.text.len(), None, cx);
    }

    pub(super) fn move_to_previous_word(
        &mut self,
        _: &MoveToPreviousWord,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let offset = self.previous_start_of_word();
        self.move_to(offset, None, cx);
    }

    pub(super) fn move_to_next_word(
        &mut self,
        _: &MoveToNextWord,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let offset = self.next_end_of_word();
        self.move_to(offset, None, cx);
    }
}
