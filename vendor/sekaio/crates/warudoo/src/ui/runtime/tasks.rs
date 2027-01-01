use super::*;
use crate::metric::duration;
use sekaio_debug_protocol::{TaskInfo, TaskState};

pub(super) fn find(snapshot: &TaskSnapshot, id: u64) -> Option<&TaskInfo> {
    snapshot.tasks.iter().find(|task| task.id == id)
}

pub(in crate::ui) fn state(state: TaskState) -> (&'static str, u32) {
    match state {
        TaskState::Queued => ("Queued", ACCENT),
        TaskState::Polling => ("Polling", BLUE),
        TaskState::Waiting => ("Waiting", 0xc8adff),
        TaskState::Completed => ("Completed", MINT),
        TaskState::Panicked => ("Panicked", BAD),
        TaskState::Cancelled => ("Cancelled", MUTED),
    }
}

fn finished(task: &TaskInfo) -> bool {
    matches!(
        task.state,
        TaskState::Completed | TaskState::Panicked | TaskState::Cancelled
    )
}

pub(in crate::ui) fn name(task: &TaskInfo) -> String {
    let mut name = task.name.trim();
    while let Some(parent) = name
        .strip_suffix("::{{closure}}")
        .or_else(|| name.strip_suffix("::{{async_block}}"))
    {
        name = parent;
    }
    if name.is_empty() || name.starts_with("{{") {
        format!("Task #{}", task.id)
    } else {
        short_name(name)
    }
}

// Use the same virtual list as the World so all rows scroll together.
pub(super) struct Section {
    snapshot: Rc<TaskSnapshot>,
    folded: bool,
    live: Vec<usize>,
    recent_count: usize,
    recent: Vec<usize>,
}

impl Section {
    pub(super) fn new(snapshot: Rc<TaskSnapshot>, folded: bool, recent_open: bool) -> Self {
        let mut live = Vec::new();
        let mut recent_count = 0;
        let mut recent = Vec::new();
        if !folded {
            for (i, task) in snapshot.tasks.iter().enumerate() {
                if finished(task) {
                    recent_count += 1;
                    if recent_open {
                        recent.push(i);
                    }
                } else {
                    live.push(i);
                }
            }
            recent.sort_unstable_by_key(|&i| {
                let t = &snapshot.tasks[i];
                std::cmp::Reverse((t.started_ns.saturating_add(t.elapsed_ns), t.id))
            });
        }
        Self {
            snapshot,
            folded,
            live,
            recent_count,
            recent,
        }
    }

    pub(super) fn len(&self) -> usize {
        1 + self.live.len() + usize::from(self.recent_count > 0) + self.recent.len()
    }

    pub(super) fn row(&self, n: usize, v: &Workbench, cx: &Context<Workbench>) -> Stateful<Div> {
        let base = row()
            .id(("runtime-task", n))
            .w_full()
            .h(px(24.))
            .gap_1()
            .px_2();
        let s = &self.snapshot;
        if n == 0 {
            return base
                .cursor_pointer()
                .hover(|s| s.bg(rgb(HOVER)))
                .child(icon(
                    if self.folded { Icon::Right } else { Icon::Down },
                    MUTED,
                ))
                .child(div().flex_1().child("Tasks"))
                .child(label(format!("{} active · {} queued", s.active, s.queued)).truncate())
                .on_click(cx.listener(|v, _, _, cx| {
                    v.runtime.tasks_folded = !v.runtime.tasks_folded;
                    cx.notify();
                }));
        }
        let i = match (n - 1).cmp(&self.live.len()) {
            std::cmp::Ordering::Less => self.live[n - 1],
            std::cmp::Ordering::Equal => {
                return base
                    .pl(px(28.))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(HOVER)))
                    .child(icon(
                        if self.recent.is_empty() {
                            Icon::Right
                        } else {
                            Icon::Down
                        },
                        MUTED,
                    ))
                    .child(label(format!("Recent · {}", self.recent_count)))
                    .on_click(cx.listener(|v, _, _, cx| {
                        v.runtime.recent_open = !v.runtime.recent_open;
                        cx.notify();
                    }));
            }
            std::cmp::Ordering::Greater => self.recent[n - 2 - self.live.len()],
        };
        let task = &s.tasks[i];
        let id = task.id;
        let (status, color) = state(task.state);
        let selected = matches!(v.selection, Selection::Runtime(Item::Task(key)) if key == id);
        let generation = v.runtime.generation;
        base.pl(px(if finished(task) { 44. } else { 28. }))
            .gap_2()
            .cursor_pointer()
            .when(selected, |s| s.bg(rgb(SELECT)))
            .hover(|s| s.bg(rgb(HOVER)))
            .child(dot(color))
            .child(div().flex_1().min_w_0().truncate().child(name(task)))
            .child(label(status).flex_none().text_color(rgb(color)))
            .on_click(cx.listener(move |v, _, _, cx| {
                v.select_task(id, generation, cx);
            }))
    }
}

impl Workbench {
    pub(in crate::ui) fn select_task(&mut self, id: u64, generation: u64, cx: &mut Context<Self>) {
        if generation == self.runtime.generation
            && self
                .runtime
                .tasks
                .as_deref()
                .and_then(|s| find(s, id))
                .is_some()
        {
            self.selection = Selection::Runtime(Item::Task(id));
            cx.notify();
        }
    }
}

pub(super) fn details(snapshot: Option<&TaskSnapshot>, id: u64) -> AnyElement {
    let Some((s, task)) = snapshot.and_then(|s| Some((s, find(s, id)?))) else {
        return div().into_any_element();
    };
    let (status, color) = state(task.state);
    let mut body = col()
        .id("task-details")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .py_2()
        .gap_1()
        .child(
            label(format!("Async task #{} · {status}", task.id))
                .px_3()
                .text_color(rgb(color)),
        )
        .child(div().px_3().text_size(px(15.)).child(name(task)))
        .when(!task.name.is_empty() && task.name != name(task), |b| {
            b.child(property("Name", task.name.clone()))
        })
        .child(property("Submitted", duration(task.started_ns)))
        .child(property("Elapsed", duration(task.elapsed_ns)))
        .child(property("Polls", task.polls.to_string()))
        .child(property("Busy", duration(task.busy_ns)))
        .child(property(
            "Not busy",
            duration(task.elapsed_ns.saturating_sub(task.busy_ns)),
        ));
    if finished(task) {
        let end = task.started_ns.saturating_add(task.elapsed_ns);
        body = body.child(property(
            "Finished",
            format!("{} ago", duration(s.now_ns.saturating_sub(end))),
        ));
    }
    body.child(
        label(format!("Executor · {} since start", duration(s.now_ns)))
            .px_3()
            .pt_2(),
    )
    .child(property("Queued", s.queued.to_string()))
    .child(property("Active", s.active.to_string()))
    .child(property("Submitted", s.submitted.to_string()))
    .child(property("Completed", s.completed.to_string()))
    .child(property("Panicked", s.panicked.to_string()))
    .child(property("Cancelled", s.cancelled.to_string()))
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;

    fn task(id: u64, state: TaskState) -> TaskInfo {
        TaskInfo {
            id,
            name: "app::fetch::{{closure}}::{{async_block}}".into(),
            state,
            started_ns: id,
            elapsed_ns: 10,
            busy_ns: 4,
            polls: 2,
        }
    }

    #[test]
    fn live_before_recent_and_newest_finish_first() {
        let snapshot = Rc::new(TaskSnapshot {
            tasks: vec![
                task(1, TaskState::Completed),
                task(2, TaskState::Polling),
                task(3, TaskState::Cancelled),
                task(4, TaskState::Panicked),
                task(5, TaskState::Waiting),
                task(6, TaskState::Queued),
            ],
            ..Default::default()
        });
        let closed = Section::new(snapshot.clone(), false, Runtime::default().recent_open);
        assert_eq!(closed.len(), 5);
        assert_eq!(closed.recent_count, 3);
        assert!(closed.recent.is_empty());
        let section = Section::new(snapshot.clone(), false, true);
        assert_eq!(section.live, [1, 4, 5]);
        assert_eq!(section.recent, [3, 2, 0]);
        assert_eq!(section.len(), 8);
        assert_eq!(name(find(&snapshot, 4).unwrap()), "fetch");
        assert_eq!(Section::new(snapshot, true, true).len(), 1);
    }

    #[cfg(all(unix, feature = "preview", debug_assertions))]
    #[gpui::test]
    fn select_live_task_from_timeline(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let manifest = dir.path().join("Cargo.toml");
        std::fs::write(&manifest, "[workspace]\nmembers=[]\nresolver='3'\n").unwrap();
        let (view, cx) = cx.add_window_view(|_, cx| Workbench::new(manifest, cx));
        cx.run_until_parked();
        view.update(cx, |v, cx| {
            v.show_runtime();
            v.receive(
                Batch {
                    idle: true,
                    tasks: Some(TaskSnapshot {
                        now_ns: 100,
                        active: 1,
                        tasks: vec![task(42, TaskState::Waiting)],
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                None,
            );
            cx.notify();
        });
        cx.run_until_parked();
        for name in ["timeline-metric", "metric-Async Tasks", "task-lane-42"] {
            let pos = cx
                .debug_bounds(name)
                .unwrap_or_else(|| panic!("missing {name}"))
                .center();
            cx.simulate_click(pos, Modifiers::default());
            cx.run_until_parked();
        }
        cx.read(|cx| {
            assert!(matches!(
                view.read(cx).selection,
                Selection::Runtime(Item::Task(42))
            ))
        });
    }

    #[cfg(all(unix, feature = "preview", debug_assertions))]
    #[gpui::test]
    fn paused_tasks_follow_ids_without_a_world_snapshot(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let manifest = dir.path().join("Cargo.toml");
        std::fs::write(&manifest, "[workspace]\nmembers=[]\nresolver='3'\n").unwrap();
        let (view, cx) = cx.add_window_view(|_, cx| Workbench::new(manifest, cx));
        cx.run_until_parked();
        let batch = |tasks| Batch {
            paused: true,
            tasks: Some(TaskSnapshot {
                tasks,
                ..Default::default()
            }),
            ..Default::default()
        };
        view.update(cx, |v, _| {
            v.receive(
                batch(vec![
                    task(1, TaskState::Waiting),
                    task(2, TaskState::Queued),
                ]),
                None,
            );
            v.selection = Selection::Runtime(Item::Task(1));
            v.pinned = Some(Selection::Runtime(Item::Task(2)));
            v.runtime.command = Some(Command::Resume);
            v.receive(
                batch(vec![
                    task(2, TaskState::Polling),
                    task(1, TaskState::Completed),
                ]),
                None,
            );
            assert!(matches!(v.selection, Selection::Runtime(Item::Task(1))));
            assert!(matches!(v.pinned, Some(Selection::Runtime(Item::Task(2)))));
            v.receive(batch(vec![task(2, TaskState::Waiting)]), None);
            assert!(matches!(v.selection, Selection::None));
            assert!(matches!(v.pinned, Some(Selection::Runtime(Item::Task(2)))));
            assert_eq!(v.runtime.command, Some(Command::Resume));
            v.disconnect();
            assert!(v.runtime.tasks.is_none());
            assert!(v.pinned.is_none());
        });
    }
}
