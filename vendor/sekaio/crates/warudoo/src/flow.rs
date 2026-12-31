//! Declared event flow; these edges are source candidates, not runtime traces.
use crate::model::{Edge, Layout, Workspace};
use std::collections::{HashMap, VecDeque};

pub struct Node {
    pub id: Option<usize>,
    pub name: String,
    pub kind: String,
    pub target: String,
}
pub struct Flow {
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    pub layout: Layout,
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
impl Flow {
    pub fn build(w: &Workspace, focus: Option<usize>) -> Self {
        let mut nodes = Vec::new();
        let mut indices = HashMap::new();
        for (i, d) in w
            .definitions
            .iter()
            .enumerate()
            .filter(|(_, d)| supported(&d.kind))
        {
            indices.insert(i, nodes.len());
            nodes.push(Node {
                id: Some(i),
                name: d.name.clone(),
                kind: d.kind.clone(),
                target: d.target.clone(),
            });
        }
        let mut edges = Vec::new();
        for (i, d) in w.definitions.iter().enumerate() {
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
                    let other = resolve(w, i, kind, ty)
                        .map(|j| indices[&j])
                        .unwrap_or_else(|| {
                            nodes.push(Node {
                                id: None,
                                name: ty.clone(),
                                kind: kind.into(),
                                target: "Unresolved".into(),
                            });
                            nodes.len() - 1
                        });
                    let (from, to) = if rel == "on" {
                        (other, indices[&i])
                    } else {
                        (indices[&i], other)
                    };
                    edges.push(Edge {
                        from,
                        to,
                        detail: rel.clone(),
                        invalid: false,
                    });
                }
            }
        }
        // Traverse in both directions so focusing an event shows producers and consumers.
        if let Some(&root) = focus.and_then(|id| indices.get(&id)) {
            let mut links = vec![vec![]; nodes.len()];
            for e in &edges {
                links[e.from].push(e.to);
                links[e.to].push(e.from);
            }
            let mut seen = vec![false; nodes.len()];
            let mut queue = VecDeque::from([root]);
            seen[root] = true;
            while let Some(i) = queue.pop_front() {
                for &j in &links[i] {
                    if !seen[j] {
                        seen[j] = true;
                        queue.push_back(j);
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
            edges.retain_mut(|edge| {
                if !seen[edge.from] {
                    return false;
                }
                edge.from = remap[edge.from];
                edge.to = remap[edge.to];
                true
            });
        }
        let layout = Layout::new(nodes.len(), &edges);
        Self {
            nodes,
            edges,
            layout,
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
