use super::*;
use crate::assembly::Slot;

fn action(id: &'static str, text: &'static str, primary: bool) -> Stateful<Div> {
    button(id, text, primary)
        .px(px(7.))
        .debug_selector(move || id.into())
}
impl Workbench {
    pub(super) fn schedule_controls(&self, cx: &Context<Self>) -> Div {
        let h = &self.editor.history;
        let mut bar = strip().bg(rgb(PANEL)).px_2().gap_1().h(px(32.));
        if self.loading {
            return bar.child(label("Working…"));
        }
        if self.editor.review.is_some() {
            return bar
                .child(label("Review changes"))
                .child(div().flex_1())
                .child(
                    action("back-draft", "Back", false).on_click(cx.listener(|v, _, _, cx| {
                        v.editor.review = None;
                        v.error = None;
                        cx.notify();
                    })),
                )
                .child(
                    action("apply-draft", "Apply", true)
                        .on_click(cx.listener(|v, _, _, cx| v.apply_draft(cx))),
                );
        }
        if self.editor.setup.busy() {
            return bar.child(label("Confirm or cancel the field edit first."));
        }
        for (id, text, redo, empty) in [
            ("undo-draft", "Undo", false, h.past.is_empty()),
            ("redo-draft", "Redo", true, h.future.is_empty()),
        ] {
            bar = bar.child(
                action(id, text, false)
                    .when(empty, |s| s.opacity(0.45).cursor_default())
                    .when(!empty, |s| {
                        s.on_click(cx.listener(move |v, _, _, cx| {
                            v.editor.setup.clear_input();
                            v.editor.history.step(redo);
                            v.editor.highlight = None;
                            v.error = None;
                            cx.notify();
                        }))
                    }),
            );
        }
        bar = bar.child(div().flex_1());
        if h.current.is_some() {
            bar = bar
                .child(
                    action("discard-draft", "Discard", false).on_click(cx.listener(
                        |v, _, _, cx| {
                            v.editor.reset(v.editor.index);
                            v.error = None;
                            cx.notify();
                        },
                    )),
                )
                .child(
                    action("preview-draft", "Review", true)
                        .on_click(cx.listener(|v, _, _, cx| v.preview_draft(cx))),
                );
        }
        bar
    }
    fn scroll_new_slot(&self) {
        if let Some(d) = &self.editor.history.current {
            self.editor
                .scroll
                .scroll_to_item(d.slots.len() - 1 + SLOT_OFFSET);
        }
    }
    pub(super) fn schedule_drop(&self, cx: &Context<Self>) -> Stateful<Div> {
        row()
            .id("drop-label")
            .debug_selector(|| "drop-label".into())
            .flex_none()
            .justify_center()
            .gap_2()
            .h(px(29.))
            .bg(rgb(PANEL))
            .child(icon(Icon::Clock, 0xe9cf7a))
            .child(label("Drop a Core Schedule here to mount"))
            .drag_over::<project::DragDefinition>(|s, _, _, _| s.bg(rgb(SELECT)))
            .on_drop(
                cx.listener(|v, item: &project::DragDefinition, _, cx| v.mount(item.0, None, cx)),
            )
    }
    pub(super) fn mount(&mut self, id: usize, slot: Option<usize>, cx: &mut Context<Self>) {
        let schedule = self
            .data
            .as_ref()
            .is_some_and(|w| w.definitions.get(id).is_some_and(|d| d.kind == "Schedule"));
        let index = self.editor.index;
        self.modify(cx, |d, w, a| {
            if !schedule && slot.is_none() {
                return Err("Drop a System on its destination schedule.".into());
            }
            let binding = bindings::resolve(w, &a.package, &a.file, id)?;
            if d.paths()
                .any(|p| crate::usages::lookup(w, index, p) == Some(id))
            {
                return Err(
                    "Already mounted in this composition. Move the existing row instead.".into(),
                );
            }
            d.add(binding, id, if schedule { None } else { slot })
        });
        if schedule && self.error.is_none() {
            self.editor.schedules_closed = false;
            self.scroll_new_slot();
        }
    }
    pub(super) fn slot_tools(
        &self,
        i: usize,
        slots: &[Slot],
        driver: bool,
        cx: &Context<Self>,
    ) -> Div {
        let mut tools = row().gap_1();
        for (id, glyph, j) in [
            ("slot-up", Icon::Up, i.checked_sub(1)),
            ("slot-down", Icon::Down, Some(i + 1)),
        ] {
            if let Some(j) = j
                && let Some(other) = slots.get(j)
                && !(driver && standard(&other.label))
            {
                tools = tools.child(
                    row()
                        .id((id, i))
                        .debug_selector(move || format!("{id}-{i}"))
                        .cursor_pointer()
                        .p_1()
                        .hover(|s| s.bg(rgb(HOVER)))
                        .child(icon(glyph, TEXT))
                        .on_click(cx.listener(move |v, _, _, cx| {
                            v.modify(cx, |d, _, _| d.shift(i, j, driver));
                            v.editor.scroll.scroll_to_item(j + SLOT_OFFSET);
                        })),
                );
            }
        }
        if slots[i].systems.is_empty() {
            tools = tools.child(
                row()
                    .id(("detach", i))
                    .debug_selector(move || format!("detach-{i}"))
                    .px_1()
                    .cursor_pointer()
                    .hover(|s| s.text_color(rgb(BAD)))
                    .child("Remove")
                    .on_click(cx.listener(move |v, _, _, cx| v.modify(cx, |d, _, _| d.detach(i)))),
            );
        }
        tools
    }
    pub(in crate::ui) fn usages(&self, w: &Workspace, id: usize, cx: &Context<Self>) -> Div {
        let uses = &w.usages.registrations[id];
        let mut list = col().flex_none().child(
            strip()
                .px_3()
                .gap_2()
                .child(icon(Icon::Clock, 0xe9cf7a))
                .child(format!("Saved registrations  ·  {}", uses.len())),
        );
        if uses.is_empty() {
            return list.child(label("No resolved registrations").px_3().py_1());
        }
        for (key, u) in uses.iter().enumerate() {
            let (index, slot, system) = (u.assembly, u.slot, u.system);
            let a = &w.assemblies[index];
            let s = &a.schedules[slot];
            let (target, description) = match system {
                Some(j) => (
                    s.systems[j].clone(),
                    format!("{}  /  {}   #{}", a.name, s.label, j + 1),
                ),
                None => (
                    s.label.clone(),
                    format!("{}  /  Schedule #{}", a.name, slot + 1),
                ),
            };
            list = list.child(
                col()
                    .id(("usage", key))
                    .debug_selector(move || format!("usage-{key}"))
                    .px_3()
                    .py_1()
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(HOVER)))
                    .child(label(a.package.clone()).truncate())
                    .child(
                        row()
                            .child(
                                div()
                                    .truncate()
                                    .flex_1()
                                    .text_color(rgb(BLUE))
                                    .child(description),
                            )
                            .child(icon(Icon::Right, MUTED)),
                    )
                    .on_click(cx.listener(move |v, _, _, cx| {
                        if v.loading || !v.can_reload(cx) {
                            return;
                        }
                        v.pinned = None;
                        v.select_composition(index, cx);
                        if let Some(w) = &v.data {
                            v.editor
                                .folded
                                .remove(&w.assemblies[index].schedules[slot].label);
                        }
                        v.editor.schedules_closed = false;
                        v.editor.scroll.scroll_to_top_of_item(slot + SLOT_OFFSET);
                        v.editor.highlight = Some(target.clone());
                        v.error = None;
                        cx.notify();
                    })),
            );
        }
        list
    }
}
