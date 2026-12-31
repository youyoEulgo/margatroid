use super::*;
impl Workbench {
    pub(super) fn graph(
        &self,
        w: Arc<Workspace>,
        frame: layout::Rect,
        cx: &Context<Self>,
    ) -> AnyElement {
        let aw = frame.w;
        let ah = frame.h - STRIP;
        let flow = self.flow.clone();
        let layout = flow.as_ref().map_or(&w.layout, |f| &f.layout);
        let grid = self.grid;
        let z = ((aw - 48.) / layout.width)
            .min((ah - 32.) / layout.height)
            .clamp(0.3, 1.2)
            * self.zoom;
        let origin = (
            (aw - layout.width * z) / 2. + self.offset.0,
            (ah - layout.height * z) / 2. + self.offset.1,
        );
        let positions: Vec<_> = layout
            .xy
            .iter()
            .map(|&(x, y)| (origin.0 + x * z, origin.1 + y * z))
            .collect();
        let selected = if let Some(f) = &flow {
            match self.selection {
                Selection::Definition(id) => f.nodes.iter().position(|n| n.id == Some(id)),
                _ => None,
            }
        } else {
            self.member
        };
        let mut surface = div()
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(rgb(BASE))
            .id("graph-canvas")
            .debug_selector(|| "graph-canvas".to_owned())
            .drag_over::<project::DragDefinition>(|s, _, _, _| s.bg(rgb(0x263849)))
            .on_drop(cx.listener(|v, item: &project::DragDefinition, _, cx| {
                if v.data.as_ref().is_some_and(|w| {
                    w.definitions
                        .get(item.0)
                        .is_some_and(|d| crate::flow::supported(&d.kind))
                }) {
                    v.open_events(Some(item.0));
                }
                cx.notify();
            }))
            .on_scroll(cx.listener(|v, e: &ScrollEvent, _, cx| {
                let d = e.delta.pixel_delta(px(18.));
                if e.modifiers.control || e.modifiers.platform {
                    v.scale((f32::from(d.y) * 0.006).exp());
                } else {
                    v.offset.0 += f32::from(d.x);
                    v.offset.1 += f32::from(d.y);
                }
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|v, e: &MouseDownEvent, _, _| v.drag = Some(e.position)),
            )
            .on_mouse_move(cx.listener(|v, e: &MouseMoveEvent, _, cx| {
                if !e.dragging() || v.drag.is_none() {
                    v.drag = None;
                    return;
                }
                if let Some(last) = v.drag.replace(e.position) {
                    v.offset.0 += f32::from(e.position.x - last.x);
                    v.offset.1 += f32::from(e.position.y - last.y);
                    cx.notify();
                }
            }));
        let nodes = positions.clone();
        let data = w.clone();
        let routes = flow.clone();
        surface = surface.child(
            canvas(
                |_, _, _| (),
                move |bounds, _, win, _| {
                    let at = |x, y| bounds.origin + point(px(x), px(y));
                    if grid {
                        let spacing = 24. * z.clamp(0.6, 1.8);
                        for (axis, limit, start) in [(true, aw, origin.0), (false, ah, origin.1)] {
                            let mut pos = start.rem_euclid(4. * spacing) - 4. * spacing;
                            let mut line = 0;
                            while pos < limit {
                                if pos >= 0. {
                                    let (x, y, w, h) = if axis {
                                        (pos, 0., 1., ah)
                                    } else {
                                        (0., pos, aw, 1.)
                                    };
                                    win.paint_quad(fill(
                                        Bounds::new(at(x, y), gpui::size(px(w), px(h))),
                                        rgb(if line % 4 == 0 { 0x343537 } else { 0x292a2c }),
                                    ));
                                }
                                line += 1;
                                pos += spacing;
                            }
                        }
                    }
                    let (edges, lanes) = routes
                        .as_ref()
                        .map_or((&data.edges, &data.layout.lanes), |f| {
                            (&f.edges, &f.layout.lanes)
                        });
                    for highlighted in [false, true] {
                        for (e, lane) in edges.iter().zip(lanes) {
                            let focus = selected == Some(e.from) || selected == Some(e.to);
                            if (focus || e.invalid) != highlighted {
                                continue;
                            }
                            let color = if e.invalid {
                                BAD
                            } else if focus && routes.is_none() {
                                ACCENT
                            } else if routes.is_some() {
                                match e.detail.as_str() {
                                    "on" => BLUE,
                                    "spawns" => MINT,
                                    _ => ACCENT,
                                }
                            } else {
                                0x828487
                            };
                            let (ax, ay) = nodes[e.from];
                            let (bx, by) = nodes[e.to];
                            let (x, y) = (ax + W * z, ay + H * z / 2.);
                            let (u, v) = (bx, by + H * z / 2.);
                            let mut path =
                                PathBuilder::stroke(px(if highlighted { 2.2 } else { 1.3 }));
                            path.move_to(at(x, y));
                            if ax == bx {
                                let side = x + 35. * z;
                                path.cubic_bezier_to(at(x, v), at(side, y), at(side, v));
                                path.move_to(at(x + 6., v - 4.));
                                path.line_to(at(x, v));
                                path.line_to(at(x + 6., v + 4.));
                            } else {
                                if let Some(lane) = lane {
                                    let lane = origin.1 + lane * z;
                                    path.cubic_bezier_to(
                                        at(x + 66. * z, lane),
                                        at(x + 38. * z, y),
                                        at(x + 28. * z, lane),
                                    );
                                    path.line_to(at(u - 66. * z, lane));
                                    path.cubic_bezier_to(
                                        at(u, v),
                                        at(u - 28. * z, lane),
                                        at(u - 38. * z, v),
                                    );
                                } else {
                                    let mid = (u + x) / 2.;
                                    path.cubic_bezier_to(at(u, v), at(mid, y), at(mid, v));
                                }
                                path.move_to(at(u - 7., v - 4.));
                                path.line_to(at(u, v));
                                path.line_to(at(u - 7., v + 4.));
                            }
                            if let Ok(p) = path.build() {
                                win.paint_path(p, rgb(color));
                            }
                        }
                    }
                },
            )
            .absolute()
            .size_full(),
        );
        for (i, &(x, y)) in positions.iter().enumerate() {
            if x > aw || y > ah || x + W * z < 0. || y + H * z < 0. {
                continue;
            }
            let (name, kind, color, header, subtitle, definition) = if let Some(f) = &flow {
                let n = &f.nodes[i];
                let header = match n.kind.as_str() {
                    "System" => 0x345671,
                    "Event" => 0x745337,
                    _ => 0x35594a,
                };
                (
                    n.name.clone(),
                    n.kind.clone(),
                    project::kind_color(&n.kind),
                    if n.id.is_none() { 0x484b50 } else { header },
                    n.target.clone(),
                    n.id,
                )
            } else {
                let m = &w.members[i];
                let (kind, color) = role(m.role);
                let header = match m.role {
                    Some(Role::Compose) => 0x544663,
                    Some(Role::Plugin) => 0x345671,
                    Some(Role::App) => 0x35594a,
                    Some(Role::Core) => 0x745337,
                    _ => 0x484b50,
                };
                (
                    m.name.clone(),
                    kind.to_owned(),
                    color,
                    header,
                    format!("v{}", m.version),
                    None,
                )
            };
            let events = flow.is_some();
            let active = selected == Some(i);
            surface = surface.child(
                col()
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .w(px(W * z))
                    .h(px(H * z))
                    .id(("node", i))
                    .debug_selector(|| format!("node-{i}"))
                    .when(!events || definition.is_some(), |s| s.cursor_pointer())
                    .rounded(px(5. * z))
                    .border_1()
                    .border_color(rgb(if active { ACCENT } else { 0x101112 }))
                    .bg(rgb(0x393a3c))
                    .shadow_sm()
                    .hover(|s| s.border_color(rgb(TEXT)))
                    .child(
                        row()
                            .flex_none()
                            .w_full()
                            .h(px(29. * z))
                            .rounded_t(px(4. * z))
                            .px(px(9. * z))
                            .gap(px(6. * z))
                            .bg(rgb(header))
                            .when(events, |s| s.child(project::symbol(&kind, 14. * z)))
                            .when(!events, |s| s.child(dot(color).size(px(6. * z))))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(if name.len() > 20 { 11. * z } else { 12.5 * z }))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(name),
                            ),
                    )
                    .child(
                        row()
                            .flex_1()
                            .px(px(12. * z))
                            .justify_between()
                            .text_size(px(11. * z))
                            .child(div().text_color(rgb(color)).child(kind))
                            .child(
                                div()
                                    .text_color(rgb(MUTED))
                                    .ml(px(5. * z))
                                    .truncate()
                                    .child(subtitle),
                            ),
                    )
                    .children([true, false].map(|left| {
                        div()
                            .absolute()
                            .top(px((H / 2. - 5.) * z))
                            .when(left, |s| s.left(px(-5. * z)))
                            .when(!left, |s| s.right(px(-5. * z)))
                            .size(px(9. * z))
                            .rounded_full()
                            .border_1()
                            .border_color(rgb(BORDER))
                            .bg(rgb(if active { ACCENT } else { 0xc2c3c6 }))
                    }))
                    .on_click(cx.listener(move |view, _, _, cx| {
                        if let Some(id) = definition {
                            view.selection = Selection::Definition(id);
                        } else if !events {
                            view.choose(Some(i));
                        }
                        cx.notify();
                    })),
            );
        }
        if let Some(f) = flow {
            if f.nodes.is_empty() {
                surface = surface.child(
                    col()
                        .size_full()
                        .items_center()
                        .justify_center()
                        .child("No event, system or async task declarations."),
                );
            }
            let mut legend = row()
                .absolute()
                .left(px(7.))
                .bottom(px(6.))
                .gap_2()
                .px_1()
                .py(px(2.))
                .bg(rgb(PANEL))
                .rounded(px(3.));
            for (key, color) in [("on", BLUE), ("emits", ACCENT), ("spawns", MINT)] {
                legend = legend.child(dot(color)).child(label(key));
            }
            surface = surface.child(
                legend.child(
                    button(
                        "all-flows",
                        if self.focused { "All flows" } else { "Focus" },
                        false,
                    )
                    .on_click(cx.listener(move |v, _, _, cx| {
                        if v.focused {
                            v.flow = Some(Rc::new(Flow::build(&w, None)));
                            v.focused = false;
                            v.reset();
                        } else {
                            v.open_events(None);
                        }
                        cx.notify();
                    })),
                ),
            );
        }
        surface.into_any_element()
    }
}
