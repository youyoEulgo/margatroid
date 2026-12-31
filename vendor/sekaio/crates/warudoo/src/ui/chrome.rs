use super::*;

// A small set of monochrome line icons, drawn at the current display scale.
#[derive(Clone, Copy)]
pub(super) enum Icon {
    Play,
    Pause,
    Step,
    Stop,
    Pulse,
    Grip,
    Locked,
    Unlocked,
    List,
    Event,
    Resource,
    System,
    Clock,
    Plugin,
    Task,
    Cube,
    Folder,
    Graph,
    Layers,
    Sliders,
    Code,
    Alert,
    Refresh,
    Grid,
    Fit,
    Expand,
    Restore,
    Down,
    Right,
    Up,
}

pub(super) fn icon(kind: Icon, color: u32) -> impl IntoElement {
    sized_icon(kind, color, 15.)
}
pub(super) fn sized_icon(kind: Icon, color: u32, side: f32) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, win, _| {
            use Icon::*;
            let lines: &[&[(u8, u8)]] = match kind {
                Locked => &[
                    &[(2, 6), (12, 6), (12, 13), (2, 13), (2, 6)],
                    &[(4, 6), (4, 3), (6, 1), (8, 1), (10, 3), (10, 6)],
                    &[(7, 8), (7, 11)],
                ],
                Unlocked => &[
                    &[(2, 6), (12, 6), (12, 13), (2, 13), (2, 6)],
                    &[(4, 6), (4, 3), (6, 1), (8, 1), (10, 3)],
                    &[(7, 8), (7, 11)],
                ],
                List => &[
                    &[(1, 3), (3, 3)],
                    &[(5, 3), (14, 3)],
                    &[(1, 7), (3, 7)],
                    &[(5, 7), (14, 7)],
                    &[(1, 11), (3, 11)],
                    &[(5, 11), (14, 11)],
                ],
                Event => &[&[
                    (8, 1),
                    (2, 8),
                    (7, 8),
                    (6, 14),
                    (13, 6),
                    (8, 6),
                    (9, 1),
                    (8, 1),
                ]],
                Resource => &[
                    &[
                        (1, 3),
                        (4, 1),
                        (10, 1),
                        (13, 3),
                        (10, 5),
                        (4, 5),
                        (1, 3),
                        (1, 11),
                        (4, 13),
                        (10, 13),
                        (13, 11),
                        (13, 3),
                    ],
                    &[(1, 7), (4, 9), (10, 9), (13, 7)],
                ],
                System => &[
                    &[(7, 1), (13, 4), (13, 10), (7, 14), (1, 10), (1, 4), (7, 1)],
                    &[(6, 5), (9, 7), (6, 9), (6, 5)],
                ],
                Clock => &[
                    &[
                        (4, 1),
                        (10, 1),
                        (13, 4),
                        (13, 10),
                        (10, 13),
                        (4, 13),
                        (1, 10),
                        (1, 4),
                        (4, 1),
                    ],
                    &[(7, 3), (7, 7), (10, 9)],
                ],
                Plugin => &[
                    &[(4, 1), (4, 5)],
                    &[(10, 1), (10, 5)],
                    &[(1, 5), (13, 5), (13, 8), (9, 11), (5, 11), (1, 8), (1, 5)],
                    &[(7, 11), (7, 14)],
                ],
                Task => &[&[(1, 3), (6, 7), (1, 11)], &[(7, 3), (12, 7), (7, 11)]],
                Play => &[&[(3, 1), (13, 7), (3, 13), (3, 1)]],
                Stop => &[&[(2, 2), (12, 2), (12, 12), (2, 12), (2, 2)]],
                Pause => &[
                    &[(3, 2), (5, 2), (5, 12), (3, 12), (3, 2)],
                    &[(9, 2), (11, 2), (11, 12), (9, 12), (9, 2)],
                ],
                Step => &[&[(2, 2), (10, 7), (2, 12), (2, 2)], &[(12, 1), (12, 13)]],
                Pulse => &[&[(0, 8), (3, 8), (5, 2), (8, 13), (10, 6), (12, 8), (15, 8)]],
                Grip => &[&[(1, 5), (13, 5)], &[(1, 9), (13, 9)]],
                Cube => &[
                    &[
                        (1, 4),
                        (7, 1),
                        (13, 4),
                        (13, 11),
                        (7, 14),
                        (1, 11),
                        (1, 4),
                        (7, 7),
                        (13, 4),
                    ],
                    &[(7, 7), (7, 14)],
                ],
                Folder => &[
                    &[(1, 12), (1, 2), (6, 2), (8, 4), (13, 4), (13, 12), (1, 12)],
                    &[(1, 6), (13, 6)],
                ],
                Graph => &[
                    &[(1, 5), (5, 5), (5, 9), (1, 9), (1, 5)],
                    &[(10, 1), (14, 1), (14, 5), (10, 5), (10, 1)],
                    &[(10, 9), (14, 9), (14, 13), (10, 13), (10, 9)],
                    &[(5, 7), (8, 7)],
                    &[(10, 3), (8, 3), (8, 11), (10, 11)],
                ],
                Layers => &[
                    &[(1, 4), (7, 1), (13, 4), (7, 7), (1, 4)],
                    &[(1, 7), (7, 10), (13, 7)],
                    &[(1, 10), (7, 13), (13, 10)],
                ],
                Sliders => &[
                    &[(1, 3), (13, 3)],
                    &[(1, 7), (13, 7)],
                    &[(1, 11), (13, 11)],
                    &[(4, 1), (4, 5)],
                    &[(10, 5), (10, 9)],
                    &[(6, 9), (6, 13)],
                ],
                Code => &[
                    &[(4, 3), (1, 7), (4, 11)],
                    &[(10, 3), (13, 7), (10, 11)],
                    &[(8, 1), (6, 13)],
                ],
                Alert => &[
                    &[(1, 12), (7, 1), (13, 12), (1, 12)],
                    &[(7, 5), (7, 8)],
                    &[(7, 9), (7, 10)],
                ],
                Refresh => &[
                    &[
                        (12, 6),
                        (10, 3),
                        (7, 2),
                        (4, 3),
                        (2, 6),
                        (2, 9),
                        (4, 12),
                        (8, 13),
                        (12, 10),
                    ],
                    &[(12, 1), (12, 6), (7, 6)],
                ],
                Grid => &[
                    &[(1, 1), (13, 1), (13, 13), (1, 13), (1, 1)],
                    &[(5, 1), (5, 13)],
                    &[(9, 1), (9, 13)],
                    &[(1, 5), (13, 5)],
                    &[(1, 9), (13, 9)],
                ],
                Fit => &[
                    &[(1, 5), (1, 1), (5, 1)],
                    &[(9, 1), (13, 1), (13, 5)],
                    &[(13, 9), (13, 13), (9, 13)],
                    &[(5, 13), (1, 13), (1, 9)],
                ],
                Expand => &[&[(2, 2), (12, 2), (12, 12), (2, 12), (2, 2)]],
                Restore => &[
                    &[(2, 5), (9, 5), (9, 12), (2, 12), (2, 5)],
                    &[(5, 4), (5, 2), (12, 2), (12, 9), (10, 9)],
                ],
                Down => &[&[(3, 5), (7, 9), (11, 5)]],
                Right => &[&[(5, 3), (9, 7), (5, 11)]],
                Up => &[&[(3, 9), (7, 5), (11, 9)]],
            };
            let at = |(x, y): (u8, u8)| {
                bounds.origin + point(px(x as f32 * side / 15.), px(y as f32 * side / 15.))
            };
            let mut path = PathBuilder::stroke(px(1.0 + side * 0.02));
            for line in lines {
                path.move_to(at(line[0]));
                for &p in &line[1..] {
                    path.line_to(at(p));
                }
            }
            if let Ok(p) = path.build() {
                win.paint_path(p, rgb(color));
            }
        },
    )
    .size(px(side))
    .flex_none()
}

pub(super) fn tool(
    id: &'static str,
    kind: Icon,
    text: &'static str,
    active: bool,
) -> Stateful<Div> {
    row()
        .id(id)
        .debug_selector(|| id.to_string())
        .h(px(23.))
        .px(px(7.))
        .gap(px(5.))
        .cursor_pointer()
        .rounded(px(3.))
        .border_1()
        .border_color(rgb(BORDER))
        .bg(rgb(if active { SELECT } else { CONTROL }))
        .hover(|s| s.bg(rgb(HOVER)))
        .child(icon(kind, TEXT))
        .when(!text.is_empty(), |s| s.child(text))
}
pub(super) fn strip() -> Div {
    row()
        .h(px(28.))
        .flex_none()
        .bg(rgb(HEADER))
        .border_b_1()
        .border_color(rgb(BORDER))
}
pub(super) fn heading(kind: Icon, title: &'static str) -> Div {
    strip()
        .px(px(10.))
        .gap_2()
        .child(icon(kind, MUTED))
        .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
}
pub(super) fn property(key: &str, value: impl Into<SharedString>) -> Div {
    row()
        .flex_none()
        .gap_2()
        .px_3()
        .py(px(2.))
        .child(
            div()
                .w(px(72.))
                .flex_none()
                .text_color(rgb(MUTED))
                .child(key.to_string()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .px_2()
                .py(px(3.))
                .rounded(px(2.))
                .bg(rgb(BASE))
                .child(value.into()),
        )
}
