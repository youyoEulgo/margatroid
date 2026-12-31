use super::*;
use std::ops::Range;

pub(super) struct Search {
    focus: FocusHandle,
    hint: &'static str,
    text: String,
    // Internal positions are UTF-8 byte boundaries; native input uses UTF-16.
    anchor: usize,
    caret: usize,
    marked: Option<Range<usize>>,
    line: Option<(ShapedLine, Point<Pixels>)>,
    scroll: Pixels,
}

fn bytes(text: &str, range: Range<usize>) -> Range<usize> {
    let offset = |units: usize| {
        let mut n = 0;
        for (i, c) in text.char_indices() {
            n += c.len_utf16();
            if n > units {
                return i;
            }
        }
        text.len()
    };
    offset(range.start)..offset(range.end.max(range.start))
}

impl Search {
    pub(super) fn new(cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle(),
            hint: "Search",
            text: String::new(),
            anchor: 0,
            caret: 0,
            marked: None,
            line: None,
            scroll: px(0.),
        }
    }

    pub(super) fn field(cx: &mut Context<Self>, hint: &'static str, value: &str) -> Self {
        Self {
            hint,
            text: value.to_owned(),
            caret: value.len(),
            anchor: value.len(),
            ..Self::new(cx)
        }
    }
    pub(super) fn clear(&mut self, cx: &mut Context<Self>) {
        self.set_text("", cx);
    }
    pub(super) fn set_text(&mut self, value: &str, cx: &mut Context<Self>) {
        self.text = value.to_owned();
        self.anchor = value.len();
        self.caret = value.len();
        self.marked = None;
        self.line = None;
        cx.notify();
    }
    pub(super) fn text(&self) -> &str {
        &self.text
    }

    fn selection(&self) -> Range<usize> {
        self.anchor.min(self.caret)..self.anchor.max(self.caret)
    }

    fn utf16(&self, r: Range<usize>) -> Range<usize> {
        let start = self.text[..r.start].encode_utf16().count();
        start..start + self.text[r].encode_utf16().count()
    }

    fn index(&self, x: Pixels) -> usize {
        self.line.as_ref().map_or(0, |(line, origin)| {
            line.closest_index_for_x(x - origin.x).min(self.text.len())
        })
    }

    fn edit(
        &mut self,
        range: Range<usize>,
        input: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = input.replace(['\n', '\r', '\t', '\u{2028}', '\u{2029}'], " ");
        self.caret = range.start + input.len();
        self.anchor = self.caret;
        self.marked = None;
        if self.text[range.clone()] == input {
            window.notify_text_selection_changed(&self.focus);
            window.refresh();
            return;
        }
        self.text.replace_range(range, &input);
        self.line = None;
        window.notify_text_input_changed(&self.focus);
        cx.notify();
    }

    fn move_to(&mut self, pos: usize, extend: bool, window: &mut Window) {
        self.caret = pos;
        if !extend {
            self.anchor = pos;
        }
        window.notify_text_selection_changed(&self.focus);
        window.refresh();
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // Leave printable keys and composition navigation to the platform.
        if self.marked.is_some() {
            return;
        }
        let mods = event.keystroke.modifiers;
        let key = event.keystroke.key.as_str();
        let mut r = self.selection();
        let prev = self.text.floor_char_boundary(self.caret.saturating_sub(1));
        let next = self.text.ceil_char_boundary(self.caret + 1);
        match (mods.platform || (mods.control && !mods.alt), key) {
            (true, "a") => {
                self.anchor = 0;
                self.move_to(self.text.len(), true, window);
            }
            (true, "v") => {
                if let Some(item) = cx.read_from_clipboard() {
                    self.paste(item, window, cx);
                }
            }
            (true, "c" | "x") if !r.is_empty() => {
                cx.write_to_clipboard(ClipboardItem::new_string(self.text[r.clone()].to_owned()));
                if key == "x" {
                    self.edit(r, "", window, cx);
                }
            }
            (false, "backspace" | "delete") => {
                if r.is_empty() {
                    if key == "backspace" {
                        r.start = prev;
                    } else {
                        r.end = next;
                    }
                }
                self.edit(r, "", window, cx);
            }
            (false, "escape") if !self.text.is_empty() => {
                self.edit(0..self.text.len(), "", window, cx)
            }
            (false, "escape" | "enter") => window.blur(cx),
            (shortcut, "left" | "right" | "home" | "end") => {
                let collapse = !mods.shift && !r.is_empty();
                let pos = match key {
                    "home" => 0,
                    "end" => self.text.len(),
                    "left" if shortcut => 0,
                    "right" if shortcut => self.text.len(),
                    "left" if collapse => r.start,
                    "right" if collapse => r.end,
                    "left" => prev,
                    _ => next,
                };
                self.move_to(pos, mods.shift, window);
            }
            _ => return,
        }
        cx.stop_propagation();
        window.prevent_default();
    }
}

impl EntityInputHandler for Search {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let r = bytes(&self.text, range);
        *adjusted = Some(self.utf16(r.clone()));
        Some(self.text[r].to_owned())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.utf16(self.selection()),
            reversed: self.caret < self.anchor,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.clone().map(|r| self.utf16(r))
    }

    fn unmark_text(&mut self, window: &mut Window, _: &mut Context<Self>) {
        self.marked = None;
        window.refresh();
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let r = range
            .map(|r| bytes(&self.text, r))
            .or_else(|| self.marked.clone())
            .unwrap_or_else(|| self.selection());
        self.edit(r, text, window, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let r = range
            .map(|r| bytes(&self.text, r))
            .or_else(|| self.marked.clone())
            .unwrap_or_else(|| self.selection());
        let start = r.start;
        self.edit(r, text, window, cx);
        if !text.is_empty() {
            self.marked = Some(start..self.caret);
            if let Some(selected) = selected {
                let relative = bytes(&self.text[start..self.caret], selected);
                self.anchor = start + relative.start;
                self.caret = start + relative.end;
            }
        }
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let (line, origin) = self.line.as_ref()?;
        let r = bytes(&self.text, range);
        let x = line.x_for_index(r.start);
        Some(Bounds::new(
            point(origin.x + x, origin.y),
            size(
                (line.x_for_index(r.end) - x).max(px(1.)),
                bounds.size.height,
            ),
        ))
    }

    fn character_index_for_point(
        &mut self,
        p: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.text[..self.index(p.x)].encode_utf16().count())
    }
}

impl Render for Search {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus.is_focused(window);
        if !focused {
            self.marked = None;
        }
        let empty = self.text.is_empty();
        let text: SharedString = if empty {
            self.hint.into()
        } else {
            self.text.clone().into()
        };
        let mut run = window.text_style().to_run(text.len());
        run.color = rgb(if empty { MUTED } else { TEXT }).into();
        let line = window.text_system().shape_line(text, px(12.), &[run], None);
        let view = cx.entity();
        let focus = self.focus.clone();
        let field = canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                window.handle_input(&focus, ElementInputHandler::new(bounds, view.clone()), cx);
                window.with_content_mask(Some(ContentMask { bounds }), |window| {
                    view.update(cx, |this, cx| {
                        let width = (bounds.size.width - px(1.)).max(px(0.));
                        let caret = line.x_for_index(this.caret);
                        this.scroll = if focused && !empty {
                            this.scroll
                                .min(caret)
                                .min(line.width() - width)
                                .max(caret - width)
                                .max(px(0.))
                        } else {
                            px(0.)
                        };
                        let origin = point(bounds.origin.x - this.scroll, bounds.origin.y);
                        let height = bounds.size.height;
                        let rect = |r: Range<usize>, h| {
                            let x = line.x_for_index(r.start);
                            Bounds::new(
                                point(origin.x + x, origin.y + height - h),
                                size((line.x_for_index(r.end) - x).max(px(1.)), h),
                            )
                        };
                        if focused {
                            if !this.selection().is_empty() {
                                window
                                    .paint_quad(fill(rect(this.selection(), height), rgb(SELECT)));
                            }
                            if let Some(r) = this.marked.clone() {
                                window.paint_quad(fill(rect(r, px(1.)), rgb(BLUE)));
                            }
                        }
                        let _ = line.paint(origin, height, TextAlign::Left, None, window, cx);
                        if focused && this.selection().is_empty() {
                            window.paint_quad(fill(rect(this.selection(), height), rgb(TEXT)));
                        }
                        this.line = Some((line, origin));
                    });
                });
            },
        )
        .flex_1()
        .h(px(16.));

        row()
            .id(self.hint)
            .debug_selector(|| {
                if self.hint == "Search" {
                    "search-field".to_owned()
                } else {
                    self.hint.to_owned()
                }
            })
            .track_focus(&self.focus)
            .size_full()
            .rounded(px(3.))
            .bg(rgb(BASE))
            .border_1()
            .border_color(rgb(if focused { BLUE } else { BORDER }))
            .pl(px(6.))
            .cursor_text()
            .on_key_down(cx.listener(Self::key))
            .on_mouse_down_out(cx.listener(|this, _, window, cx| {
                if this.focus.is_focused(window) {
                    window.blur(cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, window, cx| {
                    window.focus(&this.focus, cx);
                    this.marked = None;
                    this.move_to(this.index(e.position.x), e.modifiers.shift, window);
                    cx.stop_propagation();
                }),
            )
            .child(field)
            .when(!empty, |el| {
                el.child(
                    row()
                        .id("clear-search")
                        .justify_center()
                        .w(px(20.))
                        .h_full()
                        .cursor_pointer()
                        .text_color(rgb(MUTED))
                        .hover(|s| s.text_color(rgb(TEXT)))
                        .child("×")
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| {
                                window.focus(&this.focus, cx);
                                this.edit(0..this.text.len(), "", window, cx);
                                cx.stop_propagation();
                            }),
                        ),
                )
            })
    }
}
