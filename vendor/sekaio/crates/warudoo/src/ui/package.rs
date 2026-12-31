//! Member-owned objects. The package selects the creation target, never a registration.
use super::*;
mod create;
pub(super) use create::Creation;

fn groups(role: Option<Role>) -> &'static [(&'static str, &'static str)] {
    match role {
        Some(Role::Core) => &[
            ("Component", "Components"),
            ("Resource", "Resources"),
            ("Event", "Events"),
            ("Schedule", "Schedules"),
        ],
        Some(Role::Plugin) => &[("System", "Systems"), ("AsyncTask", "Async Tasks")],
        Some(Role::Compose) => &[("Compose", "Compositions")],
        Some(Role::Foundation) => &[("Module", "Modules")],
        _ => &[],
    }
}

fn item(kind: &str, name: &str, summary: &str) -> Div {
    row()
        .h(px(27.))
        .px_3()
        .gap_2()
        .flex_none()
        .cursor_pointer()
        .hover(|s| s.bg(rgb(HOVER)))
        .child(project::symbol(kind, 15.))
        .child(div().flex_1().truncate().child(name.to_owned()))
        .when(!summary.is_empty(), |s| {
            s.child(label(summary.to_owned()).truncate())
        })
        .child(icon(Icon::Right, MUTED))
}
impl Workbench {
    // Explicit navigation within Inspector, unlike a click in the locked Project browser.
    pub(super) fn inspect_object(&mut self, selection: Selection, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        self.pinned = None;
        match selection {
            Selection::Composition(id) => self.select_composition(id, cx),
            Selection::Scope(scope) => self.browse(scope),
            other => self.selection = other,
        }
        cx.notify();
    }
    pub(super) fn package_panel(&self, w: &Workspace, i: usize, cx: &Context<Self>) -> Div {
        let m = &w.members[i];
        let (kind, color) = role(m.role);
        let file = m.manifest.clone();
        let path = file.clone();
        let folder = path.parent().unwrap_or(&path);
        let mut panel = col().flex_none().gap_1().child(
            col()
                .flex_none()
                .px_3()
                .gap_1()
                .child(
                    row()
                        .gap_2()
                        .child(sized_icon(Icon::Cube, color, 19.))
                        .child(
                            div()
                                .flex_1()
                                .truncate()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_size(px(14.))
                                .child(m.name.clone()),
                        )
                        .child(label(kind).text_color(rgb(color))),
                )
                .child(
                    row()
                        .gap_2()
                        .child(
                            label(
                                folder
                                    .strip_prefix(&w.root)
                                    .unwrap_or(folder)
                                    .display()
                                    .to_string(),
                            )
                            .flex_1()
                            .truncate(),
                        )
                        .child(label(format!("v{}", m.version))),
                )
                .child(
                    row()
                        .gap_1()
                        .py_1()
                        .child(
                            button("open-package", "Cargo.toml", false)
                                .px_2()
                                .on_click(move |_, _, cx| cx.open_with_system(&file)),
                        )
                        .child(
                            button("manifest", "Reveal", false)
                                .px_2()
                                .on_click(move |_, _, cx| cx.reveal_path(&path)),
                        )
                        .child(
                            button(
                                "decls",
                                format!("Project  {}", catalog::count(w, &Scope::Member(i))),
                                false,
                            )
                            .px_2()
                            .on_click(cx.listener(
                                move |v, _, _, cx| {
                                    v.choose(Some(i));
                                    v.tab = Tab::Project;
                                    v.collapsed = false;
                                    v.inspector_full = false;
                                    cx.notify();
                                },
                            )),
                        ),
                ),
        );
        panel = panel.child(self.package_properties(w, i, cx));
        for &(kind, title) in groups(m.role) {
            let mut items = Vec::new();
            match kind {
                "Compose" => {
                    for (id, a) in w
                        .assemblies
                        .iter()
                        .enumerate()
                        .filter(|(_, a)| a.package == m.name)
                    {
                        let driver = match a.setup.driver {
                            None => "Manual".to_string(),
                            Some(0) => "Event".into(),
                            Some(rate) => format!("{rate} fps"),
                        };
                        let count: usize = a.schedules.iter().map(|s| s.systems.len()).sum();
                        let summary = if a.error.is_some() {
                            "Invalid composition".into()
                        } else {
                            format!(
                                "{driver}  ·  {} schedules  ·  {count} systems",
                                a.schedules.len()
                            )
                        };
                        items.push(
                            col()
                                .id(("open-builder", id))
                                .debug_selector(move || format!("open-builder-{id}"))
                                .cursor_pointer()
                                .hover(|s| s.bg(rgb(HOVER)))
                                .child(item(kind, &a.name, &format!("{}:{}", a.target, a.line)))
                                .child(label(summary).px_3().pb_1())
                                .on_click(cx.listener(move |v, _, _, cx| {
                                    v.inspect_object(Selection::Composition(id), cx)
                                }))
                                .into_any_element(),
                        );
                    }
                }
                "Module" => {
                    for (id, (name, path)) in m.modules.iter().enumerate() {
                        let path = path.clone();
                        items.push(
                            item(kind, name, "Declaration")
                                .id(("open-module", id))
                                .on_click(move |_, _, cx| cx.open_with_system(&path))
                                .into_any_element(),
                        );
                    }
                }
                _ => {
                    for &id in &m.definitions {
                        let d = &w.definitions[id];
                        if d.kind != kind {
                            continue;
                        }
                        let summary = match (d.once, d.always) {
                            (Some(true), _) => "Once",
                            (Some(false), _) => "Recurring",
                            (_, Some(true)) => "Always",
                            (_, Some(false)) => "Event",
                            _ => "",
                        };
                        items.push(
                            item(kind, &d.name, summary)
                                .id(("open-definition", id))
                                .debug_selector(move || format!("open-definition-{id}"))
                                .on_click(cx.listener(move |v, _, _, cx| {
                                    v.inspect_object(Selection::Definition(id), cx)
                                }))
                                .into_any_element(),
                        );
                    }
                }
            }
            let folded = self.folded.contains(kind);
            panel = panel.child(
                strip()
                    .gap_1()
                    .px_1()
                    .child(
                        row()
                            .id(title)
                            .flex_1()
                            .h_full()
                            .gap_2()
                            .cursor_pointer()
                            .hover(|s| s.bg(rgb(HOVER)))
                            .child(icon(if folded { Icon::Right } else { Icon::Down }, MUTED))
                            .child(project::symbol(kind, 15.))
                            .child(
                                div()
                                    .flex_1()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(title),
                            )
                            .child(label(items.len().to_string()))
                            .on_click(cx.listener(move |v, _, _, cx| {
                                if !v.folded.remove(kind) {
                                    v.folded.insert(kind);
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        button(kind, "+", false)
                            .debug_selector(move || {
                                if kind == "Schedule" {
                                    "add-label".into()
                                } else {
                                    format!("add-{kind}")
                                }
                            })
                            .px_2()
                            .on_click(
                                cx.listener(move |v, _, _, cx| v.start_creation(i, kind, cx)),
                            ),
                    ),
            );
            if !folded {
                panel = panel.children(items);
            }
        }
        if m.role == Some(Role::Plugin) {
            let mut contracts =
                std::collections::BTreeMap::<&str, std::collections::BTreeSet<&str>>::new();
            for &id in &m.definitions {
                for (key, types) in &w.definitions[id].relations {
                    let group = match key.as_str() {
                        "reads" | "writes" => "Components",
                        "resources" | "resources_mut" => "Resources",
                        "on" | "emits" => "Events",
                        _ => continue,
                    };
                    contracts
                        .entry(group)
                        .or_default()
                        .extend(types.iter().map(String::as_str));
                }
            }
            panel = panel.child(strip().px_3().child("Declared contracts"));
            if contracts.is_empty() {
                panel = panel.child(label("No declared inputs or outputs").px_3());
            }
            for (group, types) in contracts {
                panel = panel.child(property(
                    group,
                    types.into_iter().collect::<Vec<_>>().join(", "),
                ));
            }
        }
        if m.role == Some(Role::App) {
            panel = panel.child(self.app_entries(w, i, cx));
        }
        if m.role == Some(Role::Foundation)
            && let Some(p) = w.metadata.as_ref().and_then(|meta| {
                meta.workspace_packages()
                    .into_iter()
                    .find(|p| p.manifest_path.as_std_path() == m.manifest)
            })
        {
            panel = panel.child(strip().px_3().child("Targets"));
            for (n, t) in p.targets.iter().enumerate() {
                let path = t.src_path.clone().into_std_path_buf();
                panel = panel.child(
                    item(
                        "Target",
                        &t.name,
                        &t.kind
                            .iter()
                            .map(ToString::to_string)
                            .collect::<Vec<_>>()
                            .join(", "),
                    )
                    .id(("target", n))
                    .on_click(move |_, _, cx| cx.open_with_system(&path)),
                );
            }
        }
        panel.child(self.package_dependencies(w, i, cx))
    }
}

#[cfg(all(test, feature = "preview", debug_assertions))]
mod tests {
    use super::*;
    use crate::scaffold::{self, Kind};
    use ::core::prelude::v1::test;
    use std::{fs, path::Path};
    fn click(cx: &mut VisualTestContext, name: &'static str) {
        let pos = cx
            .debug_bounds(name)
            .unwrap_or_else(|| panic!("missing {name}"))
            .center();
        cx.simulate_click(pos, Modifiers::default());
        cx.run_until_parked();
    }
    fn fill(cx: &mut VisualTestContext, hint: &'static str, value: &str) {
        click(cx, hint);
        cx.simulate_input(value);
        cx.run_until_parked();
    }
    #[gpui::test]
    fn package_dependency_and_entry_review(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        fs::write(
            root.join("Cargo.toml"),
            "[workspace]\nmembers=[]\nresolver='3'\n[workspace.dependencies]\nsekaio='1'\n",
        )
        .unwrap();
        scaffold::create(Kind::App, &root, Path::new(""), "client").unwrap();
        scaffold::create(Kind::Compose, &root, Path::new(""), "game").unwrap();
        let main = root.join("apps/client/src/main.rs");
        let manifest = root.join("apps/client/Cargo.toml");
        let (view, cx) = cx.add_window_view(|_, cx| Workbench::new(root, cx));
        cx.run_until_parked();
        click(cx, "add-dependency");
        click(cx, "pick-dependency-1");
        click(cx, "manifest-review");
        cx.read(|cx| assert_eq!(view.read(cx).error, None));
        assert!(!fs::read_to_string(&manifest).unwrap().contains("game"));
        click(cx, "manifest-apply");
        assert!(fs::read_to_string(&manifest).unwrap().contains("game"));
        click(cx, "entry-0");
        click(cx, "entry-builder-0");
        click(cx, "entry-review");
        assert!(!fs::read_to_string(&main).unwrap().contains("game::"));
        click(cx, "entry-apply");
        cx.read(|cx| assert_eq!(view.read(cx).error, None));
        assert!(
            fs::read_to_string(&main)
                .unwrap()
                .contains("game::Game::build()")
        );
    }
    #[gpui::test]
    fn create_contract_and_use_it_in_another_package(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        fs::write(
            root.join("Cargo.toml"),
            "[workspace]\nmembers=[]\nresolver='3'\n[workspace.dependencies]\nsekaio='1'\n",
        )
        .unwrap();
        scaffold::create(Kind::Core, &root, Path::new(""), "data").unwrap();
        scaffold::create(Kind::Plugin, &root, Path::new(""), "logic").unwrap();
        let core = root.join("crates/data/src/lib.rs");
        fs::write(&core, "").unwrap();
        let plugin = root.join("crates/logic/src/lib.rs");
        fs::write(&plugin, "").unwrap();
        let (view, cx) = cx.add_window_view(|_, cx| Workbench::new(root, cx));
        cx.run_until_parked();
        click(cx, "add-Component");
        fill(cx, "PascalCase name", "Health");
        click(cx, "add-field");
        fill(cx, "Field name", "value");
        fill(cx, "Rust type", "u32");
        click(cx, "undo-new");
        click(cx, "redo-new");
        click(cx, "review-label");
        assert_eq!(fs::read_to_string(&core).unwrap(), "");
        click(cx, "create-label");
        assert!(
            fs::read_to_string(&core)
                .unwrap()
                .contains("pub value: u32")
        );
        click(cx, "open-definition-0");
        click(cx, "back-package");
        click(cx, "open-definition-0");
        click(cx, "edit-object");
        click(cx, "pub name: Type");
        cx.simulate_keystrokes("cmd-a");
        cx.simulate_input("pub value: u64");
        cx.run_until_parked();
        click(cx, "review-object");
        cx.read(|cx| assert_eq!(view.read(cx).error, None));
        click(cx, "apply-object");
        assert!(
            fs::read_to_string(&core)
                .unwrap()
                .contains("pub value: u64")
        );
        view.update(cx, |v, cx| {
            v.choose(Some(1));
            cx.notify();
        });
        cx.run_until_parked();
        click(cx, "add-System");
        fill(cx, "snake_case name", "heal");
        click(cx, "scope-0");
        let start = cx.debug_bounds("definition-0").unwrap().center();
        let end = cx.debug_bounds("drop-writes").unwrap().center();
        cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(end, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
        click(cx, "review-label");
        cx.read(|cx| assert_eq!(view.read(cx).error, None));
        assert_eq!(fs::read_to_string(&plugin).unwrap(), "");
        click(cx, "create-label");
        assert!(
            fs::read_to_string(&plugin)
                .unwrap()
                .contains("writes(::data::Health)")
        );
        cx.read(|cx| {
            let w = view.read(cx).data.as_ref().unwrap();
            assert_eq!(w.edges.len(), 1);
            assert_eq!(w.definitions.len(), 2);
            let path = &w.definitions[1].relations["writes"][0];
            assert_eq!(crate::flow::resolve(w, 1, "Component", path), Some(0));
        });
    }
}
