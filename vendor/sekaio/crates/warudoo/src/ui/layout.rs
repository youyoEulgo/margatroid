use super::*;

const GAP: f32 = 5.;
const MIN_GRAPH: f32 = 374.;
const MIN_ROW: f32 = 132.;
const MIN_GRAPH_HEIGHT: f32 = 222.;
pub(super) const ERROR_HEIGHT: f32 = 46.;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Pane {
    Hierarchy,
    Inspector,
    Data,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Handle {
    Left,
    Right,
    Stack,
    Project,
    Data,
    Move(Pane),
}
impl Handle {
    fn cursor(self) -> CursorStyle {
        match self {
            Self::Left | Self::Right | Self::Project => CursorStyle::ResizeLeftRight,
            Self::Stack | Self::Data => CursorStyle::ResizeUpDown,
            Self::Move(_) => CursorStyle::ClosedHand,
        }
    }
}
#[derive(Clone, Copy, Default, Debug)]
pub(super) struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}
impl Rect {
    fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }
    pub fn frame(self) -> Div {
        div()
            .absolute()
            .left(px(self.x))
            .top(px(self.y))
            .w(px(self.w))
            .h(px(self.h))
            .overflow_hidden()
    }
    fn contains(self, p: Point<Pixels>) -> bool {
        let (x, y) = (f32::from(p.x), f32::from(p.y));
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}
#[derive(Clone, Copy, Debug)]
pub(super) struct Layout {
    hierarchy_right: bool,
    inspector_right: bool,
    inspector_first: bool,
    data_top: bool,
    widths: [f32; 2],
    data_height: Option<f32>,
    stack_fraction: f32,
    project_width: f32,
    pub reverse_tabs: bool,
}
impl Default for Layout {
    fn default() -> Self {
        Self {
            hierarchy_right: false,
            inspector_right: true,
            inspector_first: false,
            data_top: false,
            widths: [LEFT, RIGHT],
            data_height: None,
            stack_fraction: 0.46,
            project_width: LEFT,
            reverse_tabs: false,
        }
    }
}
#[derive(Default, Clone)]
pub(super) struct Frames {
    pub hierarchy: Rect,
    pub inspector: Rect,
    pub graph: Rect,
    pub data: Rect,
    pub dividers: Vec<(Handle, Rect)>,
}
impl Layout {
    pub fn project_width(self, w: f32) -> f32 {
        self.project_width.clamp(145., (w - 315.).max(145.))
    }
    fn stacked(self) -> bool {
        self.hierarchy_right == self.inspector_right
    }
    pub(super) fn place(&mut self, pane: Pane, right: bool, below: bool) {
        match pane {
            Pane::Hierarchy => {
                self.hierarchy_right = right;
                self.inspector_first = below;
            }
            Pane::Inspector => {
                self.inspector_right = right;
                self.inspector_first = !below;
            }
            Pane::Data => self.data_top = !below,
        }
    }
    // Resolve requested widths against the current window without losing them on resize.
    fn widths(self, width: f32, expanded: bool) -> [f32; 2] {
        let mut minimum = [0., 0.];
        if !expanded {
            minimum[self.hierarchy_right as usize] = 176.;
        }
        minimum[self.inspector_right as usize] = 246.;
        let mut result = minimum;
        let mut available = width - MIN_GRAPH;
        let mut extra = [0., 0.];
        for i in 0..2 {
            if minimum[i] > 0. {
                available -= minimum[i] + GAP;
                extra[i] = (self.widths[i] - minimum[i]).max(0.);
            }
        }
        let ratio = (available / (extra[0] + extra[1]).max(1.)).clamp(0., 1.);
        for i in 0..2 {
            result[i] += extra[i] * ratio;
        }
        let index = self.inspector_right as usize;
        result[index] = result[index].min((width - 525. - GAP).max(246.));
        result
    }
    pub fn frames(
        self,
        width: f32,
        height: f32,
        error: bool,
        expanded: bool,
        collapsed: bool,
    ) -> Frames {
        let mut frames = Frames::default();
        let y = TOP + if error { ERROR_HEIGHT } else { 0. };
        let height = height - y - STATUS;
        let widths = self.widths(width, expanded);
        let iw = widths[self.inspector_right as usize];
        let ix = if self.inspector_right { width - iw } else { 0. };
        let dx = if self.inspector_right { 0. } else { iw + GAP };
        let dw = width - iw - GAP;
        frames.inspector = Rect::new(ix, y, iw, height);
        frames.dividers.push((
            if self.inspector_right {
                Handle::Right
            } else {
                Handle::Left
            },
            Rect::new(
                if self.inspector_right { ix - GAP } else { iw },
                y,
                GAP,
                height,
            ),
        ));
        if expanded {
            frames.data = Rect::new(dx, y, dw, height);
            return frames;
        }
        let dh = if collapsed {
            STRIP
        } else {
            self.data_height
                .unwrap_or((height * 0.36).min(380.))
                .clamp(150., (height - MIN_GRAPH_HEIGHT - GAP).max(150.))
        };
        let dy = if self.data_top { y } else { y + height - dh };
        frames.data = Rect::new(dx, dy, dw, dh);
        if !collapsed {
            frames.dividers.push((
                Handle::Data,
                Rect::new(dx, if self.data_top { dy + dh } else { dy - GAP }, dw, GAP),
            ));
        }
        let space = dh + if collapsed { 0. } else { GAP };
        let gy = if self.data_top { y + space } else { y };
        let gh = height - space;
        frames.graph = Rect::new(dx, gy, dw, gh);
        if self.stacked() {
            let first =
                ((height - GAP) * self.stack_fraction).clamp(MIN_ROW, height - GAP - MIN_ROW);
            let top = Rect::new(ix, y, iw, first);
            let bottom = Rect::new(ix, y + first + GAP, iw, height - first - GAP);
            (frames.hierarchy, frames.inspector) = if self.inspector_first {
                (bottom, top)
            } else {
                (top, bottom)
            };
            frames
                .dividers
                .push((Handle::Stack, Rect::new(ix, y + first, iw, GAP)));
        } else {
            let hw = widths[self.hierarchy_right as usize];
            let hx = if self.hierarchy_right { width - hw } else { 0. };
            frames.hierarchy = Rect::new(hx, gy, hw, gh);
            frames.dividers.push((
                if self.hierarchy_right {
                    Handle::Right
                } else {
                    Handle::Left
                },
                Rect::new(
                    if self.hierarchy_right { hx - GAP } else { hw },
                    gy,
                    GAP,
                    gh,
                ),
            ));
            frames.graph.w -= hw + GAP;
            if !self.hierarchy_right {
                frames.graph.x += hw + GAP;
            }
        }
        frames
    }
}
#[derive(Clone, Copy)]
pub(super) struct Gesture {
    handle: Handle,
    start: Point<Pixels>,
    pointer: Point<Pixels>,
    initial: Layout,
    dimensions: [f32; 2],
    error: bool,
    expanded: bool,
    collapsed: bool,
}
impl Gesture {
    fn frames(self) -> Frames {
        self.initial.frames(
            self.dimensions[0],
            self.dimensions[1],
            self.error,
            self.expanded,
            self.collapsed,
        )
    }
    fn targets(self) -> Vec<(Rect, bool, bool, &'static str)> {
        let [w, h] = self.dimensions;
        let y = TOP + if self.error { ERROR_HEIGHT } else { 0. };
        let h = h - y - STATUS;
        let mut zones = Vec::new();
        if self.handle == Handle::Move(Pane::Data) {
            for below in [false, true] {
                zones.push((
                    Rect::new(
                        10.,
                        if below { y + h * 0.7 } else { y + 6. },
                        w - 20.,
                        h * 0.3 - 6.,
                    ),
                    false,
                    below,
                    if below { "Dock bottom" } else { "Dock top" },
                ));
            }
        } else {
            let other_right = if self.handle == Handle::Move(Pane::Hierarchy) {
                self.initial.inspector_right
            } else {
                self.initial.hierarchy_right
            };
            for right in [false, true] {
                let width = w * 0.27;
                let x = if right { w - width - 8. } else { 8. };
                if right == other_right {
                    zones.push((
                        Rect::new(x, y + 6., width, h * 0.5 - 10.),
                        right,
                        false,
                        "Stack above",
                    ));
                    zones.push((
                        Rect::new(x, y + h * 0.5 + 4., width, h * 0.5 - 10.),
                        right,
                        true,
                        "Stack below",
                    ));
                } else {
                    zones.push((
                        Rect::new(x, y + 6., width, h - 12.),
                        right,
                        false,
                        if right { "Dock right" } else { "Dock left" },
                    ));
                }
            }
        }
        zones
    }
    fn apply(self, p: Point<Pixels>, finish: bool) -> Layout {
        let mut layout = self.initial;
        let delta = p - self.start;
        let (dx, dy) = (f32::from(delta.x), f32::from(delta.y));
        let frames = self.frames();
        match self.handle {
            Handle::Move(pane) => {
                if finish
                    && dx.abs() + dy.abs() > 5.
                    && let Some((_, right, below, _)) =
                        self.targets().into_iter().find(|t| t.0.contains(p))
                {
                    layout.place(pane, right, below);
                }
            }
            Handle::Data => {
                layout.data_height = Some(
                    (frames.data.h + if layout.data_top { dy } else { -dy })
                        .clamp(150., frames.graph.h + frames.data.h - MIN_GRAPH_HEIGHT),
                )
            }
            Handle::Project => {
                layout.project_width = (layout.project_width(frames.data.w) + dx)
                    .clamp(145., (frames.data.w - 315.).max(145.));
            }
            Handle::Stack => {
                let height = frames.inspector.h + frames.hierarchy.h;
                let first = if layout.inspector_first {
                    frames.inspector.h
                } else {
                    frames.hierarchy.h
                };
                layout.stack_fraction = (first + dy).clamp(MIN_ROW, height - MIN_ROW) / height;
            }
            Handle::Left | Handle::Right => {
                let right = self.handle == Handle::Right;
                let index = right as usize;
                let widths = layout.widths(self.dimensions[0], self.expanded);
                let free = if self.expanded {
                    frames.data.w
                } else {
                    frames.graph.w
                };
                let min = if right == layout.inspector_right {
                    246.
                } else {
                    176.
                };
                if !self.expanded && !layout.stacked() {
                    layout.widths = widths;
                }
                layout.widths[index] = (widths[index] + if right { -dx } else { dx })
                    .clamp(min, (widths[index] + free - MIN_GRAPH).max(min));
            }
        }
        layout
    }
}
impl Workbench {
    pub(super) fn grip(
        &self,
        handle: Handle,
        cx: &Context<Self>,
    ) -> impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static {
        cx.listener(move |v, e: &MouseDownEvent, win, cx| {
            let size = win.viewport_size();
            v.drag = None;
            v.gesture = Some(Gesture {
                handle,
                start: e.position,
                pointer: e.position,
                initial: v.layout,
                dimensions: [size.width.into(), size.height.into()],
                error: v.error.is_some(),
                expanded: v.expanded,
                collapsed: v.collapsed,
            });
            cx.notify();
        })
    }
    pub(super) fn divider(&self, (handle, bounds): (Handle, Rect), cx: &Context<Self>) -> Div {
        bounds
            .frame()
            .bg(rgb(BORDER))
            .cursor(handle.cursor())
            .hover(|s| s.bg(rgb(BLUE)))
            .on_mouse_down(MouseButton::Left, self.grip(handle, cx))
    }
    pub(super) fn capture(&self, g: Gesture, cx: &Context<Self>) -> Div {
        let mut shield = div()
            .absolute()
            .inset_0()
            .occlude()
            .cursor(g.handle.cursor())
            .on_mouse_move(cx.listener(|v, e: &MouseMoveEvent, _, cx| {
                if let Some(mut drag) = v.gesture {
                    if e.dragging() {
                        drag.pointer = e.position;
                        v.layout = drag.apply(e.position, false);
                        v.gesture = Some(drag);
                    } else {
                        v.gesture = None;
                    }
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|v, e: &MouseUpEvent, _, cx| {
                    if let Some(drag) = v.gesture.take() {
                        v.layout = drag.apply(e.position, true);
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|v, _, _, cx| {
                    v.gesture = None;
                    cx.notify();
                }),
            );
        if let Handle::Move(_) = g.handle {
            let d = g.pointer - g.start;
            if f32::from(d.x).abs() + f32::from(d.y).abs() > 5. {
                for (bounds, _, _, label) in g.targets() {
                    let hot = bounds.contains(g.pointer);
                    shield = shield.child(
                        bounds
                            .frame()
                            .flex()
                            .items_center()
                            .justify_center()
                            .border_1()
                            .border_color(rgb(if hot { BLUE } else { MUTED }))
                            .bg(rgba(if hot { 0x355d85d0 } else { 0x222325bd }))
                            .child(div().bg(rgb(PANEL)).px_3().py_1().child(label)),
                    );
                }
            }
        }
        shield
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;
    #[test]
    fn docking_partitions_the_available_window() {
        for bits in 0..128 {
            let set = |bit: u32| bits & (1_i32 << bit) != 0;
            let layout = Layout {
                hierarchy_right: set(0),
                inspector_right: set(1),
                inspector_first: set(2),
                data_top: set(3),
                widths: [1800., 1200.],
                data_height: Some(900.),
                ..Layout::default()
            };
            for (w, h) in [(920., 560.), (1260., 760.), (1920., 1080.)] {
                let f = layout.frames(w, h, set(4), set(5), set(6));
                let mut panes = vec![f.data, f.inspector];
                if !set(5) {
                    assert!(f.graph.w >= MIN_GRAPH - 0.01 && f.graph.h >= MIN_GRAPH_HEIGHT);
                    panes.extend([f.graph, f.hierarchy]);
                }
                panes.extend(f.dividers.into_iter().map(|(_, r)| r));
                for (i, a) in panes.iter().enumerate() {
                    assert!(
                        a.w > 0.
                            && a.h > 0.
                            && a.x >= 0.
                            && a.y >= TOP
                            && a.x + a.w <= w + 0.01
                            && a.y + a.h <= h - STATUS + 0.01
                    );
                    for b in &panes[i + 1..] {
                        assert!(
                            a.x + a.w <= b.x + 0.01
                                || b.x + b.w <= a.x + 0.01
                                || a.y + a.h <= b.y + 0.01
                                || b.y + b.h <= a.y + 0.01
                        );
                    }
                }
                let area = panes.iter().map(|r| r.w * r.h).sum::<f32>();
                assert!(
                    (area - w * (h - TOP - STATUS - if set(4) { ERROR_HEIGHT } else { 0. })).abs()
                        < 1.
                );
            }
        }
    }
    #[cfg(feature = "preview")]
    #[gpui::test]
    fn drag_panels(cx: &mut TestAppContext) {
        let (view, cx) = cx
            .add_window_view(|_, cx| Workbench::new(PathBuf::from(env!("CARGO_MANIFEST_DIR")), cx));
        cx.run_until_parked();
        let pos = |x, y| point(px(x), px(y));
        let drag = |cx: &mut VisualTestContext, from, to| {
            cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
            cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::default());
            cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
        };
        let state = |cx: &VisualTestContext| cx.read(|cx| view.read(cx).layout);
        let size = cx.update(|win, _| win.viewport_size());
        let w = f32::from(size.width);
        drag(cx, pos(LEFT + 2., 120.), pos(LEFT + 32., 120.));
        assert_eq!(state(cx).widths[0], LEFT + 30.);
        drag(cx, pos(68., TOP + 12.), pos(w - 60., 120.));
        assert!(state(cx).stacked());
        let f = state(cx).frames(w, size.height.into(), false, false, false);
        drag(cx, pos(f.data.w - 100., f.data.y + 12.), pos(400., 100.));
        assert!(state(cx).data_top);
        let stack_y = f.hierarchy.y + f.hierarchy.h + 2.;
        drag(cx, pos(w - 54., stack_y), pos(w - 54., stack_y + 12.));
        assert!(state(cx).stack_fraction > 0.46);
        let header = TOP + 14.;
        drag(cx, pos(50., header), pos(185., header));
        assert!(state(cx).reverse_tabs);
        cx.simulate_click(pos(f.data.w - 15., header), Modifiers::default());
        assert!(cx.read(|cx| view.read(cx).collapsed));
        #[cfg(debug_assertions)]
        {
            let reset = cx.debug_bounds("reset-layout").unwrap().center();
            cx.simulate_click(reset, Modifiers::default());
            assert!(!state(cx).stacked() && !state(cx).reverse_tabs && !state(cx).data_top);
            assert!(!cx.read(|cx| view.read(cx).collapsed));
        }
    }
}
