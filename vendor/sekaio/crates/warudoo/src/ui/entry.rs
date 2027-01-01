use super::*;
use crate::entry as entries;

impl Workbench {
    pub(super) fn app_entries(&self, w: &Workspace, i: usize, cx: &Context<Self>) -> Div {
        let mut list = col().flex_none().child(
            strip()
                .px_2()
                .gap_2()
                .child(icon(Icon::Code, MINT))
                .child(div().flex_1().child("Application Entries"))
                .child(label(entries::targets(w, i).count().to_string())),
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
        self.runtime.select_target(i, target);
        if self.pinned.is_some() && !explicit {
            self.selection = Selection::Entry(i, target);
            cx.notify();
            return;
        }
        self.inspect_object(Selection::Entry(i, target), cx);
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
        let Some(info) = self.entry_info.get(&(i, target)) else {
            return body.child(label("Custom or unresolved entry point").px_3());
        };
        let Some((index, runtime)) = *info else {
            return body.child(label("Unbound application template").px_3());
        };
        let a = &w.assemblies[index];
        body.child(property(
            "Execution",
            if runtime { "Runtime" } else { "Single tick" },
        ))
        .child(strip().px_3().child("Composition"))
        .child(
            row()
                .id("entry-composition")
                .px_3()
                .py_1()
                .gap_2()
                .cursor_pointer()
                .hover(|s| s.bg(rgb(HOVER)))
                .child(icon(Icon::Layers, BLUE))
                .child(div().flex_1().child(format!("{}::{}", a.package, a.name)))
                .child(icon(Icon::Right, MUTED))
                .on_click(cx.listener(move |v, _, _, cx| {
                    v.inspect_object(Selection::Composition(index), cx)
                })),
        )
    }
}
