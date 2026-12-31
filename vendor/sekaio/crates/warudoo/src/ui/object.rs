use super::*;
use crate::object::{self as source, Review, Snapshot};
use search::Search;

pub(super) struct Edit {
    pub(super) id: usize,
    snapshot: Arc<Snapshot>,
    rows: Vec<Entity<Search>>,
    review: Option<Arc<Review>>,
}
impl Edit {
    fn values(&self, cx: &App) -> Vec<String> {
        self.rows
            .iter()
            .map(|r| r.read(cx).text().trim().to_owned())
            .collect()
    }
}
fn input(value: &str, fields: bool, cx: &mut Context<Workbench>) -> Entity<Search> {
    cx.new(|cx| {
        Search::field(
            cx,
            if fields {
                "pub name: Type"
            } else {
                "Macro arguments"
            },
            value,
        )
    })
}
impl Workbench {
    fn prepare_object(&mut self, id: usize, fields: bool, review: bool, cx: &mut Context<Self>) {
        if self.loading || (!review && !self.can_reload(cx)) {
            return;
        }
        let Some(w) = self.data.clone() else { return };
        let draft = if review {
            let Some(e) = self.object_edit.as_ref().filter(|e| e.id == id) else {
                return;
            };
            Some((e.snapshot.clone(), e.values(cx)))
        } else {
            None
        };
        self.loading = true;
        self.error = None;
        let job = cx.background_spawn(async move {
            if let Some((snapshot, rows)) = draft {
                let result = snapshot.review(&w, id, &rows)?;
                Ok::<_, String>((snapshot, Some((rows, Arc::new(result)))))
            } else {
                Ok((Arc::new(source::open(&w, id)?), None))
            }
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |v, cx| {
                v.loading = false;
                match result {
                    Ok((snapshot, None)) => {
                        let rows = snapshot
                            .rows()
                            .iter()
                            .map(|s| input(s, fields, cx))
                            .collect();
                        v.object_edit = Some(Edit {
                            id,
                            snapshot,
                            rows,
                            review: None,
                        });
                    }
                    Ok((_, Some((rows, plan)))) => {
                        if let Some(e) = v
                            .object_edit
                            .as_mut()
                            .filter(|e| e.id == id && e.values(cx) == rows)
                        {
                            e.review = Some(plan)
                        } else {
                            v.error = Some("Draft changed; review again.".into())
                        }
                    }
                    Err(e) => v.error = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    pub(super) fn object_controls(&self, w: &Workspace, id: usize, cx: &Context<Self>) -> Div {
        let d = &w.definitions[id];
        let Some(expected) = source::role(&d.kind) else {
            return div();
        };
        let Some(member) = w
            .members
            .iter()
            .find(|m| m.name == d.package && m.role == Some(expected))
        else {
            return div();
        };
        let Some(dir) = member.manifest.parent() else {
            return div();
        };
        let fields = expected == Role::Core;
        let mut body = col().flex_none().gap_2().px_3().py_1();
        let Some(e) = self.object_edit.as_ref().filter(|e| e.id == id) else {
            if !d.conditions.is_empty() {
                return body.child(label("Read-only · conditional declaration"));
            }
            return body.child(
                button(
                    "edit-object",
                    if fields {
                        "Edit fields"
                    } else {
                        "Edit macro arguments"
                    },
                    false,
                )
                .debug_selector(|| "edit-object".into())
                .on_click(cx.listener(move |v, _, _, cx| v.prepare_object(id, fields, false, cx))),
            );
        };
        let cancel =
            button("cancel-object", "Cancel", false).on_click(cx.listener(|v, _, _, cx| {
                if !v.loading {
                    v.object_edit = None;
                    v.error = None;
                    cx.notify();
                }
            }));
        if let Some(review) = &e.review {
            let dir = dir.to_owned();
            body = body.child(label(format!(
                "{}:{} · {}",
                d.file.display(),
                d.line,
                d.name
            )));
            for (title, text, color) in [("Before", &review.old, BAD), ("After", &review.new, MINT)]
            {
                body = body.child(label(title)).child(
                    div().bg(rgb(BASE)).p_2().text_color(rgb(color)).child(
                        if text.trim().is_empty() {
                            "(empty)".to_owned()
                        } else {
                            text.trim().to_owned()
                        },
                    ),
                );
            }
            return body
                .child(label("No usage updates or type checking."))
                .child(
                    row()
                        .gap_1()
                        .child(cancel)
                        .child(button("back-object", "Back", false).on_click(cx.listener(
                            |v, _, _, cx| {
                                if !v.loading
                                    && let Some(e) = &mut v.object_edit
                                {
                                    e.review = None;
                                    cx.notify();
                                }
                            },
                        )))
                        .child(
                            button("apply-object", "Apply", true)
                                .debug_selector(|| "apply-object".into())
                                .on_click(cx.listener(move |v, _, _, cx| {
                                    if v.loading {
                                        return;
                                    }
                                    let Some(e) = v.object_edit.as_ref().filter(|e| e.id == id)
                                    else {
                                        return;
                                    };
                                    let Some(review) = e.review.clone() else {
                                        return;
                                    };
                                    let snapshot = e.snapshot.clone();
                                    let rows = e.values(cx);
                                    v.write_source(cx, Some(dir.clone()), move |w| {
                                        let verified = snapshot.review(w, id, &rows)?;
                                        if verified.change != review.change {
                                            return Err("Review no longer matches source.".into());
                                        }
                                        verified.change.commit()
                                    });
                                })),
                        ),
                );
        }
        body = body.child(label(if fields {
            "One field per row · omit trailing commas"
        } else if d.kind == "System" {
            "always or on(Event) · reads, writes, resources, resources_mut, emits, spawns"
        } else {
            "emits(Event), spawns(Task) · optional"
        }));
        for (i, field) in e.rows.iter().enumerate() {
            let mut line = row()
                .gap_1()
                .child(div().flex_1().min_w_0().h(px(23.)).child(field.clone()));
            if fields {
                line = line.child(button(("delete-object-field", i), "−", false).on_click(
                    cx.listener(move |v, _, _, cx| {
                        if !v.loading
                            && let Some(e) = v
                                .object_edit
                                .as_mut()
                                .filter(|e| e.id == id && i < e.rows.len())
                        {
                            e.rows.remove(i);
                            cx.notify();
                        }
                    }),
                ));
            }
            body = body.child(line);
        }
        if fields {
            body = body.child(
                button("add-object-field", "+ Field", false)
                    .debug_selector(|| "add-object-field".into())
                    .on_click(cx.listener(move |v, _, _, cx| {
                        if !v.loading
                            && let Some(e) = v.object_edit.as_mut().filter(|e| e.id == id)
                        {
                            e.rows.push(input("", true, cx));
                            cx.notify();
                        }
                    })),
            )
        }
        body.child(
            row().gap_1().child(cancel).child(
                button("review-object", "Review", true)
                    .debug_selector(|| "review-object".into())
                    .on_click(
                        cx.listener(move |v, _, _, cx| v.prepare_object(id, fields, true, cx)),
                    ),
            ),
        )
    }
}
