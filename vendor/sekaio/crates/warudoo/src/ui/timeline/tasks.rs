//! One lane per task, using only the executor's monotonic time domain.
use super::*;
use sekaio_debug_protocol::{TaskInfo, TaskSnapshot, TaskState};
use std::cmp::Reverse;

const NAME: f32 = 152.;
const STATE: f32 = 62.;
const TIME: f32 = 64.;

impl Chart {
    pub(super) fn task_ranges(&self, cx: &Context<Self>) -> Div {
        let mut ranges = row().flex_none().rounded(px(3.)).bg(rgb(BASE));
        for seconds in [1, 5, 15, 60] {
            let selected = self.task_seconds == seconds;
            ranges = ranges.child(
                button(
                    ("task-seconds", seconds as usize),
                    format!("{seconds}s"),
                    selected,
                )
                .px_0()
                .w(px(30.))
                .text_size(px(10.))
                .when(!selected, |b| b.bg(rgb(BASE)).text_color(rgb(MUTED)))
                .on_click(cx.listener(move |chart, _, _, cx| {
                    chart.task_seconds = seconds;
                    cx.notify();
                })),
            );
        }
        ranges
    }
}

#[derive(Clone, Copy, Debug)]
struct Lane {
    index: usize,
    live: bool,
    // Ages relative to the right edge. Subtract before converting to floats
    // so even short spans remain precise after a long executor uptime.
    start_age: u64,
    end_age: u64,
}

fn lanes(snapshot: &TaskSnapshot, span: u64) -> Vec<Lane> {
    let now = snapshot.now_ns;
    let mut lanes = Vec::new();
    for (index, task) in snapshot.tasks.iter().enumerate() {
        let Some(start_age) = now.checked_sub(task.started_ns) else {
            continue;
        };
        let live = matches!(
            task.state,
            TaskState::Queued | TaskState::Polling | TaskState::Waiting
        );
        let end_age = if live {
            0
        } else {
            start_age.saturating_sub(task.elapsed_ns)
        };
        if end_age <= span {
            lanes.push(Lane {
                index,
                live,
                start_age,
                end_age,
            });
        }
    }
    // Keep outstanding work above the newest finishes, independent of wire order.
    lanes.sort_unstable_by_key(|lane| {
        let task = &snapshot.tasks[lane.index];
        (!lane.live, lane.end_age, task.started_ns, Reverse(task.id))
    });
    lanes
}

impl Lane {
    fn bar(&self, width: f32, span: u64) -> (f32, f32) {
        let x = |age: u64| (width as f64 * span.saturating_sub(age) as f64 / span as f64) as f32;
        // Make instantaneous completions visible without crossing either edge.
        let right = x(self.end_age).max(width.min(3.));
        let left = x(self.start_age).min((right - 3.).max(0.));
        (left, right - left)
    }

    fn render(self, task: &TaskInfo, span: u64) -> Stateful<Div> {
        let (state, color) = runtime::tasks::state(task.state);
        let name = runtime::tasks::name(task);
        let track = canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let w = f32::from(bounds.size.width);
                if w < 3. {
                    return;
                }
                let mut rect = |x, y, width, height, color| {
                    window.paint_quad(fill(
                        Bounds::new(
                            bounds.origin + point(px(x), px(y)),
                            gpui::size(px(width), px(height)),
                        ),
                        rgb(color),
                    ));
                };
                for i in 0..4 {
                    rect((w * i as f32 / 4.).round(), 0., 1., 18., 0x393c41);
                }
                rect(w - 1., 0., 1., 18., HOVER);
                let (x, width) = self.bar(w, span);
                rect(x, 6., width, 6., color);
                if self.live {
                    rect(w - 2., 4., 2., 10., WHITE);
                }
            },
        );
        row()
            .id(("task-lane", task.id as usize))
            .w_full()
            .h(px(18.))
            .px(px(6.))
            .hover(|s| s.bg(rgb(PANEL)))
            .child(
                row()
                    .w(px(NAME))
                    .flex_none()
                    .overflow_hidden()
                    .gap(px(4.))
                    .pr(px(5.))
                    .child(div().text_color(rgb(MUTED)).child(format!("#{}", task.id)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(11.))
                            .child(name),
                    ),
            )
            .child(
                div()
                    .w(px(STATE))
                    .flex_none()
                    .text_color(rgb(color))
                    .child(state),
            )
            .child(track.flex_1().h_full())
            .child(
                div()
                    .w(px(TIME))
                    .flex_none()
                    .text_right()
                    .child(duration(if self.live {
                        self.start_age
                    } else {
                        task.elapsed_ns
                    })),
            )
    }
}

pub(super) fn view(v: &Workbench, owner: WeakEntity<Workbench>, seconds: u64) -> Div {
    let generation = v.runtime.generation;
    let selected = match v.selection {
        Selection::Runtime(runtime::Item::Task(id)) => Some(id),
        _ => None,
    };
    let snapshot = v.runtime.tasks.clone();
    let body = col()
        .flex_1()
        .min_h_0()
        .text_size(px(10.))
        .whitespace_nowrap()
        .overflow_hidden();
    let empty = |message: &'static str| row().flex_1().justify_center().child(label(message));
    let Some(snapshot) = snapshot else {
        return body.child(empty(
            "No task data · enable sekaio-async-runtime/inspector",
        ));
    };
    let span = seconds * 1_000_000_000;
    let lanes = lanes(&snapshot, span);
    let footer = row()
        .h(px(20.))
        .flex_none()
        .px(px(6.))
        .text_color(rgb(MUTED))
        .child(
            row()
                .w(px(NAME + STATE))
                .flex_none()
                .gap(px(5.))
                .overflow_hidden()
                .child(dot(MINT))
                .child(format!(
                    "{} active  ·  {} queued",
                    snapshot.active, snapshot.queued
                )),
        )
        .child(
            row()
                .flex_1()
                .justify_between()
                .child(format!("−{seconds}s"))
                .child(div().text_color(rgb(MINT)).child("Now")),
        )
        .child(
            div()
                .w(px(TIME))
                .flex_none()
                .text_right()
                .child(format!("{} shown", lanes.len())),
        );
    if lanes.is_empty() {
        return body
            .child(empty("No tasks in this time window"))
            .child(footer);
    }
    body.child(
        uniform_list("task-lanes", lanes.len(), move |range, _, _| {
            range
                .map(|i| lanes[i])
                .map(|lane| {
                    let task = &snapshot.tasks[lane.index];
                    let id = task.id;
                    let owner = owner.clone();
                    lane.render(task, span)
                        .cursor_pointer()
                        .when(selected == Some(id), |s| s.bg(rgb(SELECT)))
                        .debug_selector(move || format!("task-lane-{id}"))
                        .on_click(move |_, _, cx| {
                            let _ = owner.update(cx, |v, cx| v.select_task(id, generation, cx));
                        })
                })
                .collect()
        })
        .flex_1()
        .min_h_0()
        .w_full(),
    )
    .child(footer)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;

    fn task(state: TaskState, started_ns: u64, elapsed_ns: u64) -> TaskInfo {
        TaskInfo {
            id: started_ns,
            name: "fetch".into(),
            state,
            started_ns,
            elapsed_ns,
            polls: 0,
            busy_ns: 0,
        }
    }

    #[test]
    fn overlapping_lifetimes_follow_executor_time_without_frames() {
        let mut snapshot = TaskSnapshot {
            now_ns: 200,
            tasks: vec![
                task(TaskState::Completed, 120, 60),
                task(TaskState::Queued, 190, 0),
                task(TaskState::Polling, 150, 10),
                task(TaskState::Waiting, 80, 5),
            ],
            ..Default::default()
        };
        let bars = |s: &TaskSnapshot| {
            lanes(s, 100)
                .iter()
                .map(|lane| (lane.index, lane.bar(100., 100)))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            bars(&snapshot),
            vec![
                (3, (0., 100.)),
                (2, (50., 50.)),
                (1, (90., 10.)),
                (0, (20., 60.))
            ]
        );
        snapshot.now_ns += 10;
        assert_eq!(
            bars(&snapshot),
            vec![
                (3, (0., 100.)),
                (2, (40., 60.)),
                (1, (80., 20.)),
                (0, (10., 60.))
            ]
        );
    }

    #[test]
    fn clips_terminal_tasks_and_keeps_instantaneous_edges_visible() {
        let snapshot = TaskSnapshot {
            now_ns: u64::MAX - 100,
            tasks: vec![
                task(TaskState::Cancelled, u64::MAX - 220, 20),
                task(TaskState::Completed, u64::MAX - 100, 0),
                task(TaskState::Panicked, u64::MAX - 250, 80),
                task(TaskState::Completed, u64::MAX - 240, 39),
                task(TaskState::Queued, u64::MAX, 0),
            ],
            ..Default::default()
        };
        let rows = lanes(&snapshot, 100);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].bar(100., 100), (97., 3.));
        assert_eq!(rows[1].bar(100., 100), (0., 30.));
        assert_eq!(rows[2].bar(100., 100), (0., 3.));
    }
}
