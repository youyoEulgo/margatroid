//! Static contracts and observed edges share nodes only when identity is unambiguous.
use crate::model::{Edge, Layout, Workspace};
use sekaio_debug_protocol::{FlowEdge, FlowSnapshot};
use std::collections::{HashMap, VecDeque};

pub struct Node {
    pub id: Option<usize>,
    pub name: String,
    pub kind: String,
    pub target: String,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Static,
    Live,
    Overlay,
}

#[derive(Default)]
pub struct Evidence {
    pub declared: Vec<String>,
    pub observed: Vec<FlowEdge>,
}
impl Evidence {
    pub fn count(&self) -> u64 {
        self.observed
            .iter()
            .fold(0u64, |n, e| n.saturating_add(e.count))
    }
    pub fn last(&self) -> u64 {
        self.observed.iter().map(|e| e.last).max().unwrap_or(0)
    }
}

pub struct Flow {
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    pub layout: Layout,
    pub evidence: Vec<Evidence>,
    pub focus: Option<usize>,
    pub mode: Mode,
}
pub fn supported(kind: &str) -> bool {
    matches!(kind, "Event" | "System" | "AsyncTask")
}

// Resolve only simple paths within a target, its package library or a direct
// dependency's library. Names are never matched globally across the workspace.
pub fn resolve(w: &Workspace, source: usize, kind: &str, ty: &str) -> Option<usize> {
    let d = &w.definitions[source];
    if let Some(&id) = w.usages.contracts.get(source).and_then(|r| r.get(ty)) {
        return (w.definitions[id].kind == kind).then_some(id);
    }
    // Do not recover a hidden or ambiguous binding by guessing from another
    // module. Keep legacy simple-name matching for non-contract references.
    if matches!(kind, "Event" | "AsyncTask") && matches!(d.target_kind.as_str(), "lib" | "bin") {
        return None;
    }
    let name = ty.trim();
    if !name.chars().all(|ch| ch.is_alphanumeric() || ch == '_') {
        return None;
    }
    let owner = w.members.iter().position(|m| m.name == d.package)?;
    let mut hits = w.definitions.iter().enumerate().filter(|(_, other)| {
        if other.name != name || other.kind != kind {
            return false;
        }
        let library = other.target_kind == "lib";
        if other.package == d.package {
            return library || (other.target == d.target && other.target_kind == d.target_kind);
        }
        library
            && w.edges
                .iter()
                .any(|edge| edge.from == owner && w.members[edge.to].name == other.package)
    });
    let id = hits.next()?.0;
    hits.next().is_none().then_some(id)
}
// An executor label is not a Rust path. Use a unique conventional marker
// ("Load workspaces" -> load_workspaces_task) only for display in the graph.
fn label(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn declaration(w: &Workspace, kind: &str, name: &str) -> Option<usize> {
    let base = name.split('<').next()?;
    let mut matches = w.definitions.iter().enumerate().filter(|(_, d)| {
        d.kind == kind
            && base
                .strip_suffix(&d.name)
                .and_then(|p| p.strip_suffix("::"))
                == Some(d.module.as_str())
    });
    if let Some((i, _)) = matches.next() {
        return matches.next().is_none().then_some(i);
    }
    if kind != "AsyncTask" || name.contains("::") {
        return None;
    }
    let key = label(name);
    let mut candidates = w.definitions.iter().enumerate().filter(|(_, d)| {
        if d.kind != kind {
            return false;
        }
        let marker = label(&d.name);
        marker == key || marker.strip_suffix("task") == Some(key.as_str())
    });
    let (id, _) = candidates.next()?;
    candidates.next().is_none().then_some(id)
}

#[derive(Default)]
struct Builder {
    nodes: Vec<Node>,
    declarations: HashMap<usize, usize>,
    runtime: HashMap<(String, String), usize>,
    edges: Vec<Edge>,
    evidence: Vec<Evidence>,
    links: HashMap<(usize, usize, String), usize>,
}
impl Builder {
    fn node(&mut self, w: &Workspace, id: usize) -> usize {
        *self.declarations.entry(id).or_insert_with(|| {
            let d = &w.definitions[id];
            self.nodes.push(Node {
                id: Some(id),
                name: d.name.clone(),
                kind: d.kind.clone(),
                target: d.target.clone(),
            });
            self.nodes.len() - 1
        })
    }
    fn observed(&mut self, w: &Workspace, kind: &str, name: &str) -> usize {
        let key = (kind.to_owned(), name.to_owned());
        if let Some(&id) = self.runtime.get(&key) {
            return id;
        }
        let index = if let Some(id) = declaration(w, kind, name) {
            self.node(w, id)
        } else {
            self.nodes.push(Node {
                id: None,
                name: name.into(),
                kind: kind.into(),
                target: "Observed".into(),
            });
            self.nodes.len() - 1
        };
        self.runtime.insert(key, index);
        index
    }
    fn edge(&mut self, from: usize, to: usize, rel: &str) -> &mut Evidence {
        let i = *self.links.entry((from, to, rel.into())).or_insert_with(|| {
            self.edges.push(Edge {
                from,
                to,
                detail: rel.into(),
                invalid: false,
            });
            self.evidence.push(Evidence::default());
            self.edges.len() - 1
        });
        &mut self.evidence[i]
    }
}
impl Flow {
    pub fn build(w: &Workspace, focus: Option<usize>) -> Self {
        Self::view(w, focus, Mode::Static, None)
    }
    pub fn view(
        w: &Workspace,
        focus: Option<usize>,
        mode: Mode,
        live: Option<&FlowSnapshot>,
    ) -> Self {
        Self::bounded(w, focus, mode, live, usize::MAX, usize::MAX)
    }

    /// Like `view`, with independent upstream and downstream hop limits.
    pub fn bounded(
        w: &Workspace,
        focus: Option<usize>,
        mode: Mode,
        live: Option<&FlowSnapshot>,
        upstream: usize,
        downstream: usize,
    ) -> Self {
        let mut b = Builder::default();
        if mode != Mode::Live {
            for (i, d) in w
                .definitions
                .iter()
                .enumerate()
                .filter(|(_, d)| supported(&d.kind))
            {
                b.node(w, i);
                if !matches!(d.kind.as_str(), "System" | "AsyncTask") {
                    continue;
                }
                for (rel, values) in &d.relations {
                    let kind = match rel.as_str() {
                        "on" | "emits" => "Event",
                        "spawns" => "AsyncTask",
                        _ => continue,
                    };
                    for ty in values {
                        let other = if let Some(id) = resolve(w, i, kind, ty) {
                            b.node(w, id)
                        } else {
                            b.nodes.push(Node {
                                id: None,
                                name: ty.clone(),
                                kind: kind.into(),
                                target: "Unresolved".into(),
                            });
                            b.nodes.len() - 1
                        };
                        let current = b.declarations[&i];
                        let (from, to) = if rel == "on" {
                            (other, current)
                        } else {
                            (current, other)
                        };
                        b.edge(from, to, rel).declared.push(ty.clone());
                    }
                }
            }
        }
        if mode != Mode::Static
            && let Some(live) = live
        {
            for edge in &live.edges {
                let kind = match edge.relation.as_str() {
                    "on" => "System",
                    "emits" => "Event",
                    "spawns" => "AsyncTask",
                    _ => continue,
                };
                let from = b.observed(w, &edge.from_kind, &edge.from);
                let to = b.observed(w, kind, &edge.to);
                b.edge(from, to, &edge.relation).observed.push(edge.clone());
            }
        }
        let Builder {
            mut nodes,
            declarations: indices,
            mut edges,
            mut evidence,
            ..
        } = b;
        let focus = focus.filter(|i| indices.contains_key(i));
        // Traverse in both directions so focusing an event shows producers and consumers.
        if let Some(&root) = focus.and_then(|id| indices.get(&id)) {
            // Walk ancestors and descendants independently: a common source
            // such as External is not a path between two unrelated events.
            let mut seen = vec![false; nodes.len()];
            for (backwards, limit) in [(false, downstream), (true, upstream)] {
                let mut links = vec![vec![]; nodes.len()];
                for e in &edges {
                    let (a, b) = if backwards {
                        (e.to, e.from)
                    } else {
                        (e.from, e.to)
                    };
                    links[a].push(b);
                }
                let mut visited = vec![false; nodes.len()];
                let mut queue = VecDeque::from([(root, 0)]);
                visited[root] = true;
                while let Some((i, depth)) = queue.pop_front() {
                    seen[i] = true;
                    if depth == limit {
                        continue;
                    }
                    for &j in &links[i] {
                        if !visited[j] {
                            visited[j] = true;
                            queue.push_back((j, depth + 1));
                        }
                    }
                }
            }
            let mut remap = vec![0; nodes.len()];
            nodes = nodes
                .into_iter()
                .enumerate()
                .filter(|(i, _)| seen[*i])
                .enumerate()
                .map(|(new, (old, n))| {
                    remap[old] = new;
                    n
                })
                .collect();
            let mut records = evidence.into_iter();
            evidence = vec![];
            edges.retain_mut(|edge| {
                let record = records.next().unwrap();
                if !seen[edge.from] || !seen[edge.to] {
                    return false;
                }
                evidence.push(record);
                edge.from = remap[edge.from];
                edge.to = remap[edge.to];
                true
            });
        }
        let layout = Layout::events(nodes.len(), &edges);
        Self {
            nodes,
            edges,
            layout,
            evidence,
            focus,
            mode,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    #[test]
    fn focus_does_not_merge_example_and_test_symbols() {
        let w = Workspace::load(Path::new(env!("CARGO_MANIFEST_DIR"))).unwrap();
        let i = w
            .definitions
            .iter()
            .position(|d| d.kind == "System" && d.target == "counter" && d.name == "increment")
            .unwrap();
        let f = Flow::build(&w, Some(i));
        assert_eq!(f.nodes.len(), 4);
        assert!(f.nodes.iter().all(|n| n.target == "counter"));
        let names: Vec<_> = f
            .edges
            .iter()
            .map(|e| {
                (
                    f.nodes[e.from].name.as_str(),
                    e.detail.as_str(),
                    f.nodes[e.to].name.as_str(),
                )
            })
            .collect();
        assert!(names.contains(&("Increment", "on", "increment")));
        assert!(names.contains(&("increment", "emits", "Changed")));
        assert!(names.contains(&("Changed", "on", "report")));
    }
}

#[cfg(test)]
#[test]
fn overlay_keeps_concrete_evidence_and_focus_does_not_cross_external() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir(root.join("src")).unwrap();
    std::fs::write(
        root.join("Cargo.toml"),
        "[package]\nname='sekaio'\nversion='0.1.0'\nedition='2024'\n[workspace]\n",
    )
    .unwrap();
    std::fs::write(
        root.join("src/lib.rs"),
        r#"
        #[derive(Event)] pub struct Message<T>(T);
        #[async_task(emits(Message<u8>))] enum ReadTask {}
        #[system(on(Message<u8>))] fn handle() {}
    "#,
    )
    .unwrap();
    let w = Workspace::load(root).unwrap();
    let id = w
        .definitions
        .iter()
        .position(|d| d.name == "Message")
        .unwrap();
    let e = |kind: &str, from: &str, relation: &str, to: &str| FlowEdge {
        from_kind: kind.into(),
        from: from.into(),
        relation: relation.into(),
        to: to.into(),
        count: 2,
        last: 1,
        task_id: None,
    };
    let live = FlowSnapshot {
        dropped: 0,
        edges: vec![
            e("External", "External", "spawns", "Read"),
            e("External", "External", "emits", "other::Message<u8>"),
            e("AsyncTask", "Read", "emits", "sekaio::Message<u8>"),
            e("AsyncTask", "Read", "emits", "sekaio::Message<u32>"),
            e("Event", "sekaio::Message<u8>", "on", "sekaio::handle"),
        ],
    };
    let overlay = Flow::view(&w, Some(id), Mode::Overlay, Some(&live));
    assert_eq!(overlay.nodes.len(), 4);
    assert_eq!(overlay.edges.len(), 3);
    assert_eq!(overlay.focus, Some(id));
    let link = overlay
        .edges
        .iter()
        .position(|e| e.detail == "emits")
        .unwrap();
    let evidence = &overlay.evidence[link];
    assert_eq!(evidence.count(), 4);
    assert_eq!(evidence.declared.len(), 1);
    assert_eq!(evidence.observed[1].to, "sekaio::Message<u32>");
    assert_eq!(Flow::view(&w, None, Mode::Live, Some(&live)).nodes.len(), 5);
    assert_eq!(Flow::build(&w, None).edges.len(), 2);
}
