use super::*;
pub(super) fn documentation(title: impl Into<SharedString>, docs: &str) -> Div {
    col()
        .flex_none()
        .px_3()
        .py_2()
        .gap_1()
        .child(label(title))
        .child(div().child(docs.trim().to_owned()))
}

fn relation_title(key: &str) -> &'static str {
    match key {
        "on" => "Input events",
        "emits" => "Output events",
        "resources" => "Resource reads",
        "resources_mut" => "Resource writes",
        "reads" => "Component reads",
        "writes" => "Component writes",
        "spawns" => "Async tasks",
        _ => "References",
    }
}
// Discovery records syntax, not resolved Rust symbols. Only link unique local candidates.
fn reference(w: &Workspace, i: usize, key: &str, ty: &str) -> Option<usize> {
    let expected = match key {
        "on" | "emits" => "Event",
        "resources" | "resources_mut" => "Resource",
        "reads" | "writes" => "Component",
        "spawns" => "AsyncTask",
        _ => return None,
    };
    crate::flow::resolve(w, i, expected, ty)
}
impl Workbench {
    pub(super) fn open_definition(&self, i: usize, cx: &mut Context<Self>) {
        let Some(w) = &self.data else { return };
        let Some(d) = w.definitions.get(i) else {
            return;
        };
        let path = w.root.join(&d.file);
        let target = format!("{}:{}:{}", path.display(), d.line, d.column);
        let mut cmd = match std::env::var("WARUDOO_EDITOR").as_deref() {
            Ok("code") => {
                let mut cmd = std::process::Command::new("code");
                cmd.arg("--goto");
                cmd
            }
            Ok("zed") => std::process::Command::new("zed"),
            _ => return cx.open_with_system(&path),
        };
        match cmd.arg(&target).spawn() {
            Ok(mut child) => {
                cx.background_spawn(async move {
                    let _ = child.wait();
                })
                .detach();
            }
            Err(_) => cx.open_with_system(&path),
        }
    }
    pub(super) fn inspector(&self, w: &Workspace, cx: &Context<Self>) -> impl IntoElement {
        let selection = self.pinned.as_ref().unwrap_or(&self.selection);
        let id = match selection {
            Selection::Definition(i) => ("definition", *i),
            Selection::Scope(Scope::Member(i)) => ("package", *i),
            _ => ("details", 0),
        };
        let mut body = col().id(id).flex_1().overflow_y_scroll().py_2().gap_1();
        if let Selection::Trace(ref item) = *selection {
            body = body.child(self.trace_inspector(item, cx));
        } else if let Selection::FlowNode(kind, name) = selection {
            body = body
                .child(label(kind.clone()).px_3())
                .child(div().px_3().child(name.clone()));
            if let Some(flow) = &self.flow
                && let Some(index) = flow
                    .nodes
                    .iter()
                    .position(|n| n.id.is_none() && n.name == *name && n.kind == *kind)
            {
                body = body
                    .child(label(flow.nodes[index].target.clone()).px_3())
                    .child(flow_details(flow, index, cx));
            }
        } else if let Selection::Definition(i) = *selection {
            let d = &w.definitions[i];
            let path = w.root.join(&d.file);
            let location = format!("{}:{}:{}", path.display(), d.line, d.column);

            body = body
                .child(
                    row()
                        .px_3()
                        .gap_2()
                        .child(project::symbol(&d.kind, 17.))
                        .child(label(d.kind.clone()).text_color(rgb(project::kind_color(&d.kind)))),
                )
                .child(div().px_3().text_size(px(15.)).child(d.name.clone()))
                .when(!self.runtime_view, |body| {
                    if let Some(flow) = &self.flow
                        && let Some(index) = flow.nodes.iter().position(|node| node.id == Some(i))
                    {
                        body.child(flow_details(flow, index, cx))
                    } else {
                        body
                    }
                })
                .child(property("Package", d.package.clone()))
                .child(property("Module", d.module.clone()))
                .child(property(
                    "Target",
                    format!("{} / {}", d.target_kind, d.target),
                ))
                .child(property(
                    "Source",
                    format!("{}:{}:{}", d.file.display(), d.line, d.column),
                ))
                .child(
                    row()
                        .px_3()
                        .gap_2()
                        .child(
                            button("open-file", "Open file", false)
                                .debug_selector(|| "open-file".into())
                                .on_click(cx.listener(move |v, _, _, cx| {
                                    v.open_definition(i, cx);
                                })),
                        )
                        .child(
                            button("copy", "Copy location", false).on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(location.clone()))
                            }),
                        ),
                );

            if crate::flow::supported(&d.kind) {
                body = body.child(div().px_3().child(
                    tool("inspect-flow", Icon::Graph, "Show event flow", false).on_click(
                        cx.listener(move |v, _, _, cx| {
                            v.open_events(Some(i));
                            cx.notify();
                        }),
                    ),
                ));
            }
            if d.kind == "Schedule" && d.once.is_some() {
                let once = d.once.unwrap_or_default();
                body = body.child(property(
                    "Execution",
                    if once { "Once" } else { "Recurring" },
                ));
            }
            if matches!(d.kind.as_str(), "Schedule" | "System") {
                body = body.child(self.usages(w, i, cx));
            }
            if matches!(
                d.kind.as_str(),
                "Resource" | "Component" | "Event" | "AsyncTask"
            ) {
                let mut links = vec![];
                for (source, other) in w.definitions.iter().enumerate() {
                    for (key, types) in &other.relations {
                        if types
                            .iter()
                            .any(|ty| reference(w, source, key, ty) == Some(i))
                        {
                            links.push((
                                source,
                                format!(
                                    "{}  ·  {}::{}",
                                    match key.as_str() {
                                        "on" => "Listener",
                                        "emits" => "Producer",
                                        "spawns" => "Spawned by",
                                        k => k,
                                    },
                                    other.package,
                                    other.name
                                ),
                            ));
                        }
                    }
                }
                body = body.child(
                    strip()
                        .px_3()
                        .child(format!("Declared references  ·  {}", links.len())),
                );
                for (n, (source, text)) in links.into_iter().enumerate() {
                    body = body.child(
                        div()
                            .id(("reverse", n))
                            .debug_selector(move || format!("reverse-{n}"))
                            .flex_none()
                            .px_3()
                            .py_1()
                            .truncate()
                            .cursor_pointer()
                            .text_color(rgb(BLUE))
                            .hover(|s| s.bg(rgb(HOVER)))
                            .child(text)
                            .on_click(cx.listener(move |v, _, _, cx| {
                                v.inspect_object(Selection::Definition(source), cx)
                            })),
                    );
                }
            }
            if d.kind == "Resource" {
                let uses = &w.usages.initializers[i];
                body = body.child(
                    strip()
                        .px_3()
                        .child(format!("Saved initializers  ·  {}", uses.len())),
                );
                for &index in uses {
                    let a = &w.assemblies[index];
                    body = body.child(
                        div()
                            .id(("initializer", index))
                            .flex_none()
                            .px_3()
                            .py_1()
                            .truncate()
                            .cursor_pointer()
                            .text_color(rgb(BLUE))
                            .hover(|s| s.bg(rgb(HOVER)))
                            .child(format!("{}::{}", a.package, a.name))
                            .on_click(cx.listener(move |v, _, _, cx| {
                                v.inspect_object(Selection::Composition(index), cx)
                            })),
                    );
                }
            }
            if !d.docs.trim().is_empty() {
                body = body.child(documentation("Documentation", &d.docs));
            }
            if !d.shape.signature.is_empty() {
                body = body
                    .child(property("Visibility", d.shape.visibility.clone()))
                    .child(property("Signature", d.shape.signature.clone()));
            }
            for (title, items) in [("Fields", &d.shape.fields), ("Variants", &d.shape.variants)] {
                if !items.is_empty() {
                    body = body.child(strip().px_3().child(format!("{title}  ·  {}", items.len())));
                    for (name, ty) in items {
                        body = body.child(
                            col()
                                .flex_none()
                                .px_3()
                                .py_1()
                                .child(label(name.clone()))
                                .child(div().child(ty.clone())),
                        );
                    }
                }
            }
            for condition in &d.conditions {
                body = body.child(label(condition.clone()).px_3());
            }
            for (key, value) in [
                ("Always", d.always),
                ("Requires listener", d.requires_listener),
            ] {
                if let Some(flag) = value {
                    body = body.child(property(key, flag.to_string()));
                }
            }
            let mut link = 0usize;
            for (relation, types) in &d.relations {
                body = body.child(strip().px_3().child(relation_title(relation)));
                for ty in types {
                    link += 1;
                    let item = row().id(("ref", link)).px_3().py_1().gap_2().flex_none();
                    if let Some(j) = reference(w, i, relation, ty) {
                        body = body.child(
                            item.cursor_pointer()
                                .hover(|s| s.bg(rgb(HOVER)))
                                .child(project::symbol(&w.definitions[j].kind, 15.))
                                .child(div().flex_1().text_color(rgb(BLUE)).child(ty.clone()))
                                .child(icon(Icon::Right, MUTED))
                                .on_click(cx.listener(move |v, _, _, cx| {
                                    v.inspect_object(Selection::Definition(j), cx);
                                })),
                        );
                    } else {
                        body = body.child(item.child(ty.clone()));
                    }
                }
            }
        } else if let Selection::Scope(Scope::Member(i)) = *selection {
            body = body.child(self.package_panel(w, i, cx));
        } else if let Selection::Entry(i, target) = *selection {
            body = body.child(self.entry_inspector(w, i, target, cx));
        } else if let Selection::Scope(scope) = selection {
            let name = catalog::breadcrumb(w, scope, self.browser.by_role)
                .pop()
                .map(|p| p.1)
                .unwrap_or_default();
            body = body
                .child(div().px_3().child(name))
                .child(property("Items", catalog::count(w, scope).to_string()));
        } else if matches!(selection, Selection::None) {
            body = body.child(div().px_3().child("Select an item to inspect it."));
        }
        let parent = match *selection {
            Selection::Entry(i, _) => Some(i),
            Selection::Definition(i) => w
                .members
                .iter()
                .position(|m| m.name == w.definitions[i].package),
            Selection::Composition(i) => w
                .members
                .iter()
                .position(|m| m.name == w.assemblies[i].package),
            _ => None,
        };
        let panel = match selection {
            Selection::Runtime(item) => self.runtime_details(item, cx),
            Selection::Composition(i) => self.composition_inspector(w, *i, cx).into_any_element(),
            _ => body.into_any_element(),
        };
        col()
            .size_full()
            .flex_none()
            .bg(rgb(PANEL))
            .border_l_1()
            .border_color(rgb(BORDER))
            .child(
                strip()
                    .px_2()
                    .gap_1()
                    .when_some(parent, |s, i| {
                        s.child(
                            button("back-package", "‹", false)
                                .debug_selector(|| "back-package".into())
                                .text_size(px(19.))
                                .px_2()
                                .on_click(cx.listener(move |v, _, _, cx| {
                                    v.inspect_object(Selection::Scope(Scope::Member(i)), cx);
                                })),
                        )
                    })
                    .child(
                        row()
                            .flex_1()
                            .h_full()
                            .gap_2()
                            .child(icon(Icon::Sliders, MUTED))
                            .child("Inspector")
                            .when(!self.expanded && !self.inspector_full, |s| {
                                s.cursor_move().on_mouse_down(
                                    MouseButton::Left,
                                    self.grip(Handle::Move(Pane::Inspector), cx),
                                )
                            }),
                    )
                    .child(
                        tool(
                            "maximize-inspector",
                            if self.inspector_full {
                                Icon::Restore
                            } else {
                                Icon::Expand
                            },
                            "",
                            self.inspector_full,
                        )
                        .on_click(cx.listener(|v, _, _, cx| {
                            v.inspector_full = !v.inspector_full;
                            cx.notify();
                        })),
                    )
                    .child(
                        tool(
                            "pin",
                            if self.pinned.is_some() {
                                Icon::Locked
                            } else {
                                Icon::Unlocked
                            },
                            "",
                            self.pinned.is_some(),
                        )
                        .on_click(cx.listener(|v, _, _, cx| {
                            v.toggle_pin(cx);
                        })),
                    ),
            )
            .child(panel)
    }
}

// Keep concrete types and task labels even when multiple instantiations share
// a declaration. Activation counts are per matching input, not handler calls.
fn flow_details(flow: &Flow, index: usize, cx: &Context<Workbench>) -> Div {
    let node = &flow.nodes[index];
    let mut panel = col()
        .flex_none()
        .mx_2()
        .py_1()
        .gap_1()
        .bg(rgb(BASE))
        .rounded(px(4.));
    let mut found = false;
    for incoming in [true, false] {
        let mut title = true;
        for (i, edge) in flow.edges.iter().enumerate() {
            let other = if incoming && edge.to == index {
                edge.from
            } else if !incoming && edge.from == index {
                edge.to
            } else {
                continue;
            };
            if title {
                let heading = match (node.kind.as_str(), incoming) {
                    ("Event", true) => "Producers",
                    ("Event", false) => "Listeners",
                    (_, true) => "Incoming",
                    (_, false) => "Outgoing",
                };
                panel = panel.child(label(heading).px_2().text_color(rgb(TEXT)));
                title = false;
            }
            found = true;
            let neighbor = &flow.nodes[other];
            let selection = neighbor.id.map_or_else(
                || Selection::FlowNode(neighbor.kind.clone(), neighbor.name.clone()),
                Selection::Definition,
            );
            let info = &flow.evidence[i];
            let color = match edge.detail.as_str() {
                "on" => BLUE,
                "spawns" => MINT,
                _ => ACCENT,
            };
            let suffix = if info.observed.is_empty() {
                "declared".into()
            } else {
                format!("×{}", info.count())
            };
            panel = panel.child(
                row()
                    .id((if incoming { "incoming" } else { "outgoing" }, i))
                    .px_2()
                    .gap_1()
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(HOVER)))
                    .child(label(edge.detail.clone()).text_color(rgb(color)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(short_name(&neighbor.name)),
                    )
                    .child(label(suffix))
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.selection = selection.clone();
                        cx.notify();
                    })),
            );
            if neighbor.id.is_some() {
                panel = panel.child(label(neighbor.target.clone()).px_2());
            }
            for ty in &info.declared {
                if ty.contains('<') {
                    panel = panel.child(div().px_2().text_size(px(11.)).child(ty.clone()));
                }
            }
            for e in &info.observed {
                let task = e
                    .task_id
                    .map_or_else(String::new, |id| format!(" · last task #{id}"));
                panel = panel.child(
                    div()
                        .px_2()
                        .text_size(px(11.))
                        .text_color(rgb(MINT))
                        .child(format!("{} → {} · ×{}{}", e.from, e.to, e.count, task)),
                );
            }
        }
    }
    if !found {
        panel = panel.child(label("No edges in this view").px_2());
    }
    panel
}

#[cfg(all(test, feature = "preview", debug_assertions))]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;
    use std::fs;
    #[gpui::test]
    fn inspect_nested_generic_and_follow_references_without_writes(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let manifest = "[package]\nname='sekaio'\nversion='0.1.0'\nedition='2024'\n[package.metadata.sekaio]\nrole='plugin'\n[workspace]\n";
        let lib = "mod nested;";
        let src = "#[derive(Event)] pub struct Data<T>{pub payload:T}\n#[system(on(Data<u32>))] pub fn consume(w:&mut World){}";
        fs::create_dir(root.join("src")).unwrap();
        let files = [
            ("Cargo.toml", manifest),
            ("src/lib.rs", lib),
            ("src/nested.rs", src),
        ];
        for (path, text) in files {
            fs::write(root.join(path), text).unwrap();
        }
        let (view, cx) = cx.add_window_view(|_, cx| Workbench::new(root.clone(), cx));
        cx.run_until_parked();
        let click = |cx: &mut VisualTestContext, name: &'static str| {
            let p = cx
                .debug_bounds(name)
                .unwrap_or_else(|| panic!("Missing {name}"))
                .center();
            cx.simulate_click(p, Modifiers::default());
            cx.run_until_parked();
        };
        assert!(cx.debug_bounds("edit-version").is_none());
        assert!(cx.debug_bounds("add-dependency").is_none());
        click(cx, "definition-0");
        assert!(cx.debug_bounds("open-file").is_some());
        assert!(cx.debug_bounds("edit-object").is_none());
        click(cx, "reverse-0");
        cx.read(|cx| {
            let v = view.read(cx);
            assert!(matches!(v.selection, Selection::Definition(1)));
            assert_eq!(
                v.data.as_ref().unwrap().definitions[0].shape.fields[0].0,
                "payload"
            );
        });
        assert!(cx.debug_bounds("edit-object").is_none());
        click(cx, "back-package");
        for (path, text) in files {
            assert_eq!(fs::read_to_string(root.join(path)).unwrap(), text);
        }
    }
}
