use super::*;
use sekaio_debug_protocol::{Execution, Sample, Slot, Trace, Value};
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub(super) struct State {
    expanded: [HashSet<String>; 2],
    by_time: bool,
}

// Keep just the inspected occurrence, not an index into the moving history window.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct Item {
    frame: u64,
    index: usize,
    detail: Detail,
}

#[derive(Clone, PartialEq, Eq)]
enum Detail {
    Delivered(Value),
    Pending(String),
    Executed(Execution),
    Expected(Slot),
}

impl Detail {
    fn name(&self) -> &str {
        match self {
            Self::Delivered(v) => &v.name,
            Self::Pending(name) => name,
            Self::Executed(call) => &call.system.name,
            Self::Expected(slot) => &slot.name,
        }
    }
}

fn duration(ns: u64) -> String {
    match ns {
        0..1000 => format!("{ns} ns"),
        1000..1_000_000 => format!("{:.1} µs", ns as f64 / 1e3),
        _ => format!("{:.2} ms", ns as f64 / 1e6),
    }
}

fn metric(title: &'static str, value: String, color: u32, fraction: f32, narrow: bool) -> Div {
    col()
        .w(relative(fraction))
        .min_w_0()
        .px(px(if narrow { 4. } else { 8. }))
        .border_l_1()
        .border_color(rgb(BASE))
        .overflow_hidden()
        .child(
            label(title)
                .text_size(px(if narrow { 10. } else { 11. }))
                .truncate(),
        )
        .child(
            div()
                .text_size(px(if narrow { 11. } else { 13. }))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(color))
                .truncate()
                .child(value),
        )
}

fn stats(s: &Sample, previous: Option<&Sample>, budget: Option<u64>, width: f32) -> Div {
    let narrow = width < 560.;
    let delta = previous.map_or_else(
        || "—".to_owned(),
        |p| format!("{:+}", i128::from(s.entities) - i128::from(p.entities)),
    );
    let tick = match budget {
        Some(b) => format!("{:.2} / {:.2}", s.elapsed_ns as f64 / 1e6, b as f64 / 1e6),
        None => format!("{:.2} / —", s.elapsed_ns as f64 / 1e6),
    };
    row()
        .flex_none()
        .h(px(42.))
        .w_full()
        .bg(rgb(PANEL))
        .line_height(px(16.))
        .child(metric("Frame", format!("#{}", s.frame), TEXT, 0.15, narrow))
        .child(metric(
            if narrow {
                "Evt / types"
            } else {
                "Events / types"
            },
            format!("{} / {}", s.events, s.event_types),
            ACCENT,
            0.19,
            narrow,
        ))
        .child(metric(
            if narrow {
                "Active / reg"
            } else {
                "Active / registered"
            },
            format!("{} / {}", s.systems, s.registered),
            BLUE,
            0.21,
            narrow,
        ))
        .child(metric(
            if narrow {
                "Tick / limit ms"
            } else {
                "Tick / budget · ms"
            },
            tick,
            if budget.is_some_and(|b| s.elapsed_ns > b) {
                BAD
            } else {
                MINT
            },
            0.25,
            narrow,
        ))
        .child(metric(
            "Entities · Δ",
            format!("{}  {delta}", s.entities),
            TEXT,
            0.20,
            narrow,
        ))
}

// Preserve first delivery order, including repeated types interleaved with others.
#[derive(Clone, Copy)]
enum Entry {
    Group(usize, usize),
    Delivery(usize),
    Queue(usize),
    Call(usize),
    Prediction(usize),
}

fn deliveries(events: &[Value], expanded: &HashSet<String>) -> Vec<Entry> {
    let mut keys = HashMap::new();
    let mut groups = Vec::new();
    for (i, event) in events.iter().enumerate() {
        let group = *keys.entry(event.name.as_str()).or_insert_with(|| {
            groups.push((i, 0, Vec::new()));
            groups.len() - 1
        });
        let (_, count, children) = &mut groups[group];
        *count += 1;
        if expanded.contains(&event.name) {
            children.push(Entry::Delivery(i));
        }
    }
    let mut entries = Vec::new();
    for (first, count, children) in groups {
        entries.push(Entry::Group(first, count));
        entries.extend(children);
    }
    entries
}

fn calls(trace: &Trace, by_time: bool) -> Vec<Entry> {
    let mut indices: Vec<_> = (0..trace.executed.len()).collect();
    if by_time {
        indices.sort_by_key(|&i| std::cmp::Reverse(trace.executed[i].elapsed_ns));
    }
    indices.into_iter().map(Entry::Call).collect()
}

#[derive(Clone, Copy)]
struct PaneSpec {
    id: &'static str,
    right: bool,
    systems: bool,
    forecast: bool,
    wide: bool,
}

impl Workbench {
    fn recorded(&self, frame: u64) -> Option<&Sample> {
        self.history.iter().rev().find(|s| s.frame == frame)
    }

    #[cfg(feature = "preview")]
    pub(super) fn preview_execution(&mut self) {
        if let Some(sample) = self.history.back()
            && let Some(trace) = &sample.trace
            && let Some((index, call)) = trace
                .executed
                .iter()
                .enumerate()
                .max_by_key(|(_, e)| e.elapsed_ns)
        {
            self.selection = Selection::Trace(Item {
                frame: sample.frame,
                index,
                detail: Detail::Executed(call.clone()),
            });
        }
    }

    pub(super) fn frame_analysis(&self, width: f32, cx: &Context<Self>) -> Div {
        let view = col()
            .size_full()
            .min_h_0()
            .overflow_hidden()
            .gap(px(1.))
            .bg(rgb(BORDER))
            .text_size(px(12.))
            .text_color(rgb(TEXT));
        let current = match self.cursor {
            Some(n) => self.recorded(n),
            None => self.history.back(),
        };
        let Some(s) = current else {
            return view
                .items_center()
                .justify_center()
                .bg(rgb(PANEL))
                .child(label(match self.cursor {
                    Some(n) => format!("Frame #{n} is no longer available"),
                    None => "Waiting for frame samples…".to_owned(),
                }));
        };
        let prev = s.frame.checked_sub(1).and_then(|n| self.recorded(n));
        let next = s.frame.checked_add(1);
        let live = self.cursor.is_none();
        let right_sample = if live {
            Some(s)
        } else {
            next.and_then(|n| self.recorded(n))
        };
        let pair = |systems, left, right| {
            let spec = PaneSpec {
                id: left,
                right: false,
                systems,
                forecast: false,
                wide: width >= 600.,
            };
            row()
                .w_full()
                .flex_1()
                .min_h_0()
                .gap(px(1.))
                .child(self.trace_pane(spec, Some(s), Some(s.frame), cx))
                .child(self.trace_pane(
                    PaneSpec {
                        id: right,
                        right: true,
                        forecast: live,
                        ..spec
                    },
                    right_sample,
                    next,
                    cx,
                ))
        };
        view.child(stats(s, prev, self.budget_ns, width))
            .child(pair(false, "trace-events", "trace-next-events"))
            .child(pair(true, "trace-systems", "trace-next-systems"))
    }

    fn trace_pane(
        &self,
        spec: PaneSpec,
        sample: Option<&Sample>,
        target: Option<u64>,
        cx: &Context<Self>,
    ) -> Div {
        let PaneSpec {
            id,
            right,
            systems,
            forecast,
            wide,
        } = spec;
        let color = if systems { BLUE } else { ACCENT };
        let (title, count) = match (systems, forecast) {
            (false, false) => ("Events", sample.map(|s| s.events)),
            (true, false) => ("Systems", sample.map(|s| s.systems)),
            (false, true) => (
                if wide { "Pending events" } else { "Pending" },
                sample.map(|s| s.pending),
            ),
            (true, true) => (
                if wide { "Expected systems" } else { "Expected" },
                sample.map(|s| s.expected),
            ),
        };
        let mut header = row()
            .w_full()
            .flex_none()
            .h(px(24.))
            .px(px(6.))
            .gap(px(5.))
            .bg(rgb(HEADER))
            .child(dot(color))
            .child(label(title).text_color(rgb(TEXT)))
            .children(count.map(|n| label(n.to_string()).text_color(rgb(color))))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(11.))
                    .text_color(rgb(MUTED))
                    .children(target.filter(|_| right || wide).map(|n| format!("#{n}"))),
            );
        if systems && !forecast && sample.is_some() {
            let sort = self.analysis.by_time;
            header = header.child(
                button(
                    ("trace-sort", usize::from(right)),
                    if sort {
                        "Time ↓"
                    } else if wide {
                        "Schedule"
                    } else {
                        "Order"
                    },
                    sort,
                )
                .h(px(18.))
                .px(px(5.))
                .text_size(px(10.))
                .on_click(cx.listener(|v, _, _, cx| {
                    v.analysis.by_time = !v.analysis.by_time;
                    cx.notify();
                })),
            );
        }
        let pane = col()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .bg(rgb(PANEL))
            .child(header);
        let message = |text: &str| label(text.to_owned()).px_2().py_1();
        let Some(s) = sample else {
            return pane.child(message("Next frame not recorded"));
        };
        let Some(trace) = &s.trace else {
            return pane.child(message("Trace not captured"));
        };
        let entries = match (systems, forecast) {
            (false, false) => deliveries(
                &trace.delivered,
                &self.analysis.expanded[usize::from(right)],
            ),
            (true, false) => calls(trace, self.analysis.by_time),
            (false, true) => (0..trace.pending.len()).map(Entry::Queue).collect(),
            (true, true) => (0..trace.next_tick.len()).map(Entry::Prediction).collect(),
        };
        if entries.is_empty() {
            return pane.child(message(if count != Some(0) {
                "Details unavailable"
            } else {
                match (systems, forecast) {
                    (false, false) => "No events delivered",
                    (true, false) => "No systems ran",
                    (false, true) => "Queue empty",
                    (true, true) => "No systems expected",
                }
            }));
        }
        let frame = s.frame;
        let list = uniform_list(
            id,
            entries.len(),
            cx.processor(move |v, range: std::ops::Range<usize>, _, cx| {
                let Some(sample) = v.recorded(frame) else {
                    return Vec::new();
                };
                range
                    .filter_map(|n| v.trace_row(spec, sample, *entries.get(n)?, n, cx))
                    .collect()
            }),
        );
        pane.child(list.flex_1().min_h_0().w_full())
    }

    fn trace_row(
        &self,
        spec: PaneSpec,
        sample: &Sample,
        entry: Entry,
        n: usize,
        cx: &Context<Self>,
    ) -> Option<Stateful<Div>> {
        let trace = sample.trace.as_ref()?;
        let base = row()
            .id((spec.id, n))
            .w_full()
            .h(px(21.))
            .px(px(6.))
            .gap(px(5.))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(HOVER)));
        let title = |s: String| div().flex_1().min_w_0().truncate().child(s);
        let (index, detail) = match entry {
            Entry::Group(first, count) => {
                let name = trace.delivered.get(first)?.name.clone();
                let side = usize::from(spec.right);
                let open = self.analysis.expanded[side].contains(&name);
                return Some(
                    base.child(icon(if open { Icon::Down } else { Icon::Right }, MUTED))
                        .child(title(short_name(&name)))
                        .child(label(format!("×{count}")).text_color(rgb(ACCENT)))
                        .on_click(cx.listener(move |v, _, _, cx| {
                            let expanded = &mut v.analysis.expanded[side];
                            if !expanded.remove(&name) {
                                expanded.insert(name.clone());
                            }
                            cx.notify();
                        })),
                );
            }
            Entry::Delivery(i) => (i, Detail::Delivered(trace.delivered.get(i)?.clone())),
            Entry::Queue(i) => (i, Detail::Pending(trace.pending.get(i)?.clone())),
            Entry::Call(i) => (i, Detail::Executed(trace.executed.get(i)?.clone())),
            Entry::Prediction(i) => (i, Detail::Expected(trace.next_tick.get(i)?.clone())),
        };
        let item = Item {
            frame: sample.frame,
            index,
            detail,
        };
        let selected = matches!(&self.selection, Selection::Trace(i) if i == &item);
        let mut line = base
            .when(selected, |s| s.bg(rgb(SELECT)))
            .when(matches!(entry, Entry::Delivery(_)), |s| s.pl(px(21.)))
            .child(label((index + 1).to_string()).min_w(px(14.)));
        match &item.detail {
            Detail::Delivered(event) => {
                let preview = event.fields.first().map_or_else(
                    || "No fields exposed".to_owned(),
                    |(k, v)| format!("{k}: {v}"),
                );
                line = line.child(title(preview));
            }
            Detail::Pending(name) => line = line.child(title(short_name(name))),
            Detail::Executed(Execution { system: slot, .. }) | Detail::Expected(slot) => {
                line = line
                    .when(spec.wide, |s| {
                        s.child(
                            label(short_name(&slot.schedule))
                                .w(relative(0.22))
                                .truncate(),
                        )
                    })
                    .child(title(short_name(&slot.name)));
                if let Detail::Executed(call) = &item.detail {
                    let ratio = (call.elapsed_ns as f32 / sample.slowest_ns.max(1) as f32).min(1.);
                    line = line
                        .child(
                            div()
                                .w(px(if spec.wide { 46. } else { 24. }))
                                .flex_none()
                                .h(px(4.))
                                .rounded_sm()
                                .bg(rgb(BASE))
                                .child(
                                    div().h_full().w(relative(ratio)).rounded_sm().bg(rgb(BLUE)),
                                ),
                        )
                        .child(
                            label(duration(call.elapsed_ns))
                                .text_color(rgb(TEXT))
                                .text_right()
                                .min_w(px(46.)),
                        );
                }
            }
        }
        Some(line.on_click(cx.listener(move |v, _, _, cx| {
            v.selection = Selection::Trace(item.clone());
            cx.notify();
        })))
    }

    pub(super) fn trace_inspector(&self, item: &Item, _cx: &Context<Self>) -> Div {
        let (kind, color) = match &item.detail {
            Detail::Delivered(_) => ("Delivered event", ACCENT),
            Detail::Pending(_) => ("Pending event", ACCENT),
            Detail::Executed(_) => ("Executed system", BLUE),
            Detail::Expected(_) => ("Predicted system", BLUE),
        };
        let body = col()
            .flex_none()
            .gap_1()
            .child(
                label(format!("{kind} · Snapshot #{}", item.frame))
                    .px_3()
                    .text_color(rgb(color)),
            )
            .child(
                div()
                    .px_3()
                    .text_size(px(15.))
                    .child(item.detail.name().to_owned()),
            );
        let order = (item.index + 1).to_string();
        let slot_details = |slot: &Slot| {
            col()
                .flex_none()
                .gap_1()
                .child(property("Schedule", slot.schedule.clone()))
                .child(property("Slot index", slot.index.to_string()))
        };
        match &item.detail {
            Detail::Delivered(event) => body
                .child(property("Delivery #", order))
                .child(
                    label(if event.fields.is_empty() {
                        "No fields exposed"
                    } else {
                        "Exposed fields"
                    })
                    .px_3(),
                )
                .children(
                    event
                        .fields
                        .iter()
                        .map(|(key, value)| property(key, value.clone())),
                ),
            Detail::Pending(_) => body
                .child(property("Queue #", order))
                .child(label("Awaiting delivery · No payload exposed").px_3()),
            Detail::Executed(call) => body
                .child(property("Run #", order))
                .child(property("Elapsed", format!("{} ns", call.elapsed_ns)))
                .child(slot_details(&call.system)),
            Detail::Expected(slot) => body
                .child(property("Plan #", order))
                .child(slot_details(slot))
                .child(label("Next tick prediction · Not measured").px_3()),
        }
    }
}
