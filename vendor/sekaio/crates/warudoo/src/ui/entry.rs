use super::*;
use crate::{
    entry::{self as entries, Entry},
    source::Change,
};

pub(super) struct Edit {
    key: (usize, usize),
    snapshot: Result<Entry, String>,
    index: Option<usize>,
    runtime: bool,
    review: Option<Change>,
}

impl Edit {
    pub(super) fn pending(&self) -> Option<Selection> {
        let entry = self.snapshot.as_ref().ok()?;
        (self.index != entry.current || self.runtime != entry.runtime || self.review.is_some())
            .then_some(Selection::Entry(self.key.0, self.key.1))
    }
}
const HELP: &str =
    "Missing a builder? Add its Compose library under Dependencies in the App package.";

impl Workbench {
    pub(super) fn app_entries(&self, w: &Workspace, i: usize, cx: &Context<Self>) -> Div {
        let mut list = col().flex_none().child(
            strip()
                .px_2()
                .gap_2()
                .child(icon(Icon::Code, MINT))
                .child(div().flex_1().child("Application Entries"))
                .child(label(entries::targets(w, i).count().to_string()))
                .child(
                    button("add-Entry", "+", false)
                        .debug_selector(|| "add-Entry".into())
                        .px_2()
                        .on_click(cx.listener(move |v, _, _, cx| v.start_creation(i, "Entry", cx))),
                ),
        );
        let mut found = false;
        for (target, t) in entries::targets(w, i) {
            found = true;
            list = list.child(
                row()
                    .id(("open-entry", target))
                    .debug_selector(move || format!("open-entry-{target}"))
                    .gap_2()
                    .px_3()
                    .py_1()
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(HOVER)))
                    .child(dot(MINT))
                    .child(div().flex_1().truncate().child(t.name.clone()))
                    .child(label(if t.is_bin() { "Binary" } else { "Example" }))
                    .child(icon(Icon::Right, MUTED))
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.open_entry(i, target, true, cx);
                    })),
            );
        }
        list.when(!found, |s| {
            s.child(label("No binary entries in this package.").px_3().py_1())
        })
    }

    pub(super) fn open_entry(
        &mut self,
        i: usize,
        target: usize,
        explicit: bool,
        cx: &mut Context<Self>,
    ) {
        if self.loading {
            return;
        }
        if self.entry_edit.as_ref().and_then(Edit::pending).is_some() {
            self.error = Some("Apply or reset the entry first.".into());
            cx.notify();
            return;
        }
        self.runtime.select_target(i, target);
        if self.pinned.is_some() && !explicit {
            self.selection = Selection::Entry(i, target);
            cx.notify();
            return;
        }
        let Some(w) = &self.data else {
            return;
        };
        if self
            .entry_edit
            .as_ref()
            .is_none_or(|edit| edit.key != (i, target))
        {
            let snapshot = Entry::inspect(w, i, target);
            self.entry_edit = Some(Edit {
                key: (i, target),
                index: snapshot.as_ref().ok().and_then(|e| e.current),
                runtime: snapshot.as_ref().is_ok_and(|e| e.runtime),
                snapshot,
                review: None,
            });
        }
        self.inspect_object(Selection::Entry(i, target), cx);
    }
    fn choose_builder(
        &mut self,
        i: usize,
        target: usize,
        index: usize,
        runtime: bool,
        cx: &mut Context<Self>,
    ) {
        if self.loading
            || (self.entry_edit.as_ref().and_then(Edit::pending).is_none() && !self.can_reload(cx))
        {
            return;
        }
        let Some(edit) = self.entry_edit.as_mut().filter(|e| e.key == (i, target)) else {
            return;
        };
        if edit
            .snapshot
            .as_ref()
            .is_ok_and(|e| e.builders.iter().any(|b| b.index == index))
        {
            edit.index = Some(index);
            edit.runtime = runtime;
            edit.review = None;
            self.error = None;
        } else {
            self.error = Some(HELP.into());
        }
        cx.notify();
    }

    pub(super) fn entry_inspector(
        &self,
        w: &Workspace,
        i: usize,
        target: usize,
        cx: &Context<Self>,
    ) -> Div {
        let Some((_, t)) = entries::targets(w, i).find(|(n, _)| *n == target) else {
            return label("Entry not found. Reload the workspace.");
        };
        let file = t.src_path.clone().into_std_path_buf();
        let mut body = col()
            .flex_none()
            .gap_1()
            .child(label("Application Entry").px_3().text_color(rgb(MINT)))
            .child(div().px_3().text_size(px(15.)).child(t.name.clone()))
            .child(property("Package", w.members[i].name.clone()))
            .child(property(
                "Source",
                file.strip_prefix(&w.root)
                    .unwrap_or(&file)
                    .display()
                    .to_string(),
            ))
            .child(
                row().px_3().child(
                    button("open-entry-file", "Open file", false)
                        .on_click(move |_, _, cx| cx.open_with_system(&file)),
                ),
            );
        let docs = entries::documentation(w, i, t);
        if !docs.is_empty() {
            body = body.child(inspector::documentation("Documentation", docs));
        }
        let Some(edit) = self.entry_edit.as_ref().filter(|e| e.key == (i, target)) else {
            return body.child(label("Reopen the entry from its package.").px_3());
        };
        let entry = match &edit.snapshot {
            Ok(e) => e,
            Err(reason) => {
                return body
                    .child(div().px_3().text_color(rgb(ACCENT)).child(reason.clone()))
                    .child(label(HELP).px_3());
            }
        };
        let selected = edit.index;
        let runtime = edit.runtime;
        let mut choices = col()
            .mx_3()
            .gap_1()
            .p_2()
            .bg(rgb(BASE))
            .rounded_sm()
            .drag_over::<project::DragComposition>(|s, _, _, _| s.bg(rgb(SELECT)))
            .on_drop(cx.listener(move |v, d: &project::DragComposition, _, cx| {
                v.choose_builder(i, target, d.0, runtime, cx)
            }))
            .child(label("Select or drop a Compose here"));
        for builder in &entry.builders {
            let index = builder.index;
            choices = choices.child(
                row()
                    .gap_1()
                    .child(
                        button(
                            ("entry-builder", index),
                            builder.path.clone(),
                            selected == Some(index),
                        )
                        .debug_selector(move || format!("entry-builder-{index}"))
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .on_click(cx.listener(move |v, _, _, cx| {
                            v.choose_builder(i, target, index, runtime, cx)
                        })),
                    )
                    .when(edit.pending().is_none(), |s| {
                        s.child(button(("entry-compose", index), "Open", false).on_click(
                            cx.listener(move |v, _, _, cx| {
                                if !v.loading {
                                    v.pinned = None;
                                    v.select_composition(index, cx);
                                }
                            }),
                        ))
                    }),
            );
        }
        body = body
            .child(strip().px_3().child("Composition builder"))
            .child(choices)
            .child(label(HELP).px_3());
        let Some(index) = selected else { return body };
        let mut modes = row().gap_1().px_3().py_1();
        for (id, title, mode) in [
            ("entry-tick", "Single Tick", false),
            ("entry-runtime", "Runtime", true),
        ] {
            modes =
                modes.child(
                    button(id, title, runtime == mode)
                        .debug_selector(move || id.into())
                        .on_click(cx.listener(move |v, _, _, cx| {
                            v.choose_builder(i, target, index, mode, cx)
                        })),
                );
        }
        let setup = &w.assemblies[index].setup;
        let driver = match setup.driver {
            None => "Manual".to_owned(),
            Some(0) => "Event".to_owned(),
            Some(rate) => format!("{rate} fps"),
        };
        body = body
            .child(modes)
            .child(property("Runtime", driver))
            .child(property(
                "Executor",
                if setup.executor { "Async" } else { "Off" },
            ));
        if edit.pending().is_none() {
            return body;
        }

        let cancel = button("entry-cancel", "Reset", false).on_click(cx.listener(|v, _, _, cx| {
            if let Some(edit) = &mut v.entry_edit
                && let Ok(entry) = &edit.snapshot
            {
                edit.index = entry.current;
                edit.runtime = entry.runtime;
                edit.review = None;
            }
            cx.notify();
        }));
        let change = match entry.plan(&w.root, index, runtime) {
            Ok(change) => change,
            Err(reason) => {
                return body
                    .child(label(reason).px_3())
                    .when(edit.pending().is_some(), |s| {
                        s.child(row().px_3().child(cancel))
                    });
            }
        };
        if edit.review.as_ref() != Some(&change) {
            return body.child(
                row()
                    .gap_1()
                    .px_3()
                    .child(
                        button("entry-review", "Review", true)
                            .debug_selector(|| "entry-review".into())
                            .on_click(cx.listener(move |v, _, _, cx| {
                                if !v.loading
                                    && (v.entry_edit.as_ref().and_then(Edit::pending).is_some()
                                        || v.can_reload(cx))
                                {
                                    if let Some(edit) = &mut v.entry_edit {
                                        edit.review = Some(change.clone());
                                    }
                                    cx.notify();
                                }
                            })),
                    )
                    .child(cancel),
            );
        }
        let member_dir = w.members[i].manifest.parent().unwrap().to_owned();
        for (title, text, color) in [
            ("Before", &change.before, MUTED),
            ("After", &change.after, MINT),
        ] {
            body = body.child(label(title).px_3()).child(
                div()
                    .mx_3()
                    .p_2()
                    .bg(rgb(BASE))
                    .text_color(rgb(color))
                    .child(text.clone()),
            );
        }
        body.child(
            row()
                .gap_1()
                .px_3()
                .child(
                    button("entry-apply", "Apply", true)
                        .debug_selector(|| "entry-apply".into())
                        .on_click(cx.listener(move |v, _, _, cx| {
                            if v.loading {
                                return;
                            }
                            let review = change.clone();

                            v.write_source(cx, Some(member_dir.clone()), move |w| {
                                entries::apply(w, i, target, index, runtime, &review)
                            });
                        })),
                )
                .child(cancel),
        )
    }
}
