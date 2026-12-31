//! One draft per selected composition. Nothing writes until an explicit Apply.
use super::*;
use crate::{
    assembly::{self, Assembly},
    bindings,
};
mod controls;
mod diff;
use crate::draft;
mod setup;
use assembly::standard;
pub(super) use diff::Review;
pub(super) use draft::Plan;
use draft::{Draft, History};
// The setup controls and schedule header precede the individual slot cards.
const SLOT_OFFSET: usize = 2;
#[derive(Default)]
pub(super) struct Editor {
    setup: setup::Fields,
    schedules_closed: bool,
    folded: std::collections::HashSet<String>,
    index: usize,
    history: History,
    review: Option<Review>,
    confirm_lifetime: Option<usize>,
    scroll: ScrollHandle,
    highlight: Option<String>,
}
impl Editor {
    pub fn reload(&mut self, old: Option<&Workspace>, w: &Workspace) -> Option<usize> {
        let previous = old
            .filter(|p| p.root == w.root)
            .and_then(|p| p.assemblies.get(self.index));
        let next = previous.and_then(|a| {
            w.assemblies.iter().position(|b| {
                a.file == b.file
                    && a.name == b.name
                    && a.package == b.package
                    && a.target == b.target
            })
        });
        self.reset(next.unwrap_or(0));
        next
    }
    fn reset(&mut self, index: usize) {
        *self = Self {
            index,
            ..Default::default()
        };
    }
    pub fn pending(&self) -> bool {
        self.history.current.is_some() || self.setup.busy()
    }
}
#[derive(Clone)]
struct Moving(usize, Option<usize>, String);
impl Moving {
    fn place(
        &self,
        d: &mut Draft,
        _a: &Assembly,
        to: usize,
        position: usize,
    ) -> Result<(), String> {
        let Some(slot) = d.slots.get(self.0) else {
            return Err("Drag source changed".into());
        };
        if let Some(j) = self.1 {
            if slot.systems.get(j) != Some(&self.2) {
                return Err("System changed during drag".into());
            }
            d.relocate((self.0, j), (to, position));
            Ok(())
        } else if slot.label == self.2 {
            d.shift(self.0, to, d.setup.driver.is_some())
        } else {
            Err("Schedule changed during drag".into())
        }
    }
}
impl Render for Moving {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        row()
            .bg(rgb(SELECT))
            .text_color(rgb(TEXT))
            .text_size(px(12.))
            .p_2()
            .child(self.2.clone())
    }
}
impl Workbench {
    pub(super) fn inspecting_composition(&self) -> bool {
        matches!(
            self.pinned.as_ref().unwrap_or(&self.selection),
            Selection::Composition(_)
        )
    }
    pub(super) fn resume_draft(&mut self, cx: &mut Context<Self>) {
        self.pinned = None;
        self.selection = Selection::Composition(self.editor.index);
        self.error = None;
        cx.notify();
    }
    pub(super) fn can_reload(&mut self, cx: &mut Context<Self>) -> bool {
        if self.creation.is_some() || self.edit_target().is_some() {
            self.error = Some("Finish or cancel the current edit first.".into());
            cx.notify();
            return false;
        }
        if self.editor.pending() {
            if !self.inspecting_composition() {
                self.resume_draft(cx);
            }
            self.error = Some("Finish or discard the current composition draft first.".into());
            cx.notify();
            return false;
        }
        true
    }
    pub(super) fn select_composition(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        // A project click never retargets a locked Inspector.
        if self.edit_target().is_some() || self.creation.is_some() {
            return;
        }
        if !matches!(self.pinned, Some(Selection::Composition(_))) && self.editor.index != index {
            if !self.can_reload(cx) {
                return;
            }
            self.editor.reset(index);
        }
        self.selection = Selection::Composition(index);
        self.error = None;
        cx.notify();
    }
    pub(super) fn toggle_pin(&mut self, cx: &mut Context<Self>) {
        if self.creation.is_some() || self.edit_target().is_some() {
            self.error = Some("Inspector stays locked during edits.".into());
            cx.notify();
            return;
        }
        if self.loading {
            return;
        }
        if self.pinned.take().is_some() {
            if let Selection::Entry(i, t) = self.selection {
                self.open_entry(i, t, true, cx);
            }
            if let Selection::Composition(index) = self.selection {
                if self.editor.pending() && index != self.editor.index {
                    self.resume_draft(cx);
                    return;
                }
                self.select_composition(index, cx);
            }
        } else {
            self.pinned = Some(self.selection.clone());
        }
        cx.notify();
    }
    fn modify(
        &mut self,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut Draft, &Workspace, &Assembly) -> Result<(), String>,
    ) {
        if self.loading {
            return;
        }
        let Some(w) = self.data.as_deref() else {
            return;
        };
        let Some(a) = w.assemblies.get(self.editor.index) else {
            return;
        };
        if self.editor.review.is_some() || a.error.is_some() {
            return;
        }
        let mut next = self
            .editor
            .history
            .current
            .clone()
            .unwrap_or_else(|| Draft::new(a));
        self.error = edit(&mut next, w, a)
            .and_then(|()| {
                if &next.setup
                    != self
                        .editor
                        .history
                        .current
                        .as_ref()
                        .map_or(&a.setup, |d| &d.setup)
                {
                    assembly::preview_setup(a, &next.slots, &next.setup)?;
                }
                Ok(())
            })
            .err();
        if self.error.is_none() {
            self.editor.history.push(next, a);
            self.editor.highlight = None;
        }
        cx.notify();
    }
    fn inspect_binding(&mut self, path: &str, cx: &mut Context<Self>) {
        let Some(w) = &self.data else { return };
        let mounted = self
            .editor
            .history
            .current
            .as_ref()
            .and_then(|d| d.mounted.get(path))
            .map(|m| m.0);
        if let Some(id) = mounted.or_else(|| crate::usages::lookup(w, self.editor.index, path)) {
            self.selection = Selection::Definition(id);
            self.editor.highlight = Some(path.to_string());
            self.error = None;
        } else {
            self.error = Some(format!(
                "No unique source for {path}. Check imports in the composition file."
            ));
        }
        cx.notify();
    }
    // A preview plans changes in memory only. It never calls Apply.
    #[cfg(feature = "preview")]
    pub(super) fn sample_review(&mut self) {
        let Some(w) = &self.data else { return };
        let Some(a) = w.assemblies.get(self.editor.index) else {
            return;
        };
        let mut draft = Draft::new(a);
        let mut sample = || -> Result<Review, String> {
            let (label_id, label) = w
                .definitions
                .iter()
                .enumerate()
                .filter(|(_, d)| d.kind == "Schedule")
                .find_map(|(id, _)| {
                    bindings::resolve(w, &a.package, &a.file, id)
                        .ok()
                        .filter(|b| !draft.paths().any(|p| p == &b.path))
                        .map(|b| (id, b))
                })
                .ok_or("Add an unmounted Schedule to a Core library for this preview.")?;
            draft.add(label, label_id, None)?;
            if let Some((id, binding)) = w
                .definitions
                .iter()
                .enumerate()
                .filter(|(_, d)| d.kind == "System" && d.always == Some(true))
                .find_map(|(id, _)| {
                    bindings::resolve(w, &a.package, &a.file, id)
                        .ok()
                        .filter(|b| b.dependency.is_some())
                        .map(|b| (id, b))
                })
            {
                draft.add(binding, id, Some(draft.slots.len() - 1))?;
            }
            draft.plan(w, a).map(Review::new)
        };
        match sample() {
            Ok(review) => {
                self.editor.history.push(draft, a);
                self.editor.review = Some(review)
            }
            Err(e) => self.error = Some(e),
        }
    }
    fn preview_draft(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        let (Some(d), Some(w)) = (self.editor.history.current.clone(), self.data.clone()) else {
            return;
        };
        self.loading = true;
        self.error = None;
        let index = self.editor.index;
        let job =
            cx.background_spawn(async move { d.plan(&w, &w.assemblies[index]).map(Review::new) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |view, cx| {
                view.loading = false;
                match result {
                    Ok(review) => view.editor.review = Some(review),
                    Err(e) => view.error = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn apply_draft(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        let (Some(d), Some(r)) = (self.editor.history.current.clone(), &self.editor.review) else {
            return;
        };
        let index = self.editor.index;
        let plan = r.plan.clone();
        self.write_source(cx, None, move |w| {
            if *plan != d.plan(w, &w.assemblies[index])? {
                return Err("Files changed since preview. Review again before applying.".into());
            }
            plan.apply()
        });
    }
    // Metadata verification and durable writes must not block the window thread.
    pub(super) fn write_source(
        &mut self,
        cx: &mut Context<Self>,
        reveal: Option<PathBuf>,
        write: impl FnOnce(&Workspace) -> Result<(), String> + Send + 'static,
    ) {
        let Some(w) = self.data.clone() else { return };
        self.loading = true;
        let job = cx.background_spawn(async move { write(&w) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |view, cx| {
                view.loading = false;
                match result {
                    Ok(()) => {
                        view.creation = None;
                        view.manifest_edit = None;
                        view.object_edit = None;
                        view.entry_edit = None;
                        view.created = reveal;
                        view.editor.reset(view.editor.index);
                        view.load(view.path.clone(), cx);
                    }
                    Err(e) => {
                        view.error = Some(e);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
        cx.notify();
    }
    pub(super) fn lifetime_controls(&self, id: usize, once: bool, cx: &Context<Self>) -> Div {
        let confirm = self.editor.confirm_lifetime == Some(id);
        let text = match (once, confirm) {
            (true, false) => "Change to recurring",
            (false, false) => "Change to once",
            (_, true) => "Write definition",
        };
        col()
            .px_3()
            .gap_1()
            .when(confirm, |s| {
                s.child(label("Changes all uses of this schedule.").text_color(rgb(ACCENT)))
            })
            .child(
                row()
                    .gap_1()
                    .child(
                        button("change-lifetime", text, confirm).on_click(cx.listener(
                            move |v, _, _, cx| {
                                if v.loading || !v.can_reload(cx) {
                                    return;
                                }
                                if !confirm {
                                    v.editor.confirm_lifetime = Some(id);
                                    cx.notify();
                                    return;
                                }
                                v.editor.confirm_lifetime = None;
                                v.write_source(cx, None, move |w| {
                                    assembly::set_once(&w.root, &w.definitions[id], !once)
                                });
                            },
                        )),
                    )
                    .when(confirm, |s| {
                        s.child(
                            button("cancel-lifetime", "Cancel", false).on_click(cx.listener(
                                |v, _, _, cx| {
                                    v.editor.confirm_lifetime = None;
                                    cx.notify();
                                },
                            )),
                        )
                    }),
            )
    }
    pub(super) fn composition_inspector(
        &self,
        w: &Workspace,
        id: usize,
        cx: &Context<Self>,
    ) -> Div {
        debug_assert_eq!(self.editor.index, id);
        let a = &w.assemblies[id];
        let draft = self.editor.history.current.as_ref();
        let slots = draft.map_or(&a.schedules, |d| &d.slots);
        let setup = draft.map_or(&a.setup, |d| &d.setup);
        let file = a
            .file
            .strip_prefix(&w.root)
            .unwrap_or(&a.file)
            .display()
            .to_string();
        let path = a.file.clone();
        let mut panel = col()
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
                            )
                            .when(draft.is_some(), |s| s.child(dot(ACCENT))),
                    )
                    .child(label(a.package.clone()).truncate())
                    .child(
                        label(format!("{file}:{}", a.line))
                            .truncate()
                            .id("open-composition")
                            .cursor_pointer()
                            .hover(|s| s.text_color(rgb(BLUE)))
                            .on_click(move |_, _, cx| cx.open_with_system(&path)),
                    ),
            );
        if let Some(msg) = &a.error {
            return panel.child(div().p_3().text_color(rgb(BAD)).child(msg.clone()));
        }
        panel = panel.child(self.schedule_controls(cx));
        if let Some(review) = &self.editor.review {
            return panel.child(review.view());
        }
        if let Some(d) = draft
            && !d.additions().is_empty()
        {
            panel = panel.child(
                div()
                    .px_3()
                    .py_1()
                    .text_color(rgb(ACCENT))
                    .child(format!("Cargo.toml  + {}", d.additions().join(", "))),
            );
        }
        let mut list = col()
            .id(("schedule-list", id))
            .track_scroll(&self.editor.scroll)
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px_1()
            .pb_2()
            .gap_1()
            .child(
                col()
                    .flex_none()
                    .when(!a.docs.trim().is_empty(), |s| {
                        s.child(inspector::documentation("Documentation", &a.docs))
                    })
                    .child(self.setup_controls(setup, cx)),
            )
            .child(
                strip()
                    .px_2()
                    .gap_2()
                    .id("fold-schedules")
                    .debug_selector(|| "fold-schedules".into())
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(HOVER)))
                    .on_click(cx.listener(|v, _, _, cx| {
                        v.editor.schedules_closed = !v.editor.schedules_closed;
                        cx.notify();
                    }))
                    .child(icon(
                        if self.editor.schedules_closed {
                            Icon::Right
                        } else {
                            Icon::Down
                        },
                        MUTED,
                    ))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("Schedules"))
                    .child(div().flex_1())
                    .child(label(format!("{}  ·  execution order ↓", slots.len()))),
            );
        if self.editor.schedules_closed {
            return panel.child(list).child(self.schedule_drop(cx));
        }
        let mut key = 0;
        for (i, slot) in slots.iter().enumerate() {
            let systems = &slot.systems;
            let changed = a.schedules.get(i) != Some(slot);
            let fixed = setup.driver.is_some() && standard(&slot.label);
            let folded = self.editor.folded.contains(&slot.label);
            let key_name = slot.label.clone();
            let lifetime = match slot.label.as_str() {
                "Startup" => "Once",
                "PreUpdate" | "Update" | "PostUpdate" => "Recurring",
                _ => match draft
                    .and_then(|d| {
                        d.mounted
                            .get(&slot.label)
                            .and_then(|(id, _)| w.definitions[*id].once)
                    })
                    .or_else(|| {
                        crate::usages::lookup(w, id, &slot.label)
                            .and_then(|n| w.definitions[n].once)
                    }) {
                    Some(true) => "Once",
                    Some(false) => "Recurring",
                    None => "Custom",
                },
            };
            let mut card = col()
                .flex_none()
                .rounded(px(4.))
                .overflow_hidden()
                .border_1()
                .border_color(rgb(
                    if self.editor.highlight.as_ref() == Some(&slot.label) {
                        BLUE
                    } else if changed {
                        ACCENT
                    } else {
                        BORDER
                    },
                ))
                .bg(rgb(PANEL))
                .child(
                    strip()
                        .gap_1()
                        .px_2()
                        .id(("slot-title", i))
                        .debug_selector(move || format!("slot-title-{i}"))
                        .when(!fixed, |s| {
                            s.cursor_move()
                                .on_drag(Moving(i, None, slot.label.clone()), |it, _, _, cx| {
                                    cx.new(|_| it.clone())
                                })
                                .child(icon(Icon::Grip, MUTED))
                        })
                        .child(
                            row()
                                .id(("fold-slot", i))
                                .cursor_pointer()
                                .child(icon(if folded { Icon::Right } else { Icon::Down }, MUTED))
                                .on_click(cx.listener(move |v, _, _, cx| {
                                    if !v.editor.folded.remove(&key_name) {
                                        v.editor.folded.insert(key_name.clone());
                                    }
                                    cx.notify();
                                })),
                        )
                        .child(
                            div()
                                .truncate()
                                .flex_1()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(slot.label.trim_start_matches("::").to_owned()),
                        )
                        .child(label(lifetime))
                        .child(label(format!("  {}", systems.len())))
                        .when(!fixed, |s| {
                            s.child(self.slot_tools(i, slots, setup.driver.is_some(), cx))
                        }),
                );
            for (j, path) in systems.iter().enumerate().filter(|_| !folded) {
                key += 1usize;
                let target = path.clone();
                let mut line = row()
                    .id(("mounted", key))
                    .debug_selector(move || format!("mounted-{key}"))
                    .px_2()
                    .gap_2()
                    .h(px(29.))
                    .flex_none()
                    .when(self.editor.highlight.as_ref() == Some(path), |s| {
                        s.bg(rgb(SELECT))
                    })
                    .cursor_move()
                    .hover(|s| s.bg(rgb(CONTROL)))
                    .on_drag(Moving(i, Some(j), path.clone()), |it, _, _, cx| {
                        cx.new(|_| it.clone())
                    })
                    .drag_over::<Moving>(|s, _, _, _| s.bg(rgb(SELECT)))
                    .on_drop(cx.listener(move |v, m: &Moving, _, cx| {
                        v.modify(cx, |d, _, a| m.place(d, a, i, j));
                    }))
                    .child(icon(Icon::Grip, MUTED))
                    .child(icon(Icon::System, BLUE))
                    .child(
                        div()
                            .truncate()
                            .flex_1()
                            .child(path.trim_start_matches("::").to_owned())
                            .id(("show-source", key))
                            .hover(|s| s.text_color(rgb(BLUE)))
                            .on_click(
                                cx.listener(move |v, _, _, cx| v.inspect_binding(&target, cx)),
                            ),
                    );
                for (name, kind, target) in [
                    ("up", Icon::Up, j.checked_sub(1)),
                    ("down", Icon::Down, (j + 1 < systems.len()).then_some(j + 1)),
                ] {
                    if let Some(target) = target {
                        line = line.child(
                            row()
                                .id((name, key))
                                .p_1()
                                .cursor_pointer()
                                .hover(|s| s.bg(rgb(HOVER)))
                                .child(icon(kind, TEXT))
                                .on_click(cx.listener(move |v, _, _, cx| {
                                    v.modify(cx, |d, _, _| {
                                        d.relocate((i, j), (i, target));
                                        Ok(())
                                    })
                                })),
                        );
                    }
                }
                card = card.child(
                    line.child(
                        row()
                            .id(("unmount", key))
                            .debug_selector(move || format!("unmount-{key}"))
                            .px_2()
                            .cursor_pointer()
                            .hover(|s| s.text_color(rgb(BAD)))
                            .text_size(px(17.))
                            .child("×")
                            .on_click(cx.listener(move |v, _, _, cx| {
                                v.modify(cx, |d, _, _| {
                                    d.slots[i].systems.remove(j);
                                    Ok(())
                                })
                            })),
                    ),
                );
            }
            list = list.child(
                card.when(!folded && systems.is_empty(), |card| {
                    card.child(
                        row()
                            .id(("attach", i))
                            .flex_none()
                            .h(px(25.))
                            .px_3()
                            .gap_2()
                            .bg(rgb(0x292a2c))
                            .child(label("＋   Drop a System here")),
                    )
                })
                .id(("schedule", i))
                .debug_selector(move || format!("schedule-{i}"))
                .drag_over::<Moving>(|s, _, _, _| s.bg(rgb(SELECT)))
                .on_drop(cx.listener(move |v, m: &Moving, _, cx| {
                    v.modify(cx, |d, _, a| m.place(d, a, i, usize::MAX))
                }))
                .drag_over::<project::DragDefinition>(|s, _, _, _| s.border_color(rgb(BLUE)))
                .on_drop(cx.listener(
                    move |v, item: &project::DragDefinition, _, cx| {
                        v.mount(item.0, Some(i), cx);
                    },
                )),
            );
        }
        panel.child(list).child(self.schedule_drop(cx))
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
    fn drag(cx: &mut VisualTestContext, from: &'static str, to: &'static str) {
        let a = cx
            .debug_bounds(from)
            .unwrap_or_else(|| panic!("missing {from}"))
            .center();
        let b = cx
            .debug_bounds(to)
            .unwrap_or_else(|| panic!("missing {to}"))
            .center();
        cx.simulate_mouse_down(a, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(b, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(b, MouseButton::Left, Modifiers::default());
    }

    #[gpui::test]
    fn mount_move_save_and_discard(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let manifest = root.join("Cargo.toml");
        fs::write(
            &manifest,
            "[workspace]\nmembers=[]\nresolver='3'\n[workspace.dependencies]\nsekaio='1'\n",
        )
        .unwrap();
        scaffold::create(Kind::Application, &root, Path::new(""), "client").unwrap();
        scaffold::create(Kind::Domain, &root, Path::new(""), "stats").unwrap();
        let source = root.join("apps/client/compose/src/lib.rs");
        let cargo = root.join("apps/client/compose/Cargo.toml");
        fs::write(
            &source,
            fs::read_to_string(&source)
                .unwrap()
                .replace("PreUpdate {}", "PreUpdate { first, second, }"),
        )
        .unwrap();
        let (view, cx) = cx.add_window_view(|_, cx| Workbench::new(manifest, cx));
        cx.run_until_parked();
        click(cx, "scope-0");
        click(cx, "composition-0");
        click(cx, "pin");
        drag(cx, "mounted-2", "mounted-1");
        cx.read(|cx| {
            assert_eq!(
                view.read(cx).editor.history.current.as_ref().unwrap().slots[1].systems,
                ["second", "first"]
            )
        });
        view.update(cx, |v, cx| {
            let w = v.data.as_ref().unwrap();
            let plugin = w
                .members
                .iter()
                .position(|m| m.name == "stats_plugin")
                .unwrap();
            v.choose(Some(plugin));
            cx.notify();
        });
        cx.run_until_parked();
        drag(cx, "definition-2", "schedule-0");
        cx.read(|cx| {
            let v = view.read(cx);
            assert!(v.editor.history.current.is_some(), "{:?}", v.error)
        });
        assert!(
            !fs::read_to_string(&source)
                .unwrap()
                .contains("handle_stats")
        );
        assert!(!fs::read_to_string(&cargo).unwrap().contains("stats_plugin"));
        let original = fs::read_to_string(&source).unwrap();
        let before = fs::read_to_string(&cargo).unwrap();
        click(cx, "preview-draft");
        cx.run_until_parked();
        fs::write(&source, format!("{original}// external edit\n")).unwrap();
        click(cx, "apply-draft");
        cx.run_until_parked();
        cx.read(|cx| {
            let v = view.read(cx);
            assert!(v.editor.history.current.is_some());
            assert!(v.error.is_some());
        });
        assert_eq!(fs::read_to_string(&cargo).unwrap(), before);
        assert!(
            fs::read_to_string(&source)
                .unwrap()
                .contains("external edit")
        );
        fs::write(&source, original).unwrap();
        click(cx, "back-draft");
        drag(cx, "mounted-1", "schedule-1");
        click(cx, "preview-draft");
        cx.run_until_parked();
        click(cx, "apply-draft");
        cx.run_until_parked();
        cx.read(|cx| {
            let v = view.read(cx);
            assert!(v.error.is_none(), "{:?}", v.error);
            assert!(v.editor.history.current.is_none());
            let w = v.data.as_ref().unwrap();
            assert_eq!(
                w.assemblies[0].schedules[1].systems,
                ["::stats_plugin::handle_stats", "second", "first"]
            );
        });
        assert!(fs::read_to_string(&cargo).unwrap().contains("stats_plugin"));
        click(cx, "unmount-1");
        click(cx, "discard-draft");
        click(cx, "unmount-1");
        click(cx, "preview-draft");
        cx.run_until_parked();
        click(cx, "apply-draft");
        cx.run_until_parked();
        assert!(
            !fs::read_to_string(&source)
                .unwrap()
                .contains("handle_stats")
        );
    }

    #[gpui::test]
    fn setup_history_and_inspector_target(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        fs::write(
            root.join("Cargo.toml"),
            "[workspace]\nmembers=[]\nresolver='3'\n[workspace.dependencies]\nsekaio='1'\n",
        )
        .unwrap();
        scaffold::create(Kind::Compose, &root, Path::new(""), "client").unwrap();
        let path = root.join("crates/client/src/lib.rs");
        let input =
            "sekaio::compose!{pub A { schedules {} }}\nsekaio::compose!{pub B { schedules {} }}";
        fs::write(&path, input).unwrap();
        let (view, cx) = cx.add_window_view(|_, cx| Workbench::new(root, cx));
        cx.run_until_parked();
        click(cx, "scope-0");
        click(cx, "composition-1");
        click(cx, "pin");
        click(cx, "composition-0");
        click(cx, "maximize-inspector");
        assert!(cx.debug_bounds("architecture").is_none());
        click(cx, "setup-runtime");
        click(cx, "driver-fixed");
        click(cx, "setup-runtime");
        click(cx, "setup-resources");
        click(cx, "add-resource");
        click(cx, "Rust expression");
        cx.simulate_input("Config::default()");
        cx.run_until_parked();
        click(cx, "setup-confirm");
        click(cx, "undo-draft");
        cx.read(|cx| {
            let v = view.read(cx);
            assert_eq!(v.editor.index, 1);
            let d = v.editor.history.current.as_ref().unwrap();
            assert!(d.setup.resources.is_empty());
            assert_eq!(d.setup.driver, Some(60));
        });
        click(cx, "redo-draft");
        click(cx, "maximize-inspector");
        click(cx, "pin");
        click(cx, "scope-0");
        click(cx, "resume-draft");
        click(cx, "composition-0");
        cx.read(|cx| {
            let v = view.read(cx);
            assert!(v.error.is_some());
            assert_eq!(v.editor.index, 1);
        });
        click(cx, "preview-draft");
        cx.run_until_parked();
        assert_eq!(fs::read_to_string(&path).unwrap(), input);
        click(cx, "apply-draft");
        cx.run_until_parked();
        cx.read(|cx| {
            let v = view.read(cx);
            assert_eq!(v.editor.index, 1);
            let w = v.data.as_ref().unwrap();
            assert_eq!(w.assemblies[0].setup, Default::default());
            assert_eq!(w.assemblies[1].setup.resources, ["Config::default()"]);
        });
    }
    #[gpui::test]
    fn edit_schedules_and_follow_saved_usage(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        fs::write(
            root.join("Cargo.toml"),
            "[workspace]\nmembers=[]\nresolver='3'\n[workspace.dependencies]\nsekaio='1'\n",
        )
        .unwrap();
        scaffold::create(Kind::Compose, &root, Path::new(""), "client").unwrap();
        scaffold::create(Kind::Core, &root, Path::new(""), "sim").unwrap();
        fs::write(
            root.join("crates/sim/src/lib.rs"),
            "#[derive(sekaio::Schedule)] #[sekaio(recurring)] pub struct Physics;",
        )
        .unwrap();
        let src = root.join("crates/client/src/lib.rs");
        let cargo = root.join("crates/client/Cargo.toml");
        let other = "sekaio::compose! { pub Other { schedules { Update { crate::run } } } }";
        let original = format!(
            "#[sekaio::system(always)] pub fn run(_: &mut sekaio::World) {{}}\nsekaio::compose! {{ pub Client {{ schedules {{ }} }} }}\n{other}\n"
        );
        fs::write(&src, &original).unwrap();
        let (view, cx) = cx.add_window_view(|_, cx| Workbench::new(root, cx));
        cx.run_until_parked();
        view.update(cx, |v, cx| {
            v.choose(Some(1));
            cx.notify();
        });
        cx.run_until_parked();
        click(cx, "add-label");
        click(cx, "Schedule name");
        cx.simulate_input("Bootstrap");
        cx.run_until_parked();
        click(cx, "label-lifetime");
        click(cx, "review-label");
        cx.run_until_parked();
        let before = fs::read_to_string(&cargo).unwrap();
        click(cx, "create-label");
        cx.run_until_parked();
        cx.read(|cx| {
            let v = view.read(cx);
            assert!(v.error.is_none(), "{:?}", v.error);
            let w = v.data.as_ref().unwrap();
            assert_eq!(w.definitions[2].name, "Bootstrap");
            assert_eq!(w.definitions[2].package, "sim");
            assert_eq!(w.definitions[2].once, Some(true));
            assert!(w.assemblies[0].schedules.is_empty());
            assert!(v.editor.history.current.is_none());
        });
        assert_eq!(fs::read_to_string(&src).unwrap(), original);
        assert_eq!(fs::read_to_string(&cargo).unwrap(), before);
        click(cx, "scope-0");
        click(cx, "composition-0");
        click(cx, "pin");
        assert!(cx.debug_bounds("add-label").is_none());
        // Browse the Core package while the composition remains locked.
        view.update(cx, |v, cx| {
            v.choose(Some(1));
            cx.notify();
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("composition-0").is_none());
        drag(cx, "definition-2", "drop-label");
        drag(cx, "definition-1", "drop-label");
        cx.read(|cx| {
            let v = view.read(cx);
            assert!(v.error.is_none(), "{:?}", v.error);
            assert_eq!(v.editor.history.current.as_ref().unwrap().slots.len(), 2);
        });
        drag(cx, "slot-title-1", "schedule-0");
        click(cx, "slot-down-0");
        click(cx, "slot-up-1");
        click(cx, "undo-draft");
        cx.read(|cx| {
            assert_eq!(
                view.read(cx).editor.history.current.as_ref().unwrap().slots[0].label,
                "::sim::Bootstrap"
            )
        });
        click(cx, "redo-draft");
        cx.read(|cx| {
            assert_eq!(
                view.read(cx).editor.history.current.as_ref().unwrap().slots[0].label,
                "::sim::Physics"
            )
        });
        click(cx, "detach-0");
        click(cx, "undo-draft");
        click(cx, "preview-draft");
        cx.run_until_parked();
        let plan = cx.read(|cx| view.read(cx).editor.review.as_ref().unwrap().plan.clone());
        assert_eq!(fs::read_to_string(&src).unwrap(), original);
        assert_eq!(
            fs::read_to_string(&cargo).unwrap(),
            plan.manifest.as_ref().unwrap().before
        );
        assert!(plan.source.after.contains(other));
        assert!(!plan.source.after.contains("#[sekaio(once)]"));
        assert!(plan.source.after.contains("::sim::Bootstrap"));
        click(cx, "apply-draft");
        cx.run_until_parked();
        assert_eq!(fs::read_to_string(&src).unwrap(), plan.source.after);
        assert_eq!(
            fs::read_to_string(cargo).unwrap(),
            plan.manifest.as_ref().unwrap().after
        );
        cx.read(|cx| {
            let v = view.read(cx);
            let w = v.data.as_ref().unwrap();
            assert!(v.editor.history.past.is_empty());
            assert_eq!(w.usages.paths[0].len(), 2);
        });
        assert!(cx.read(|cx| matches!(view.read(cx).pinned, Some(Selection::Composition(0)))));
        click(cx, "pin");
        click(cx, "definition-1");
        click(cx, "usage-0");
        cx.read(|cx| {
            let v = view.read(cx);
            assert_eq!(v.editor.index, 0);
            assert_eq!(v.editor.highlight.as_deref(), Some("::sim::Physics"));
        });
        click(cx, "definition-0");
        click(cx, "usage-0");
        cx.read(|cx| {
            let editor = &view.read(cx).editor;
            assert_eq!(editor.index, 1);
            assert_eq!(editor.highlight.as_deref(), Some("crate::run"));
        });
    }
}
