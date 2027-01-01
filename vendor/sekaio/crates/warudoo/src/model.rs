use cargo_metadata::MetadataCommand;
use sekaio_architecture::{self as policy, Mode, Role};
use sekaio_discovery::{self as discovery, Declaration};
use std::{
    collections::{HashMap, VecDeque},
    path::{Path, PathBuf},
};

pub struct TargetDocs {
    pub name: String,
    pub kind: &'static str,
    pub file: PathBuf,
    pub docs: String,
}

pub struct Member {
    pub target_docs: Vec<TargetDocs>,
    pub name: String,
    pub role: Option<Role>,
    pub manifest: PathBuf,
    pub version: String,
    pub definitions: Vec<usize>,
    pub document: Option<toml_edit::DocumentMut>,
    pub modules: Vec<(String, PathBuf)>,
}
pub struct Edge {
    pub from: usize,
    pub to: usize,
    pub detail: String,
    pub invalid: bool,
}
pub struct Workspace {
    pub usages: crate::usages::Index,
    pub metadata: Option<cargo_metadata::Metadata>,
    #[cfg(unix)]
    pub profiles: Vec<crate::launch::Profile>,
    pub entries: Vec<(usize, usize)>,
    pub assemblies: Vec<crate::assembly::Assembly>,
    pub root: PathBuf,
    pub members: Vec<Member>,
    pub edges: Vec<Edge>,
    pub definitions: Vec<Declaration>,
    pub diagnostics: Vec<String>,
    pub mode: Mode,
    pub layout: Layout,
}

fn canonical(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_owned())
}

pub fn manifest(path: &Path) -> PathBuf {
    if path.is_dir() {
        path.join("Cargo.toml")
    } else {
        path.to_owned()
    }
}

// Only read crate roots during workspace loading, not on the UI thread.
fn target_docs(root: &Path, p: &cargo_metadata::Package) -> Vec<TargetDocs> {
    p.targets
        .iter()
        .filter_map(|t| {
            let kind = if t.is_lib() {
                "lib"
            } else if t.is_bin() {
                "bin"
            } else if t.is_example() {
                "example"
            } else {
                return None;
            };
            let file = t.src_path.as_std_path();
            crate::source::checked_file(root, file).ok()?;
            let text = std::fs::read_to_string(file).ok()?;
            if !text.contains("//!") && !text.contains("/*!") && !text.contains("doc") {
                return None;
            }
            let ast = syn::parse_file(&text).ok()?;
            let docs = discovery::documentation(&ast.attrs);
            (!docs.trim().is_empty()).then(|| TargetDocs {
                name: t.name.clone(),
                kind,
                file: file.to_owned(),
                docs,
            })
        })
        .collect()
}

// Only top-level module declarations in a Foundation library, not arbitrary files.
fn foundation_modules(root: &Path, p: &cargo_metadata::Package) -> Vec<(String, PathBuf)> {
    if policy::member_role(p).ok() != Some(Role::Foundation) {
        return Vec::new();
    }
    let mut out = Vec::new();
    for target in p.targets.iter().filter(|t| t.is_lib()) {
        let path = target.src_path.as_std_path();
        if crate::source::checked_file(root, path).is_ok()
            && let Ok(text) = std::fs::read_to_string(path)
            && let Ok(file) = syn::parse_file(&text)
        {
            for item in file.items {
                if let syn::Item::Mod(m) = item {
                    out.push((m.ident.to_string(), path.to_owned()));
                }
            }
        }
    }
    out
}
impl Workspace {
    pub fn load(path: &Path) -> Result<Self, String> {
        let meta = MetadataCommand::new()
            .manifest_path(manifest(path))
            .no_deps()
            .other_options(vec!["--offline".into()])
            .exec()
            .map_err(|e| e.to_string())?;
        let report = policy::analyze(&meta);
        let index = discovery::index_workspace(&meta);
        let mut packages = meta.workspace_packages();
        packages.sort_by_key(|p| p.name.as_str());
        let mut members: Vec<_> = packages
            .iter()
            .map(|p| Member {
                target_docs: target_docs(meta.workspace_root.as_std_path(), p),
                name: p.name.to_string(),
                role: policy::member_role(p).ok(),
                manifest: p.manifest_path.as_std_path().into(),
                version: p.version.to_string(),
                definitions: Vec::new(),
                document: None,
                modules: foundation_modules(meta.workspace_root.as_std_path(), p),
            })
            .collect();
        let ids: HashMap<_, _> = members
            .iter()
            .enumerate()
            .map(|(i, m)| (canonical(&m.manifest), i))
            .collect();
        let mut edges = Vec::new();
        for (from, p) in packages.iter().enumerate() {
            for dep in &p.dependencies {
                let Some(path) = &dep.path else { continue };
                let Some(&to) = ids.get(&canonical(path.join("Cargo.toml").as_std_path())) else {
                    continue;
                };
                let mut tags = vec![dep.kind.to_string()];
                if dep.optional {
                    tags.push("optional".into());
                }
                if let Some(rename) = &dep.rename {
                    tags.push(format!("as {rename}"));
                }
                if let Some(target) = &dep.target {
                    tags.push(target.to_string());
                }
                let invalid = report.mode != Mode::Off
                    && members[from]
                        .role
                        .zip(members[to].role)
                        .is_some_and(|(a, b)| !a.permits(b));
                edges.push(Edge {
                    from,
                    to,
                    detail: tags.join(" · "),
                    invalid,
                });
            }
        }
        for (i, d) in index.definitions.iter().enumerate() {
            if let Ok(m) = members.binary_search_by_key(&d.package.as_str(), |m| m.name.as_str()) {
                members[m].definitions.push(i);
            }
        }
        let layout = Layout::new(members.len(), &edges);
        let mut w = Self {
            usages: Default::default(),
            root: meta.workspace_root.clone().into_std_path_buf(),
            #[cfg(unix)]
            profiles: vec![],
            entries: vec![],
            assemblies: crate::assembly::discover(&meta),
            metadata: Some(meta),
            members,
            edges,
            definitions: index.definitions,
            mode: report.mode,
            diagnostics: report
                .errors
                .into_iter()
                .chain(report.violations)
                .chain(index.diagnostics)
                .collect(),
            layout,
        };
        for i in 0..w.members.len() {
            w.members[i].document = crate::manifest::read(&w, i).ok().map(|(_, doc)| doc);
        }
        for (i, _) in w
            .members
            .iter()
            .enumerate()
            .filter(|(_, m)| m.role == Some(Role::App))
        {
            w.entries.extend(
                crate::entry::targets(&w, i)
                    .map(|(target, _)| (i, target))
                    .collect::<Vec<_>>(),
            );
        }
        #[cfg(unix)]
        match crate::launch::load(&w.root) {
            Ok(profiles) => w.profiles = profiles,
            Err(error) => w.diagnostics.push(format!("Warudoo.toml: {error}")),
        }
        w.usages = crate::usages::index(&w);
        Ok(w)
    }
    pub fn initial(&self) -> Option<usize> {
        self.members
            .iter()
            .position(|m| m.manifest == self.root.join("Cargo.toml"))
            .or_else(|| (!self.members.is_empty()).then_some(0))
    }
}

pub const W: f32 = 184.;
pub const H: f32 = 66.;
pub struct Layout {
    pub xy: Vec<(f32, f32)>,
    pub width: f32,
    pub height: f32,
    pub lanes: Vec<Option<f32>>,
}
impl Layout {
    // Rank from dependencies toward consumers. Cycles (notably dev edges) stay
    // visible in the first column instead of blocking the layout.
    pub(crate) fn new(n: usize, edges: &[Edge]) -> Self {
        let mut degree = vec![0; n];
        let mut users = vec![vec![]; n];
        let mut rank = vec![0usize; n];
        for e in edges {
            degree[e.from] += 1;
            users[e.to].push(e.from);
        }
        let mut ready: VecDeque<_> = (0..n).filter(|&i| degree[i] == 0).collect();
        while let Some(i) = ready.pop_front() {
            for &u in &users[i] {
                rank[u] = rank[u].max(rank[i] + 1);
                degree[u] -= 1;
                if degree[u] == 0 {
                    ready.push_back(u);
                }
            }
        }
        let depth =
            rank.iter().copied().max().unwrap_or(0) + usize::from(degree.iter().any(|d| *d > 0));
        let mut columns = vec![vec![]; depth + 1];
        for i in 0..n {
            columns[if degree[i] > 0 { 0 } else { depth - rank[i] }].push(i);
        }
        Self::place(columns, n, edges)
    }

    // Rank event pipelines from inputs to outputs. Ignore DFS back edges only
    // for ranking: feedback still has its real source and destination ports.
    pub(crate) fn events(n: usize, edges: &[Edge]) -> Self {
        let mut outputs = vec![vec![]; n];
        let mut input = vec![false; n];
        for edge in edges {
            outputs[edge.from].push(edge.to);
            input[edge.to] = true;
        }
        let mut visited = vec![false; n];
        let mut order = Vec::with_capacity(n);
        for root in (0..n).filter(|&i| !input[i]).chain(0..n) {
            if visited[root] {
                continue;
            }
            visited[root] = true;
            let mut stack = vec![(root, outputs[root].iter())];
            while let Some((_, children)) = stack.last_mut() {
                if let Some(&child) = children.next() {
                    if !visited[child] {
                        visited[child] = true;
                        stack.push((child, outputs[child].iter()));
                    }
                } else {
                    order.push(stack.pop().unwrap().0);
                }
            }
        }
        let mut rank = vec![0usize; n];
        for node in order.into_iter().rev() {
            visited[node] = false;
            for &child in &outputs[node] {
                if visited[child] {
                    rank[child] = rank[child].max(rank[node] + 1);
                }
            }
        }
        let mut columns = vec![vec![]; rank.iter().copied().max().unwrap_or(0) + 1];
        for (i, col) in rank.into_iter().enumerate() {
            columns[col].push(i);
        }
        Self::place(columns, n, edges)
    }

    fn place(columns: Vec<Vec<usize>>, n: usize, edges: &[Edge]) -> Self {
        let depth = columns.len() - 1;
        let rows = columns.iter().map(Vec::len).max().unwrap_or(1).max(1);
        let width = W + depth as f32 * 260.;
        let height = H + (rows - 1) as f32 * 115.;
        let mut xy = vec![(0., 0.); n];
        for (col, ids) in columns.iter().enumerate() {
            let interval = (height + 49.) / ids.len().max(1) as f32;
            for (row, &i) in ids.iter().enumerate() {
                xy[i] = (col as f32 * 260., interval * (row as f32 + 0.5) - 57.5);
            }
        }
        // Compute routes once, not during every pan or zoom. A lane between
        // adjacent rows avoids crossing cards in the intervening column.
        let mut returns = 0;
        let mut top = 0f32;
        let mut lanes: Vec<_> = edges
            .iter()
            .map(|e| {
                let (x, y) = xy[e.from];
                let (u, v) = xy[e.to];
                let span = ((u - x) / 260.).round() as i32;
                if span <= 0 {
                    // Reverse and self edges travel outside the cards. Reserve
                    // horizontal clearance for both turns, even on the boundary.
                    returns += 1;
                    top = 22. + returns as f32 * 12.;
                    return Some(-top);
                }
                if span == 1 {
                    return None;
                }
                if span > 2 {
                    return Some(-18.);
                }
                let mid = (x / 260.).round() as usize + 1;
                let center = (y + v + H) / 2.;
                columns[mid]
                    .iter()
                    .flat_map(|&i| [xy[i].1 - 20., xy[i].1 + H + 20.])
                    .min_by(|a, b| (a - center).abs().total_cmp(&(b - center).abs()))
            })
            .collect();
        let mut width = width;
        let mut height = height;
        if returns > 0 {
            let pad = top + 8.;
            for (x, y) in &mut xy {
                *x += 42.;
                *y += pad;
            }
            for y in lanes.iter_mut().flatten() {
                *y += pad;
            }
            width += 84.;
            height += pad;
        }
        Self {
            xy,
            width,
            height,
            lanes,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn member_path_loads_real_workspace() {
        let w = Workspace::load(Path::new(env!("CARGO_MANIFEST_DIR"))).unwrap();
        assert_eq!(w.members[w.initial().unwrap()].name, "sekaio");
        assert!(w.diagnostics.is_empty(), "{:?}", w.diagnostics);
        assert!(
            w.edges
                .iter()
                .any(|e| w.members[e.from].name == "cargo-warudoo"
                    && w.members[e.to].name == "sekaio-discovery")
        );
        assert!(
            w.members[w.initial().unwrap()]
                .definitions
                .iter()
                .any(|&d| w.definitions[d].name == "increment")
        );
        for d in w.definitions {
            assert!(w.root.join(d.file).exists());
        }
    }
    #[test]
    fn long_edges_avoid_intermediate_nodes() {
        let edges = [(0, 1), (1, 2), (0, 2)].map(|(from, to)| Edge {
            from,
            to,
            detail: String::new(),
            invalid: false,
        });
        let l = Layout::new(3, &edges);
        let lane = l.lanes[2].unwrap();
        assert!(lane < l.xy[1].1 || lane > l.xy[1].1 + H);
    }
    #[test]
    fn feedback_returns_outside_the_pipeline_without_collapsing_it() {
        // Input event -> system -> task -> completion event -> same system.
        let edges = [(0, 1), (1, 2), (2, 3), (3, 1), (1, 4), (4, 4)].map(|(from, to)| Edge {
            from,
            to,
            detail: String::new(),
            invalid: false,
        });
        let l = Layout::events(5, &edges);
        for i in [0, 1, 2, 4] {
            assert!(l.xy[edges[i].from].0 + W < l.xy[edges[i].to].0);
        }
        for i in [3, 5] {
            let lane = l.lanes[i].unwrap();
            assert!(
                lane >= 0.
                    && l.xy
                        .iter()
                        .all(|&(x, y)| lane < y && x >= 38. && x + W + 38. <= l.width)
            );
        }
        assert_ne!(l.lanes[3], l.lanes[5]);
    }
    #[test]
    fn cycle_and_isolated_nodes_are_distinct() {
        let edges = [(0, 1), (1, 0), (1, 2)].map(|(from, to)| Edge {
            from,
            to,
            detail: String::new(),
            invalid: false,
        });
        let l = Layout::new(4, &edges);
        for (i, &p) in l.xy.iter().enumerate() {
            assert!(!l.xy[..i].contains(&p));
            assert!(p.0 >= 0. && p.1 >= 0.);
        }
    }
}
