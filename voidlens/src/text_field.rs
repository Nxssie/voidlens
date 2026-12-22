//! A one-line text field. GPUI 0.2.2 ships none, so this is the smallest one the market forms
//! need: focus by click, typing, a caret that moves, backspace and delete, paste with Ctrl+V from
//! GPUI's clipboard, Ctrl+A to select the whole value (then type, paste, delete, copy or cut it),
//! and a masked mode for passwords and tokens.
//!
//! The editing rules live in [`TextState`], apart from the element, so they are tested without a
//! window. The field consumes every key it receives, so typing in it never reaches the window's
//! own shortcuts (the collection's type-to-filter).

use crate::desktop::*;
use gpui::{prelude::*, *};

/// The text and the caret, as a byte offset that always sits on a character boundary.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TextState {
    text: String,
    caret: usize,
    max_chars: usize,
    /// Ctrl+A selected the whole value: the next edit replaces it and a move drops it.
    all_selected: bool,
}

impl TextState {
    pub fn new(max_chars: usize) -> Self {
        Self {
            text: String::new(),
            caret: 0,
            max_chars,
            all_selected: false,
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    #[cfg(test)]
    pub fn caret(&self) -> usize {
        self.caret
    }

    pub fn set(&mut self, text: &str) {
        self.text.clear();
        self.caret = 0;
        self.insert(text);
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.caret = 0;
        self.all_selected = false;
    }

    /// Select the whole value, if there is one.
    pub fn select_all(&mut self) {
        self.all_selected = !self.text.is_empty();
        self.caret = self.text.len();
    }

    pub fn all_selected(&self) -> bool {
        self.all_selected
    }

    /// Drop the selection along with what it covered; true when there was one.
    fn take_selection(&mut self) -> bool {
        let had = self.all_selected;
        if had {
            self.clear();
        }
        had
    }

    /// Insert at the caret. Line breaks and other control characters are dropped, so a pasted
    /// token with a trailing newline arrives as one line, and nothing grows past `max_chars`.
    pub fn insert(&mut self, input: &str) {
        self.take_selection();
        let room = self.max_chars.saturating_sub(self.text.chars().count());
        let kept = input
            .chars()
            .filter(|c| !c.is_control())
            .take(room)
            .collect::<String>();
        self.text.insert_str(self.caret, &kept);
        self.caret += kept.len();
    }

    fn previous(&self) -> Option<usize> {
        self.text[..self.caret]
            .char_indices()
            .last()
            .map(|(i, _)| i)
    }

    fn next(&self) -> Option<usize> {
        self.text[self.caret..]
            .chars()
            .next()
            .map(|c| self.caret + c.len_utf8())
    }

    pub fn backspace(&mut self) {
        if self.take_selection() {
            return;
        }
        if let Some(start) = self.previous() {
            self.text.replace_range(start..self.caret, "");
            self.caret = start;
        }
    }

    pub fn delete(&mut self) {
        if self.take_selection() {
            return;
        }
        if let Some(end) = self.next() {
            self.text.replace_range(self.caret..end, "");
        }
    }

    /// With everything selected, Left lands at the start and Right at the end, as in a browser.
    pub fn left(&mut self) {
        if std::mem::take(&mut self.all_selected) {
            return self.home();
        }
        self.caret = self.previous().unwrap_or(0);
    }

    pub fn right(&mut self) {
        if std::mem::take(&mut self.all_selected) {
            return self.end();
        }
        self.caret = self.next().unwrap_or(self.caret);
    }

    pub fn home(&mut self) {
        self.all_selected = false;
        self.caret = 0;
    }

    pub fn end(&mut self) {
        self.all_selected = false;
        self.caret = self.text.len();
    }

    /// What is drawn either side of the caret. Masked text shows one dot per character, so the
    /// length is visible and the value is not.
    pub fn display(&self, masked: bool) -> (String, String) {
        let (before, after) = self.text.split_at(self.caret);
        if masked {
            (
                "•".repeat(before.chars().count()),
                "•".repeat(after.chars().count()),
            )
        } else {
            (before.to_owned(), after.to_owned())
        }
    }
}

/// What a field tells whoever holds it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldEvent {
    Changed,
    /// Enter was pressed.
    Submitted,
}

pub struct TextField {
    state: TextState,
    focus: FocusHandle,
    placeholder: SharedString,
    /// The placeholder in Spanish and English, drawn in the app's language.
    translated: Option<(&'static str, &'static str)>,
    masked: bool,
}

impl EventEmitter<FieldEvent> for TextField {}

impl Focusable for TextField {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TextField {
    pub fn new(placeholder: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        Self {
            state: TextState::new(256),
            focus: cx.focus_handle(),
            placeholder: placeholder.into(),
            translated: None,
            masked: false,
        }
    }

    /// A field whose placeholder follows the app's language, even after a switch.
    pub fn translated(es: &'static str, en: &'static str, cx: &mut Context<Self>) -> Self {
        let mut field = Self::new(es, cx);
        field.translated = Some((es, en));
        field
    }

    pub fn masked(mut self) -> Self {
        self.masked = true;
        self
    }

    pub fn max_chars(mut self, max: usize) -> Self {
        self.state.max_chars = max;
        self
    }

    pub fn text(&self) -> &str {
        self.state.text()
    }

    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.state.set(text);
        cx.notify();
    }

    /// Forget the value, for a password once it has been sent.
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.state.clear();
        cx.notify();
    }

    fn key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let modifiers = keystroke.modifiers;
        // Tab is left to travel; everything else stops here.
        if keystroke.key == "tab" {
            return;
        }
        cx.stop_propagation();
        let before = self.state.clone();
        if modifiers.control || modifiers.platform {
            match keystroke.key.as_str() {
                "v" => {
                    if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                        self.state.insert(&text);
                    }
                }
                // Copying a masked value would leak it, so only plain fields copy or cut.
                "c" | "x" if self.state.all_selected() && !self.masked => {
                    cx.write_to_clipboard(ClipboardItem::new_string(self.state.text().to_owned()));
                    if keystroke.key == "x" {
                        self.state.clear();
                    }
                }
                "u" => self.state.clear(),
                "a" => self.state.select_all(),
                "home" => self.state.home(),
                "e" | "end" => self.state.end(),
                _ => {}
            }
        } else {
            match keystroke.key.as_str() {
                "enter" => {
                    cx.emit(FieldEvent::Submitted);
                    return;
                }
                "backspace" => self.state.backspace(),
                "delete" => self.state.delete(),
                "left" => self.state.left(),
                "right" => self.state.right(),
                "home" => self.state.home(),
                "end" => self.state.end(),
                "escape" => self.state.end(),
                // AltGr arrives as Alt with the character it composed, which is how `@` is typed
                // on a Spanish layout, so only the composed character is read.
                key => {
                    if let Some(typed) = &keystroke.key_char {
                        self.state.insert(typed);
                    } else if key == "space" {
                        self.state.insert(" ");
                    }
                }
            }
        }
        if self.state.text() != before.text() {
            cx.emit(FieldEvent::Changed);
        }
        if self.state != before {
            cx.notify();
        }
    }
}

impl Render for TextField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus.is_focused(window);
        let (before, after) = self.state.display(self.masked);
        let empty = self.state.text().is_empty();
        let selected = focused && self.state.all_selected();
        let caret = div().flex_none().w(px(1.5)).h(px(15.)).bg(rgb(if focused {
            palette().gold
        } else {
            palette().well
        }));
        div()
            .id("text-field")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|field, _, window, cx| {
                    window.focus(&field.focus);
                    cx.notify()
                }),
            )
            .w_full()
            .h(px(38.))
            .flex()
            .items_center()
            .px(px(12.))
            .overflow_hidden()
            .cursor_text()
            .bg(rgb(palette().well))
            .border_1()
            .border_color(rgb(if focused {
                palette().platinum_dim
            } else {
                palette().rule_control
            }))
            .text_size(px(13.))
            .text_color(rgb(palette().platinum))
            .whitespace_nowrap()
            .map(|field| {
                if empty {
                    field.child(caret).child(
                        register(
                            match self.translated {
                                Some((es, en)) => SharedString::from(tr!(es, en)),
                                None => self.placeholder.clone(),
                            },
                            9.,
                            palette().platinum_deep,
                        )
                        .ml(px(6.)),
                    )
                } else if selected {
                    field.child(
                        div()
                            .flex_none()
                            .bg(rgb(palette().rule_control))
                            .child(before),
                    )
                } else {
                    field
                        .child(div().flex_none().child(before))
                        .child(caret)
                        .child(div().flex_none().child(after))
                }
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn typing_moves_the_caret_and_edits_at_it() {
        let mut state = TextState::new(64);
        state.insert("Ñandú");
        assert_eq!(state.caret(), "Ñandú".len());
        state.left();
        state.left();
        state.insert("x");
        assert_eq!(state.text(), "Ñanxdú");
        state.backspace();
        state.delete();
        assert_eq!(state.text(), "Ñanú");
        state.home();
        state.backspace();
        assert_eq!(state.text(), "Ñanú", "nothing before the start");
        state.delete();
        assert_eq!(state.text(), "anú");
        state.end();
        state.right();
        state.delete();
        assert_eq!(state.caret(), state.text().len());
    }

    #[::core::prelude::v1::test]
    fn select_all_is_replaced_or_cleared_by_the_next_edit() {
        let mut state = TextState::new(64);
        state.select_all();
        assert!(!state.all_selected(), "nothing to select in an empty field");
        state.insert("Rhino Prime");
        state.select_all();
        state.insert("N");
        assert_eq!((state.text(), state.caret()), ("N", 1));
        state.insert("ova");
        state.select_all();
        state.backspace();
        assert_eq!(state.text(), "");
        state.insert("Nova");
        state.select_all();
        state.delete();
        assert_eq!(state.text(), "");
        state.insert("Nova");
        state.select_all();
        state.left();
        assert_eq!((state.caret(), state.all_selected()), (0, false));
        state.insert("x");
        assert_eq!(
            state.text(),
            "xNova",
            "a move drops the selection, not the text"
        );
    }

    #[::core::prelude::v1::test]
    fn a_paste_is_one_line_and_bounded() {
        let mut state = TextState::new(8);
        state.insert("eyJ.abc\n\r\tdef");
        assert_eq!(state.text(), "eyJ.abcd");
        state.insert("more");
        assert_eq!(state.text(), "eyJ.abcd");
        state.set("  12 ");
        assert_eq!(state.text(), "  12 ");
        state.clear();
        assert_eq!((state.text(), state.caret()), ("", 0));
    }

    #[::core::prelude::v1::test]
    fn a_masked_field_shows_length_not_value() {
        let mut state = TextState::new(64);
        state.insert("contraseña");
        state.left();
        assert_eq!(state.display(true), ("•".repeat(9), "•".to_owned()));
        assert_eq!(
            state.display(false),
            ("contraseñ".to_owned(), "a".to_owned())
        );
    }
}
