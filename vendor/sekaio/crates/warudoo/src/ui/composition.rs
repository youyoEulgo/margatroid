//! Read-only Inspector for saved composition schedules and their registrations.
use super::*;

impl Workbench {
    pub(super) fn inspecting_composition(&self) -> bool {
        matches!(
            self.pinned.as_ref().unwrap_or(&self.selection),
            Selection::Composition(_)
        )
    }
    pub(super) fn can_reload(&mut self, cx: &mut Context<Self>) -> bool {
        if self.creation.is_some() {
            self.error = Some("Finish or cancel creation first.".into());
            cx.notify();
            return false;
        }
        true
    }

    pub(super) fn select_composition(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.loading || self.creation.is_some() {
            return;
        }
        // Browsing Project must not retarget a pinned Inspector.
        if self.pinned.is_none() {
            self.registration = None;
            self.schedule_scroll = ScrollHandle::new();
        }
        self.selection = Selection::Composition(index);
        self.error = None;
        cx.notify();
    }

    pub(super) fn toggle_pin(&mut self, cx: &mut Context<Self>) {
        if self.loading || !self.can_reload(cx) {
            return;
        }
        if self.pinned.take().is_none() {
            self.pinned = Some(self.selection.clone());
        }
        cx.notify();
    }

    fn definition_link(id: usize, text: String, cx: &Context<Self>) -> Stateful<Div> {
        div()
            .id(("resolved", id))
            .truncate()
            .flex_1()
            .cursor_pointer()
            .text_color(rgb(BLUE))
            .hover(|s| s.underline())
            .child(text)
            .on_click(cx.listener(move |v, _, _, cx| {
                v.inspect_object(Selection::Definition(id), cx);
            }))
    }

    pub(super) fn composition_inspector(
        &self,
        w: &Workspace,
        id: usize,
        cx: &Context<Self>,
    ) -> Div {
        let a = &w.assemblies[id];
        let file = a
            .file
            .strip_prefix(&w.root)
            .unwrap_or(&a.file)
            .display()
            .to_string();
        let path = a.file.clone();
        let panel = col()
            .flex_1()
            .min_h_0()
            .bg(rgb(BASE))
            .debug_selector(|| "compose-inspector".into())
            .child(
                col()
                    .flex_none()
                    .bg(rgb(PANEL))
                    .px_3()
                    .py_2()
                    .gap_1()
                    .child(
                        row()
                            .gap_2()
                            .child(icon(Icon::Layers, 0xc3a6ed))
                            .child(label("Compose").text_color(rgb(0xc3a6ed)))
                            .child(
                                div()
                                    .flex_1()
                                    .truncate()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(a.name.clone()),
                            ),
                    )
                    .child(label(a.package.clone()).truncate())
                    .child(
                        label(format!("{file}:{}", a.line))
                            .truncate()
                            .id("open-composition")
                            .debug_selector(|| "open-composition".into())
                            .cursor_pointer()
                            .hover(|s| s.text_color(rgb(BLUE)))
                            .on_click(move |_, _, cx| cx.open_with_system(&path)),
                    ),
            );

        let mut list = col()
            .id(("schedule-list", id))
            .track_scroll(&self.schedule_scroll)
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px_1()
            .pb_2()
            .gap_1()
            .when(!a.docs.trim().is_empty(), |s| {
                s.child(inspector::documentation("Documentation", &a.docs))
            });
        if let Some(msg) = &a.error {
            return panel.child(list.child(div().p_3().text_color(rgb(BAD)).child(msg.clone())));
        }
        let driver = match a.setup.driver {
            None => "Manual".to_owned(),
            Some(0) => "Event".to_owned(),
            Some(fps) => format!("Fixed · {fps} fps"),
        };
        list = list
            .child(heading(Icon::Clock, "Runtime"))
            .child(property("Driver", driver))
            .child(property(
                "Async executor",
                if a.setup.executor { "On" } else { "Off" },
            ))
            .child(
                strip()
                    .px_2()
                    .child(format!("Resources  ·  {}", a.setup.resources.len())),
            );
        for (i, value) in a.setup.resources.iter().enumerate() {
            list = list.child(
                row()
                    .flex_none()
                    .px_2()
                    .gap_2()
                    .debug_selector(move || format!("resource-{i}"))
                    .child(label((i + 1).to_string()))
                    .child(div().flex_1().min_w_0().child(value.clone())),
            );
        }
        // Initializers are indexed by composition, not by expression. Don't guess
        // which expression corresponds to a resolved resource.
        if !a.setup.resources.is_empty() {
            for (resource, uses) in w.usages.initializers.iter().enumerate() {
                if uses.contains(&id) {
                    let d = &w.definitions[resource];
                    list = list.child(
                        row()
                            .flex_none()
                            .px_2()
                            .gap_2()
                            .child(label("Resource"))
                            .child(Self::definition_link(
                                resource,
                                format!("{}::{}", d.package, d.name),
                                cx,
                            )),
                    );
                }
            }
        }
        let closed = self.folded.contains("fold-schedules");
        list = list.child(
            strip()
                .px_2()
                .gap_2()
                .id("fold-schedules")
                .debug_selector(|| "fold-schedules".into())
                .cursor_pointer()
                .hover(|s| s.bg(rgb(HOVER)))
                .on_click(cx.listener(|v, _, _, cx| {
                    if !v.folded.remove("fold-schedules") {
                        v.folded.insert("fold-schedules");
                    }
                    cx.notify();
                }))
                .child(icon(if closed { Icon::Right } else { Icon::Down }, MUTED))
                .child("Schedules")
                .child(div().flex_1())
                .child(label(format!(
                    "{}  ·  execution order ↓",
                    a.schedules.len()
                ))),
        );
        if closed {
            return panel.child(list);
        }
        let focus = self.registration.filter(|u| u.assembly == id);
        let mut key = 0usize;
        for (i, slot) in a.schedules.iter().enumerate() {
            let schedule = crate::usages::lookup(w, id, &slot.label);
            let lifetime = match slot.label.as_str() {
                "Startup" => "Once",
                "PreUpdate" | "Update" | "PostUpdate" => "Recurring",
                _ => match schedule.and_then(|n| w.definitions[n].once) {
                    Some(true) => "Once",
                    Some(false) => "Recurring",
                    None => "Custom",
                },
            };
            let title = slot.label.trim_start_matches("::").to_owned();
            let mut card = col()
                .flex_none()
                .rounded(px(4.))
                .overflow_hidden()
                .border_1()
                .border_color(rgb(BORDER))
                .bg(rgb(PANEL))
                .id(("schedule", i))
                .debug_selector(move || format!("schedule-{i}"))
                .child(
                    strip()
                        .gap_2()
                        .px_2()
                        .debug_selector(move || format!("slot-title-{i}"))
                        .when(
                            focus.is_some_and(|u| u.slot == i && u.system.is_none()),
                            |s| s.bg(rgb(SELECT)),
                        )
                        .child(label((i + 1).to_string()))
                        .child(match schedule {
                            Some(n) => Self::definition_link(n, title, cx).into_any_element(),
                            None => div().truncate().flex_1().child(title).into_any_element(),
                        })
                        .child(label(lifetime))
                        .child(label(slot.systems.len().to_string())),
                );
            for (j, path) in slot.systems.iter().enumerate() {
                key += 1;
                let name = path.trim_start_matches("::").to_owned();
                let mut line = row()
                    .id(("mounted", key))
                    .debug_selector(move || format!("mounted-{key}"))
                    .when(
                        focus.is_some_and(|u| u.slot == i && u.system == Some(j)),
                        |s| s.bg(rgb(SELECT)),
                    )
                    .px_2()
                    .gap_2()
                    .h(px(29.))
                    .flex_none()
                    .child(label((j + 1).to_string()))
                    .child(icon(Icon::System, BLUE));
                line = match crate::usages::lookup(w, id, path) {
                    Some(n) => line.child(Self::definition_link(n, name, cx)),
                    None => line
                        .child(div().truncate().flex_1().child(name))
                        .child(label("Unresolved")),
                };
                card = card.child(line);
            }
            list = list.child(card);
        }
        panel.child(list)
    }

    pub(super) fn usages(&self, w: &Workspace, id: usize, cx: &Context<Self>) -> Div {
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
            // The first schedule follows docs, runtime, resource expressions and resolved links.
            let header = usize::from(!a.docs.trim().is_empty())
                + 5
                + a.setup.resources.len()
                + w.usages
                    .initializers
                    .iter()
                    .filter(|uses| uses.contains(&index))
                    .count();
            let usage = *u;
            let description = match system {
                Some(j) => format!("{}  /  {}   #{}", a.name, s.label, j + 1),
                None => format!("{}  /  Schedule #{}", a.name, slot + 1),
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
                        v.folded.remove("fold-schedules");
                        v.inspect_object(Selection::Composition(index), cx);
                        v.registration = Some(usage);
                        v.schedule_scroll.scroll_to_top_of_item(header + slot);
                    })),
            );
        }
        list
    }
}

#[cfg(all(test, feature = "preview", debug_assertions))]
mod tests {
    use super::*;
    use crate::scaffold::{self, Kind};
    use ::core::prelude::v1::test;
    use std::{fs, path::Path};

    fn click(cx: &mut VisualTestContext, name: &'static str) {
        let p = cx
            .debug_bounds(name)
            .unwrap_or_else(|| panic!("missing {name}"))
            .center();
        cx.simulate_click(p, Modifiers::default());
    }
    #[gpui::test]
    fn browse_saved_schedules(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        fs::write(
            root.join("Cargo.toml"),
            "[workspace]\nmembers=[]\nresolver='3'\n[workspace.dependencies]\nsekaio='1'\n",
        )
        .unwrap();
        scaffold::create(Kind::Compose, &root, Path::new(""), "client").unwrap();
        let path = root.join("crates/client/src/lib.rs");
        let input = "#[sekaio::system(always)] pub fn run(_: &mut sekaio::World) {}\n\
            sekaio::compose! { pub A { schedules {} } }\n\
            sekaio::compose! { pub B { runtime { Runtime::fixed(60), AsyncRuntime, } resources { Config, } schedules { Update { crate::run, missing, } } } }";
        fs::write(&path, input).unwrap();
        let (view, cx) = cx.add_window_view(|_, cx| Workbench::new(root, cx));
        cx.run_until_parked();
        click(cx, "scope-0");
        click(cx, "composition-1");
        click(cx, "pin");
        click(cx, "composition-0");
        cx.read(|cx| {
            let v = view.read(cx);
            assert!(matches!(v.pinned, Some(Selection::Composition(1))));
            assert!(matches!(v.selection, Selection::Composition(0)));
        });
        click(cx, "maximize-inspector");
        assert!(cx.debug_bounds("resource-0").is_some());
        assert!(cx.debug_bounds("open-composition").is_some());
        assert!(cx.debug_bounds("mounted-2").is_some());
        assert!(cx.debug_bounds("unmount-1").is_none());
        assert!(cx.debug_bounds("drop-label").is_none());
        click(cx, "fold-schedules");
        assert!(cx.debug_bounds("schedule-0").is_none());
        click(cx, "fold-schedules");
        click(cx, "mounted-1");
        cx.read(|cx| {
            let v = view.read(cx);
            assert!(v.pinned.is_none());
            let Selection::Definition(i) = v.selection else {
                panic!("expected system")
            };
            assert_eq!(v.data.as_ref().unwrap().definitions[i].name, "run");
        });
        click(cx, "usage-0");
        cx.read(|cx| {
            let v = view.read(cx);
            assert!(matches!(v.selection, Selection::Composition(1)));
            let a = &v.data.as_ref().unwrap().assemblies[1];
            assert_eq!(a.setup.driver, Some(60));
            assert!(a.setup.executor);
            assert_eq!(a.schedules[0].systems, ["crate::run", "missing"]);
        });
        assert_eq!(fs::read_to_string(path).unwrap(), input);
    }
}
