use super::*;

impl Workbench {
    fn play(&mut self, cx: &mut Context<Self>) {
        if self.runtime.active() {
            if self.runtime.paused() {
                self.request(Command::Resume, cx);
            }
            return;
        }
        if self.loading || !self.can_reload(cx) {
            return;
        }
        let (Some(w), Some(target)) = (&self.data, self.runtime.target) else {
            self.runtime.picker = true;
            cx.notify();
            return;
        };
        #[cfg(unix)]
        {
            self.runtime.confirmation = Some(match target {
                PlayTarget::Entry(i, t) => crate::launch::mode(w, i, t),
                PlayTarget::Profile(n) => Ok(w.profiles[n].describe()),
            });
        }
        #[cfg(not(unix))]
        {
            self.runtime.confirmation = Some(Err("Runtime launching requires Unix.".into()));
        }
        self.runtime.picker = true;
        cx.notify();
    }
    pub(in crate::ui) fn play_controls(&self, compact: bool, cx: &Context<Self>) -> Div {
        let r = &self.runtime;
        let name = if r.active() {
            r.name.clone()
        } else {
            self.data
                .as_ref()
                .and_then(|w| r.target.map(|target| target.name(w)))
                .unwrap_or_else(|| "Attach".into())
        };
        let busy = r.command.is_some();
        let ready = r.connected() && !busy;
        let (status, color) = r.status();
        let mut bar = row().gap(px(2.)).flex_none().child(
            row()
                .id("runtime-target")
                .debug_selector(|| "runtime-target".into())
                .cursor_pointer()
                .gap_1()
                .px_2()
                .mr_1()
                .h(px(24.))
                .w(px(if compact { 105. } else { 158. }))
                .rounded(px(3.))
                .bg(rgb(BASE))
                .hover(|s| s.bg(rgb(HOVER)))
                .child(dot(color))
                .child(div().flex_1().truncate().child(name))
                .child(icon(Icon::Down, MUTED))
                .on_click(cx.listener(|v, _, _, cx| {
                    if !v.loading {
                        v.runtime.picker = true;
                        v.runtime.confirmation = None;
                        cx.notify();
                    }
                })),
        );
        for (id, glyph, enabled, active) in [
            (
                "runtime-play",
                Icon::Play,
                !r.active() || (ready && r.paused()),
                r.connected() && !r.paused(),
            ),
            ("runtime-pause", Icon::Pause, ready, r.paused()),
            ("runtime-step", Icon::Step, ready, false),
            ("runtime-stop", Icon::Stop, r.active(), false),
        ] {
            bar = bar.child(
                tool(id, glyph, "", active)
                    .px_2()
                    .when(!enabled, |s| {
                        s.cursor_default().opacity(if active { 1. } else { 0.4 })
                    })
                    .when(enabled, |s| {
                        s.on_click(cx.listener(move |v, _, _, cx| match id {
                            "runtime-play" => v.play(cx),
                            "runtime-pause" => v.request(
                                if v.runtime.paused() {
                                    Command::Resume
                                } else {
                                    Command::Pause
                                },
                                cx,
                            ),
                            "runtime-step" => v.request(Command::Step, cx),
                            _ => {
                                v.disconnect();
                                cx.notify();
                            }
                        }))
                    }),
            );
        }
        bar.when(!compact, |s| {
            s.child(
                label(if busy { "Waiting…" } else { status })
                    .ml_2()
                    .w(px(78.))
                    .truncate()
                    .text_color(rgb(color)),
            )
        })
    }
    pub(in crate::ui) fn runtime_picker(&self, cx: &Context<Self>) -> Option<Div> {
        #[cfg(unix)]
        if let Some(dialog) = &self.runtime.release {
            return Some(self.release_panel(dialog, cx));
        }
        #[cfg(unix)]
        if let Some(dialog) = &self.runtime.profiles {
            return Some(self.profile_panel(dialog, cx));
        }
        let w = self.data.as_ref()?;
        let r = &self.runtime;
        if !r.picker {
            return None;
        }
        let panel = col()
            .w(px(474.))
            .max_h(px(440.))
            .bg(rgb(PANEL))
            .rounded(px(5.))
            .shadow_lg()
            .overflow_hidden()
            .child(
                strip()
                    .px_3()
                    .gap_2()
                    .child(icon(Icon::Pulse, BLUE))
                    .child("Runtime target")
                    .child(div().flex_1())
                    .child(
                        button("close-target", "Close", false)
                            .debug_selector(|| "close-target".into())
                            .on_click(cx.listener(|v, _, _, cx| {
                                v.runtime.picker = false;
                                v.runtime.confirmation = None;
                                cx.notify();
                            })),
                    ),
            );
        let mut body = col()
            .id("target-list")
            .min_h_0()
            .overflow_y_scroll()
            .p_3()
            .gap_2();
        if r.active() {
            let (message, action) = if r.owned() {
                (
                    "Stop disconnects the debugger and stops the launched session.",
                    "Stop",
                )
            } else {
                (
                    "Disconnect detaches without killing the external process. A paused runtime may resume.",
                    "Disconnect",
                )
            };
            body = body.child(r.name.clone()).child(label(message)).child(
                button("end-session", action, false).on_click(cx.listener(|v, _, _, cx| {
                    v.runtime.picker = false;
                    v.disconnect();
                    cx.notify();
                })),
            );
        } else if let Some(mode) = &r.confirmation {
            let (title, warning) = match r.target? {
                PlayTarget::Entry(i, t) => (
                    format!("{}  /  {}", w.members[i].name, target_name(w, i, t)),
                    "Only build and run trusted workspaces. Cargo can execute build scripts and procedural macros.",
                ),
                #[cfg(unix)]
                PlayTarget::Profile(n) => (
                    format!(
                        "Launch profile: {} ({})",
                        w.profiles[n].name, w.profiles[n].id
                    ),
                    "Only run profiles and workspace code you trust. This profile can execute arbitrary code during build and launch.",
                ),
            };
            let description = match mode {
                Ok(text) | Err(text) => text.clone(),
            };
            let actions = row()
                .gap_2()
                .child(
                    button("back-target", "Back", false).on_click(cx.listener(|v, _, _, cx| {
                        v.runtime.confirmation = None;
                        cx.notify();
                    })),
                )
                .when(mode.is_ok(), |s| {
                    s.child(
                        button("confirm-play", "Build & Run", true)
                            .debug_selector(|| "confirm-play".into())
                            .on_click(cx.listener(|v, _, _, cx| v.connect_runtime(true, cx))),
                    )
                });
            body = body
                .child(title)
                .child(label(w.root.display().to_string()))
                .child(div().flex_none().p_2().bg(rgb(BASE)).child(description))
                .child(label(warning).text_color(rgb(ACCENT)))
                .child(actions);
        } else {
            #[cfg(unix)]
            {
                body = body.child(
                    row()
                        .flex_none()
                        .gap_2()
                        .child(label("LAUNCH PROFILES"))
                        .child(div().flex_1())
                        .child(
                            button("new-profile", "+ New Profile…", false)
                                .debug_selector(|| "new-profile".into())
                                .on_click(cx.listener(|v, _, _, cx| v.manage_profiles(true, cx))),
                        )
                        .child(
                            button("manage-profiles", "Manage Profiles…", false)
                                .debug_selector(|| "manage-profiles".into())
                                .on_click(cx.listener(|v, _, _, cx| v.manage_profiles(false, cx))),
                        ),
                );

                for (n, profile) in w.profiles.iter().enumerate() {
                    let target = PlayTarget::Profile(n);
                    body = body.child(
                        row()
                            .flex_none()
                            .h(px(29.))
                            .id(("pick-profile", n))
                            .debug_selector(move || format!("pick-profile-{n}"))
                            .px_2()
                            .gap_2()
                            .cursor_pointer()
                            .rounded(px(3.))
                            .when(r.target == Some(target), |s| s.bg(rgb(SELECT)))
                            .hover(|s| s.bg(rgb(HOVER)))
                            .child(icon(Icon::Play, BLUE))
                            .child(div().flex_1().truncate().child(profile.name.clone()))
                            .when(n == 0, |s| s.child(label("Default").text_color(rgb(MINT))))
                            .child(label(profile.id.clone()).truncate())
                            .on_click(cx.listener(move |v, _, _, cx| {
                                v.runtime.select_play_target(target);
                                v.runtime.picker = false;
                                cx.notify();
                            })),
                    );
                }
            }
            #[cfg(unix)]
            if let Some(PlayTarget::Entry(i, t)) = r.target
                && crate::manifest::package(w, i)?.targets[t].is_bin()
            {
                body = body.child(
                    row()
                        .flex_none()
                        .gap_2()
                        .child(label("SELECTED"))
                        .child(div().flex_1().truncate().child(target_name(w, i, t)))
                        .child(
                            button("review-release", "Build Release…", false)
                                .debug_selector(|| "review-release".into())
                                .on_click(cx.listener(|v, _, _, cx| v.review_release(cx))),
                        ),
                );
            }
            body = body.child(label("APPLICATION ENTRIES"));
            if w.entries.is_empty() {
                body = body.child(label(
                    "No App binaries. Create an Application or attach a runtime.",
                ));
            }
            for (n, &(i, t)) in w.entries.iter().enumerate() {
                let target = &crate::manifest::package(w, i)?.targets[t];
                body = body.child(
                    row()
                        .flex_none()
                        .h(px(29.))
                        .id(("pick-target", n))
                        .debug_selector(move || format!("pick-target-{n}"))
                        .px_2()
                        .gap_2()
                        .cursor_pointer()
                        .rounded(px(3.))
                        .when(r.target == Some(PlayTarget::Entry(i, t)), |s| {
                            s.bg(rgb(SELECT))
                        })
                        .hover(|s| s.bg(rgb(HOVER)))
                        .child(icon(Icon::Code, MINT))
                        .child(div().flex_1().truncate().child(target.name.clone()))
                        .child(label(w.members[i].name.clone()))
                        .child(label(if target.is_bin() { "Binary" } else { "Example" }))
                        .on_click(cx.listener(move |v, _, _, cx| {
                            v.runtime.select_target(i, t);
                            v.runtime.picker = false;
                            cx.notify();
                        })),
                );
            }
            body = body.child(label("EXTERNAL SESSION").mt_2()).child(
                button(
                    "attach-runtime",
                    "Listen for a trusted debug-ipc app · 60 s",
                    false,
                )
                .on_click(cx.listener(|v, _, _, cx| v.connect_runtime(false, cx))),
            );
        }
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .bg(rgba(0x08090bad))
                .flex()
                .items_center()
                .justify_center()
                .child(panel.child(body)),
        )
    }
    pub(in crate::ui) fn runtime_center(&self, frame: layout::Rect, cx: &Context<Self>) -> Div {
        let available = frame.h - STRIP;
        let chart = (available * 0.28).clamp(126., 195.);
        let height = (available - chart).max(210.);
        let panel = col().size_full().bg(rgb(BASE));
        let content =
            if self.history.is_empty() {
                let (title, detail) = match &self.runtime.state {
                    Status::Offline => (
                        "Runtime analysis",
                        "Choose an App and press Play, or listen for an external connection.",
                    ),
                    Status::Failed(err) => ("Session ended", err.as_str()),
                    Status::Building => (
                        "Building…",
                        "The selected target will connect automatically.",
                    ),
                    Status::Waiting(_) if self.runtime.owned() => (
                        "Waiting for the selected App…",
                        "The application must connect within 60 seconds.",
                    ),
                    Status::Waiting(_) => (
                        "Waiting for a connection…",
                        "Pass the socket path in Hierarchy to your debug application.",
                    ),
                    Status::Connected { paused: true, .. } => (
                        "Paused before the first tick",
                        "Press Step to record one tick or Play to resume.",
                    ),
                    _ => (
                        "Waiting for frame samples…",
                        "Only completed ticks appear in the timeline.",
                    ),
                };
                col()
                    .size_full()
                    .items_center()
                    .justify_center()
                    .px_3()
                    .gap_2()
                    .child(sized_icon(Icon::Pulse, BLUE, 32.))
                    .child(div().text_size(px(15.)).child(title))
                    .child(label(detail.chars().take(200).collect::<String>()))
                    .when(!self.runtime.active(), |s| {
                        s.child(
                            row()
                                .gap_2()
                                .child(button("select-entry", "Select target", true).on_click(
                                    cx.listener(|v, _, _, cx| {
                                        v.runtime.picker = true;
                                        cx.notify();
                                    }),
                                ))
                                .child(button("attach", "Attach", false).on_click(
                                    cx.listener(|v, _, _, cx| v.connect_runtime(false, cx)),
                                )),
                        )
                    })
            } else {
                self.frame_analysis(frame.w, cx)
            };
        let sections = col()
            .id("analysis-scroll")
            .size_full()
            .overflow_y_scroll()
            .child(div().flex_none().h(px(height)).child(content))
            .child(div().flex_none().h(px(chart)).child(self.timeline(cx)));
        panel.child(sections)
    }
    pub(in crate::ui) fn runtime_title(&self) -> Div {
        let (status, color) = self.runtime.status();
        let value = match self.cursor {
            Some(f) => format!("History  #{f}  ·  {status}"),
            None if !self.runtime.connected() && !self.history.is_empty() => "Last capture".into(),
            None => status.into(),
        };
        row()
            .gap_1()
            .px_1()
            .child(dot(color))
            .child(label(value).truncate())
    }
    pub(in crate::ui) fn runtime_hint(&self) -> &'static str {
        if !self.runtime.active() && !self.history.is_empty() {
            "Session ended   ·   Reviewing last capture"
        } else if self.cursor.is_some() {
            "History does not pause the app   ·   Live follows new ticks"
        } else if self.runtime.connected() {
            "Timeline menu: ticks or async tasks   ·   Click a bar to inspect"
        } else {
            "Play builds a trusted App   ·   Attach listens for a local debug connection"
        }
    }
}
