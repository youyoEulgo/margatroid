use super::*;
use crate::draft::Plan;
use crate::{bindings, definition};
mod review;
use review::Review;
use search::Search;
use std::collections::BTreeSet;

const RELATIONS: [(&str, &str, &str); 7] = [
    ("on", "On", "Event"),
    ("reads", "Reads", "Component"),
    ("writes", "Writes", "Component"),
    ("resources", "Resource reads", "Resource"),
    ("resources_mut", "Resource writes", "Resource"),
    ("emits", "Emits", "Event"),
    ("spawns", "Spawns", "AsyncTask"),
];
#[derive(Clone, PartialEq, Eq)]
struct Link {
    relation: &'static str,
    id: usize,
    path: String,
    dependency: Option<String>,
}
#[derive(Clone, Default, PartialEq, Eq)]
struct State {
    once: bool,
    template: String,
    links: Vec<Link>,
    fields: Vec<(String, String)>,
}

pub(in crate::ui) struct Creation {
    member: usize,
    kind: &'static str,
    name: Entity<Search>,
    fields: Vec<(Entity<Search>, Entity<Search>)>,
    state: State,
    past: Vec<State>,
    future: Vec<State>,
    review: Option<Review>,
}
#[derive(Clone)]
struct Request {
    package: String,
    kind: &'static str,
    name: String,
    state: State,
}
impl Request {
    fn plan(&self, w: &Workspace) -> Result<Plan, String> {
        let mut deps = BTreeSet::new();
        let state = &self.state;
        let options = match self.kind {
            "Compose" => state.template.clone(),
            "Component" | "Resource" | "Event" => {
                let mut entries = vec![];
                for (key, ty) in &state.fields {
                    syn::parse_str::<syn::Ident>(key)
                        .map_err(|_| "Enter one field name per row.")?;
                    syn::parse_str::<syn::Type>(ty)
                        .map_err(|_| "Enter one Rust type per field.")?;
                    entries.push(format!("{key}: {ty}"));
                }
                entries.join(", ")
            }
            "System" | "AsyncTask" => {
                for l in &state.links {
                    let binding = bindings::contract(w, &self.package, l.id)?;
                    if binding.path != l.path || binding.dependency != l.dependency {
                        return Err("Contract changed; refresh the workspace.".into());
                    }
                    deps.extend(binding.dependency);
                }
                let mut attrs = vec![];
                if self.kind == "System" && !state.links.iter().any(|l| l.relation == "on") {
                    attrs.push("always".into());
                }
                for (key, _, _) in RELATIONS {
                    let paths = state
                        .links
                        .iter()
                        .filter(|l| l.relation == key)
                        .map(|l| l.path.as_str())
                        .collect::<Vec<_>>();
                    if !paths.is_empty() {
                        attrs.push(format!("{key}({})", paths.join(", ")));
                    }
                }
                attrs.join(", ")
            }
            _ => String::new(),
        };
        let source = if self.kind == "Entry" {
            crate::entry::new_binary(w, &self.package, &self.name)?
        } else if self.kind == "Schedule" {
            definition::plan(w, &self.package, &self.name, state.once)?
        } else {
            definition::create(w, &self.package, self.kind, &self.name, &options)?
        };
        if self.kind == "Compose" {
            return Plan::new_builder(w, &self.package, source);
        }
        let manifest =
            bindings::plan_dependencies(w, &self.package, &deps.into_iter().collect::<Vec<_>>())?;
        Ok(Plan { source, manifest })
    }
}
impl Creation {
    fn snapshot(&self, cx: &App) -> State {
        let mut state = self.state.clone();
        state.fields = self
            .fields
            .iter()
            .map(|(name, ty)| {
                (
                    name.read(cx).text().trim().to_owned(),
                    ty.read(cx).text().trim().to_owned(),
                )
            })
            .collect();
        state
    }
    fn restore(&mut self, state: State, cx: &mut Context<Workbench>) {
        self.fields = state
            .fields
            .iter()
            .map(|(name, ty)| {
                (
                    cx.new(|cx| Search::field(cx, "Field name", name)),
                    cx.new(|cx| Search::field(cx, "Rust type", ty)),
                )
            })
            .collect();
        self.state = state;
    }
    fn request(&self, w: &Workspace, cx: &App) -> Request {
        Request {
            package: w.members[self.member].name.clone(),
            kind: self.kind,
            name: self.name.read(cx).text().trim().to_owned(),
            state: self.snapshot(cx),
        }
    }
}
fn action(id: &'static str, text: &'static str, primary: bool) -> Stateful<Div> {
    button(id, text, primary)
        .px_2()
        .debug_selector(move || id.into())
}
impl Workbench {
    #[cfg(feature = "preview")]
    pub(in crate::ui) fn preview_creation(&mut self, i: usize, kind: &str, cx: &mut Context<Self>) {
        if let Some(&(kind, _)) = groups(self.data.as_ref().unwrap().members[i].role)
            .iter()
            .find(|(k, _)| *k == kind)
        {
            self.start_creation(i, kind, cx);
        }
    }
    pub(in crate::ui) fn start_creation(
        &mut self,
        member: usize,
        kind: &'static str,
        cx: &mut Context<Self>,
    ) {
        if self.loading || self.wizard.is_some() || !self.can_reload(cx) {
            return;
        }
        let hint = match kind {
            "Schedule" => "Schedule name",
            "System" | "AsyncTask" | "Module" | "Entry" => "snake_case name",
            _ => "PascalCase name",
        };
        self.creation = Some(Creation {
            member,
            kind,
            name: cx.new(|cx| Search::field(cx, hint, "")),
            fields: vec![],
            state: State {
                template: "Standard".into(),
                ..Default::default()
            },
            past: vec![],
            future: vec![],
            review: None,
        });
        self.error = None;
        cx.notify();
    }
    fn change_creation(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut State)) {
        if self.loading {
            return;
        }
        let Some(form) = &mut self.creation else {
            return;
        };
        if form.review.is_some() {
            return;
        }
        let prev = form.snapshot(cx);
        let mut next = prev.clone();
        f(&mut next);
        if prev != next {
            if form.past.len() == 64 {
                form.past.remove(0);
            }
            form.past.push(prev);
            form.future.clear();
            form.restore(next, cx);
        }
        self.error = None;
        cx.notify();
    }
    fn drop_contract(
        &mut self,
        key: &'static str,
        expected: &str,
        id: usize,
        cx: &mut Context<Self>,
    ) {
        let (Some(form), Some(w)) = (&self.creation, &self.data) else {
            return;
        };
        let result = (|| -> Result<Link, String> {
            if w.definitions.get(id).is_none_or(|d| d.kind != expected) {
                return Err(format!("Drop a {expected} here."));
            }
            let pair = match key {
                "reads" => "writes",
                "writes" => "reads",
                "resources" => "resources_mut",
                "resources_mut" => "resources",
                _ => key,
            };
            if form
                .state
                .links
                .iter()
                .any(|l| l.id == id && (l.relation == key || l.relation == pair))
            {
                return Err("Already declared; remove the existing reference first.".into());
            }
            let binding = bindings::contract(w, &w.members[form.member].name, id)?;
            Ok(Link {
                relation: key,
                id,
                path: binding.path,
                dependency: binding.dependency,
            })
        })();
        match result {
            Ok(link) => self.change_creation(cx, |s| s.links.push(link)),
            Err(e) => {
                self.error = Some(e);
                cx.notify();
            }
        }
    }
    fn review_creation(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        let (Some(form), Some(w)) = (&self.creation, self.data.clone()) else {
            return;
        };
        let request = form.request(&w, cx);
        self.loading = true;
        self.error = None;
        let job = cx.background_spawn(async move { request.plan(&w).map(Review::new) });
        cx.spawn(async move |view, cx| {
            let result = job.await;
            let _ = view.update(cx, |v, cx| {
                v.loading = false;
                if let Some(f) = &mut v.creation {
                    match result {
                        Ok(review) => f.review = Some(review),
                        Err(err) => v.error = Some(err),
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    // Only explicit Project creation commits a reviewed source plan.
    fn write_source(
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
                        view.created = reveal;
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
    fn apply_creation(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        let (Some(form), Some(w)) = (&self.creation, &self.data) else {
            return;
        };
        let Some(review) = &form.review else {
            return;
        };
        let expected = review.plan.clone();
        let request = form.request(w, cx);
        let dir = w.members[form.member]
            .manifest
            .parent()
            .map(|p| p.to_owned());
        self.write_source(cx, dir, move |w| {
            let fresh = Workspace::load(&w.root)?;
            if *expected != request.plan(&fresh)? {
                return Err(
                    "Source or dependencies changed since review. Refresh and try again.".into(),
                );
            }
            if request.kind == "Entry" {
                return crate::entry::create_binary(&expected.source);
            }
            expected.apply()
        });
    }
    // Occlude only the dialog: Project remains available for browsing and contract drops.
    pub(in crate::ui) fn creation_dialog(&self, w: &Workspace, cx: &Context<Self>) -> Option<Div> {
        let form = self.creation.as_ref()?;
        Some(
            col()
                .absolute()
                .right(px(10.))
                .top(px(TOP + 10.))
                .bottom(px(STATUS + 10.))
                .w(px(if form.review.is_some() { 540. } else { 360. }))
                .max_w_full()
                .occlude()
                .rounded(px(5.))
                .shadow_lg()
                .border_1()
                .border_color(rgb(BORDER))
                .bg(rgb(PANEL))
                .overflow_hidden()
                .child(self.creation_form(w, form, cx)),
        )
    }
    fn creation_form(&self, w: &Workspace, form: &Creation, cx: &Context<Self>) -> Div {
        let m = &w.members[form.member];
        let kind = form.kind;
        let header = col()
            .flex_none()
            .px_3()
            .gap_1()
            .py_2()
            .child(
                row().gap_2().child(project::symbol(kind, 18.)).child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(format!("New {kind}")),
                ),
            )
            .child(
                label(format!(
                    "{}  /  {}",
                    m.name,
                    if kind == "Entry" {
                        "src/bin"
                    } else {
                        "Library root"
                    }
                ))
                .truncate(),
            );
        let panel = col().flex_1().min_h_0().child(header);
        let mut controls = row().px_2().py_2().gap_1().flex_none().bg(rgb(HEADER));
        if self.loading {
            return panel.child(controls.child(label("Working…")));
        }
        if let Some(review) = &form.review {
            return panel.child(review.view()).child(
                controls
                    .child(action("back-creation", "Back", false).on_click(cx.listener(
                        |v, _, _, cx| {
                            if let Some(f) = &mut v.creation {
                                f.review = None;
                            }
                            v.error = None;
                            cx.notify();
                        },
                    )))
                    .child(div().flex_1())
                    .child(
                        action("create-label", "Create", true)
                            .on_click(cx.listener(|v, _, _, cx| v.apply_creation(cx))),
                    ),
            );
        }
        let mut body = col()
            .id("new-object")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px_3()
            .gap_2()
            .child(div().h(px(26.)).flex_none().child(form.name.clone()));
        match kind {
            "Schedule" => {
                body = body
                    .child(
                        row().gap_2().child(label("Execution")).child(
                            action(
                                "label-lifetime",
                                if form.state.once { "Once" } else { "Recurring" },
                                false,
                            )
                            .on_click(cx.listener(|v, _, _, cx| {
                                v.change_creation(cx, |s| s.once = !s.once)
                            })),
                        ),
                    )
                    .child(label("Declares the label without mounting it."));
            }
            "Component" | "Resource" | "Event" => {
                body = body.child(
                    row()
                        .child(label("Public fields"))
                        .child(div().flex_1())
                        .child(action("add-field", "+ Field", false).on_click(cx.listener(
                            |v, _, _, cx| {
                                v.change_creation(cx, |s| s.fields.push(Default::default()))
                            },
                        ))),
                );
                for (j, (name, ty)) in form.fields.iter().enumerate() {
                    body = body.child(
                        row()
                            .flex_none()
                            .gap_1()
                            .h(px(26.))
                            .child(div().flex_1().min_w_0().child(name.clone()))
                            .child(":")
                            .child(div().flex_1().min_w_0().child(ty.clone()))
                            .child(button(("remove-field", j), "×", false).px_2().on_click(
                                cx.listener(move |v, _, _, cx| {
                                    v.change_creation(cx, |s| {
                                        s.fields.remove(j);
                                    })
                                }),
                            )),
                    );
                }
                body = body.child(label(
                    "No fields creates a unit struct. Types must be in scope.",
                ));
            }
            "Compose" => {
                body = body.child(label("Template"));
                let choices = ["Standard".to_owned(), "Empty".to_owned()]
                    .into_iter()
                    .chain(
                        w.assemblies
                            .iter()
                            .filter(|a| {
                                a.package == m.name
                                    && a.error.is_none()
                                    && crate::manifest::package(w, form.member).is_some_and(|p| {
                                        p.targets.iter().any(|t| {
                                            t.is_lib() && t.src_path.as_std_path() == a.file
                                        })
                                    })
                            })
                            .map(|a| format!("Copy:{}", a.name)),
                    );
                for (n, template) in choices.enumerate() {
                    body = body.child(
                        button(
                            ("template", n),
                            template.clone(),
                            form.state.template == template,
                        )
                        .on_click(cx.listener(move |v, _, _, cx| {
                            v.change_creation(cx, |s| s.template = template.clone())
                        })),
                    );
                }
                body = body.child(label(
                    "Standard installs the event-driven runtime. Copies are independent.",
                ));
            }
            "System" | "AsyncTask" => {
                if kind == "System" {
                    body = body.child(row().gap_2().child(label("Trigger")).child(
                        if form.state.links.iter().any(|l| l.relation == "on") {
                            "Event"
                        } else {
                            "Always"
                        },
                    ));
                }
                body = body.child(label(
                    "Drag contracts from Project. Edit the function body in Rust.",
                ));
                for (key, title, expected) in RELATIONS {
                    if kind == "AsyncTask" && !matches!(key, "emits" | "spawns") {
                        continue;
                    }
                    body = body.child(
                        row()
                            .id(key)
                            .debug_selector(move || format!("drop-{key}"))
                            .bg(rgb(BASE))
                            .px_2()
                            .flex_none()
                            .h(px(28.))
                            .gap_1()
                            .drag_over::<project::DragDefinition>(|s, _, _, _| s.bg(rgb(SELECT)))
                            .on_drop(cx.listener(
                                move |v, item: &project::DragDefinition, _, cx| {
                                    v.drop_contract(key, expected, item.0, cx)
                                },
                            ))
                            .child(title)
                            .child(div().flex_1())
                            .child(project::symbol(expected, 14.))
                            .child(label(expected))
                            .child("↓"),
                    );
                    for (n, link) in form
                        .state
                        .links
                        .iter()
                        .enumerate()
                        .filter(|(_, l)| l.relation == key)
                    {
                        body = body.child(
                            row()
                                .gap_1()
                                .child(div().flex_1().truncate().child(link.path.clone()))
                                .child(button(("remove-relation", n), "×", false).px_2().on_click(
                                    cx.listener(move |v, _, _, cx| {
                                        v.change_creation(cx, |s| {
                                            s.links.remove(n);
                                        })
                                    }),
                                )),
                        );
                    }
                }
            }
            "Entry" => {
                body = body
                    .child(label(
                        "Create an empty binary. Wire the composition in Rust.",
                    ))
                    .child(label("For multiple binaries use cargo run --bin NAME."));
            }
            _ => body = body.child(label("Adds a public inline module in the library root.")),
        }
        for (redo, id, title, empty) in [
            (false, "undo-new", "Undo", form.past.is_empty()),
            (true, "redo-new", "Redo", form.future.is_empty()),
        ] {
            controls = controls.child(
                action(id, title, false)
                    .when(empty, |s| s.opacity(0.45).cursor_default())
                    .when(!empty, |s| {
                        s.on_click(cx.listener(move |v, _, _, cx| {
                            if let Some(f) = &mut v.creation {
                                let current = f.snapshot(cx);
                                let (from, to) = if redo {
                                    (&mut f.future, &mut f.past)
                                } else {
                                    (&mut f.past, &mut f.future)
                                };
                                if let Some(s) = from.pop() {
                                    to.push(current);
                                    f.restore(s, cx);
                                    v.error = None;
                                    cx.notify();
                                }
                            }
                        }))
                    }),
            );
        }
        panel.child(body).child(
            controls
                .child(div().flex_1())
                .child(
                    action("cancel-label", "Cancel", false).on_click(cx.listener(|v, _, _, cx| {
                        v.creation = None;
                        v.error = None;
                        cx.notify();
                    })),
                )
                .child(
                    action("review-label", "Review", true)
                        .on_click(cx.listener(|v, _, _, cx| v.review_creation(cx))),
                ),
        )
    }
}
