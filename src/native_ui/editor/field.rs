//! One-line text field.
use super::super::theme::{self, Theme, px};
use gpui::{prelude::*, *};
use std::ops::Range;

actions!(
    cut_field,
    [
        Backspace,
        Delete,
        Left,
        Right,
        SelectLeft,
        SelectRight,
        Home,
        End,
        SelectHome,
        SelectEnd,
        SelectAll,
        Copy,
        Cut,
        Paste
    ]
);

pub fn bind(cx: &mut App) {
    let on = Some("CutField");
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, on),
        KeyBinding::new("delete", Delete, on),
        KeyBinding::new("left", Left, on),
        KeyBinding::new("right", Right, on),
        KeyBinding::new("shift-left", SelectLeft, on),
        KeyBinding::new("shift-right", SelectRight, on),
        KeyBinding::new("home", Home, on),
        KeyBinding::new("end", End, on),
        KeyBinding::new("shift-home", SelectHome, on),
        KeyBinding::new("shift-end", SelectEnd, on),
        KeyBinding::new("ctrl-a", SelectAll, on),
        KeyBinding::new("ctrl-c", Copy, on),
        KeyBinding::new("ctrl-x", Cut, on),
        KeyBinding::new("ctrl-v", Paste, on),
    ]);
}

pub struct Field {
    text: String,
    /// Byte positions: where the selection began and where the cursor is.
    anchor: usize,
    cursor: usize,
    marked: Option<Range<usize>>,
    focus: FocusHandle,
    line: Option<ShapedLine>,
    bounds: Bounds<Pixels>,
    shift: Pixels,
    selecting: bool,
    pub light: bool,
    /// Cuántas letras caben.
    pub limit: usize,
}

impl Field {
    pub fn new(text: String, cx: &mut Context<Self>) -> Self {
        Self {
            anchor: text.len(),
            cursor: text.len(),
            text,
            marked: None,
            focus: cx.focus_handle(),
            line: None,
            bounds: Bounds::default(),
            shift: px(0.),
            selecting: false,
            light: false,
            limit: usize::MAX,
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn set(&mut self, text: String, cx: &mut Context<Self>) {
        (self.anchor, self.cursor) = (text.len(), text.len());
        self.text = text;
        self.marked = None;
        cx.notify();
    }

    pub fn focused(&self, window: &Window) -> bool {
        self.focus.is_focused(window)
    }

    pub fn focus_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        (self.anchor, self.cursor) = (0, self.text.len());
        window.focus(&self.focus);
        cx.notify();
    }

    fn range(&self) -> Range<usize> {
        self.anchor.min(self.cursor)..self.anchor.max(self.cursor)
    }

    fn before(&self, at: usize) -> usize {
        self.text[..at]
            .char_indices()
            .next_back()
            .map_or(0, |(i, _)| i)
    }

    fn after(&self, at: usize) -> usize {
        self.text[at..]
            .chars()
            .next()
            .map_or(at, |c| at + c.len_utf8())
    }

    fn go(&mut self, to: usize, select: bool, cx: &mut Context<Self>) {
        self.cursor = to;
        if !select {
            self.anchor = to;
        }
        cx.notify();
    }

    fn replace(&mut self, range: Range<usize>, text: &str, cx: &mut Context<Self>) {
        let kept = self.text.chars().count() - self.text[range.clone()].chars().count();
        let clean: String = text
            .chars()
            .filter(|c| !c.is_control())
            .take(self.limit.saturating_sub(kept))
            .collect();
        let end = range.start + clean.len();
        self.text.replace_range(range, &clean);
        self.marked = None;
        self.go(end, false, cx);
    }

    fn copy(&self, cx: &mut Context<Self>) {
        if !self.range().is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(self.text[self.range()].into()));
        }
    }

    fn index_at(&self, position: Point<Pixels>) -> usize {
        self.line.as_ref().map_or(0, |line| {
            line.closest_index_for_x(position.x - self.bounds.left() + self.shift)
                .min(self.text.len())
        })
    }

    fn to_utf16(&self, at: usize) -> usize {
        self.text[..at].encode_utf16().count()
    }

    fn byte_of(&self, at: usize) -> usize {
        let mut seen = 0;
        for (i, c) in self.text.char_indices() {
            if seen >= at {
                return i;
            }
            seen += c.len_utf16();
        }
        self.text.len()
    }

    fn bytes(&self, range: &Range<usize>) -> Range<usize> {
        self.byte_of(range.start)..self.byte_of(range.end)
    }
}

impl EntityInputHandler for Field {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.bytes(&range);
        *adjusted = Some(self.to_utf16(range.start)..self.to_utf16(range.end));
        Some(self.text[range].into())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let range = self.range();
        Some(UTF16Selection {
            range: self.to_utf16(range.start)..self.to_utf16(range.end),
            reversed: self.cursor < self.anchor,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked
            .as_ref()
            .map(|r| self.to_utf16(r.start)..self.to_utf16(r.end))
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.marked = None;
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Windows también envía Enter, Esc y Retroceso como caracteres.
        if !text.is_empty() && text.chars().all(char::is_control) {
            return;
        }
        let range = range
            .map(|r| self.bytes(&r))
            .or(self.marked.clone())
            .unwrap_or(self.range());
        self.replace(range, text, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range
            .map(|r| self.bytes(&r))
            .or(self.marked.clone())
            .unwrap_or(self.range());
        let start = range.start;
        self.replace(range, text, cx);
        self.marked = (self.cursor > start).then_some(start..self.cursor);
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let range = self.bytes(&range);
        let line = self.line.as_ref()?;
        let x = |i| bounds.left() + line.x_for_index(i) - self.shift;
        Some(Bounds::from_corners(
            point(x(range.start), bounds.top()),
            point(x(range.end), bounds.bottom()),
        ))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.to_utf16(self.index_at(point)))
    }
}

impl Render for Field {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let th = if self.light {
            Theme::light()
        } else {
            Theme::dark()
        };
        let entity = cx.entity();
        div()
            .key_context("CutField")
            .track_focus(&self.focus)
            .cursor(CursorStyle::IBeam)
            .size_full()
            .overflow_hidden()
            .on_action(cx.listener(|this, _: &Backspace, _, cx| {
                let range = this.range();
                let range = if range.is_empty() {
                    this.before(range.start)..range.start
                } else {
                    range
                };
                this.replace(range, "", cx);
            }))
            .on_action(cx.listener(|this, _: &Delete, _, cx| {
                let range = this.range();
                let range = if range.is_empty() {
                    range.start..this.after(range.start)
                } else {
                    range
                };
                this.replace(range, "", cx);
            }))
            .on_action(cx.listener(|this, _: &Left, _, cx| {
                let range = this.range();
                let to = if range.is_empty() {
                    this.before(range.start)
                } else {
                    range.start
                };
                this.go(to, false, cx);
            }))
            .on_action(cx.listener(|this, _: &Right, _, cx| {
                let range = this.range();
                let to = if range.is_empty() {
                    this.after(range.end)
                } else {
                    range.end
                };
                this.go(to, false, cx);
            }))
            .on_action(cx.listener(|this, _: &SelectLeft, _, cx| {
                this.go(this.before(this.cursor), true, cx);
            }))
            .on_action(cx.listener(|this, _: &SelectRight, _, cx| {
                this.go(this.after(this.cursor), true, cx);
            }))
            .on_action(cx.listener(|this, _: &Home, _, cx| this.go(0, false, cx)))
            .on_action(cx.listener(|this, _: &SelectHome, _, cx| this.go(0, true, cx)))
            .on_action(cx.listener(|this, _: &End, _, cx| this.go(this.text.len(), false, cx)))
            .on_action(cx.listener(|this, _: &SelectEnd, _, cx| this.go(this.text.len(), true, cx)))
            .on_action(cx.listener(|this, _: &SelectAll, _, cx| {
                this.anchor = 0;
                this.go(this.text.len(), true, cx);
            }))
            .on_action(cx.listener(|this, _: &Copy, _, cx| this.copy(cx)))
            .on_action(cx.listener(|this, _: &Cut, _, cx| {
                this.copy(cx);
                this.replace(this.range(), "", cx);
            }))
            .on_action(cx.listener(|this, _: &Paste, _, cx| {
                let text = cx.read_from_clipboard().and_then(|item| item.text());
                if let Some(text) = text {
                    this.replace(this.range(), &text, cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    window.focus(&this.focus);
                    if event.click_count > 1 {
                        this.anchor = 0;
                        this.go(this.text.len(), true, cx);
                    } else {
                        this.selecting = true;
                        let at = this.index_at(event.position);
                        this.go(at, event.modifiers.shift, cx);
                    }
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if this.selecting && event.pressed_button == Some(MouseButton::Left) {
                    let at = this.index_at(event.position);
                    this.go(at, true, cx);
                } else {
                    this.selecting = false;
                }
            }))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, cx| {
                        let (text, range, cursor, focus, old_shift) = {
                            let field = entity.read(cx);
                            (
                                field.text.clone(),
                                field.range(),
                                field.cursor,
                                field.focus.clone(),
                                field.shift,
                            )
                        };
                        let style = window.text_style();
                        let size = style.font_size.to_pixels(window.rem_size());
                        let run = TextRun {
                            len: text.len(),
                            font: style.font(),
                            color: th.text,
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        };
                        let line = window
                            .text_system()
                            .shape_line(text.into(), size, &[run], None);
                        let at = line.x_for_index(cursor);
                        let room = bounds.size.width - px(2.);
                        let shift = old_shift.max(at - room).min(at).max(gpui::px(0.));
                        let left = bounds.left() - shift;
                        let focused = focus.is_focused(window);
                        window.with_content_mask(Some(ContentMask { bounds }), |window| {
                            let box_at = |from: Pixels, width: Pixels| {
                                Bounds::new(
                                    point(left + from, bounds.center().y - size * 0.75),
                                    gpui::size(width, size * 1.5),
                                )
                            };
                            if focused && !range.is_empty() {
                                let from = line.x_for_index(range.start);
                                let width = line.x_for_index(range.end) - from;
                                window.paint_quad(fill(
                                    box_at(from, width),
                                    theme::hexa(theme::ACCENT, 0.35),
                                ));
                            }
                            let _ = line.paint(
                                point(left, bounds.center().y - size * 0.75),
                                size * 1.5,
                                window,
                                cx,
                            );
                            if focused {
                                window.paint_quad(fill(box_at(at, px(1.)), th.accent));
                            }
                        });
                        window.handle_input(
                            &focus,
                            ElementInputHandler::new(bounds, entity.clone()),
                            cx,
                        );
                        entity.update(cx, |field, _| {
                            field.line = Some(line);
                            field.bounds = bounds;
                            field.shift = shift;
                        });
                    },
                )
                .size_full(),
            )
    }
}
