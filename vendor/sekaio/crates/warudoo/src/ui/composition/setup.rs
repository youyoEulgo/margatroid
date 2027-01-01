use super::*;
use crate::assembly::Setup;
use search::Search;

#[derive(Clone, Copy)]
enum Target {
    Fps,
    Resource(Option<usize>),
}

#[derive(Default)]
pub(super) struct Fields {
    runtime: bool,
    resources: bool,
    input: Option<(Target, Entity<Search>)>,
}

impl Fields {
    pub fn busy(&self) -> bool {
        self.input.is_some()
    }

    pub fn clear_input(&mut self) {
        self.input = None;
    }
}

fn action(id: &'static str, text: &'static str, selected: bool) -> Stateful<Div> {
    button(id, text, selected)
        .px(px(7.))
        .debug_selector(move || id.into())
}

fn heading(id: &'static str, title: &'static str, summary: String, open: bool) -> Stateful<Div> {
    strip()
        .id(id)
        .debug_selector(move || id.into())
        .cursor_pointer()
        .hover(|s| s.bg(rgb(HOVER)))
        .px_2()
        .gap_1()
        .child(icon(if open { Icon::Down } else { Icon::Right }, MUTED))
        .child(
            div()
                .flex_none()
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
        .child(div().flex_1())
        .child(label(summary).truncate())
}

impl Workbench {
    fn begin_setup_input(&mut self, target: Target, value: &str, cx: &mut Context<Self>) {
        if self.loading || self.editor.setup.busy() {
            return;
        }
        let hint = match target {
            Target::Fps => "Frames per second",
            Target::Resource(_) => "Rust expression",
        };
        self.editor.setup.input = Some((target, cx.new(|cx| Search::field(cx, hint, value))));
        self.error = None;
        cx.notify();
    }

    fn confirm_setup_input(&mut self, cx: &mut Context<Self>) {
        let Some((target, field)) = &self.editor.setup.input else {
            return;
        };
        let target = *target;
        let text = field.read(cx).text().trim().to_owned();
        let mut edited = false;
        self.modify(cx, |d, _, _| {
            match target {
                Target::Fps => {
                    let fps = text
                        .parse::<u64>()
                        .ok()
                        .filter(|n| *n > 0)
                        .ok_or("Enter a positive whole number of frames per second.")?;
                    d.setup.driver = Some(fps);
                }
                Target::Resource(index) => {
                    assembly::validate_resource(&text)?;
                    if let Some(i) = index {
                        *d.setup
                            .resources
                            .get_mut(i)
                            .ok_or("Resource no longer exists.")? = text;
                    } else {
                        d.setup.resources.push(text);
                    }
                }
            }
            edited = true;
            Ok(())
        });
        // Keep the buffer on validation failure or if modify skipped the edit.
        if edited && self.error.is_none() {
            self.editor.setup.clear_input();
        }
    }

    fn setup_input(&self, field: &Entity<Search>, cx: &Context<Self>) -> Div {
        col()
            .gap_1()
            .child(div().h(px(25.)).child(field.clone()))
            .child(
                row()
                    .gap_1()
                    .child(
                        action("setup-confirm", "Confirm", true)
                            .on_click(cx.listener(|v, _, _, cx| v.confirm_setup_input(cx))),
                    )
                    .child(
                        action("setup-cancel", "Cancel", false).on_click(cx.listener(
                            |v, _, _, cx| {
                                v.editor.setup.clear_input();
                                v.error = None;
                                cx.notify();
                            },
                        )),
                    ),
            )
    }

    pub(super) fn setup_controls(&self, setup: &Setup, cx: &Context<Self>) -> Div {
        let fields = &self.editor.setup;
        let driver = match setup.driver {
            None => "Manual".to_owned(),
            Some(0) => "Event".to_owned(),
            Some(fps) => format!("{fps} fps"),
        };
        let runtime = match &fields.input {
            Some((Target::Fps, _)) => "Editing FPS".to_owned(),
            _ if setup.executor => format!("{driver} · Async"),
            _ => driver,
        };
        let resources = match &fields.input {
            Some((Target::Resource(_), _)) => "Editing".to_owned(),
            _ => setup.resources.len().to_string(),
        };
        col()
            .flex_none()
            .min_w_0()
            .bg(rgb(PANEL))
            .child(
                heading("setup-runtime", "Runtime", runtime, fields.runtime).on_click(cx.listener(
                    |v, _, _, cx| {
                        v.editor.setup.runtime = !v.editor.setup.runtime;
                        cx.notify();
                    },
                )),
            )
            .when(fields.runtime, |s| {
                s.child(self.runtime_controls(setup, cx))
            })
            .child(
                heading("setup-resources", "Resources", resources, fields.resources).on_click(
                    cx.listener(|v, _, _, cx| {
                        v.editor.setup.resources = !v.editor.setup.resources;
                        cx.notify();
                    }),
                ),
            )
            .when(fields.resources, |s| {
                s.child(self.resource_controls(setup, cx))
            })
    }

    fn runtime_controls(&self, setup: &Setup, cx: &Context<Self>) -> Div {
        let fields = &self.editor.setup;
        let fixed = setup.driver.filter(|fps| *fps > 0);
        let mut modes = row().gap_1();
        for (id, text, driver) in [
            ("driver-manual", "Manual", None),
            ("driver-event", "Event", Some(0)),
            ("driver-fixed", "Fixed", Some(fixed.unwrap_or(60))),
        ] {
            let selected = setup.driver == driver;
            modes = modes.child(
                action(id, text, selected)
                    .when(fields.busy(), |s| s.opacity(0.5).cursor_default())
                    .when(!fields.busy() && !selected, |s| {
                        s.on_click(cx.listener(move |v, _, _, cx| {
                            v.modify(cx, |d, _, _| {
                                d.setup.driver = driver;
                                Ok(())
                            });
                        }))
                    }),
            );
        }
        let mut body = col().gap_1().p_2().child(modes);
        if let Some((Target::Fps, field)) = &fields.input {
            body = body.child(self.setup_input(field, cx));
        } else if let Some(fps) = fixed {
            body = body.child(
                row()
                    .gap_1()
                    .child(label(format!("{fps} fps")).flex_1().truncate())
                    .when(!fields.busy(), |s| {
                        s.child(action("edit-fps", "Edit FPS", false).on_click(cx.listener(
                            move |v, _, _, cx| {
                                v.begin_setup_input(Target::Fps, &fps.to_string(), cx)
                            },
                        )))
                    }),
            );
        }
        let executor = setup.executor;
        body.child(
            row()
                .gap_1()
                .child(div().flex_1().child("Async executor"))
                .child(
                    action(
                        "setup-executor",
                        if executor { "On" } else { "Off" },
                        executor,
                    )
                    .when(fields.busy(), |s| s.opacity(0.5).cursor_default())
                    .when(!fields.busy(), |s| {
                        s.on_click(cx.listener(|v, _, _, cx| {
                            v.modify(cx, |d, _, _| {
                                d.setup.executor = !d.setup.executor;
                                Ok(())
                            });
                        }))
                    }),
                ),
        )
        .child(label("Requires the sekaio-async-runtime plugin."))
    }

    fn resource_controls(&self, setup: &Setup, cx: &Context<Self>) -> Div {
        let fields = &self.editor.setup;
        let mut body = col().p_2().gap_1();
        if let Some((Target::Resource(None), field)) = &fields.input {
            body = body.child(self.setup_input(field, cx));
        } else if !fields.busy() {
            body = body.child(row().child(
                action("add-resource", "+ Add resource", false).on_click(
                    cx.listener(|v, _, _, cx| v.begin_setup_input(Target::Resource(None), "", cx)),
                ),
            ));
        }
        body = body.child(label(
            "Add imports and dependencies in source and Cargo.toml.",
        ));
        for (i, value) in setup.resources.iter().enumerate() {
            if let Some((Target::Resource(Some(index)), field)) = &fields.input
                && *index == i
            {
                body = body.child(self.setup_input(field, cx));
                continue;
            }
            let mut line = row()
                .gap_1()
                .h(px(25.))
                .child(div().min_w_0().flex_1().truncate().child(value.clone()));
            if !fields.busy() {
                for (id, glyph, target) in [
                    ("resource-up", Icon::Up, i.checked_sub(1)),
                    (
                        "resource-down",
                        Icon::Down,
                        (i + 1 < setup.resources.len()).then_some(i + 1),
                    ),
                ] {
                    if let Some(j) = target {
                        line = line.child(
                            row()
                                .id((id, i))
                                .debug_selector(move || format!("{id}-{i}"))
                                .flex_none()
                                .p_1()
                                .cursor_pointer()
                                .hover(|s| s.bg(rgb(HOVER)))
                                .child(icon(glyph, TEXT))
                                .on_click(cx.listener(move |v, _, _, cx| {
                                    v.modify(cx, |d, _, _| {
                                        d.setup.resources.swap(i, j);
                                        Ok(())
                                    });
                                })),
                        );
                    }
                }
                let original = value.clone();
                line = line
                    .child(
                        button(("resource-edit", i), "Edit", false)
                            .px_1()
                            .debug_selector(move || format!("resource-edit-{i}"))
                            .on_click(cx.listener(move |v, _, _, cx| {
                                v.begin_setup_input(Target::Resource(Some(i)), &original, cx)
                            })),
                    )
                    .child(
                        button(("resource-remove", i), "×", false)
                            .px_1()
                            .text_size(px(16.))
                            .debug_selector(move || format!("resource-remove-{i}"))
                            .text_color(rgb(BAD))
                            .on_click(cx.listener(move |v, _, _, cx| {
                                v.modify(cx, |d, _, _| {
                                    d.setup.resources.remove(i);
                                    Ok(())
                                });
                            })),
                    );
            }
            body = body.child(line);
        }
        body
    }
}
