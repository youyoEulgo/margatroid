mod analysis;
mod entry;
mod manifest;
mod timeline;
use crate::model::{H, W, Workspace};
use gpui::{Context, Window, prelude::*, *};
mod catalog;
mod wizard;
use crate::flow::{Flow, Mode as FlowMode};
mod chrome;
mod inspector;
mod package;
mod project;
mod runtime;
mod search;
use catalog::Scope;
use project::Browser;
#[derive(Clone)]
enum Selection {
    None,
    Scope(Scope),
    Definition(usize),
    FlowNode(String, String),
    Entry(usize, usize),
    Composition(usize),
    Runtime(runtime::Item),
    Trace(analysis::Item),
}
mod composition;
mod graph;
mod layout;
use chrome::*;
use layout::{ERROR_HEIGHT, Gesture, Handle, Layout, Pane};
use sekaio_architecture::Role;
use std::{path::PathBuf, rc::Rc, sync::Arc};

const BASE: u32 = 0x222325;
const PANEL: u32 = 0x303133;
const HEADER: u32 = 0x393b3e;
const CONTROL: u32 = 0x45474a;
const SELECT: u32 = 0x355d85;
const HOVER: u32 = 0x505359;
const BORDER: u32 = 0x17181a;
const MUTED: u32 = 0xb2b5b9;
const TEXT: u32 = 0xe2e3e5;
const ACCENT: u32 = 0xffaa52;
const BLUE: u32 = 0x70b6ff;
const MINT: u32 = 0x79c89a;
const BAD: u32 = 0xff8179;
const LEFT: f32 = 226.;
const RIGHT: f32 = 354.;
const TOP: f32 = 38.;
const STATUS: f32 = 23.;
const STRIP: f32 = 28.;

fn role(role: Option<Role>) -> (&'static str, u32) {
    match role {
        Some(Role::Core) => ("Core", 0xffbe78),
        Some(Role::Plugin) => ("Plugin", BLUE),
        Some(Role::Compose) => ("Compose", 0xc3a6ed),
        Some(Role::App) => ("App", MINT),
        Some(Role::Foundation) => ("Foundation", MUTED),
        None => ("Invalid role", BAD),
    }
}
// Compact rows keep the identifying suffix. Inspector retains the qualified name.
fn short_name(name: &str) -> String {
    let end = name.find('<').unwrap_or(name.len());
    let start = name[..end].rfind("::").map_or(0, |i| i + 2);
    name[start..].to_string()
}
fn row() -> Div {
    div().flex().items_center()
}
fn col() -> Div {
    div().flex().flex_col()
}
fn label(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(11.))
        .text_color(rgb(MUTED))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text.into())
}
fn dot(color: u32) -> Div {
    div().flex_none().size(px(7.)).rounded_full().bg(rgb(color))
}
fn button(id: impl Into<ElementId>, text: impl Into<SharedString>, active: bool) -> Stateful<Div> {
    row()
        .id(id)
        .flex_none()
        .justify_center()
        .px(px(10.))
        .h(px(23.))
        .rounded(px(3.))
        .cursor_pointer()
        .bg(rgb(if active { SELECT } else { CONTROL }))
        .text_color(rgb(if active { 0xffffff } else { TEXT }))
        .hover(|s| s.bg(rgb(HOVER)))
        .child(text.into())
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Project,
    Diagnostics,
}

pub struct Workbench {
    path: PathBuf,
    wizard: Option<wizard::Wizard>,
    creation: Option<package::Creation>,
    registration: Option<crate::usages::Usage>,
    schedule_scroll: ScrollHandle,
    created: Option<PathBuf>,
    entry_info: std::collections::HashMap<(usize, usize), Option<(usize, bool)>>,
    flow: Option<Rc<Flow>>,
    observed: Option<sekaio_debug_protocol::FlowSnapshot>,
    flow_mode: FlowMode,
    data: Option<Arc<Workspace>>,
    loading: bool,
    error: Option<String>,
    tab: Tab,
    collapsed: bool,
    expanded: bool,
    inspector_full: bool,
    grid: bool,
    layout: Layout,
    gesture: Option<Gesture>,
    selection: Selection,
    pinned: Option<Selection>,
    runtime: runtime::Runtime,
    runtime_view: bool,
    timeline: timeline::Timeline,
    analysis: analysis::State,
    history: std::collections::VecDeque<sekaio_debug_protocol::Sample>,
    budget_ns: Option<u64>,
    cursor: Option<u64>,
    browser: Browser,
    search: Entity<search::Search>,
    folded: std::collections::HashSet<&'static str>,
    member: Option<usize>,

    zoom: f32,
    offset: (f32, f32),
    drag: Option<Point<Pixels>>,
}
impl Workbench {
    pub fn new(path: PathBuf, cx: &mut Context<Self>) -> Self {
        let search = cx.new(search::Search::new);
        cx.observe(&search, |v, _, cx| {
            v.browser.reset_results();
            cx.notify();
        })
        .detach();
        cx.on_app_quit(|v, _| {
            v.disconnect();
            #[cfg(unix)]
            v.cancel_release();
            async {}
        })
        .detach();
        let mut view = Self {
            path: path.clone(),
            wizard: None,
            creation: None,
            registration: None,
            schedule_scroll: ScrollHandle::new(),
            created: None,
            entry_info: Default::default(),
            flow: None,
            observed: None,
            flow_mode: FlowMode::Static,
            data: None,
            loading: false,
            error: None,
            tab: Tab::Project,
            collapsed: false,
            expanded: false,
            inspector_full: false,
            grid: true,
            layout: Layout::default(),
            gesture: None,
            selection: Selection::None,
            pinned: None,
            runtime: runtime::Runtime::default(),
            runtime_view: false,
            timeline: Default::default(),
            analysis: Default::default(),
            history: Default::default(),
            budget_ns: None,
            cursor: None,
            browser: Browser::default(),
            search,
            folded: [
                "Metadata",
                "External Dependencies",
                "Used by",
                "Diagnostics",
            ]
            .into_iter()
            .collect(),
            member: None,

            zoom: 1.,
            offset: (0., 0.),
            drag: None,
        };
        view.load(path, cx);
        view
    }
    fn load(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.load_workspace(path, None, cx);
    }
    fn load_workspace(
        &mut self,
        path: PathBuf,
        after_save: Option<(String, bool)>,
        cx: &mut Context<Self>,
    ) {
        if self.loading || !self.can_reload(cx) {
            return;
        }
        self.loading = true;
        self.error = None;
        let job = cx.background_spawn(async move {
            Workspace::load(&path).map(|data| {
                let entries = data
                    .entries
                    .iter()
                    .filter_map(|&(i, t)| {
                        let entry = crate::entry::Entry::inspect(&data, i, t).ok()?;
                        Some(((i, t), entry.current.map(|a| (a, entry.runtime))))
                    })
                    .collect();
                (data, entries)
            })
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |view, cx| {
                view.loading = false;
                match result {
                    Ok((data, entries)) => {
                        view.entry_info = entries;
                        let was_pinned = view.pinned.is_some();
                        let restore = match view.pinned.as_ref().unwrap_or(&view.selection) {
                            Selection::Composition(i) if view.created.is_none() => view
                                .data
                                .as_ref()
                                .filter(|old| old.root == data.root)
                                .and_then(|old| old.assemblies.get(*i))
                                .and_then(|a| {
                                    data.assemblies.iter().position(|b| {
                                        a.file == b.file
                                            && a.name == b.name
                                            && a.package == b.package
                                            && a.target == b.target
                                    })
                                }),
                            _ => None,
                        };
                        if view.data.as_ref().is_some_and(|w| w.root != data.root) {
                            view.disconnect();
                            view.clear_history();
                            view.leave_runtime();
                        }
                        view.runtime.reset_workspace(view.data.as_deref(), &data);
                        #[cfg(unix)]
                        if let Some((id, review)) = after_save {
                            view.runtime.select_saved_profile(&data, &id, review);
                        }
                        #[cfg(not(unix))]
                        let _ = after_save;
                        view.path = data.root.join("Cargo.toml");
                        view.pinned = None;
                        view.creation = None;
                        view.registration = None;
                        view.schedule_scroll = ScrollHandle::new();
                        view.browser.folded.clear();
                        let initial = data.initial();
                        view.data = Some(Arc::new(data));
                        view.flow = None;
                        if let Some(index) = restore {
                            view.browse(Scope::All);
                            view.selection = Selection::Composition(index);
                            if was_pinned {
                                view.pinned = Some(view.selection.clone());
                            }
                        } else {
                            view.choose(initial);
                            view.inspector_full = false;
                        }
                        if let Some(dir) = view.created.take() {
                            view.browser = Browser::default();
                            view.search.update(cx, |query, cx| query.clear(cx));
                            let scope = view
                                .data
                                .as_ref()
                                .and_then(|w| {
                                    w.members
                                        .iter()
                                        .position(|m| m.manifest.parent() == Some(dir.as_path()))
                                })
                                .map_or(Scope::Directory(dir), Scope::Member);
                            view.browse(scope);
                            view.collapsed = false;
                        }
                        view.tab = Tab::Project;
                        view.gesture = None;

                        #[cfg(feature = "preview")]
                        if std::env::var_os("WARUDOO_PREVIEW").is_some() {
                            match std::env::var("WARUDOO_TAB").as_deref() {
                                Ok(key) if crate::scaffold::Kind::from_key(key).is_some() => view
                                    .new_scaffold(
                                        crate::scaffold::Kind::from_key(key).unwrap(),
                                        cx,
                                    ),
                                Ok("events") => view.open_events(None),
                                Ok("definition") => {
                                    if let Ok(path) = std::env::var("WARUDOO_DEFINITION")
                                        && let Some(id) =
                                            view.data.as_ref().unwrap().definitions.iter().position(
                                                |d| format!("{}::{}", d.module, d.name) == path,
                                            )
                                    {
                                        let data = view.data.as_ref().unwrap();
                                        view.choose(
                                            data.members.iter().position(|m| {
                                                m.name == data.definitions[id].package
                                            }),
                                        );
                                        view.selection = Selection::Definition(id);
                                    }
                                }
                                Ok("composition" | "schedules") => {
                                    view.browse(Scope::All);
                                    if !view.data.as_ref().unwrap().assemblies.is_empty() {
                                        view.select_composition(0, cx);
                                        view.pinned = Some(view.selection.clone());
                                    }
                                }
                                Ok("entry") => {
                                    if let Some(&(i, target)) =
                                        view.data.as_ref().unwrap().entries.first()
                                    {
                                        view.choose(Some(i));
                                        view.open_entry(i, target, true, cx);
                                    }
                                }
                                Ok("package") => {
                                    if let Ok(name) = std::env::var("WARUDOO_PACKAGE")
                                        && let Some(i) = view
                                            .data
                                            .as_ref()
                                            .unwrap()
                                            .members
                                            .iter()
                                            .position(|m| m.name == name)
                                    {
                                        view.choose(Some(i));
                                        if let Ok(kind) = std::env::var("WARUDOO_NEW") {
                                            view.preview_creation(i, &kind, cx);
                                        }
                                    }
                                }
                                #[cfg(unix)]
                                Ok("release") => view.review_release(cx),
                                #[cfg(unix)]
                                Ok("profiles") => view.manage_profiles(false, cx),
                                Ok("runtime") => view.show_runtime(),
                                Ok("runtime-live" | "runtime-tasks" | "events-live") => {
                                    view.connect_runtime(false, cx)
                                }
                                Ok("stacked") => {
                                    view.layout.place(Pane::Hierarchy, true, false);
                                    view.layout.place(Pane::Data, false, false);
                                }
                                Ok("definitions" | "project" | "crates") => {
                                    view.expanded = true;
                                    view.browser.by_role =
                                        std::env::var("WARUDOO_TAB").as_deref() == Ok("crates");
                                    view.browser.list = view.browser.by_role;
                                    if let Some(id) = view
                                        .data
                                        .as_ref()
                                        .unwrap()
                                        .definitions
                                        .iter()
                                        .position(|d| d.kind == "System")
                                    {
                                        let data = view.data.as_ref().unwrap();
                                        view.choose(
                                            data.members.iter().position(|m| {
                                                m.name == data.definitions[id].package
                                            }),
                                        );
                                        view.selection = Selection::Definition(id);
                                    }
                                }
                                Ok("diagnostics") => view.tab = Tab::Diagnostics,
                                _ => {}
                            }
                        }
                        view.reset();
                    }
                    Err(e) => view.error = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn open(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        let prompt = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Open workspace".into()),
        });
        cx.spawn(async move |this, cx| {
            let response = prompt.await;
            let _ = this.update(cx, |view, cx| match response {
                Ok(Ok(Some(paths))) => {
                    if let Some(path) = paths.into_iter().next() {
                        view.load(path, cx)
                    }
                }
                Ok(Ok(None)) => {}
                _ => {
                    view.error = Some("Could not open the folder picker".into());
                    cx.notify();
                }
            });
        })
        .detach();
    }
    fn open_events(&mut self, id: Option<usize>) {
        self.leave_runtime();
        let Some(w) = &self.data else { return };

        let focus = id.or_else(|| match self.selection {
            Selection::Definition(i) if crate::flow::supported(&w.definitions[i].kind) => Some(i),
            _ => None,
        });
        self.inspector_full = false;
        self.rebuild_flow(focus);
        if let Some(i) = focus {
            self.selection = Selection::Definition(i);
        }
        self.expanded = false;
        self.reset();
    }
    fn rebuild_flow(&mut self, focus: Option<usize>) {
        if let Some(w) = self.data.as_deref() {
            self.flow = Some(Rc::new(Flow::view(
                w,
                focus,
                self.flow_mode,
                self.observed.as_ref(),
            )));
        }
    }
    fn reset(&mut self) {
        self.zoom = 1.;
        self.offset = (0., 0.);
        self.drag = None;
    }
    fn scale(&mut self, factor: f32) {
        let old = self.zoom;
        self.zoom = (old * factor).clamp(0.25, 6.);
        self.offset.0 *= self.zoom / old;
        self.offset.1 *= self.zoom / old;
    }
    fn choose(&mut self, index: Option<usize>) {
        self.browse(index.map_or(Scope::All, Scope::Member));
    }
    fn sidebar(&self, cx: &Context<Self>) -> impl IntoElement {
        col()
            .size_full()
            .bg(rgb(PANEL))
            .child(
                heading(Icon::Layers, "Hierarchy")
                    .cursor_move()
                    .on_mouse_down(
                        MouseButton::Left,
                        self.grip(Handle::Move(Pane::Hierarchy), cx),
                    ),
            )
            .child(self.hierarchy_body(cx))
    }
    fn dock(&self, w: Arc<Workspace>, width: f32, cx: &Context<Self>) -> Div {
        let mut bar = strip().border_t_1();
        let mut tabs = [
            (
                Tab::Project,
                Icon::Folder,
                "Project",
                catalog::count(&w, &Scope::All),
            ),
            (
                Tab::Diagnostics,
                Icon::Alert,
                "Diagnostics",
                w.diagnostics.len(),
            ),
        ];
        if self.layout.reverse_tabs {
            tabs.reverse();
        }
        for (i, (tab, kind, name, n)) in tabs.into_iter().enumerate() {
            let active = self.tab == tab && !self.collapsed;
            bar = bar.child(
                row()
                    .id(("tab", i))
                    .on_drag(tab, |tab, _, _, cx| cx.new(|_| *tab))
                    .drag_over::<Tab>(|s, _, _, _| s.bg(rgb(SELECT)))
                    .on_drop(cx.listener(move |v, source: &Tab, _, cx| {
                        if *source != tab {
                            v.layout.reverse_tabs = !v.layout.reverse_tabs;
                            v.tab = *source;
                            v.collapsed = false;
                            cx.notify();
                        }
                    }))
                    .h_full()
                    .px_3()
                    .gap_2()
                    .border_r_1()
                    .border_color(rgb(BORDER))
                    .cursor_pointer()
                    .when(active, |s| {
                        s.bg(rgb(PANEL)).border_t_2().border_color(rgb(BLUE))
                    })
                    .hover(|s| s.bg(rgb(HOVER)))
                    .child(icon(
                        kind,
                        if tab == Tab::Diagnostics && n != 0 {
                            BAD
                        } else {
                            MUTED
                        },
                    ))
                    .child(name)
                    .child(label(n.to_string()))
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.tab = tab;
                        v.collapsed = false;
                        cx.notify();
                    })),
            );
        }
        bar = bar
            .child(
                row()
                    .flex_1()
                    .justify_center()
                    .h_full()
                    .when(!self.expanded, |s| {
                        s.cursor_move()
                            .on_mouse_down(
                                MouseButton::Left,
                                self.grip(Handle::Move(Pane::Data), cx),
                            )
                            .child(icon(Icon::Grip, MUTED))
                    }),
            )
            .child(
                tool(
                    "maximize",
                    if self.expanded {
                        Icon::Restore
                    } else {
                        Icon::Expand
                    },
                    "",
                    false,
                )
                .on_click(cx.listener(|v, _, _, cx| {
                    v.expanded = !v.expanded;
                    v.collapsed = false;
                    cx.notify();
                })),
            )
            .child(
                tool(
                    "collapse",
                    if self.collapsed { Icon::Up } else { Icon::Down },
                    "",
                    false,
                )
                .on_click(cx.listener(|v, _, _, cx| {
                    v.collapsed = !v.collapsed;
                    v.expanded = false;
                    cx.notify();
                })),
            );
        let dock = col().size_full().bg(rgb(BASE)).child(bar);
        if self.collapsed {
            return dock;
        }
        match self.tab {
            Tab::Project => dock.child(self.project(w, width, cx)),
            Tab::Diagnostics => dock.child(
                col()
                    .id("issues")
                    .flex_1()
                    .overflow_y_scroll()
                    .when(w.diagnostics.is_empty(), |s| {
                        s.child(div().p_3().child("No reported issues."))
                    })
                    .children(w.diagnostics.iter().map(|e| {
                        row()
                            .flex_none()
                            .px_3()
                            .py_1()
                            .gap_2()
                            .border_b_1()
                            .border_color(rgb(BORDER))
                            .child(icon(Icon::Alert, BAD))
                            .child(div().flex_1().child(e.clone()))
                    })),
            ),
        }
    }
}
impl Render for Tab {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .bg(rgb(SELECT))
            .text_color(rgb(TEXT))
            .text_size(px(12.))
            .px_2()
            .py_1()
            .child(match self {
                Tab::Project => "Project",
                Tab::Diagnostics => "Diagnostics",
            })
    }
}
impl Render for Workbench {
    fn render(&mut self, win: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut root = col()
            .size_full()
            // A quick press and release can arrive before the drag overlay is painted.
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|v, _, _, cx| {
                    if v.gesture.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .bg(rgb(BASE))
            .text_color(rgb(TEXT))
            .text_size(px(12.))
            .child(
                row()
                    .flex_none()
                    .h(px(TOP))
                    .px_3()
                    .gap_2()
                    .bg(rgb(PANEL))
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .child(icon(Icon::Graph, ACCENT))
                    .child(div().font_weight(FontWeight::BOLD).child("Warudoo"))
                    .child(div().mx_1().w(px(1.)).h(px(17.)).bg(rgb(BORDER)))
                    .child(
                        tool("open", Icon::Folder, "Open folder", false)
                            .on_click(cx.listener(|v, _, _, cx| v.open(cx))),
                    )
                    .child(
                        tool(
                            "refresh",
                            Icon::Refresh,
                            if self.loading {
                                "Scanning…"
                            } else {
                                "Refresh"
                            },
                            false,
                        )
                        .on_click(cx.listener(|v, _, _, cx| v.load(v.path.clone(), cx))),
                    )
                    .child(div().flex_1())
                    .child(self.play_controls(f32::from(win.viewport_size().width) < 1050., cx))
                    .child(div().flex_1())
                    .child(
                        tool("reset-layout", Icon::Restore, "Reset layout", false).on_click(
                            cx.listener(|v, _, _, cx| {
                                v.layout = Layout::default();
                                v.inspector_full = false;
                                v.expanded = false;
                                v.collapsed = false;
                                cx.notify();
                            }),
                        ),
                    )
                    .child(
                        div().max_w(px(170.)).min_w_0().truncate().child(
                            self.data
                                .as_ref()
                                .map(|w| w.root.display().to_string())
                                .unwrap_or_default(),
                        ),
                    ),
            );
        if let Some(err) = &self.error {
            root = root.child(
                div()
                    .id("error")
                    .flex_none()
                    .h(px(ERROR_HEIGHT))
                    .overflow_y_scroll()
                    .p_2()
                    .text_color(rgb(BAD))
                    .child(err.clone()),
            );
        }
        if let Some(w) = self.data.clone() {
            #[cfg(feature = "preview")]
            if let Some(path) = std::env::var_os("WARUDOO_PREVIEW")
                && match std::env::var("WARUDOO_TAB").as_deref() {
                    Ok("runtime-live") => self.history.len() >= 120,
                    Ok("events-live") => self.observed.as_ref().is_some_and(|f| {
                        f.edges.iter().any(|e| {
                            e.relation == "on"
                                && std::env::var("WARUDOO_EVENT").ok().is_none_or(|event| {
                                    e.from.split('<').next() == Some(event.as_str())
                                })
                        })
                    }),
                    Ok("runtime-tasks") => self
                        .runtime
                        .tasks
                        .as_ref()
                        .is_some_and(|s| s.now_ns >= 2_000_000_000),
                    _ => true,
                }
            {
                if std::env::var("WARUDOO_TAB").as_deref() == Ok("events-live") {
                    self.flow_mode = FlowMode::Live;
                    self.open_events(w.definitions.iter().position(|d| {
                        d.kind == "Event"
                            && std::env::var("WARUDOO_EVENT").ok()
                                == Some(format!("{}::{}", d.module, d.name))
                    }));
                    self.collapsed = true;
                } else if std::env::var("WARUDOO_TAB").as_deref() == Ok("runtime-tasks") {
                    if let Some(t) = self.runtime.tasks.as_ref().and_then(|s| s.tasks.first()) {
                        self.selection = Selection::Runtime(runtime::Item::Task(t.id));
                    }
                } else if self.runtime_view {
                    self.preview_execution();
                }
                win.on_next_frame(move |window, cx| {
                    window
                        .render_to_image()
                        .expect("render preview")
                        .save(path)
                        .expect("write preview");
                    cx.quit();
                });
            }
            let size = win.viewport_size();
            let frames = self.layout.frames(
                size.width.into(),
                size.height.into(),
                self.error.is_some(),
                self.expanded,
                self.collapsed,
            );
            let compact = frames.graph.w < 660.;
            let toolbar = strip()
                .px_1()
                .gap_1()
                .child(
                    tool(
                        "architecture",
                        Icon::Graph,
                        if compact { "Arch" } else { "Architecture" },
                        self.flow.is_none() && !self.runtime_view,
                    )
                    .on_click(cx.listener(|v, _, _, cx| {
                        v.leave_runtime();
                        cx.notify();
                        if v.flow.take().is_some() {
                            v.reset();
                            cx.notify();
                        }
                    })),
                )
                .child(
                    tool(
                        "events",
                        Icon::Event,
                        if compact { "Events" } else { "Event Graph" },
                        self.flow.is_some() && !self.runtime_view,
                    )
                    .on_click(cx.listener(|v, _, _, cx| {
                        v.open_events(None);
                        cx.notify();
                    })),
                )
                .child(
                    tool("runtime", Icon::Pulse, "Runtime", self.runtime_view).on_click(
                        cx.listener(|v, _, _, cx| {
                            v.show_runtime();
                            cx.notify();
                        }),
                    ),
                )
                .child(div().flex_1());
            let toolbar = if self.runtime_view {
                toolbar.child(self.runtime_title())
            } else {
                toolbar
                    .child(
                        tool(
                            "grid",
                            Icon::Grid,
                            if compact { "" } else { "Grid" },
                            self.grid,
                        )
                        .on_click(cx.listener(|v, _, _, cx| {
                            v.grid = !v.grid;
                            cx.notify();
                        })),
                    )
                    .child(
                        row()
                            .gap(px(1.))
                            .child(button("minus", "−", false).on_click(cx.listener(
                                |v, _, _, cx| {
                                    v.scale(0.8);
                                    cx.notify();
                                },
                            )))
                            .when(!compact, |s| {
                                s.child(label(format!("{:.0}%", self.zoom * 100.)).mx_2())
                            })
                            .child(button("plus", "+", false).on_click(cx.listener(
                                |v, _, _, cx| {
                                    v.scale(1.25);
                                    cx.notify();
                                },
                            ))),
                    )
                    .child(
                        tool("fit", Icon::Fit, if compact { "" } else { "Fit" }, false).on_click(
                            cx.listener(|v, _, _, cx| {
                                v.reset();
                                cx.notify();
                            }),
                        ),
                    )
            };
            root = root.child(div().flex_1().bg(rgb(BORDER)));
            if self.inspector_full {
                let y = TOP
                    + if self.error.is_some() {
                        ERROR_HEIGHT
                    } else {
                        0.
                    };
                root = root.child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .top(px(y))
                        .bottom(px(STATUS))
                        .child(self.inspector(&w, cx)),
                );
            } else {
                if !self.expanded {
                    root =
                        root.child(frames.hierarchy.frame().child(self.sidebar(cx)))
                            .child(frames.graph.frame().child(
                                col().size_full().child(toolbar).child(
                                    div().min_h_0().flex_1().child(if self.runtime_view {
                                        self.runtime_center(frames.graph, cx).into_any_element()
                                    } else {
                                        self.graph(w.clone(), frames.graph, cx).into_any_element()
                                    }),
                                ),
                            ));
                }
                root = root
                    .child(
                        frames
                            .data
                            .frame()
                            .child(self.dock(w.clone(), frames.data.w, cx)),
                    )
                    .child(frames.inspector.frame().child(self.inspector(&w, cx)))
                    .children(frames.dividers.into_iter().map(|d| self.divider(d, cx)));
            }
            let hint = if self.inspector_full {
                "Inspector"
            } else if self.runtime_view && !self.expanded {
                self.runtime_hint()
            } else if self.flow.is_some() && !self.expanded {
                "Select a node for producers and listeners   ·   × counts observed occurrences"
            } else if self.inspecting_composition() {
                "Saved composition   ·   Select a linked schedule or system to inspect its definition"
            } else if self.expanded {
                "Project browser"
            } else {
                "Drag headers to dock    ·    Drag dividers to resize    ·    Ctrl / Cmd + scroll to zoom"
            };
            root = root.child(
                row()
                    .h(px(STATUS))
                    .flex_none()
                    .px_3()
                    .gap_3()
                    .bg(rgb(PANEL))
                    .border_t_1()
                    .border_color(rgb(BORDER))
                    .child(dot(if w.diagnostics.is_empty() { MINT } else { BAD }))
                    .child(label(format!("Policy: {:?}", w.mode)))
                    .child(label(format!(
                        "{} packages   |   {} dependencies",
                        w.members.len(),
                        w.edges.len()
                    )))
                    .child(div().flex_1())
                    .child(label(hint)),
            );
        } else {
            root = root.child(col().flex_1().justify_center().items_center().child(
                if self.loading {
                    "Reading Cargo workspace…"
                } else {
                    "Open a folder containing Cargo.toml to begin."
                },
            ));
        }
        root.children(self.runtime_picker(cx))
            .children(
                self.data
                    .as_deref()
                    .and_then(|w| self.creation_dialog(w, cx)),
            )
            .when_some(self.gesture, |s, g| s.child(self.capture(g, cx)))
            .when_some(self.wizard.as_ref(), |s, d| {
                s.child(self.create_dialog(d, cx))
            })
    }
}
