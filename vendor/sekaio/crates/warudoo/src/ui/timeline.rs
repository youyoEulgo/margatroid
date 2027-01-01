mod tasks;

use super::*;
use sekaio_debug_protocol::Sample;
use std::{
    cell::{Cell, OnceCell},
    collections::VecDeque,
};

// Keep pointer movement and display preferences local to the chart. The only
// interaction that changes the workbench is selecting a frame (or Live).
#[derive(Default)]
pub(super) struct Timeline(Rc<OnceCell<Entity<Chart>>>);

#[derive(IntoElement)]
struct Mount(WeakEntity<Workbench>, Rc<OnceCell<Entity<Chart>>>);

impl Workbench {
    pub(super) fn timeline(&self, cx: &Context<Self>) -> Div {
        div()
            .size_full()
            .child(Mount(cx.weak_entity(), self.timeline.0.clone()))
    }
}

impl RenderOnce for Mount {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        self.1
            .get_or_init(|| {
                cx.new(|_| Chart {
                    owner: self.0,
                    metric: Metric::Events,
                    range: 120,
                    show_tasks: cfg!(feature = "preview")
                        && std::env::var("WARUDOO_TAB").as_deref() == Ok("runtime-tasks"),
                    task_seconds: 5,
                    menu: false,
                    pointer: None,
                    bounds: Default::default(),
                })
            })
            .clone()
    }
}

struct Chart {
    owner: WeakEntity<Workbench>,
    metric: Metric,
    range: usize,
    show_tasks: bool,
    task_seconds: u64,
    menu: bool,
    pointer: Option<Point<Pixels>>,
    bounds: Rc<Cell<Bounds<Pixels>>>,
}

use crate::metric::{Metric, duration};
const METRICS: [(Metric, &str); 7] = [
    (Metric::Events, "Events"),
    (Metric::Systems, "Active Systems"),
    (Metric::Tick, "Tick Time"),
    (Metric::Types, "Event Types"),
    (Metric::Entities, "Entities"),
    (Metric::Activity, "System Activity"),
    (Metric::Slowest, "Slowest System"),
];
const RANGES: [usize; 5] = [30, 60, 120, 300, 600];
const PIN: u32 = 0xc8adff;
const WHITE: u32 = 0xffffff;
const UNKNOWN: &str = "—";

// A range counts tick positions, including the two fixed slots. Do not
// compact dropped ticks or clone potentially large traces into the paint pass.
fn slots(history: &VecDeque<Sample>, range: usize) -> Vec<Option<&Sample>> {
    let mut result = vec![None; range];
    if let Some(last) = history.back() {
        for s in history.iter().rev() {
            let Some(age) = last.frame.checked_sub(s.frame) else {
                continue;
            };
            if age > (range - 2) as u64 {
                break;
            }
            result[range - 2 - age as usize] = Some(s);
        }
    }
    result
}

// Reserve usable hit targets for Live and Next even at 600 ticks on a
// narrow panel. The history still advances by exactly one pitch per tick.
struct Grid {
    count: usize,
    pitch: f32,
    tail: f32,
}

impl Grid {
    fn new(width: f32, count: usize) -> Self {
        let tail = (width / count as f32).max(6.).min(width / 3.);
        Self {
            count,
            pitch: (width - 2. * tail) / (count - 2) as f32,
            tail,
        }
    }

    fn cell(&self, i: usize) -> (f32, f32) {
        let end = self.count - 2;
        if i < end {
            (i as f32 * self.pitch, self.pitch)
        } else {
            (
                end as f32 * self.pitch + (i - end) as f32 * self.tail,
                self.tail,
            )
        }
    }

    fn hit(&self, x: f32) -> Option<usize> {
        let (start, _) = self.cell(self.count - 2);
        if self.pitch <= 0. || x < 0. || x >= start + 2. * self.tail {
            return None;
        }
        if x >= start {
            Some(self.count - 2 + usize::from(x >= start + self.tail))
        } else {
            Some(((x / self.pitch) as usize).min(self.count - 3))
        }
    }
}

struct Plot {
    values: Vec<Option<f64>>,
    selected: Option<usize>,
    hovered: Option<usize>,
    budget: Option<f64>,
    ceiling: f64,
}

impl Plot {
    fn new(
        samples: &[Option<&Sample>],
        metric: Metric,
        cursor: Option<u64>,
        budget: Option<u64>,
        hovered: Option<usize>,
    ) -> Self {
        let mut values: Vec<_> = samples
            .iter()
            .map(|s| s.and_then(|s| metric.value(s)))
            .collect();
        let now = samples.len() - 2;
        values[now + 1] = samples[now].and_then(|s| metric.forecast(s));
        let budget = budget.filter(|&n| metric.time() && n > 0).map(|n| n as f64);
        let peak = values
            .iter()
            .flatten()
            .copied()
            .chain(budget)
            .fold(0., f64::max);
        let ceiling = if metric == Metric::Activity {
            peak.max(100.)
        } else {
            peak.max(1.)
        };
        let selected = cursor.and_then(|id| {
            samples
                .iter()
                .position(|s| s.is_some_and(|s| s.frame == id))
        });
        Self {
            values,
            selected,
            hovered,
            budget,
            ceiling,
        }
    }

    fn paint(self, bounds: Bounds<Pixels>, window: &mut Window) {
        let w = f32::from(bounds.size.width);
        let h = f32::from(bounds.size.height);
        if w < 20. || h < 16. {
            return;
        }
        let grid = Grid::new(w, self.values.len());
        let now = grid.count - 2;
        let at = |x, y| bounds.origin + point(px(x), px(y));
        let mut rect = |x, y, width, height, color| {
            window.paint_quad(fill(
                Bounds::new(at(x, y), gpui::size(px(width), px(height))),
                rgb(color),
            ));
        };
        let top = 9.;
        let base = h - 2.;
        let scale = |n: f64| (n / self.ceiling) as f32 * (base - top);
        for (i, color) in [
            (Some(now), 0x283c51),
            (Some(now + 1), 0x44362a),
            (self.hovered, 0x424952),
            (self.selected, 0x514361),
        ] {
            if let Some(i) = i {
                let (x, width) = grid.cell(i);
                rect(x, 0., width.max(1.), h, color);
            }
        }
        for i in 0..=4 {
            rect(
                0.,
                (base - (base - top) * i as f32 / 4.).round(),
                w,
                1.,
                if i == 0 { CONTROL } else { 0x34373b },
            );
        }
        for (i, &value) in self.values.iter().enumerate() {
            let Some(value) = value else { continue };
            let (x, width) = grid.cell(i);
            let inset = if width >= 3. {
                (width * 0.1).clamp(0.5, 2.)
            } else {
                0.
            };
            let color = if i == now {
                BLUE
            } else if i > now {
                ACCENT
            } else if self.selected == Some(i) {
                PIN
            } else if self.hovered == Some(i) {
                TEXT
            } else if self.budget.is_some_and(|b| value > b) {
                BAD
            } else {
                0x8293a6
            };
            let height = scale(value).max(if value == 0. { 1. } else { 2. });
            rect(
                x + inset,
                base + 1. - height,
                width - 2. * inset,
                height,
                color,
            );
        }
        if let Some(budget) = self.budget {
            for x in (0..w as usize).step_by(7) {
                rect(x as f32, (base - scale(budget)).round(), 4., 1., BAD);
            }
        }
        if let Some(i) = self.selected {
            let (x, width) = grid.cell(i);
            rect(x + width / 2. - 1., 1., 2., h - 1., PIN);
            rect(x, h - 3., width.max(2.), 3., PIN);
        }
        let (x, width) = grid.cell(now);
        let x = x + width / 2.;
        rect(x - 0.5, 5., 1., h - 5., WHITE);
        let mut pointer = PathBuilder::fill();
        pointer.move_to(at(x - 4., 0.));
        pointer.line_to(at(x + 4., 0.));
        pointer.line_to(at(x, 6.));
        pointer.close();
        if let Ok(path) = pointer.build() {
            window.paint_path(path, rgb(WHITE));
        }
    }
}

fn tooltip(s: &Sample, next: bool, pointer: Point<Pixels>) -> impl IntoElement {
    let frame = if next {
        s.frame.checked_add(1)
    } else {
        Some(s.frame)
    };
    let title = if next { "Forecast" } else { "Frame" };
    let color = if next { ACCENT } else { BLUE };
    let mut card = col()
        .w(px(236.))
        .p(px(10.))
        .gap(px(3.))
        .rounded_md()
        .shadow_lg()
        .bg(rgb(0x26272a))
        .border_1()
        .border_color(rgb(HOVER))
        .text_size(px(11.))
        .line_height(px(15.))
        .child(
            label(format!(
                "{title}  #{}",
                frame.map_or_else(|| UNKNOWN.into(), |n| n.to_string())
            ))
            .text_color(rgb(color)),
        );
    let known = |v: u64| {
        if next {
            UNKNOWN.to_owned()
        } else {
            v.to_string()
        }
    };
    let time = |v: u64| {
        if next {
            UNKNOWN.to_owned()
        } else {
            duration(v)
        }
    };
    for (name, value) in [
        (
            "Events",
            if next { s.pending } else { s.events }.to_string(),
        ),
        (
            "Event types",
            if next { s.pending_types } else { s.event_types }.to_string(),
        ),
        (
            "Active systems",
            if next { s.expected } else { s.systems }.to_string(),
        ),
        ("Registered", known(s.registered)),
        ("Tick time", time(s.elapsed_ns)),
        ("Entities", known(s.entities)),
        ("Pending events", known(s.pending)),
        ("Pending types", known(s.pending_types)),
        ("Expected systems", known(s.expected)),
        ("Slowest system", time(s.slowest_ns)),
    ] {
        card = card.child(
            row()
                .justify_between()
                .text_color(rgb(MUTED))
                .child(name)
                .child(div().text_color(rgb(TEXT)).child(value)),
        );
    }
    if !next
        && let Some(call) = s
            .trace
            .as_ref()
            .and_then(|t| t.executed.iter().max_by_key(|e| e.elapsed_ns))
        && call.elapsed_ns == s.slowest_ns
    {
        card = card.child(div().text_color(rgb(BLUE)).child(call.system.name.clone()));
    }
    deferred(
        anchored()
            .anchor(Anchor::BottomLeft)
            .attach(Bounds::new(pointer, Default::default()), Anchor::TopRight)
            .offset(point(px(12.), px(-10.)))
            .child(card),
    )
    .with_priority(2)
}

impl Chart {
    fn menu(&self, cx: &Context<Self>) -> impl IntoElement {
        let mut list = col()
            .occlude()
            .w(px(156.))
            .p(px(4.))
            .rounded_md()
            .shadow_lg()
            .border_1()
            .border_color(rgb(BORDER))
            .bg(rgb(PANEL))
            .text_size(px(12.))
            .on_mouse_down_out(cx.listener(|chart, _, _, cx| {
                chart.menu = false;
                cx.notify();
            }));
        for (metric, name) in METRICS {
            list = list.child(
                button(
                    ("timeline-metric", metric as usize),
                    name,
                    !self.show_tasks && metric == self.metric,
                )
                .debug_selector(move || format!("metric-{name}"))
                .justify_start()
                .on_click(cx.listener(move |chart, _, _, cx| {
                    chart.metric = metric;
                    chart.show_tasks = false;
                    chart.menu = false;
                    cx.notify();
                })),
            );
        }
        list = list.child(
            button("timeline-tasks", "Async Tasks", self.show_tasks)
                .debug_selector(|| "metric-Async Tasks".into())
                .justify_start()
                .on_click(cx.listener(|chart, _, _, cx| {
                    chart.show_tasks = true;
                    chart.menu = false;
                    cx.notify();
                })),
        );
        deferred(
            anchored()
                .anchor(Anchor::BottomLeft)
                .offset(point(px(0.), px(-4.)))
                .child(list),
        )
        .with_priority(3)
    }

    fn tick_ranges(&self, cx: &Context<Self>) -> Div {
        let mut ranges = row().flex_none().rounded(px(3.)).bg(rgb(BASE));
        for n in RANGES {
            ranges = ranges.child(
                button(("timeline-range", n), n.to_string(), self.range == n)
                    .px_0()
                    .w(px(if n < 100 { 24. } else { 29. }))
                    .text_size(px(10.))
                    .when(n != self.range, |b| b.bg(rgb(BASE)).text_color(rgb(MUTED)))
                    .on_click(cx.listener(move |chart, _, _, cx| {
                        chart.range = n;
                        cx.notify();
                    })),
            );
        }
        ranges
    }

    fn toolbar(&self, live: bool, cx: &Context<Self>) -> Div {
        let open = self.menu;
        let trigger = row()
            .id("timeline-metric")
            .debug_selector(|| "timeline-metric".into())
            .relative()
            .h(px(23.))
            .w(px(112.))
            .flex_none()
            .justify_between()
            .px(px(6.))
            .cursor_pointer()
            .rounded(px(3.))
            .bg(rgb(CONTROL))
            .hover(|s| s.bg(rgb(HOVER)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |chart, _, _, cx| {
                    chart.menu = !open;
                    chart.pointer = None;
                    cx.notify();
                }),
            )
            .when(open, |b| {
                b.child(div().absolute().top_0().left_0().child(self.menu(cx)))
            })
            .child(if self.show_tasks {
                "Async Tasks"
            } else {
                METRICS[self.metric as usize].1
            })
            .child(sized_icon(Icon::Up, MUTED, 11.));
        let bar = row()
            .h(px(33.))
            .flex_none()
            .px(px(6.))
            .gap(px(5.))
            .bg(rgb(HEADER))
            .text_size(px(11.))
            .child(label("Timeline").text_color(rgb(TEXT)))
            .child(trigger)
            .child(div().flex_1().min_w_0());
        if self.show_tasks {
            return bar.child(self.task_ranges(cx));
        }
        bar.child(self.tick_ranges(cx)).child(
            button("timeline-live", "Live", false)
                .debug_selector(|| "timeline-live".into())
                .px(px(6.))
                .gap(px(4.))
                .bg(rgb(if live { BASE } else { SELECT }))
                .child(dot(if live { MINT } else { MUTED }))
                .on_click(cx.listener(|chart, _, _, cx| {
                    let _ = chart.owner.update(cx, |v, cx| v.select_frame(None, cx));
                })),
        )
    }

    fn hit(&self, p: Point<Pixels>) -> Option<usize> {
        let bounds = self.bounds.get();
        if !bounds.contains(&p) {
            return None;
        }
        Grid::new(f32::from(bounds.size.width), self.range).hit(f32::from(p.x - bounds.origin.x))
    }
}

impl Render for Chart {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(owner) = self.owner.upgrade() else {
            return div();
        };
        let v = owner.read(cx);
        let panel = col()
            .size_full()
            .bg(rgb(BASE))
            .text_color(rgb(TEXT))
            .border_t_1()
            .border_color(rgb(BORDER))
            .child(self.toolbar(v.cursor.is_none(), cx));
        // Follow the current executor snapshot even while inspecting a historical tick.
        if self.show_tasks {
            return panel.child(tasks::view(v, self.owner.clone(), self.task_seconds));
        }
        let samples = slots(&v.history, self.range);
        let now = self.range - 2;
        let hovered = self.pointer.and_then(|p| self.hit(p));
        let plot = Plot::new(&samples, self.metric, v.cursor, v.budget_ns, hovered);
        let mut footer = row()
            .h(px(22.))
            .flex_none()
            .px(px(7.))
            .gap(px(8.))
            .text_size(px(10.))
            .text_color(rgb(MUTED))
            .overflow_hidden()
            .whitespace_nowrap();
        if let Some(id) = v.cursor {
            footer = footer.child(div().text_color(rgb(PIN)).child(format!("Selected #{id}")));
        }
        if let Some(limit) = plot.budget {
            footer = footer.child(
                div()
                    .text_color(rgb(BAD))
                    .child(format!("Budget {}", duration(limit as u64))),
            );
        }
        footer = footer.child(div().flex_1().min_w_0());
        if let Some(last) = samples[now] {
            let value =
                |i: usize| plot.values[i].map_or_else(|| UNKNOWN.into(), |n| self.metric.format(n));
            footer = footer
                .child(div().text_color(rgb(BLUE)).child(format!(
                    "#{}  {}",
                    last.frame,
                    value(now)
                )))
                .child(
                    div()
                        .text_color(rgb(ACCENT))
                        .child(format!("Next  {}", value(now + 1))),
                );
        }
        let bounds = self.bounds.clone();
        let ids: Vec<_> = samples.iter().map(|s| s.map(|s| s.frame)).collect();
        let mut area = div()
            .id("timeline-plot")
            .debug_selector(|| "timeline-plot".into())
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .on_mouse_move(cx.listener(|chart, e: &MouseMoveEvent, _, cx| {
                if !chart.menu && chart.pointer != Some(e.position) {
                    chart.pointer = Some(e.position);
                    cx.notify();
                }
            }))
            .on_hover(cx.listener(|chart, inside: &bool, _, cx| {
                if !inside && chart.pointer.take().is_some() {
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |chart, e: &MouseDownEvent, _, cx| {
                    if let Some(id) = chart
                        .hit(e.position)
                        .and_then(|i| ids.get(i).copied().flatten())
                    {
                        let _ = chart.owner.update(cx, |v, cx| v.select_frame(Some(id), cx));
                    }
                }),
            );
        if let (Some(i), Some(p)) = (hovered, self.pointer)
            && let Some(s) = samples[i.min(now)]
        {
            area = area.child(tooltip(s, i > now, p));
        }
        let axis = col()
            .flex_none()
            .w(px(58.))
            .h_full()
            .pt(px(2.))
            .pr(px(5.))
            .items_end()
            .justify_between()
            .text_size(px(10.))
            .line_height(px(12.))
            .text_color(rgb(MUTED))
            .child(self.metric.format(plot.ceiling))
            .child("0");
        area = area.child(
            canvas(
                move |b, _, _| bounds.set(b),
                move |b, _, win, _| plot.paint(b, win),
            )
            .size_full(),
        );
        if samples[now].is_none() {
            area = area.child(
                row()
                    .absolute()
                    .inset_0()
                    .justify_center()
                    .child(label("Waiting for frames…")),
            );
        }
        panel
            .child(
                row()
                    .flex_1()
                    .min_h_0()
                    .pr(px(7.))
                    .pt(px(5.))
                    .child(axis)
                    .child(area),
            )
            .child(footer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;

    fn sample(frame: u64) -> Sample {
        Sample {
            frame,
            events: 7,
            event_types: 2,
            systems: 3,
            registered: 4,
            elapsed_ns: 24_000,
            slowest_ns: 8_000,
            entities: 19,
            pending: 11,
            pending_types: 5,
            expected: 6,
            ..Default::default()
        }
    }

    #[test]
    fn gaps_scroll_by_frame_number_and_selection_follows_the_sample() {
        let mut history = VecDeque::from([sample(0), sample(1), sample(27), sample(29)]);
        let before = slots(&history, 30);
        assert_eq!(before[0].unwrap().frame, 1);
        assert_eq!(before[26].unwrap().frame, 27);
        assert!(before[27].is_none());
        assert_eq!(before[28].unwrap().frame, 29);
        assert!(before[29].is_none());
        history.push_back(sample(30));
        let after = slots(&history, 30);
        assert!(after[0].is_none());
        let chart = Plot::new(&after, Metric::Events, Some(27), None, None);
        assert_eq!(chart.selected, Some(25));
        assert_eq!(&chart.values[26..], &[None, Some(7.), Some(7.), Some(11.)]);
        for cursor in [None, Some(1), Some(28), Some(31)] {
            assert_eq!(
                Plot::new(&after, Metric::Events, cursor, None, None).selected,
                None
            );
        }
    }

    #[test]
    fn forecast_is_not_a_copy_of_the_latest_frame() {
        let s = sample(0);
        for (metric, value, forecast) in [
            (Metric::Events, 7., Some(11.)),
            (Metric::Types, 2., Some(5.)),
            (Metric::Systems, 3., Some(6.)),
            (Metric::Entities, 19., None),
            (Metric::Activity, 75., None),
            (Metric::Tick, 24_000., None),
            (Metric::Slowest, 8_000., None),
        ] {
            assert_eq!(metric.value(&s), Some(value));
            assert_eq!(metric.forecast(&s), forecast);
        }
        let zero = Sample::default();
        assert_eq!(Metric::Activity.value(&zero), None);
        assert_eq!(Metric::Events.forecast(&zero), Some(0.));
    }

    #[test]
    fn scale_includes_forecast_and_only_uses_time_budgets_for_durations() {
        let s = sample(1);
        let plot = |metric| Plot::new(&[None, Some(&s), None], metric, None, Some(16_000), None);
        assert_eq!(plot(Metric::Events).ceiling, 11.);
        assert_eq!(plot(Metric::Events).budget, None);
        assert_eq!(plot(Metric::Tick).ceiling, 24_000.);
        assert_eq!(plot(Metric::Slowest).ceiling, 16_000.);
        assert_eq!(plot(Metric::Tick).budget, Some(16_000.));
        let empty = Plot::new(
            &slots(&VecDeque::new(), 120),
            Metric::Tick,
            None,
            Some(0),
            None,
        );
        assert!(empty.values.iter().all(Option::is_none));
        assert!(empty.ceiling > 0.);
        assert!(empty.budget.is_none());
    }

    #[test]
    fn hit_testing_matches_painted_centers_including_dense_ranges() {
        for count in RANGES {
            for width in [309., 535., 1135.] {
                let grid = Grid::new(width, count);
                assert_eq!(grid.hit(-0.1), None);
                assert_eq!(grid.hit(width + 0.1), None);
                assert_eq!(grid.hit(width - 0.1), Some(count - 1));
                for i in 0..count {
                    let (left, size) = grid.cell(i);
                    assert_eq!(grid.hit(left + size / 2.), Some(i));
                }
            }
        }
    }
}
