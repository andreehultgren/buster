use std::ops::Range;

use gpui::{
    App, AvailableSpace, Bounds, ClipboardItem, Context, CursorStyle, Element, ElementId,
    ElementInputHandler, Entity, EntityInputHandler, EventEmitter, FocusHandle, Focusable,
    GlobalElementId, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    PaintQuad, Pixels, Point, SharedString, Size, Style, TextAlign, TextRun, UTF16Selection,
    UnderlineStyle, Window, WrappedLine, actions, div, fill, point, prelude::*, px, relative, size,
};
use unicode_segmentation::UnicodeSegmentation;

use crate::theme::Theme;

actions!(
    buster_text_input,
    [
        Backspace,
        Delete,
        DeleteWordLeft,
        DeleteWordRight,
        DeleteToLineStart,
        DeleteToLineEnd,
        Left,
        Right,
        Up,
        Down,
        WordLeft,
        WordRight,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        SelectWordLeft,
        SelectWordRight,
        SelectLineStart,
        SelectLineEnd,
        SelectToStart,
        SelectToEnd,
        SelectAll,
        LineStart,
        LineEnd,
        Home,
        End,
        Undo,
        Redo,
        InsertNewline,
        SubmitPrompt,
        ShowCharacterPalette,
        Paste,
        Cut,
        Copy,
    ]
);

#[derive(Clone, Debug)]
pub enum TextInputEvent {
    Submit(String),
}

struct ShapedParagraph {
    byte_start: usize,
    byte_end: usize,
    y_offset: Pixels,
    height: Pixels,
    wrapped_line: WrappedLine,
}

#[derive(Clone, Debug)]
struct UndoSnapshot {
    content: SharedString,
    selected_range: Range<usize>,
    selection_reversed: bool,
}

pub struct TextInput {
    focus_handle: FocusHandle,
    content: SharedString,
    placeholder: SharedString,
    selected_range: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
    last_paragraphs: Vec<ShapedParagraph>,
    last_bounds: Option<Bounds<Pixels>>,
    last_line_height: Pixels,
    min_lines: f32,
    is_selecting: bool,
    undo_stack: Vec<UndoSnapshot>,
    redo_stack: Vec<UndoSnapshot>,
}

impl EventEmitter<TextInputEvent> for TextInput {}

impl TextInput {
    pub fn new(placeholder: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            content: "".into(),
            placeholder: placeholder.into(),
            selected_range: 0..0,
            selection_reversed: false,
            marked_range: None,
            last_paragraphs: Vec::new(),
            last_bounds: None,
            last_line_height: px(21.0),
            min_lines: 2.0,
            is_selecting: false,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
        }
    }

    pub fn new_single_line(placeholder: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        let mut input = Self::new(placeholder, cx);
        input.min_lines = 1.0;
        input
    }

    pub fn clear(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.content = "".into();
        self.selected_range = 0..0;
        self.selection_reversed = false;
        self.marked_range = None;
        self.last_paragraphs.clear();
        self.is_selecting = false;
        self.undo_stack.clear();
        self.redo_stack.clear();
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.content = text.to_string().into();
        let end = self.content.len();
        self.selected_range = end..end;
        self.selection_reversed = false;
        self.marked_range = None;
        self.last_paragraphs.clear();
        self.is_selecting = false;
        self.undo_stack.clear();
        self.redo_stack.clear();
        cx.notify();
    }

    pub fn set_placeholder(
        &mut self,
        placeholder: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) {
        self.placeholder = placeholder.into();
        cx.notify();
    }

    pub fn text_snapshot(&self) -> String {
        self.content.to_string()
    }

    pub fn submit_current(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.content.to_string();
        if text.trim().is_empty() {
            return;
        }
        self.clear(window, cx);
        cx.emit(TextInputEvent::Submit(text));
    }

    fn left(&mut self, _: &Left, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.previous_boundary(self.cursor_offset()), window, cx);
        } else {
            self.move_to(self.selected_range.start, window, cx);
        }
    }

    fn right(&mut self, _: &Right, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.next_boundary(self.selected_range.end), window, cx);
        } else {
            self.move_to(self.selected_range.end, window, cx);
        }
    }

    fn move_up(&mut self, _: &Up, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(current_position) = self.position_for_index(self.cursor_offset()) {
            let target_y = current_position.y - self.last_line_height;
            if target_y < px(0.0) {
                self.move_to(0, window, cx);
            } else {
                let target_index = self.index_for_local_position(point(
                    current_position.x,
                    target_y + self.last_line_height * 0.5,
                ));
                self.move_to(target_index, window, cx);
            }
        } else {
            self.move_to(0, window, cx);
        }
    }

    fn move_down(&mut self, _: &Down, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(current_position) = self.position_for_index(self.cursor_offset()) {
            let target_y = current_position.y + self.last_line_height;
            let total_height = self
                .last_paragraphs
                .last()
                .map(|paragraph| paragraph.y_offset + paragraph.height)
                .unwrap_or(self.last_line_height);
            if target_y >= total_height {
                self.move_to(self.content.len(), window, cx);
            } else {
                let target_index = self.index_for_local_position(point(
                    current_position.x,
                    target_y + self.last_line_height * 0.5,
                ));
                self.move_to(target_index, window, cx);
            }
        } else {
            self.move_to(self.content.len(), window, cx);
        }
    }

    fn word_left(&mut self, _: &WordLeft, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.previous_word_boundary(self.cursor_offset());
        self.move_to(target, window, cx);
    }

    fn word_right(&mut self, _: &WordRight, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.next_word_boundary(self.cursor_offset());
        self.move_to(target, window, cx);
    }

    fn select_left(&mut self, _: &SelectLeft, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.previous_boundary(self.cursor_offset()), window, cx);
    }

    fn select_right(&mut self, _: &SelectRight, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.next_boundary(self.cursor_offset()), window, cx);
    }

    fn select_up(&mut self, _: &SelectUp, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(current_position) = self.position_for_index(self.cursor_offset()) {
            let target_y = current_position.y - self.last_line_height;
            let target_index = if target_y < px(0.0) {
                0
            } else {
                self.index_for_local_position(point(
                    current_position.x,
                    target_y + self.last_line_height * 0.5,
                ))
            };
            self.select_to(target_index, window, cx);
        } else {
            self.select_to(0, window, cx);
        }
    }

    fn select_down(&mut self, _: &SelectDown, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(current_position) = self.position_for_index(self.cursor_offset()) {
            let target_y = current_position.y + self.last_line_height;
            let total_height = self
                .last_paragraphs
                .last()
                .map(|paragraph| paragraph.y_offset + paragraph.height)
                .unwrap_or(self.last_line_height);
            let target_index = if target_y >= total_height {
                self.content.len()
            } else {
                self.index_for_local_position(point(
                    current_position.x,
                    target_y + self.last_line_height * 0.5,
                ))
            };
            self.select_to(target_index, window, cx);
        } else {
            self.select_to(self.content.len(), window, cx);
        }
    }

    fn select_word_left(
        &mut self,
        _: &SelectWordLeft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = self.previous_word_boundary(self.cursor_offset());
        self.select_to(target, window, cx);
    }

    fn select_word_right(
        &mut self,
        _: &SelectWordRight,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = self.next_word_boundary(self.cursor_offset());
        self.select_to(target, window, cx);
    }

    fn select_line_start(
        &mut self,
        _: &SelectLineStart,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = self.line_start_offset(self.cursor_offset());
        self.select_to(target, window, cx);
    }

    fn select_line_end(&mut self, _: &SelectLineEnd, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.line_end_offset(self.cursor_offset());
        self.select_to(target, window, cx);
    }

    fn select_to_start(&mut self, _: &SelectToStart, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(0, window, cx);
    }

    fn select_to_end(&mut self, _: &SelectToEnd, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.content.len(), window, cx);
    }

    fn select_all(&mut self, _: &SelectAll, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, window, cx);
        self.select_to(self.content.len(), window, cx);
    }

    fn line_start(&mut self, _: &LineStart, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.line_start_offset(self.cursor_offset());
        self.move_to(target, window, cx);
    }

    fn line_end(&mut self, _: &LineEnd, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.line_end_offset(self.cursor_offset());
        self.move_to(target, window, cx);
    }

    fn home(&mut self, _: &Home, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, window, cx);
    }

    fn end(&mut self, _: &End, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.content.len(), window, cx);
    }

    fn undo(&mut self, _: &Undo, window: &mut Window, cx: &mut Context<Self>) {
        let Some(previous) = self.undo_stack.pop() else {
            return;
        };
        self.redo_stack.push(UndoSnapshot {
            content: self.content.clone(),
            selected_range: self.selected_range.clone(),
            selection_reversed: self.selection_reversed,
        });
        self.content = previous.content;
        self.selected_range = previous.selected_range;
        self.selection_reversed = previous.selection_reversed;
        self.marked_range = None;
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn redo(&mut self, _: &Redo, window: &mut Window, cx: &mut Context<Self>) {
        let Some(next) = self.redo_stack.pop() else {
            return;
        };
        self.undo_stack.push(UndoSnapshot {
            content: self.content.clone(),
            selected_range: self.selected_range.clone(),
            selection_reversed: self.selection_reversed,
        });
        self.content = next.content;
        self.selected_range = next.selected_range;
        self.selection_reversed = next.selection_reversed;
        self.marked_range = None;
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn insert_newline(&mut self, _: &InsertNewline, window: &mut Window, cx: &mut Context<Self>) {
        self.replace_text_in_range(None, "\n", window, cx);
    }

    fn submit_prompt(&mut self, _: &SubmitPrompt, window: &mut Window, cx: &mut Context<Self>) {
        self.submit_current(window, cx);
    }

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let previous = self.previous_boundary(self.cursor_offset());
            if self.cursor_offset() == previous {
                return;
            }
            self.select_to(previous, window, cx);
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let next = self.next_boundary(self.cursor_offset());
            if self.cursor_offset() == next {
                return;
            }
            self.select_to(next, window, cx);
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    fn delete_word_left(
        &mut self,
        _: &DeleteWordLeft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.selected_range.is_empty() {
            let target = self.previous_word_boundary(self.cursor_offset());
            if self.cursor_offset() == target {
                return;
            }
            self.select_to(target, window, cx);
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    fn delete_word_right(
        &mut self,
        _: &DeleteWordRight,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.selected_range.is_empty() {
            let target = self.next_word_boundary(self.cursor_offset());
            if self.cursor_offset() == target {
                return;
            }
            self.select_to(target, window, cx);
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    fn delete_to_line_start(
        &mut self,
        _: &DeleteToLineStart,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.selected_range.is_empty() {
            let cursor = self.cursor_offset();
            let start = self.line_start_offset(cursor);
            let target = if start == cursor {
                self.previous_boundary(cursor)
            } else {
                start
            };
            if cursor == target {
                return;
            }
            self.select_to(target, window, cx);
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    fn delete_to_line_end(
        &mut self,
        _: &DeleteToLineEnd,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.selected_range.is_empty() {
            let cursor = self.cursor_offset();
            let end = self.line_end_offset(cursor);
            let target = if end == cursor {
                self.next_boundary(cursor)
            } else {
                end
            };
            if cursor == target {
                return;
            }
            self.select_to(target, window, cx);
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle, cx);
        self.is_selecting = true;
        window.request_virtual_keyboard();

        let target_index = self.index_for_mouse_position(event.position);
        if event.click_count >= 3 {
            let start = self.line_start_offset(target_index);
            let end = self.line_end_offset(target_index);
            self.selected_range = start..end;
            self.selection_reversed = false;
            self.is_selecting = false;
            window.notify_text_selection_changed(&self.focus_handle);
            cx.notify();
        } else if event.click_count == 2 {
            let (start, end) = self.word_range_at(target_index);
            self.selected_range = start..end;
            self.selection_reversed = false;
            self.is_selecting = false;
            window.notify_text_selection_changed(&self.focus_handle);
            cx.notify();
        } else if event.modifiers.shift {
            self.select_to(target_index, window, cx);
        } else {
            self.move_to(target_index, window, cx);
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _window: &mut Window, _cx: &mut Context<Self>) {
        self.is_selecting = false;
    }

    fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_selecting {
            let target_index = self.index_for_mouse_position(event.position);
            self.select_to(target_index, window, cx);
        }
    }

    fn show_character_palette(
        &mut self,
        _: &ShowCharacterPalette,
        window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        window.show_character_palette();
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
            self.replace_text_in_range(None, &normalized, window, cx);
        }
    }

    fn copy(&mut self, _: &Copy, _window: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_string(),
            ));
        }
    }

    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_string(),
            ));
            self.replace_text_in_range(None, "", window, cx);
        }
    }

    fn move_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        self.selected_range = offset..offset;
        self.selection_reversed = false;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn line_start_offset(&self, offset: usize) -> usize {
        self.content[..offset]
            .rfind('\n')
            .map(|index| index + 1)
            .unwrap_or(0)
    }

    fn line_end_offset(&self, offset: usize) -> usize {
        self.content[offset..]
            .find('\n')
            .map(|delta| offset + delta)
            .unwrap_or(self.content.len())
    }

    fn previous_word_boundary(&self, offset: usize) -> usize {
        if offset == 0 {
            return 0;
        }
        let slice = &self.content[..offset];
        let mut chars: Vec<(usize, char)> = slice.char_indices().collect();
        while let Some(&(_, ch)) = chars.last() {
            if !ch.is_whitespace() {
                break;
            }
            chars.pop();
        }
        let Some(&(_, last_ch)) = chars.last() else {
            return 0;
        };
        let is_word = is_word_char(last_ch);
        while let Some(&(_, ch)) = chars.last() {
            if ch.is_whitespace() || is_word_char(ch) != is_word {
                break;
            }
            chars.pop();
        }
        chars
            .last()
            .map(|(idx, ch)| idx + ch.len_utf8())
            .unwrap_or(0)
    }

    fn next_word_boundary(&self, offset: usize) -> usize {
        if offset >= self.content.len() {
            return self.content.len();
        }
        let slice = &self.content[offset..];
        let mut iter = slice.char_indices().peekable();
        while let Some(&(_, ch)) = iter.peek() {
            if !ch.is_whitespace() {
                break;
            }
            iter.next();
        }
        let Some(&(_, first_ch)) = iter.peek() else {
            return self.content.len();
        };
        let is_word = is_word_char(first_ch);
        while let Some(&(rel_idx, ch)) = iter.peek() {
            if ch.is_whitespace() || is_word_char(ch) != is_word {
                return offset + rel_idx;
            }
            iter.next();
        }
        self.content.len()
    }

    fn word_range_at(&self, offset: usize) -> (usize, usize) {
        if self.content.is_empty() {
            return (0, 0);
        }
        let clamped = offset.min(self.content.len());
        let start = self.previous_word_boundary(clamped);
        let end = self.next_word_boundary(start);
        if end >= clamped {
            (start, end)
        } else {
            (clamped, self.next_word_boundary(clamped))
        }
    }

    fn push_undo_snapshot(&mut self) {
        if self.undo_stack.len() >= 100 {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(UndoSnapshot {
            content: self.content.clone(),
            selected_range: self.selected_range.clone(),
            selection_reversed: self.selection_reversed,
        });
        self.redo_stack.clear();
    }

    fn cursor_offset(&self) -> usize {
        if self.selection_reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        }
    }

    fn select_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        if self.selection_reversed {
            self.selected_range.start = offset;
        } else {
            self.selected_range.end = offset;
        }
        if self.selected_range.end < self.selected_range.start {
            self.selection_reversed = !self.selection_reversed;
            self.selected_range = self.selected_range.end..self.selected_range.start;
        }
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn position_for_index(&self, byte_index: usize) -> Option<Point<Pixels>> {
        position_in_paragraphs(&self.last_paragraphs, byte_index, self.last_line_height)
    }

    fn index_for_mouse_position(&self, position: Point<Pixels>) -> usize {
        if self.content.is_empty() {
            return 0;
        }
        let Some(bounds) = self.last_bounds else {
            return 0;
        };
        if position.y < bounds.top() {
            return 0;
        }
        let local = point(position.x - bounds.left(), position.y - bounds.top());
        self.index_for_local_position(local)
    }

    fn index_for_local_position(&self, local: Point<Pixels>) -> usize {
        if self.content.is_empty() || self.last_paragraphs.is_empty() {
            return 0;
        }
        if local.y < px(0.0) {
            return 0;
        }
        for paragraph in &self.last_paragraphs {
            let paragraph_bottom = paragraph.y_offset + paragraph.height;
            if local.y <= paragraph_bottom {
                let relative_point = point(
                    local.x.max(px(0.0)),
                    (local.y - paragraph.y_offset).max(px(0.0)),
                );
                let local_index = match paragraph
                    .wrapped_line
                    .closest_index_for_position(relative_point, self.last_line_height)
                {
                    Ok(index) | Err(index) => index,
                };
                return (paragraph.byte_start + local_index).min(paragraph.byte_end);
            }
        }
        self.content.len()
    }

    fn offset_from_utf16(&self, offset: usize) -> usize {
        let mut utf8_offset = 0;
        let mut utf16_count = 0;
        for character in self.content.chars() {
            if utf16_count >= offset {
                break;
            }
            utf16_count += character.len_utf16();
            utf8_offset += character.len_utf8();
        }
        utf8_offset
    }

    fn offset_to_utf16(&self, offset: usize) -> usize {
        let mut utf16_offset = 0;
        let mut utf8_count = 0;
        for character in self.content.chars() {
            if utf8_count >= offset {
                break;
            }
            utf8_count += character.len_utf8();
            utf16_offset += character.len_utf16();
        }
        utf16_offset
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    fn range_from_utf16(&self, range_utf16: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(range_utf16.start)..self.offset_from_utf16(range_utf16.end)
    }

    fn previous_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .rev()
            .find_map(|(index, _)| (index < offset).then_some(index))
            .unwrap_or(0)
    }

    fn next_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .find_map(|(index, _)| (index > offset).then_some(index))
            .unwrap_or(self.content.len())
    }
}

impl EntityInputHandler for TextInput {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        actual_range.replace(self.range_to_utf16(&range));
        Some(self.content[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.selected_range),
            reversed: self.selection_reversed,
        })
    }

    fn set_selected_text_range(
        &mut self,
        range_utf16: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected_range = self.range_from_utf16(&range_utf16);
        self.selection_reversed = false;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn text_length_utf16(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.content.encode_utf16().count())
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.marked_range
            .as_ref()
            .map(|range| self.range_to_utf16(range))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.marked_range = None;
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|range_utf16| self.range_from_utf16(range_utf16))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());

        self.push_undo_snapshot();
        self.content =
            (self.content[0..range.start].to_owned() + new_text + &self.content[range.end..])
                .into();
        let cursor = range.start + new_text.len();
        self.selected_range = cursor..cursor;
        self.selection_reversed = false;
        self.marked_range.take();
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|range_utf16| self.range_from_utf16(range_utf16))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());

        self.content =
            (self.content[0..range.start].to_owned() + new_text + &self.content[range.end..])
                .into();
        if !new_text.is_empty() {
            self.marked_range = Some(range.start..range.start + new_text.len());
        } else {
            self.marked_range = None;
        }
        let insertion_start_utf16 = self.offset_to_utf16(range.start);
        let inserted_length_utf16 = new_text.encode_utf16().count();
        self.selected_range = new_selected_range_utf16
            .map(|selected| {
                self.range_from_utf16(
                    &(insertion_start_utf16 + selected.start.min(inserted_length_utf16)
                        ..insertion_start_utf16 + selected.end.min(inserted_length_utf16)),
                )
            })
            .unwrap_or_else(|| range.start + new_text.len()..range.start + new_text.len());
        self.selection_reversed = false;

        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let range = self.range_from_utf16(&range_utf16);
        let start_position = self.position_for_index(range.start)?;
        let end_position = self.position_for_index(range.end)?;
        Some(Bounds::from_corners(
            point(
                bounds.left() + start_position.x,
                bounds.top() + start_position.y,
            ),
            point(
                bounds.left() + end_position.x,
                bounds.top() + end_position.y + self.last_line_height,
            ),
        ))
    }

    fn selection_bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Vec<Bounds<Pixels>> {
        let range = self.range_from_utf16(&range_utf16);
        selection_rects_for_paragraphs(&self.last_paragraphs, range, bounds, self.last_line_height)
    }

    fn character_index_for_point(
        &mut self,
        position: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let local = self.last_bounds?.localize(&position)?;
        let utf8_index = self.index_for_local_position(local);
        Some(self.offset_to_utf16(utf8_index))
    }
}

struct MultilineTextElement {
    input: Entity<TextInput>,
}

struct MultilinePrepaintState {
    paragraphs: Vec<ShapedParagraph>,
    cursor: Option<PaintQuad>,
    selections: Vec<PaintQuad>,
    line_height: Pixels,
}

impl Element for MultilineTextElement {
    type RequestLayoutState = ();
    type PrepaintState = MultilinePrepaintState;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        _cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.0).into();
        let input_entity = self.input.clone();
        let layout_id = window.request_measured_layout(
            style,
            move |known_dimensions, available_space, window, cx| {
                let line_height = window.line_height();
                let input = input_entity.read(cx);
                let min_height = line_height * input.min_lines;
                let max_height = line_height * 7.0;
                let width = known_dimensions
                    .width
                    .unwrap_or_else(|| match available_space.width {
                        AvailableSpace::Definite(definite_width) => definite_width,
                        AvailableSpace::MinContent | AvailableSpace::MaxContent => px(660.0),
                    });
                let content = input.content.clone();
                let placeholder = input.placeholder.clone();
                let marked_range = input.marked_range.clone();
                let paragraphs = shape_paragraphs(
                    &content,
                    &placeholder,
                    marked_range.as_ref(),
                    width.max(px(40.0)),
                    line_height,
                    window,
                );
                let content_height = paragraphs
                    .last()
                    .map(|paragraph| paragraph.y_offset + paragraph.height)
                    .unwrap_or(min_height);
                let height = content_height.max(min_height).min(max_height);
                Size { width, height }
            },
        );
        (layout_id, ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let line_height = window.line_height();
        let input = self.input.read(cx);
        let content = input.content.clone();
        let placeholder = input.placeholder.clone();
        let selected_range = input.selected_range.clone();
        let cursor_index = input.cursor_offset();
        let marked_range = input.marked_range.clone();

        let paragraphs = shape_paragraphs(
            &content,
            &placeholder,
            marked_range.as_ref(),
            bounds.size.width.max(px(40.0)),
            line_height,
            window,
        );

        let (selections, cursor) = if selected_range.is_empty() {
            let cursor_local = if content.is_empty() {
                point(px(0.0), px(0.0))
            } else {
                position_in_paragraphs(&paragraphs, cursor_index, line_height)
                    .unwrap_or(point(px(0.0), px(0.0)))
            };
            let caret_top = bounds.top() + cursor_local.y + px(2.0);
            let caret_height = (line_height - px(4.0)).max(px(12.0));
            (
                Vec::new(),
                Some(fill(
                    Bounds::new(
                        point(bounds.left() + cursor_local.x, caret_top),
                        size(px(1.5), caret_height),
                    ),
                    Theme::text_primary(),
                )),
            )
        } else {
            let rects =
                selection_rects_for_paragraphs(&paragraphs, selected_range, bounds, line_height);
            let quads = rects
                .into_iter()
                .map(|rect| fill(rect, Theme::selection_bg()))
                .collect();
            (quads, None)
        };

        MultilinePrepaintState {
            paragraphs,
            cursor,
            selections,
            line_height,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus_handle = self.input.read(cx).focus_handle.clone();
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(bounds, self.input.clone()),
            cx,
        );

        for selection in prepaint.selections.drain(..) {
            window.paint_quad(selection);
        }

        for paragraph in &prepaint.paragraphs {
            let origin = point(bounds.left(), bounds.top() + paragraph.y_offset);
            let _ = paragraph.wrapped_line.paint(
                origin,
                prepaint.line_height,
                TextAlign::Left,
                Some(bounds),
                window,
                cx,
            );
        }

        if focus_handle.is_focused(window)
            && let Some(cursor) = prepaint.cursor.take()
        {
            window.paint_quad(cursor);
        }

        let paragraphs = std::mem::take(&mut prepaint.paragraphs);
        let line_height = prepaint.line_height;
        self.input.update(cx, |input, _cx| {
            input.last_paragraphs = paragraphs;
            input.last_bounds = Some(bounds);
            input.last_line_height = line_height;
        });
    }
}

fn shape_paragraphs(
    content: &SharedString,
    placeholder: &SharedString,
    marked_range: Option<&Range<usize>>,
    wrap_width: Pixels,
    line_height: Pixels,
    window: &Window,
) -> Vec<ShapedParagraph> {
    let style = window.text_style();
    let font_size = style.font_size.to_pixels(window.rem_size());
    let is_placeholder = content.is_empty();
    let source_text = if is_placeholder {
        placeholder.as_ref()
    } else {
        content.as_ref()
    };
    let text_color = if is_placeholder {
        Theme::text_subtle()
    } else {
        style.color
    };

    let mut paragraphs = Vec::new();
    let mut byte_offset = 0;
    let mut y_offset = px(0.0);

    for segment in source_text.split('\n') {
        let byte_start = byte_offset;
        let byte_end = byte_start + segment.len();
        let runs = build_segment_runs(
            segment.len(),
            byte_start,
            if is_placeholder { None } else { marked_range },
            style.font(),
            text_color,
        );
        let shaped = window
            .text_system()
            .shape_text(
                SharedString::from(segment.to_string()),
                font_size,
                &runs,
                Some(wrap_width),
                None,
            )
            .ok()
            .and_then(|mut lines| lines.drain(..).next());

        if let Some(wrapped_line) = shaped {
            let height = wrapped_line.size(line_height).height.max(line_height);
            paragraphs.push(ShapedParagraph {
                byte_start,
                byte_end,
                y_offset,
                height,
                wrapped_line,
            });
            y_offset += height;
        } else {
            y_offset += line_height;
        }

        byte_offset = byte_end + 1;
    }

    paragraphs
}

fn build_segment_runs(
    segment_len: usize,
    segment_byte_start: usize,
    marked_range: Option<&Range<usize>>,
    font: gpui::Font,
    color: gpui::Hsla,
) -> Vec<TextRun> {
    let base_run = TextRun {
        len: segment_len,
        font,
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    if segment_len == 0 {
        return vec![base_run];
    }
    let Some(marked) = marked_range else {
        return vec![base_run];
    };
    let segment_byte_end = segment_byte_start + segment_len;
    let overlap_start = marked.start.max(segment_byte_start);
    let overlap_end = marked.end.min(segment_byte_end);
    if overlap_start >= overlap_end {
        return vec![base_run];
    }
    let local_start = overlap_start - segment_byte_start;
    let local_end = overlap_end - segment_byte_start;
    vec![
        TextRun {
            len: local_start,
            ..base_run.clone()
        },
        TextRun {
            len: local_end - local_start,
            underline: Some(UnderlineStyle {
                color: Some(color),
                thickness: px(1.0),
                wavy: false,
            }),
            ..base_run.clone()
        },
        TextRun {
            len: segment_len - local_end,
            ..base_run
        },
    ]
    .into_iter()
    .filter(|run| run.len > 0)
    .collect()
}

fn position_in_paragraphs(
    paragraphs: &[ShapedParagraph],
    byte_index: usize,
    line_height: Pixels,
) -> Option<Point<Pixels>> {
    for paragraph in paragraphs {
        if byte_index >= paragraph.byte_start && byte_index <= paragraph.byte_end {
            let local_index = byte_index - paragraph.byte_start;
            let local_pos = paragraph
                .wrapped_line
                .position_for_index(local_index, line_height)
                .unwrap_or(point(px(0.0), px(0.0)));
            return Some(point(local_pos.x, paragraph.y_offset + local_pos.y));
        }
    }
    paragraphs.last().map(|paragraph| {
        let local_pos = paragraph
            .wrapped_line
            .position_for_index(paragraph.byte_end - paragraph.byte_start, line_height)
            .unwrap_or(point(px(0.0), px(0.0)));
        point(local_pos.x, paragraph.y_offset + local_pos.y)
    })
}

fn selection_rects_for_paragraphs(
    paragraphs: &[ShapedParagraph],
    selected_range: Range<usize>,
    bounds: Bounds<Pixels>,
    line_height: Pixels,
) -> Vec<Bounds<Pixels>> {
    let mut rects = Vec::new();
    for paragraph in paragraphs {
        let overlap_start = selected_range.start.max(paragraph.byte_start);
        let overlap_end = selected_range.end.min(paragraph.byte_end);
        let includes_newline =
            selected_range.end > paragraph.byte_end && selected_range.start <= paragraph.byte_end;
        if overlap_start > overlap_end || (overlap_start == overlap_end && !includes_newline) {
            continue;
        }
        let local_start = overlap_start - paragraph.byte_start;
        let local_end = overlap_end - paragraph.byte_start;
        let start_pos = paragraph
            .wrapped_line
            .position_for_index(local_start, line_height)
            .unwrap_or(point(px(0.0), px(0.0)));
        let end_pos = paragraph
            .wrapped_line
            .position_for_index(local_end, line_height)
            .unwrap_or(point(px(0.0), px(0.0)));

        if (start_pos.y - end_pos.y).abs() < px(0.5) {
            let right_x = if includes_newline {
                (end_pos.x + px(6.0)).min(bounds.size.width)
            } else {
                end_pos.x
            };
            rects.push(Bounds::from_corners(
                point(
                    bounds.left() + start_pos.x,
                    bounds.top() + paragraph.y_offset + start_pos.y,
                ),
                point(
                    bounds.left() + right_x,
                    bounds.top() + paragraph.y_offset + start_pos.y + line_height,
                ),
            ));
        } else {
            let mut row_y = start_pos.y;
            while row_y <= end_pos.y + px(0.5) {
                let left_x = if (row_y - start_pos.y).abs() < px(0.5) {
                    start_pos.x
                } else {
                    px(0.0)
                };
                let right_x = if (row_y - end_pos.y).abs() < px(0.5) {
                    if includes_newline {
                        (end_pos.x + px(6.0)).min(bounds.size.width)
                    } else {
                        end_pos.x
                    }
                } else {
                    bounds.size.width
                };
                rects.push(Bounds::from_corners(
                    point(
                        bounds.left() + left_x,
                        bounds.top() + paragraph.y_offset + row_y,
                    ),
                    point(
                        bounds.left() + right_x,
                        bounds.top() + paragraph.y_offset + row_y + line_height,
                    ),
                ));
                row_y += line_height;
            }
        }
    }
    rects
}

impl Focusable for TextInput {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for TextInput {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id(ElementId::Name(
                format!("buster-text-input-{:?}", cx.entity_id()).into(),
            ))
            .key_context("BusterTextInput")
            .track_focus(&self.focus_handle(cx))
            .cursor(CursorStyle::IBeam)
            .w_full()
            .text_size(px(14.0))
            .line_height(px(21.0))
            .text_color(Theme::text_primary())
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::delete_word_left))
            .on_action(cx.listener(Self::delete_word_right))
            .on_action(cx.listener(Self::delete_to_line_start))
            .on_action(cx.listener(Self::delete_to_line_end))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::move_up))
            .on_action(cx.listener(Self::move_down))
            .on_action(cx.listener(Self::word_left))
            .on_action(cx.listener(Self::word_right))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_up))
            .on_action(cx.listener(Self::select_down))
            .on_action(cx.listener(Self::select_word_left))
            .on_action(cx.listener(Self::select_word_right))
            .on_action(cx.listener(Self::select_line_start))
            .on_action(cx.listener(Self::select_line_end))
            .on_action(cx.listener(Self::select_to_start))
            .on_action(cx.listener(Self::select_to_end))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::line_start))
            .on_action(cx.listener(Self::line_end))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(cx.listener(Self::insert_newline))
            .on_action(cx.listener(Self::submit_prompt))
            .on_action(cx.listener(Self::show_character_palette))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::copy))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .child(MultilineTextElement { input: cx.entity() })
    }
}

fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}
