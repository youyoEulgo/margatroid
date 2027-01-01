//! Line comparison for the actual file replacements, without invoking Git.
use super::*;
use crate::source::Change;

#[derive(Clone, Debug, PartialEq)]
struct Line {
    kind: char,
    text: String,
}
fn diff(before: &str, after: &str) -> Vec<Line> {
    let a: Vec<_> = before.split_inclusive('\n').collect();
    let b: Vec<_> = after.split_inclusive('\n').collect();
    let start = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let end = a[start..]
        .iter()
        .rev()
        .zip(b[start..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let (a, b) = (&a[start..a.len() - end], &b[start..b.len() - end]);
    // Bound the LCS table for large generated files. A single replacement is still exact.
    let width = b.len() + 1;
    let cells = (a.len() + 1).saturating_mul(width);
    let mut table = vec![0usize; if cells <= 1_000_000 { cells } else { 0 }];
    if !table.is_empty() {
        for i in (0..a.len()).rev() {
            for j in (0..b.len()).rev() {
                let k = i * width + j;
                table[k] = if a[i] == b[j] {
                    1 + table[k + width + 1]
                } else {
                    table[k + width].max(table[k + 1])
                };
            }
        }
    }
    let mut out = vec![];
    let (mut i, mut j) = (0, 0);
    while i < a.len() || j < b.len() {
        let k = i * width + j;
        let (kind, text) = if i < a.len() && j < b.len() && a[i] == b[j] {
            let text = a[i];
            i += 1;
            j += 1;
            (' ', text)
        } else if j == b.len()
            || (i < a.len() && (table.is_empty() || table[k + width] >= table[k + 1]))
        {
            let text = a[i];
            i += 1;
            ('-', text)
        } else {
            let text = b[j];
            j += 1;
            ('+', text)
        };
        let number = if kind == '-' { i } else { j };
        let suffix = if text.ends_with('\n') {
            ""
        } else {
            "   [no newline]"
        };
        out.push(Line {
            kind,
            text: format!(
                "{:>4}  {kind} {}{suffix}",
                start + number,
                text.trim_end_matches(['\r', '\n'])
            ),
        });
    }
    let mut visible = Vec::new();
    for group in out.chunk_by(|a, b| a.kind == b.kind) {
        if group[0].kind == ' ' && group.len() > 3 {
            visible.push(Line {
                kind: ' ',
                text: format!("      …  {} unchanged lines", group.len()),
            });
        } else {
            visible.extend_from_slice(group);
        }
    }
    visible
}
pub(in crate::ui) struct Review {
    pub plan: Arc<Plan>,
    files: Vec<(String, Vec<Line>)>,
}
impl Review {
    pub fn new(plan: Plan) -> Self {
        let file = |c: &Change| {
            (
                c.path
                    .strip_prefix(&c.root)
                    .unwrap_or(&c.path)
                    .display()
                    .to_string(),
                diff(&c.before, &c.after),
            )
        };
        let files = std::iter::once(file(&plan.source))
            .chain(plan.manifest.as_ref().map(file))
            .collect();
        Self {
            plan: Arc::new(plan),
            files,
        }
    }
    pub fn view(&self) -> Stateful<Div> {
        let mut body = col()
            .id("changes")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .bg(rgb(BASE))
            .pb_3();
        for (path, lines) in &self.files {
            body = body.child(
                strip()
                    .px_3()
                    .gap_2()
                    .child(icon(Icon::Code, BLUE))
                    .child(path.clone()),
            );
            for line in lines {
                let (bg, fg) = match line.kind {
                    '+' => (0x213e32, MINT),
                    '-' => (0x492b30, BAD),
                    _ => (BASE, MUTED),
                };
                body = body.child(
                    div()
                        .flex_none()
                        .px_2()
                        .py(px(2.))
                        .font_family(if cfg!(target_os = "macos") {
                            "Menlo"
                        } else {
                            "monospace"
                        })
                        .bg(rgb(bg))
                        .text_color(rgb(fg))
                        .child(line.text.clone()),
                );
            }
        }
        body
    }
}
#[cfg(test)]
mod tests {
    use super::diff;
    #[test]
    fn preserves_order_lines_and_unicode() {
        let changes = diff("header\n第一\na\nb\ntail\n", "header\n第二\na\nc\ntail\n");
        assert_eq!(changes.iter().map(|l| l.kind).collect::<String>(), "-+ -+");
        assert!(changes[0].text.contains("2  - 第一"));
        assert_eq!(diff("", "one")[0].kind, '+');
        assert_eq!(diff("one", "")[0].kind, '-');
        assert!(diff("same", "same").is_empty());
    }
}
