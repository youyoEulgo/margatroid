use super::*;
use crate::manifest as cargo;

impl Workbench {
    fn manifest_section(
        &self,
        title: &'static str,
        count: Option<usize>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        strip()
            .id(title)
            .px_2()
            .gap_2()
            .cursor_pointer()
            .hover(|s| s.bg(rgb(HOVER)))
            .child(icon(
                if self.folded.contains(title) {
                    Icon::Right
                } else {
                    Icon::Down
                },
                MUTED,
            ))
            .child(
                div()
                    .flex_1()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .when_some(count, |s, n| s.child(label(n.to_string())))
            .on_click(cx.listener(move |v, _, _, cx| {
                if !v.folded.remove(title) {
                    v.folded.insert(title);
                }
                cx.notify();
            }))
    }

    pub(super) fn package_properties(&self, w: &Workspace, i: usize, cx: &Context<Self>) -> Div {
        let mut body = col()
            .flex_none()
            .gap_1()
            .child(self.manifest_section("Metadata", None, cx));
        if self.folded.contains("Metadata") {
            return body;
        }
        let Some(p) = cargo::package(w, i) else {
            return body.child(label("No Cargo metadata"));
        };
        let doc = w.members[i].document.as_ref();
        let mut from_workspace = false;
        for (key, title, value) in [
            ("version", "Version", p.version.to_string()),
            (
                "description",
                "Description",
                p.description.clone().unwrap_or_default(),
            ),
            ("edition", "Edition", p.edition.to_string()),
        ] {
            let local = doc.as_ref().and_then(|doc| doc["package"].get(key));
            let inherited = local
                .and_then(|x| x.get("workspace"))
                .and_then(|x| x.as_bool())
                == Some(true);

            let value = if inherited {
                from_workspace = true;
                format!("{value}  ·  workspace")
            } else if value.is_empty() {
                "—".to_string()
            } else {
                value
            };
            body = body.child(property(title, value));
        }
        if from_workspace {
            let manifest = w.root.join("Cargo.toml");
            body = body.child(
                row().px_3().child(
                    button("workspace-manifest", "Open workspace Cargo.toml", false)
                        .on_click(move |_, _, cx| cx.open_with_system(&manifest)),
                ),
            );
        }
        for target in &w.members[i].target_docs {
            body = body.child(inspector::documentation(
                format!("{} · {}", target.kind, target.name),
                &target.docs,
            ));
        }
        body
    }

    pub(super) fn package_dependencies(&self, w: &Workspace, i: usize, cx: &Context<Self>) -> Div {
        let mut body = col().flex_none().gap_1();
        for (title, outgoing) in [("Dependencies", true), ("Used by", false)] {
            let links = w
                .edges
                .iter()
                .filter(|e| if outgoing { e.from == i } else { e.to == i })
                .collect::<Vec<_>>();
            let mut section = col()
                .id(("links", usize::from(outgoing)))
                .flex_none()
                .gap_1()
                .child(self.manifest_section(title, Some(links.len()), cx));
            if self.folded.contains(title) {
                body = body.child(section);
                continue;
            }
            for (n, e) in links.into_iter().enumerate() {
                let other = if outgoing { e.to } else { e.from };
                let m = &w.members[other];
                section = section.child(
                    row().px_3().gap_1().child(
                        col()
                            .id((if outgoing { "out" } else { "in" }, n))
                            .flex_1()
                            .min_w_0()
                            .cursor_pointer()
                            .py_1()
                            .hover(|s| s.bg(rgb(HOVER)))
                            .child(
                                row()
                                    .gap_2()
                                    .child(dot(role(m.role).1))
                                    .child(m.name.clone()),
                            )
                            .child(label(e.detail.clone()).ml_4().text_color(rgb(if e.invalid {
                                BAD
                            } else {
                                MUTED
                            })))
                            .on_click(cx.listener(move |v, _, _, cx| {
                                v.pinned = None;
                                v.choose(Some(other));
                                v.expanded = false;
                                cx.notify();
                            })),
                    ),
                );
            }
            body = body.child(section);
            if outgoing {
                let external = cargo::package(w, i)
                    .into_iter()
                    .flat_map(|p| &p.dependencies)
                    .filter(|d| cargo::member(w, d).is_none())
                    .collect::<Vec<_>>();
                let title = "External Dependencies";
                body = body.child(self.manifest_section(title, Some(external.len()), cx));
                if !self.folded.contains(title) {
                    for d in external {
                        let mut detail = format!("{} · {}", d.kind, d.req);
                        if let Some(alias) = &d.rename {
                            detail.push_str(&format!(" · as {alias}"));
                        }
                        if d.optional {
                            detail.push_str(" · optional");
                        }
                        if let Some(target) = &d.target {
                            detail.push_str(&format!(" · {target}"));
                        }
                        body = body.child(col().px_3().child(d.name.clone()).child(label(detail)));
                    }
                }
            }
        }
        let incoming = format!(" -> {} (", w.members[i].name);
        let diagnostics = w
            .diagnostics
            .iter()
            .filter(|text| {
                // Diagnostics can use either absolute paths or workspace-relative source paths.
                if text.contains(&incoming) {
                    return true;
                }
                let location = text.strip_prefix("module cycle at ").unwrap_or(text);
                let path = w.root.join(location.split(':').next().unwrap_or_default());
                w.members
                    .iter()
                    .enumerate()
                    .filter_map(|(id, m)| Some((id, m.manifest.parent()?)))
                    .filter(|(_, dir)| path.starts_with(dir))
                    .max_by_key(|(_, dir)| dir.components().count())
                    .is_some_and(|(id, _)| id == i)
            })
            .collect::<Vec<_>>();
        body = body.child(self.manifest_section("Diagnostics", Some(diagnostics.len()), cx));
        if !self.folded.contains("Diagnostics") {
            for text in diagnostics {
                body = body.child(div().px_3().text_color(rgb(BAD)).child(text.clone()));
            }
        }
        body
    }
}
