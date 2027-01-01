use super::*;
use catalog::Item;

#[derive(Clone)]
pub(super) struct DragDefinition(pub usize, String);
impl Render for DragDefinition {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        row()
            .px_2()
            .py_1()
            .bg(rgb(SELECT))
            .text_color(rgb(TEXT))
            .text_size(px(12.))
            .child(self.1.clone())
    }
}
const KINDS: [&str; 8] = [
    "Component",
    "Resource",
    "Event",
    "System",
    "Schedule",
    "AsyncTask",
    "Compose",
    "Entry",
];
pub(super) fn kind_color(kind: &str) -> u32 {
    match kind {
        "Component" => MINT,
        "Resource" => 0xcaa5f8,
        "Event" => ACCENT,
        "System" => BLUE,
        "Schedule" => 0xe9cf7a,
        "AsyncTask" => 0x73d9d3,
        "Entry" => MINT,
        "Compose" => role(Some(Role::Compose)).1,
        _ => MUTED,
    }
}
fn kind_icon(kind: &str) -> Icon {
    match kind {
        "Component" => Icon::Cube,
        "Resource" => Icon::Resource,
        "Event" => Icon::Event,
        "System" => Icon::System,
        "Schedule" => Icon::Clock,
        "AsyncTask" => Icon::Task,
        "Compose" => Icon::Layers,
        _ => Icon::Code,
    }
}
pub(super) fn symbol(kind: &str, side: f32) -> impl IntoElement {
    sized_icon(kind_icon(kind), kind_color(kind), side)
}
pub(super) struct Browser {
    pub scope: Scope,
    pub by_role: bool,
    pub folded: Vec<Scope>,
    pub list: bool,
    kind: Option<&'static str>,
    filters: bool,
    create: bool,
    tree_scroll: UniformListScrollHandle,
    results: UniformListScrollHandle,
}
impl Default for Browser {
    fn default() -> Self {
        Self {
            scope: Scope::All,
            by_role: false,
            folded: Vec::new(),
            list: false,
            kind: None,
            filters: false,
            create: false,
            tree_scroll: UniformListScrollHandle::new(),
            results: UniformListScrollHandle::new(),
        }
    }
}
impl Browser {
    pub fn reset_results(&self) {
        self.results.scroll_to_item(0, ScrollStrategy::Top);
    }
    fn reveal(&mut self, w: &Workspace) {
        let path = catalog::breadcrumb(w, &self.scope, self.by_role);
        self.folded
            .retain(|s| !path.iter().any(|(item, _)| item == s && s != &self.scope));
        if let Some(i) = catalog::tree(w, self.by_role, &self.folded)
            .iter()
            .position(|e| e.scope == self.scope)
        {
            self.tree_scroll.scroll_to_item(i, ScrollStrategy::Nearest);
        }
    }
}
impl Workbench {
    pub(super) fn browse(&mut self, scope: Scope) {
        self.member = match scope {
            Scope::Member(i) => Some(i),
            _ => None,
        };
        self.selection = Selection::Scope(scope.clone());
        self.browser.scope = scope;
        self.browser.reset_results();
        if let Some(w) = &self.data {
            self.browser.reveal(w);
        }
    }
    fn tree_view(&self, w: Arc<Workspace>, cx: &Context<Self>) -> impl IntoElement {
        let entries = catalog::tree(&w, self.browser.by_role, &self.browser.folded);
        uniform_list(
            "scope-tree",
            entries.len(),
            cx.processor(move |v, range: std::ops::Range<usize>, _, cx| {
                range
                    .map(|i| {
                        let e = &entries[i];
                        let scope = e.scope.clone();
                        let toggle = scope.clone();
                        let closed = v.browser.folded.contains(&scope);
                        let glyph = match e.scope {
                            Scope::Member(j) => icon(Icon::Cube, role(w.members[j].role).1),
                            Scope::Role(r) => icon(Icon::Layers, role(r).1),
                            _ => icon(Icon::Folder, 0xe2bb74),
                        };
                        row()
                            .id(("entry", i))
                            .debug_selector(|| format!("scope-{i}"))
                            .cursor_pointer()
                            .h(px(22.))
                            .w_full()
                            .pl(px(3. + e.depth as f32 * 12.))
                            .pr_2()
                            .gap(px(4.))
                            .when(scope == v.browser.scope, |s| s.bg(rgb(SELECT)))
                            .hover(|s| s.bg(rgb(HOVER)))
                            .child(row().id(("fold", i)).w(px(15.)).h_full().flex_none().when(
                                e.branch,
                                |s| {
                                    s.child(icon(
                                        if closed { Icon::Right } else { Icon::Down },
                                        MUTED,
                                    ))
                                    .on_click(cx.listener(
                                        move |v, _, _, cx| {
                                            cx.stop_propagation();
                                            if closed {
                                                v.browser.folded.retain(|s| s != &toggle);
                                            } else {
                                                v.browser.folded.push(toggle.clone());
                                            }
                                            cx.notify();
                                        },
                                    ))
                                },
                            ))
                            .child(glyph)
                            .child(div().flex_1().truncate().child(e.name.clone()))
                            .when(e.count > 0, |s| s.child(label(e.count.to_string())))
                            .on_click(cx.listener(move |v, _, _, cx| {
                                v.browse(scope.clone());
                                cx.notify();
                            }))
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.browser.tree_scroll)
        .size_full()
    }
    fn navigator(&self, w: Arc<Workspace>, width: f32, cx: &Context<Self>) -> Div {
        let mut modes = strip().px_1().gap_1();
        for (by_role, name) in [(false, "Project"), (true, "Crates")] {
            modes = modes.child(
                button(name, name, by_role == self.browser.by_role)
                    .debug_selector(|| name.to_owned())
                    .px(px(6.))
                    .flex_1()
                    .on_click(cx.listener(move |v, _, _, cx| {
                        if by_role != v.browser.by_role {
                            v.browser.by_role = by_role;
                            if matches!(v.browser.scope, Scope::Role(_) | Scope::Directory(_)) {
                                v.browse(Scope::All);
                            } else if let Some(w) = &v.data {
                                v.browser.reveal(w);
                            }
                            cx.notify();
                        }
                    })),
            );
        }
        col()
            .w(px(width))
            .flex_none()
            .bg(rgb(PANEL))
            .child(modes)
            .child(div().flex_1().min_h_0().child(self.tree_view(w, cx)))
    }
    fn results(
        &self,
        w: Arc<Workspace>,
        ids: Vec<Item>,
        width: f32,
        cx: &Context<Self>,
    ) -> AnyElement {
        if ids.is_empty() {
            return col()
                .size_full()
                .items_center()
                .justify_center()
                .text_color(rgb(MUTED))
                .child(
                    if self.browser.kind.is_some() || !self.search.read(cx).text().is_empty() {
                        "No matching items"
                    } else {
                        "No items in this scope"
                    },
                )
                .into_any_element();
        }
        let list = self.browser.list;
        let columns = if list {
            1
        } else {
            ((width / 103.).floor() as usize).max(1)
        };
        let cell = width / columns as f32;
        uniform_list(
            "results",
            ids.len().div_ceil(columns),
            cx.processor(move |v, range: std::ops::Range<usize>, _, cx| {
                range
                    .map(|n| {
                        let mut line = row().h(px(if list { 24. } else { 77. })).w_full();
                        for &item in ids.iter().skip(n * columns).take(columns) {
                            let Some(d) = item.details(&w) else {
                                continue;
                            };
                            let kind = d.kind;
                            let (id, selected, name) = match item {
                                Item::Definition(i) => (
                                    ("item", i),
                                    matches!(v.selection, Selection::Definition(j) if j == i),
                                    d.name.to_owned(),
                                ),
                                Item::Entry(n)=>{let (i,target)=w.entries[n];(("app-entry",n),matches!(v.selection,Selection::Entry(j,t) if (i,target)==(j,t)),d.name.to_owned())}
                                Item::Composition(i) => {
                                    let name = if w
                                        .assemblies
                                        .iter()
                                        .enumerate()
                                        .any(|(j, a)| j != i && a.name == d.name)
                                    {
                                        format!("#{} {} ({}:{})", i + 1, d.name, d.target, d.line)
                                    } else {
                                        d.name.to_owned()
                                    };
                                    (
                                        ("composition", i),
                                        matches!(v.selection, Selection::Composition(j) if j == i),
                                        name,
                                    )
                                }
                            };
                            let mut tile = if list {
                                row().w_full().px_2().gap_2()
                            } else {
                                col()
                                    .justify_center()
                                    .items_center()
                                    .gap(px(3.))
                                    .w(px(cell))
                                    .px_1()
                            };
                            if list {
                                tile = tile
                                    .child(symbol(kind, 15.))
                                    .child(div().flex_1().truncate().child(name.clone()))
                                    .child(
                                        label(kind.to_owned())
                                            .w(px(77.))
                                            .text_color(rgb(kind_color(kind))),
                                    )
                                    .when(width > 460., |s| {
                                        s.child(
                                            div()
                                                .w(relative(0.2))
                                                .truncate()
                                                .text_color(rgb(MUTED))
                                                .child(d.target.to_owned()),
                                        )
                                    })
                                    .child(
                                        div()
                                            .w(relative(0.29))
                                            .truncate()
                                            .text_color(rgb(MUTED))
                                            .child(d.source()),
                                    );
                            } else {
                                tile = tile
                                    .child(symbol(kind, 26.))
                                    .child(div().max_w_full().truncate().child(name.clone()))
                                    .child(
                                        label(kind.to_owned())
                                            .text_size(px(10.))
                                            .text_color(rgb(if selected { TEXT } else { MUTED })),
                                    );
                            }
                            let tile = tile
                                .id(id)
                                .cursor_pointer()
                                .h_full()
                                .when(selected, |s| s.bg(rgb(SELECT)))
                                .hover(|s| s.bg(rgb(HOVER)));
                            line = line.child(match item {
                                Item::Definition(i) => tile
                                    .debug_selector(|| format!("definition-{i}"))
                                    .on_drag(DragDefinition(i, name), |item, _, _, cx| {
                                        cx.new(|_| item.clone())
                                    })
                                    .on_click(cx.listener(move |v, event: &ClickEvent, _, cx| {
                                        v.selection = Selection::Definition(i);
                                        if event.click_count() == 2 {
                                            v.open_definition(i, cx);
                                        }
                                        cx.notify();
                                    })),
                                Item::Entry(n)=>{let (i,target)=w.entries[n];tile.debug_selector(move||format!("entry-{n}")).on_click(cx.listener(move|v,_,_,cx|v.open_entry(i,target,false,cx)))}
                                Item::Composition(i) => tile
                                    .debug_selector(|| format!("composition-{i}"))
                                    .on_click(cx.listener(move |v, _, _, cx| {
                                        v.select_composition(i, cx);
                                    })),
                            });
                        }
                        line
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .size_full()
        .track_scroll(&self.browser.results)
        .into_any_element()
    }
    fn crumbs(&self, w: &Workspace, cx: &Context<Self>) -> Div {
        let mut path = row().flex_1().min_w_0().overflow_hidden();
        for (i, (scope, name)) in catalog::breadcrumb(w, &self.browser.scope, self.browser.by_role)
            .into_iter()
            .enumerate()
        {
            if i > 0 {
                path = path.child(icon(Icon::Right, MUTED));
            }
            path = path.child(
                div()
                    .id(("crumb", i))
                    .cursor_pointer()
                    .px_1()
                    .truncate()
                    .hover(|s| s.bg(rgb(HOVER)))
                    .child(name)
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.browse(scope.clone());
                        cx.notify();
                    })),
            );
        }
        path
    }
    fn filters(&self, cx: &Context<Self>) -> impl IntoElement {
        let mut options = row()
            .id("kinds")
            .h(px(27.))
            .flex_none()
            .px_1()
            .gap_1()
            .overflow_x_scroll()
            .bg(rgb(PANEL));
        for (i, kind) in std::iter::once(None)
            .chain(KINDS.into_iter().map(Some))
            .enumerate()
        {
            options = options.child(
                button(
                    ("kind", i),
                    kind.unwrap_or("All"),
                    self.browser.kind == kind,
                )
                .px(px(6.))
                .text_size(px(11.))
                .on_click(cx.listener(move |v, _, _, cx| {
                    v.browser.kind = kind;
                    v.browser.reset_results();
                    v.browser.filters = false;
                    cx.notify();
                })),
            );
        }
        options
    }
    fn creation_tools(&self, w: &Workspace, cx: &Context<Self>) -> impl IntoElement {
        let mut tools = strip()
            .id("creation-tools")
            .overflow_x_scroll()
            .px_1()
            .gap_1()
            .child(
                tool("project-scaffold", Icon::Folder, "Workspace member…", false)
                    .flex_none()
                    .on_click(cx.listener(|v, _, _, cx| {
                        v.browser.create = false;
                        v.new_scaffold(crate::scaffold::Kind::Domain, cx);
                    })),
            );
        if let Scope::Member(i) = self.browser.scope {
            let member = &w.members[i];
            tools = tools.child(
                label(format!("In {}", member.name))
                    .max_w(px(135.))
                    .truncate()
                    .mx_1(),
            );
            for &(kind, _) in package::groups(member.role) {
                let title = match kind {
                    "Compose" => "Composition",
                    "AsyncTask" => "Async Task",
                    _ => kind,
                };
                tools = tools.child(
                    tool(kind, kind_icon(kind), title, false)
                        .flex_none()
                        .debug_selector(move || format!("add-{kind}"))
                        .on_click(cx.listener(move |v, _, _, cx| {
                            v.browser.create = false;
                            v.start_creation(i, kind, cx);
                        })),
                );
            }
        } else {
            tools = tools.child(label("Select a package to create objects."));
        }
        tools
    }
    pub(super) fn project(&self, w: Arc<Workspace>, width: f32, cx: &Context<Self>) -> Div {
        let nav = self.layout.project_width(width);
        let available = width - nav - 5.;
        let query = self.search.read(cx).text();
        let ids = catalog::project_items(&w, &self.browser.scope, query, self.browser.kind);
        let mut bar = strip()
            .px_1()
            .gap_1()
            .child(
                button("project-create", "+ Create", self.browser.create)
                    .debug_selector(|| "project-create".into())
                    .px_1()
                    .on_click(cx.listener(|v, _, _, cx| {
                        v.browser.create = !v.browser.create;
                        cx.notify();
                    })),
            )
            .when(available > 460., |s| s.child(self.crumbs(&w, cx)))
            .when(
                available > 500. && (!query.is_empty() || self.browser.kind.is_some()),
                |s| s.child(label(format!("{} found", ids.len()))),
            )
            .child(
                div()
                    .min_w_0()
                    .w(px((available * 0.34).clamp(102., 210.)))
                    .h(px(23.))
                    .child(self.search.clone()),
            )
            .child(
                tool(
                    "filters",
                    Icon::Sliders,
                    self.browser.kind.unwrap_or("Type"),
                    self.browser.filters || self.browser.kind.is_some(),
                )
                .on_click(cx.listener(|v, _, _, cx| {
                    v.browser.filters = !v.browser.filters;
                    cx.notify();
                })),
            );
        for (list, id, kind) in [(false, "tiles", Icon::Grid), (true, "list", Icon::List)] {
            bar = bar.child(
                tool(id, kind, "", list == self.browser.list).on_click(cx.listener(
                    move |v, _, _, cx| {
                        v.browser.list = list;
                        v.browser.reset_results();
                        cx.notify();
                    },
                )),
            );
        }
        let content = col()
            .flex_1()
            .min_w_0()
            .child(bar)
            .when(self.browser.filters, |s| s.child(self.filters(cx)))
            .when(available <= 460., |s| {
                s.child(self.crumbs(&w, cx).flex_none().h(px(21.)))
            })
            .when(self.browser.list, |s| {
                s.child(
                    row()
                        .h(px(21.))
                        .flex_none()
                        .px_2()
                        .gap_2()
                        .bg(rgb(PANEL))
                        .child(label("Name").flex_1())
                        .child(label("Type").w(px(77.)))
                        .when(available > 460., |s| {
                            s.child(label("Target").w(relative(0.20)))
                        })
                        .child(label("Source").w(relative(0.29))),
                )
            })
            .child(
                div()
                    .min_h_0()
                    .flex_1()
                    .child(self.results(w.clone(), ids, available, cx)),
            );
        col()
            .flex_1()
            .min_h_0()
            .when(self.browser.create, |s| {
                s.child(self.creation_tools(&w, cx))
            })
            .child(
                row()
                    .items_stretch()
                    .flex_1()
                    .min_h_0()
                    .child(self.navigator(w, nav, cx))
                    .child(
                        div()
                            .flex_none()
                            .id("project-divider")
                            .debug_selector(|| "project-divider".to_owned())
                            .w(px(5.))
                            .bg(rgb(BORDER))
                            .cursor(CursorStyle::ResizeLeftRight)
                            .hover(|s| s.bg(rgb(BLUE)))
                            .on_mouse_down(MouseButton::Left, self.grip(Handle::Project, cx)),
                    )
                    .child(content),
            )
    }
}

#[cfg(all(test, feature = "preview", debug_assertions))]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;
    #[gpui::test]
    fn project_selection_and_search(cx: &mut TestAppContext) {
        let (view, cx) = cx
            .add_window_view(|_, cx| Workbench::new(PathBuf::from(env!("CARGO_MANIFEST_DIR")), cx));
        cx.run_until_parked();
        let click = |cx: &mut VisualTestContext, name: &'static str| {
            let p = cx
                .debug_bounds(name)
                .unwrap_or_else(|| panic!("missing {name}"))
                .center();
            cx.simulate_click(p, Modifiers::default());
        };
        let divider = cx.debug_bounds("project-divider").unwrap().center();
        let to = divider + point(px(18.), px(0.));
        cx.simulate_mouse_down(divider, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
        assert_eq!(cx.debug_bounds("project-divider").unwrap().center(), to);
        click(cx, "scope-0");
        click(cx, "scope-1");
        let member = cx.read(|app| view.read(app).member.unwrap());
        click(cx, "definition-0");
        click(cx, "pin");
        click(cx, "definition-1");
        click(cx, "Crates");
        click(cx, "list");
        cx.read(|app| {
            let v = view.read(app);
            assert!(v.browser.by_role && v.browser.list);
            assert_eq!(v.member, Some(member));
            assert_eq!(v.browser.scope, Scope::Member(member));
            assert!(matches!(v.selection, Selection::Definition(1)));
            assert!(matches!(v.pinned, Some(Selection::Definition(0))));
        });
        click(cx, "pin");
        click(cx, "search-field");
        cx.simulate_input("t:System writes:Counter");
        cx.run_until_parked();
        cx.read(|app| {
            let v = view.read(app);
            let w = v.data.as_ref().unwrap();
            let q = v.search.read(app).text();
            assert_eq!(q, "t:System writes:Counter");
            let visible = catalog::items(w, &v.browser.scope, q, None);
            assert!(!visible.is_empty());
            assert!(visible.iter().all(|&i| w.definitions[i].kind == "System"));
        });
        assert!(cx.debug_bounds("definition-0").is_none());
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(cx.debug_bounds("definition-0").is_some());
    }
}
