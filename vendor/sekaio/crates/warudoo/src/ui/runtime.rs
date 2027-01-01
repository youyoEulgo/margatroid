use super::*;
use sekaio_debug_protocol::{Batch, Command, Frame, Sample, Value};
mod controls;
#[cfg(unix)]
mod release;
#[cfg(unix)]
mod worker;

// Indices refer to the same immutable workspace snapshot passed to the worker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PlayTarget {
    Entry(usize, usize),
    #[cfg(unix)]
    Profile(usize),
}

impl PlayTarget {
    fn name(self, w: &Workspace) -> String {
        match self {
            Self::Entry(i, t) => target_name(w, i, t),
            #[cfg(unix)]
            Self::Profile(n) => format!("Profile: {}", w.profiles[n].name),
        }
    }
}

#[derive(Default)]
pub(super) struct Runtime {
    frame: Option<Rc<Frame>>,
    folded: [bool; 2],
    #[cfg(unix)]
    session: Option<worker::Session>,
    generation: u64,
    state: Status,
    command: Option<Command>,
    target: Option<PlayTarget>,
    name: String,
    picker: bool,
    #[cfg(unix)]
    release: Option<release::Dialog>,
    confirmation: Option<Result<String, String>>,
    previous_collapse: Option<bool>,
}

#[derive(Default)]
enum Status {
    #[default]
    Offline,
    Building,
    Waiting(String),
    Connected {
        paused: bool,
        idle: bool,
    },
    Failed(String),
}

impl Runtime {
    pub(super) fn select_target(&mut self, i: usize, target: usize) {
        self.select_play_target(PlayTarget::Entry(i, target));
    }
    fn select_play_target(&mut self, target: PlayTarget) {
        if !self.active() {
            self.confirmation = None;
            self.target = Some(target);
        }
    }
    pub(super) fn reset_workspace(&mut self, old: Option<&Workspace>, w: &Workspace) {
        self.picker = false;
        #[cfg(unix)]
        {
            self.release = None;
        }
        self.confirmation = None;
        #[cfg(unix)]
        {
            let same = old.filter(|old| old.root == w.root);
            let keep_entry = same.is_some() && matches!(self.target, Some(PlayTarget::Entry(..)));
            if !keep_entry && !w.profiles.is_empty() {
                let previous = match self.target {
                    Some(PlayTarget::Profile(n)) => same.and_then(|old| old.profiles.get(n)),
                    _ => None,
                };
                let n = previous
                    .and_then(|p| w.profiles.iter().position(|new| new.id == p.id))
                    .unwrap_or(0);
                self.target = Some(PlayTarget::Profile(n));
                return;
            }
        }
        let previous = match self.target {
            Some(PlayTarget::Entry(i, t)) => old
                .and_then(|w| crate::manifest::package(w, i))
                .and_then(|p| p.targets.get(t)),
            _ => None,
        };
        self.target = w
            .entries
            .iter()
            .copied()
            .find(|&(i, t)| {
                crate::manifest::package(w, i).and_then(|p| p.targets.get(t)) == previous
            })
            .or_else(|| w.entries.first().copied())
            .map(|(i, t)| PlayTarget::Entry(i, t));
    }
    fn paused(&self) -> bool {
        matches!(self.state, Status::Connected { paused: true, .. })
    }
    fn connected(&self) -> bool {
        matches!(self.state, Status::Connected { .. })
    }
    fn active(&self) -> bool {
        !matches!(self.state, Status::Offline | Status::Failed(_))
    }
    fn owned(&self) -> bool {
        #[cfg(unix)]
        {
            self.session.as_ref().is_some_and(|s| s.owned)
        }
        #[cfg(not(unix))]
        {
            false
        }
    }
    fn status(&self) -> (&'static str, u32) {
        match &self.state {
            Status::Offline => ("Offline", MUTED),
            Status::Building => ("Building…", ACCENT),
            Status::Waiting(_) => ("Waiting…", ACCENT),
            Status::Failed(_) => ("Disconnected", BAD),
            Status::Connected { paused: true, .. } => ("Paused", ACCENT),
            Status::Connected { idle: true, .. } => ("Idle", BLUE),
            Status::Connected { .. } => ("Running", MINT),
        }
    }
}

// Metrics outlive details. The producer additionally limits the size of each trace.
fn append(history: &mut std::collections::VecDeque<Sample>, frames: Vec<Sample>) {
    for sample in frames {
        if history
            .back()
            .is_some_and(|last| last.frame >= sample.frame)
        {
            continue;
        }
        if history.len() == 600 {
            history.pop_front();
        }
        if let Some(i) = history.len().checked_sub(120) {
            history[i].trace = None;
        }
        history.push_back(sample);
    }
}
// Indices are local to one snapshot. Never reuse a row number across frames.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Item {
    Entity(usize),
    Resource(usize),
}

impl Item {
    #[cfg(unix)]
    fn refreshed(self, old: &Frame, new: &Frame) -> Option<Self> {
        match self {
            Self::Entity(i) => {
                let e = old.entities.get(i)?;
                new.entities
                    .iter()
                    .position(|n| (n.index, n.generation) == (e.index, e.generation))
                    .map(Self::Entity)
            }
            Self::Resource(i) => {
                let name = &old.resources.get(i)?.name;
                let mut found = new
                    .resources
                    .iter()
                    .enumerate()
                    .filter_map(|(i, r)| (&r.name == name).then_some(i));
                let index = found.next()?;
                (found.next().is_none()
                    && old.resources.iter().filter(|r| &r.name == name).count() == 1)
                    .then_some(Self::Resource(index))
            }
        }
    }

    fn title(self, f: &Frame) -> String {
        match self {
            Self::Entity(i) => {
                let e = &f.entities[i];
                format!("Entity {}:{}", e.index, e.generation)
            }
            Self::Resource(i) => f.resources[i].name.clone(),
        }
    }
}

impl Workbench {
    pub(super) fn select_frame(&mut self, frame: Option<u64>, cx: &mut Context<Self>) {
        self.cursor = frame;
        if matches!(self.selection, Selection::Trace(_)) {
            self.selection = Selection::None;
        }
        cx.notify();
    }
    pub(super) fn leave_runtime(&mut self) {
        if let Some(collapsed) = self.runtime.previous_collapse.take() {
            self.collapsed = collapsed;
        }
        self.runtime_view = false;
    }
    pub(super) fn show_runtime(&mut self) {
        if !self.runtime_view {
            self.runtime.previous_collapse = Some(self.collapsed);
            self.collapsed = true;
        }
        self.runtime_view = true;
        self.inspector_full = false;
        self.expanded = false;
        self.drag = None;
        self.gesture = None;
    }
    pub(super) fn disconnect(&mut self) {
        #[cfg(unix)]
        {
            self.runtime.session = None;
        }
        self.runtime.generation = self.runtime.generation.wrapping_add(1);
        self.runtime.command = None;
        self.runtime.state = Status::Offline;
        self.runtime.frame = None;
        if matches!(self.selection, Selection::Runtime(_)) {
            self.selection = Selection::None;
        }
        if matches!(self.pinned, Some(Selection::Runtime(_))) {
            self.pinned = None;
        }
    }
    pub(super) fn clear_history(&mut self) {
        self.history.clear();
        self.cursor = None;
        self.budget_ns = None;
        self.analysis = Default::default();
        if matches!(self.selection, Selection::Trace(_)) {
            self.selection = Selection::None;
        }
        if matches!(self.pinned, Some(Selection::Trace(_))) {
            self.pinned = None;
        }
    }
    #[cfg(unix)]
    fn replace_snapshot(&mut self, frame: Frame) {
        let remap = |item: Item| {
            item.refreshed(self.runtime.frame.as_deref()?, &frame)
                .map(Selection::Runtime)
        };
        if let Selection::Runtime(item) = self.selection {
            self.selection = remap(item).unwrap_or(Selection::None);
        }
        if let Some(Selection::Runtime(item)) = self.pinned {
            self.pinned = remap(item);
        }
        self.runtime.frame = Some(Rc::new(frame));
    }
    #[cfg(unix)]
    fn receive(&mut self, batch: Batch, snapshot: Option<Box<Frame>>) {
        self.runtime.state = Status::Connected {
            paused: batch.paused,
            idle: batch.idle,
        };
        self.budget_ns = batch.budget_ns.filter(|b| *b > 0);
        append(&mut self.history, batch.frames);
        if let Some(frame) = snapshot {
            self.runtime.command = None;
            self.replace_snapshot(*frame);
        }
    }
    fn request(&mut self, command: Command, cx: &mut Context<Self>) {
        if self.runtime.command.is_some() || !self.runtime.connected() {
            return;
        }
        #[cfg(unix)]
        if let Some(session) = &self.runtime.session
            && session.send(command)
        {
            self.runtime.command = Some(command);
            if matches!(command, Command::Step | Command::Resume) {
                self.select_frame(None, cx);
            }
        }
        cx.notify();
    }
    pub(super) fn connect_runtime(&mut self, launch: bool, cx: &mut Context<Self>) {
        if launch && !matches!(self.runtime.confirmation, Some(Ok(_))) {
            return;
        }
        self.runtime.picker = false;
        self.runtime.confirmation = None;
        if self.runtime.active() || self.loading {
            return;
        }
        #[cfg(unix)]
        {
            let target = if launch {
                let (Some(target), Some(w)) = (self.runtime.target, &self.data) else {
                    return;
                };
                self.runtime.name = target.name(w);
                Some((w.clone(), target))
            } else {
                self.runtime.name = "External".into();
                None
            };
            self.disconnect();
            self.clear_history();
            self.show_runtime();
            let (session, rx) = match worker::Session::start(target, &self.path) {
                Ok(session) => session,
                Err(e) => {
                    self.runtime.state = Status::Failed(e.to_string());
                    cx.notify();
                    return;
                }
            };
            self.runtime.session = Some(session);
            self.runtime.state = if launch {
                Status::Building
            } else {
                Status::Waiting(String::new())
            };
            let generation = self.runtime.generation;
            cx.spawn(async move |this, cx| {
                while let Ok(update) = rx.recv().await {
                    if !this
                        .update(cx, |v, cx| {
                            if v.runtime.generation != generation {
                                return false;
                            }
                            match update {
                                worker::Update::Waiting(path) => {
                                    #[cfg(feature = "preview")]
                                    if std::env::var_os("WARUDOO_PREVIEW").is_some() {
                                        eprintln!("Preview endpoint: {path}");
                                    }
                                    v.runtime.state = Status::Waiting(path);
                                }
                                worker::Update::Data(batch, snapshot) => v.receive(batch, snapshot),
                                worker::Update::Stopped => v.disconnect(),
                                worker::Update::Failed(e) => {
                                    v.disconnect();
                                    v.runtime.state = Status::Failed(e);
                                }
                            }
                            cx.notify();
                            true
                        })
                        .unwrap_or(false)
                    {
                        return;
                    }
                }
                let _ = this.update(cx, |v, cx| {
                    if v.runtime.generation == generation {
                        v.disconnect();
                        v.runtime.state = Status::Failed("Debug worker closed".into());
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        #[cfg(not(unix))]
        {
            self.runtime.state = Status::Failed("Debug IPC requires Unix".into());
        }
        cx.notify();
    }
    pub(super) fn hierarchy_body(&self, cx: &Context<Self>) -> AnyElement {
        let body = col().flex_1().min_h_0().overflow_hidden();
        let (status, color) = self.runtime.status();
        let body = body.child(
            row()
                .px_2()
                .py_1()
                .gap_2()
                .flex_none()
                .child(dot(color))
                .child(status)
                .child(div().flex_1())
                .when(self.runtime.active(), |s| {
                    s.child(
                        button(
                            "runtime-disconnect",
                            if self.runtime.owned() {
                                "Stop"
                            } else {
                                "Disconnect"
                            },
                            false,
                        )
                        .px_2()
                        .on_click(cx.listener(|v, _, _, cx| {
                            v.disconnect();
                            cx.notify();
                        })),
                    )
                }),
        );
        let body = match &self.runtime.state {
            Status::Offline | Status::Failed(_) => {
                let mut empty = body
                    .id("runtime-empty")
                    .overflow_y_scroll()
                    .p_2()
                    .gap_2()
                    .child(label(
                        "Run a trusted App or listen for a local debug-ipc connection.",
                    ));
                if let Status::Failed(e) = &self.runtime.state {
                    empty = empty.child(div().text_color(rgb(BAD)).child(e.clone()));
                }
                return empty
                    .child(
                        button("runtime-listen", "Listen · 60 s", false)
                            .debug_selector(|| "runtime-listen".into())
                            .on_click(cx.listener(|v, _, _, cx| v.connect_runtime(false, cx))),
                    )
                    .into_any_element();
            }
            Status::Building => {
                return body
                    .child(label("Building selected target…").p_2())
                    .into_any_element();
            }
            Status::Waiting(path) => {
                let path = path.clone();
                return body
                    .p_2()
                    .gap_2()
                    .child(label("Waiting up to 60 s for the application…"))
                    .when(!path.is_empty(), |s| {
                        s.child(button("runtime-copy", "Copy socket path", false).on_click(
                            move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(path.clone()))
                            },
                        ))
                    })
                    .into_any_element();
            }
            Status::Connected { .. } => body.child(
                row()
                    .gap_1()
                    .p_1()
                    .flex_none()
                    .child(label(self.runtime.name.clone()).flex_1().truncate())
                    .child(
                        button("runtime-refresh", "Snapshot", false)
                            .px_2()
                            .on_click(cx.listener(|v, _, _, cx| v.request(Command::Snapshot, cx))),
                    ),
            ),
        };
        let Some(f) = &self.runtime.frame else {
            return body
                .child(label("Pause or take a snapshot to inspect the World.").p_2())
                .into_any_element();
        };
        type Group = (&'static str, usize, fn(usize) -> Item, u32);
        let groups: [Group; 2] = [
            ("Entities", f.entities.len(), Item::Entity, BLUE),
            ("Resources", f.resources.len(), Item::Resource, MINT),
        ];
        let folded = self.runtime.folded;
        let count = groups
            .iter()
            .zip(folded)
            .map(|((_, len, _, _), closed)| if closed { 1 } else { 1 + len })
            .sum();
        let frame = f.clone();
        let list = uniform_list(
            "runtime-list",
            count,
            cx.processor(move |v, range: std::ops::Range<usize>, _, cx| {
                let mut rows = Vec::new();

                let mut start = 0;
                for (g, (name, len, item, color)) in groups.into_iter().enumerate() {
                    if range.contains(&start) {
                        rows.push(
                            row()
                                .id(("runtime-group", g))
                                .w_full()
                                .h(px(24.))
                                .gap_1()
                                .px_2()
                                .cursor_pointer()
                                .hover(|s| s.bg(rgb(HOVER)))
                                .child(icon(
                                    if folded[g] { Icon::Right } else { Icon::Down },
                                    MUTED,
                                ))
                                .child(div().flex_1().truncate().child(name))
                                .child(label(len.to_string()))
                                .on_click(cx.listener(move |v, _, _, cx| {
                                    v.runtime.folded[g] = !v.runtime.folded[g];
                                    cx.notify();
                                })),
                        );
                    }
                    start += 1;
                    if folded[g] {
                        continue;
                    }
                    for n in start.max(range.start)..(start + len).min(range.end) {
                        let key = item(n - start);
                        let source = Rc::downgrade(&frame);
                        let selected = matches!(&v.selection, Selection::Runtime(i) if *i==key);
                        rows.push(
                            row()
                                .id(("runtime-row", n))
                                .w_full()
                                .h(px(24.))
                                .gap_2()
                                .pl(px(28.))
                                .pr_2()
                                .cursor_pointer()
                                .when(selected, |s| s.bg(rgb(SELECT)))
                                .hover(|s| s.bg(rgb(HOVER)))
                                .child(dot(color))
                                .child(
                                    div()
                                        .flex_1()
                                        .truncate()
                                        .child(short_name(&key.title(&frame))),
                                )
                                .on_click(cx.listener(move |v, _, _, cx| {
                                    // Ignore input from rows painted before a refresh.
                                    if !v
                                        .runtime
                                        .frame
                                        .as_ref()
                                        .is_some_and(|f| Rc::as_ptr(f) == source.as_ptr())
                                    {
                                        return;
                                    }
                                    v.selection = Selection::Runtime(key);
                                    cx.notify();
                                })),
                        );
                    }
                    start += len;
                }
                rows
            }),
        );
        body.child(
            label(format!("World snapshot · #{}", f.total_frames))
                .px_2()
                .py_1(),
        )
        .child(list.flex_1().min_h_0().w_full())
        .into_any_element()
    }

    pub(super) fn runtime_details(&self, item: &Item, _cx: &Context<Self>) -> AnyElement {
        let Some(f) = &self.runtime.frame else {
            return div().into_any_element();
        };
        let body = col()
            .id("runtime-details")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .py_2()
            .gap_1()
            .child(
                label(format!("Snapshot · Frame {}", f.total_frames))
                    .px_3()
                    .text_color(rgb(MINT)),
            )
            .child(div().px_3().text_size(px(15.)).child(item.title(f)));
        let body = match *item {
            Item::Entity(i) => {
                let e = &f.entities[i];
                body.child(property("Index", e.index.to_string()))
                    .child(property("Generation", e.generation.to_string()))
                    .child(property("Components", e.components.len().to_string()))
                    .children(e.components.iter().map(|c| {
                        col()
                            .flex_none()
                            .gap_1()
                            .child(label(c.name.clone()).px_3().text_color(rgb(BLUE)))
                            .child(fields(c))
                    }))
            }
            Item::Resource(i) => body
                .child(property("Kind", "Resource"))
                .child(fields(&f.resources[i])),
        };
        body.into_any_element()
    }
}

fn fields(value: &Value) -> Div {
    let body = col().flex_none().gap_1();
    if value.fields.is_empty() {
        return body.child(label("No fields exposed").px_3());
    }
    body.children(value.fields.iter().map(|(k, v)| property(k, v.clone())))
}

fn target_name(w: &Workspace, i: usize, t: usize) -> String {
    crate::manifest::package(w, i)
        .and_then(|p| p.targets.get(t))
        .map(|t| t.name.clone())
        .unwrap_or_else(|| "No entry".into())
}
#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;
    #[cfg(unix)]
    #[test]
    fn switching_between_profile_and_entry_invalidates_play_review() {
        let mut runtime = Runtime::default();
        runtime.select_play_target(PlayTarget::Profile(0));
        runtime.confirmation = Some(Ok("Profile preview".into()));
        runtime.select_target(0, 0);
        assert_eq!(runtime.target, Some(PlayTarget::Entry(0, 0)));
        assert!(runtime.confirmation.is_none());

        runtime.confirmation = Some(Ok("Entry preview".into()));
        runtime.select_play_target(PlayTarget::Profile(0));
        assert_eq!(runtime.target, Some(PlayTarget::Profile(0)));
        assert!(runtime.confirmation.is_none());
    }

    #[test]
    fn bounded_history_ignores_repeats_and_keeps_gaps() {
        let mut history = Default::default();
        let samples = |frame| Sample {
            frame,
            trace: Some(Default::default()),
            ..Default::default()
        };
        append(&mut history, (1..=630).map(samples).collect());
        append(&mut history, vec![samples(630), samples(632)]);
        assert_eq!(history.len(), 600);
        assert_eq!(history[0].frame, 32);
        assert_eq!(history[598].frame, 630);
        assert_eq!(history[599].frame, 632);
        assert_eq!(history.iter().filter(|s| s.trace.is_some()).count(), 120);
    }
}

#[cfg(all(unix, test, feature = "preview", debug_assertions))]
use ::core::prelude::v1::test;
#[cfg(all(unix, test, feature = "preview", debug_assertions))]
#[gpui::test]
fn history_selection_does_not_pause_capture(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let manifest = dir.path().join("Cargo.toml");
    std::fs::write(&manifest, "[workspace]\nmembers=[]\nresolver='3'\n").unwrap();
    let (view, cx) = cx.add_window_view(|_, cx| Workbench::new(manifest, cx));
    cx.run_until_parked();
    let click = |cx: &mut VisualTestContext, name: &'static str| {
        let p = cx
            .debug_bounds(name)
            .unwrap_or_else(|| panic!("Missing {name}"))
            .center();
        cx.simulate_click(p, Modifiers::default());
    };
    let batch = |range: std::ops::RangeInclusive<u64>| Batch {
        frames: range
            .map(|frame| Sample {
                frame,
                events: frame,
                trace: Some(Default::default()),
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    };
    click(cx, "runtime");
    view.update(cx, |v, cx| {
        v.receive(batch(1..=120), None);
        cx.notify();
    });
    cx.run_until_parked();
    click(cx, "timeline-plot");
    view.update(cx, |v, cx| {
        let frame = v.cursor.expect("selected a past bar");
        assert!(frame < 120);
        v.receive(batch(121..=125), None);
        assert_eq!(v.cursor, Some(frame));
        assert!(!v.runtime.paused());
        assert_eq!(v.history.back().unwrap().frame, 125);
        cx.notify();
    });
    cx.run_until_parked();
    click(cx, "timeline-live");
    cx.read(|cx| assert!(view.read(cx).cursor.is_none()));
    click(cx, "timeline-metric");
    click(cx, "metric-Tick Time");
    click(cx, "architecture");
    cx.read(|cx| assert!(!view.read(cx).runtime_view));
}

#[cfg(all(unix, test, feature = "preview", debug_assertions))]
#[gpui::test]
fn launch_picker_requires_confirmation(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let manifest = root.join("Cargo.toml");
    std::fs::write(&manifest, "[workspace]\nmembers=[]\nresolver='3'\n").unwrap();
    std::fs::write(
        root.join("Warudoo.toml"),
        r#"
[launch.desktop]
entry='desktop'
[launch.server]
prepare=['touch','prepared']
entry='server'
"#,
    )
    .unwrap();
    let (view, cx) = cx.add_window_view(|_, cx| Workbench::new(manifest, cx));
    cx.run_until_parked();
    let click = |cx: &mut VisualTestContext, name: &'static str| {
        let p = cx
            .debug_bounds(name)
            .unwrap_or_else(|| panic!("Missing {name}"))
            .center();
        cx.simulate_click(p, Modifiers::default());
        cx.run_until_parked();
    };
    cx.read(|cx| assert_eq!(view.read(cx).runtime.target, Some(PlayTarget::Profile(0))));
    click(cx, "runtime-target");
    assert!(cx.debug_bounds("review-release").is_none());
    click(cx, "pick-profile-1");
    click(cx, "runtime-play");
    assert!(cx.debug_bounds("confirm-play").is_some());
    assert!(!root.join("prepared").exists());
    cx.read(|cx| {
        let runtime = &view.read(cx).runtime;
        assert_eq!(runtime.target, Some(PlayTarget::Profile(1)));
        assert!(matches!(&runtime.confirmation, Some(Ok(description)) if description.contains("prepared")));
        assert!(!runtime.active());
    });
}
