use super::*;
use crate::manifest::{self as cargo, Action};
use composition::{Plan, Review};

pub(super) struct Edit {
    pub(super) member: usize,
    action: Option<Action>,
    snapshot: String,
    input: Entity<search::Search>,
    review: Option<Review>,
}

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

    fn edit_manifest(&mut self, i: usize, action: Option<Action>, cx: &mut Context<Self>) {
        if self.loading
            || (!self
                .manifest_edit
                .as_ref()
                .is_some_and(|e| e.member == i && e.action.is_none())
                && !self.can_reload(cx))
        {
            return;
        }
        let Some(w) = &self.data else { return };
        let mut start = || {
            let (snapshot, doc) = cargo::read(w, i)?;
            let (hint, value) = match action {
                Some(Action::Field(key)) => (
                    key,
                    doc["package"]
                        .get(key)
                        .and_then(|x| x.as_str())
                        .unwrap_or(""),
                ),
                Some(Action::Add(j)) => {
                    cargo::candidate(w, i, j)?;
                    ("Dependency alias", w.members[j].name.as_str())
                }
                _ => ("", ""),
            };
            Ok(Edit {
                member: i,
                action,
                snapshot,
                input: cx.new(|cx| search::Search::field(cx, hint, value)),
                review: None,
            })
        };
        match start() {
            Ok(edit) => {
                self.manifest_edit = Some(edit);
                self.error = None;
                if !matches!(action, Some(Action::Field(_))) {
                    self.folded.remove("Dependencies");
                }
            }
            Err(e) => self.error = Some(e),
        }
        cx.notify();
    }

    fn confirm_manifest(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        let (Some(w), Some(edit)) = (self.data.clone(), &self.manifest_edit) else {
            return;
        };
        let Some(action) = edit.action else { return };
        let i = edit.member;
        let input = edit.input.read(cx).text().to_owned();
        let snapshot = edit.snapshot.clone();
        self.error = None;
        if let Some(review) = &edit.review {
            let change = review.plan.source.clone();
            let Some(dir) = change.path.parent().map(PathBuf::from) else {
                return;
            };
            self.write_source(cx, Some(dir), move |w| {
                if cargo::plan(w, i, action, &input, &snapshot)? != change {
                    return Err("Manifest changed since review".into());
                }
                change.commit()
            });
            return;
        }
        self.loading = true;
        let job = cx.background_spawn(async move { cargo::plan(&w, i, action, &input, &snapshot) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |v, cx| {
                v.loading = false;
                if let Some(edit) = &mut v.manifest_edit {
                    match result {
                        Ok(source) => {
                            edit.review = Some(Review::new(Plan {
                                source,
                                manifest: None,
                            }))
                        }
                        Err(error) => v.error = Some(error),
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn manifest_form(&self, w: &Workspace, edit: &Edit, cx: &Context<Self>) -> Div {
        let i = edit.member;
        let mut form = col()
            .flex_none()
            .gap_2()
            .px_3()
            .py_1()
            .child(label(w.members[i].name.clone()))
            .child(div().font_weight(FontWeight::SEMIBOLD).child("Cargo.toml"));
        let cancel =
            button("cancel-manifest", "Cancel", false).on_click(cx.listener(|v, _, _, cx| {
                if !v.loading {
                    v.manifest_edit = None;
                    v.error = None;
                    cx.notify();
                }
            }));
        let Some(action) = edit.action else {
            let mut found = false;
            for (j, m) in w
                .members
                .iter()
                .enumerate()
                .filter(|(j, _)| cargo::candidate(w, i, *j).is_ok())
            {
                found = true;
                form = form.child(
                    button(("pick-dependency", j), m.name.clone(), false)
                        .debug_selector(move || format!("pick-dependency-{j}"))
                        .on_click(cx.listener(move |v, _, _, cx| {
                            v.edit_manifest(i, Some(Action::Add(j)), cx)
                        })),
                );
            }
            if !found {
                form = form.child(label("No eligible workspace libraries"));
            }
            return form.child(cancel);
        };
        if let Some(review) = &edit.review {
            form = form.child(col().h(px(240.)).child(review.view()));
        } else {
            form = form.child(label(match action {
                Action::Field("edition") => {
                    "Changing the Rust edition can break builds. Check compatibility.".into()
                }
                Action::Field(key) => format!("Edit {key}"),
                Action::Add(j) => format!("Add {} as", w.members[j].name),
                Action::Remove(j) => format!(
                    "Remove {}? Check indirect uses before applying.",
                    w.members[j].name
                ),
            }));
            if !matches!(action, Action::Remove(_)) {
                form = form.child(div().h(px(23.)).child(edit.input.clone()));
            }
        }
        let title = if edit.review.is_some() {
            "Apply"
        } else {
            "Review"
        };
        form.child(
            row().gap_1().child(cancel).child(
                button("confirm-manifest", title, true)
                    .debug_selector(move || format!("manifest-{}", title.to_lowercase()))
                    .on_click(cx.listener(|v, _, _, cx| v.confirm_manifest(cx))),
            ),
        )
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
            let editable = doc.is_some() && local.is_none_or(|x| x.is_str());
            let value = if inherited {
                format!("{value}  ·  workspace")
            } else if value.is_empty() {
                "—".to_string()
            } else {
                value
            };
            body = body.child(
                row()
                    .pr_2()
                    .child(property(title, value).flex_1().min_w_0())
                    .when(editable, |s| {
                        s.child(
                            button(key, "Edit", false)
                                .px_2()
                                .debug_selector(move || format!("edit-{key}"))
                                .on_click(cx.listener(move |v, _, _, cx| {
                                    v.edit_manifest(i, Some(Action::Field(key)), cx)
                                })),
                        )
                    }),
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
            if outgoing {
                section = section
                    .drag_over::<project::DragPackage>(|s, _, _, _| s.bg(rgb(SELECT)))
                    .on_drop(cx.listener(move |v, item: &project::DragPackage, _, cx| {
                        v.edit_manifest(i, Some(Action::Add(item.0)), cx)
                    }));
            }
            if self.folded.contains(title) {
                body = body.child(section);
                continue;
            }
            let doc = if outgoing {
                section = section.child(
                    row()
                        .px_3()
                        .gap_2()
                        .child(
                            button("add-dependency", "+ Add", false)
                                .debug_selector(|| "add-dependency".into())
                                .on_click(
                                    cx.listener(move |v, _, _, cx| v.edit_manifest(i, None, cx)),
                                ),
                        )
                        .child(label("or drop a workspace package")),
                );
                w.members[i].document.as_ref()
            } else {
                None
            };
            for (n, e) in links.into_iter().enumerate() {
                let other = if outgoing { e.to } else { e.from };
                let m = &w.members[other];
                let removable = doc
                    .as_ref()
                    .and_then(|d| cargo::removable(w, i, other, d))
                    .is_some();
                section = section.child(
                    row()
                        .px_3()
                        .gap_1()
                        .child(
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
                                .child(
                                    label(e.detail.clone()).ml_4().text_color(rgb(if e.invalid {
                                        BAD
                                    } else {
                                        MUTED
                                    })),
                                )
                                .on_click(cx.listener(move |v, _, _, cx| {
                                    v.pinned = None;
                                    v.choose(Some(other));
                                    v.expanded = false;
                                    cx.notify();
                                })),
                        )
                        .when(removable, |s| {
                            s.child(
                                button(("remove-dependency", n), "Remove", false)
                                    .px_2()
                                    .debug_selector(move || format!("remove-dependency-{other}"))
                                    .on_click(cx.listener(move |v, _, _, cx| {
                                        v.edit_manifest(i, Some(Action::Remove(other)), cx)
                                    })),
                            )
                        }),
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
