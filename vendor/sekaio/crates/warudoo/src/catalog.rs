//! Saved-source Project scopes and search shared by GUI and CLI.
use crate::model::Workspace;
use sekaio_architecture::Role;
use std::path::PathBuf;
use std::{collections::BTreeMap, path::Path};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Scope {
    All,
    Directory(PathBuf),
    Role(Option<Role>),
    Member(usize),
}

pub struct Entry {
    pub scope: Scope,
    pub name: String,
    pub depth: usize,
    pub branch: bool,
    // Number of project objects, independent of folding and search.
    pub count: usize,
}

#[derive(Default)]
struct Folder<'a> {
    dirs: BTreeMap<&'a Path, Folder<'a>>,
    members: Vec<usize>,
    count: usize,
}

fn directory(w: &Workspace, i: usize) -> &Path {
    w.members[i].manifest.parent().unwrap_or(&w.root)
}

impl<'a> Folder<'a> {
    fn insert(&mut self, w: &'a Workspace, i: usize) {
        // Stop at the common ancestor for external packages, too. Never
        // turn an ancestor of the workspace into a selectable subtree.
        let path: Vec<_> = directory(w, i)
            .ancestors()
            .take_while(|p| !w.root.starts_with(p))
            .collect();
        let mut node = self;
        let n = member_count(w, i);
        node.count += n;
        for dir in path.into_iter().rev() {
            node = node.dirs.entry(dir).or_default();
            node.count += n;
        }
        node.members.push(i);
    }

    fn emit(
        &self,
        w: &Workspace,
        here: &Path,
        depth: usize,
        folded: &[Scope],
        out: &mut Vec<Entry>,
    ) {
        let mut leaves = self.members.clone();
        for child in self.dirs.values().filter(|c| c.dirs.is_empty()) {
            leaves.extend_from_slice(&child.members);
        }
        // Resolve duplicate names together, then pin the local crate first.
        let start = out.len();
        emit_members(w, leaves, depth, out);
        out[start..]
            .sort_by_key(|e| !matches!(e.scope, Scope::Member(i) if directory(w, i) == here));

        for (&path, child) in self.dirs.iter().filter(|(_, c)| !c.dirs.is_empty()) {
            let scope = Scope::Directory(path.to_owned());
            let open = !folded.contains(&scope);
            let name = if depth == 1 && !path.starts_with(&w.root) {
                path.display().to_string()
            } else {
                path.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            };
            out.push(Entry {
                scope,
                name,
                depth,
                branch: true,
                count: child.count,
            });
            if open {
                child.emit(w, path, depth + 1, folded, out);
            }
        }
    }
}

fn emit_members(w: &Workspace, mut ids: Vec<usize>, depth: usize, out: &mut Vec<Entry>) {
    ids.sort_by_key(|&i| (&w.members[i].name, &w.members[i].manifest));
    for (pos, &i) in ids.iter().enumerate() {
        let m = &w.members[i];
        let dir = directory(w, i);
        let duplicate = [pos.wrapping_sub(1), pos + 1]
            .into_iter()
            .any(|j| ids.get(j).is_some_and(|&k| w.members[k].name == m.name));
        let name = if !dir.starts_with(&w.root) || duplicate {
            let path = dir.strip_prefix(&w.root).unwrap_or(dir);
            let path = if path.as_os_str().is_empty() {
                Path::new(".")
            } else {
                path
            };
            format!("{} ({})", m.name, path.display())
        } else {
            m.name.clone()
        };
        out.push(Entry {
            scope: Scope::Member(i),
            name,
            depth,
            branch: false,
            count: member_count(w, i),
        });
    }
}

pub fn tree(w: &Workspace, by_role: bool, folded: &[Scope]) -> Vec<Entry> {
    let mut out = vec![Entry {
        scope: Scope::All,
        name: "All".into(),
        depth: 0,
        branch: !w.members.is_empty(),
        count: count(w, &Scope::All),
    }];
    if folded.contains(&Scope::All) {
        return out;
    }
    if by_role {
        for r in [
            Some(Role::App),
            Some(Role::Compose),
            Some(Role::Plugin),
            Some(Role::Core),
            Some(Role::Foundation),
            None,
        ] {
            let ids: Vec<_> = (0..w.members.len())
                .filter(|&i| w.members[i].role == r)
                .collect();
            if ids.is_empty() {
                continue;
            }
            let scope = Scope::Role(r);
            let open = !folded.contains(&scope);
            out.push(Entry {
                scope,
                name: role_name(r).into(),
                depth: 1,
                branch: true,
                count: ids.iter().map(|&i| member_count(w, i)).sum(),
            });
            if open {
                emit_members(w, ids, 2, &mut out);
            }
        }
    } else {
        let mut root = Folder::default();
        for i in 0..w.members.len() {
            root.insert(w, i);
        }
        root.emit(w, &w.root, 1, folded, &mut out);
    }
    out
}

pub fn breadcrumb(w: &Workspace, scope: &Scope, by_role: bool) -> Vec<(Scope, String)> {
    // Branch selections retain their own ancestry across a view switch.
    let roles = match scope {
        Scope::Role(_) => true,
        Scope::Directory(_) => false,
        _ => by_role,
    };
    let mut trail = Vec::new();
    for e in tree(w, roles, &[]) {
        trail.truncate(e.depth);
        let found = &e.scope == scope;
        trail.push((e.scope, e.name));
        if found {
            return trail;
        }
    }
    trail.truncate(1);
    trail
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    Definition(usize),
    Composition(usize),
    Entry(usize),
}

fn included(w: &Workspace, scope: &Scope, i: usize) -> bool {
    match scope {
        Scope::All => true,
        Scope::Directory(path) => directory(w, i).starts_with(path),
        Scope::Role(r) => w.members[i].role == *r,
        Scope::Member(id) => i == *id,
    }
}

// Prefer the closest matching package when member names repeat. A target
// may also be outside its package directory.
fn owner(w: &Workspace, a: &crate::assembly::Assembly) -> Option<usize> {
    (0..w.members.len())
        .filter(|&i| w.members[i].name == a.package)
        .max_by_key(|&i| {
            let dir = directory(w, i);
            a.file.starts_with(dir).then(|| dir.components().count())
        })
}

fn member_count(w: &Workspace, i: usize) -> usize {
    let m = &w.members[i];
    m.definitions.len()
        + w.entries.iter().filter(|(j, _)| *j == i).count()
        + w.assemblies
            .iter()
            .filter(|a| a.package == m.name && owner(w, a) == Some(i))
            .count()
}

pub fn count(w: &Workspace, scope: &Scope) -> usize {
    if *scope == Scope::All {
        return w.definitions.len() + w.assemblies.len() + w.entries.len();
    }
    (0..w.members.len())
        .filter(|&i| included(w, scope, i))
        .map(|i| member_count(w, i))
        .sum()
}

pub struct Details<'a> {
    pub kind: &'a str,
    pub name: &'a str,
    pub target: &'a str,
    pub file: &'a Path,
    pub line: usize,
    pub package: &'a str,
    declaration: Option<&'a crate::discovery::Declaration>,
}

impl Item {
    pub fn details(self, w: &Workspace) -> Option<Details<'_>> {
        Some(match self {
            Self::Definition(i) => {
                let d = w.definitions.get(i)?;
                Details {
                    kind: &d.kind,
                    package: &d.package,
                    name: &d.name,
                    target: &d.target,
                    file: &d.file,
                    line: d.line,
                    declaration: Some(d),
                }
            }
            Self::Entry(n) => {
                let &(member, target) = w.entries.get(n)?;
                let t = crate::manifest::package(w, member)?.targets.get(target)?;
                let file = t.src_path.as_std_path();
                Details {
                    kind: "Entry",
                    package: &w.members[member].name,
                    name: &t.name,
                    target: &t.name,
                    file: file.strip_prefix(&w.root).unwrap_or(file),
                    line: 1,
                    declaration: None,
                }
            }
            Self::Composition(i) => {
                let a = w.assemblies.get(i)?;
                Details {
                    kind: "Compose",
                    package: &a.package,
                    name: &a.name,
                    target: &a.target,
                    file: a.file.strip_prefix(&w.root).unwrap_or(&a.file),
                    line: a.line,
                    declaration: None,
                }
            }
        })
    }
}

impl Details<'_> {
    pub fn source(&self) -> String {
        format!("{}:{}", self.file.display(), self.line)
    }

    fn matches(&self, query: &str, kind: Option<&str>, member_role: Option<Role>) -> bool {
        if kind.is_some_and(|k| !self.kind.eq_ignore_ascii_case(k)) {
            return false;
        }
        query.split_whitespace().all(|term| {
            let contains = |s: &str, needle: &str| s.to_lowercase().contains(needle);
            let source = |needle: &str| contains(&self.source(), needle);
            match term.split_once(':') {
                Some(("t", value)) => contains(self.kind, value),
                Some(("c", value)) => contains(self.package, value),
                Some(("r", value)) => contains(role_name(member_role), value),
                Some(("source", value)) => source(value),
                Some(("target", value)) => contains(self.target, value),
                Some(("name", value)) => contains(self.name, value),
                Some((
                    key @ ("reads" | "writes" | "on" | "emits" | "resources" | "resources_mut"
                    | "spawns"),
                    needle,
                )) => self
                    .declaration
                    .and_then(|d| d.relations.get(key))
                    .is_some_and(|types| types.iter().any(|ty| contains(ty, needle))),
                _ => {
                    [self.name, self.package, self.kind, self.target]
                        .into_iter()
                        .any(|s| contains(s, term))
                        || self.declaration.is_some_and(|d| {
                            contains(&d.module, term)
                                || d.relations.iter().any(|(key, values)| {
                                    contains(key, term) || values.iter().any(|v| contains(v, term))
                                })
                        })
                        || source(term)
                }
            }
        })
    }
}

// Event Graph consumes only indices into Workspace::definitions.
pub fn items(w: &Workspace, scope: &Scope, query: &str, kind: Option<&str>) -> Vec<usize> {
    let query = query.to_lowercase();
    let mut result = Vec::new();
    for (i, m) in w.members.iter().enumerate() {
        if !included(w, scope, i) {
            continue;
        }
        for &index in &m.definitions {
            if Item::Definition(index)
                .details(w)
                .is_some_and(|d| d.matches(&query, kind, m.role))
            {
                result.push(index);
            }
        }
    }
    result.sort_unstable();
    result
}

pub fn project_items(w: &Workspace, scope: &Scope, query: &str, kind: Option<&str>) -> Vec<Item> {
    let mut result: Vec<_> = items(w, scope, query, kind)
        .into_iter()
        .map(Item::Definition)
        .collect();
    let query = query.to_lowercase();
    for (i, a) in w.assemblies.iter().enumerate() {
        let member = owner(w, a);
        if *scope != Scope::All && !member.is_some_and(|j| included(w, scope, j)) {
            continue;
        }
        let item = Item::Composition(i);
        let member_role = member.and_then(|j| w.members[j].role);
        if item
            .details(w)
            .is_some_and(|d| d.matches(&query, kind, member_role))
        {
            result.push(item);
        }
    }
    for (n, &(i, _)) in w.entries.iter().enumerate() {
        let item = Item::Entry(n);
        if included(w, scope, i)
            && item
                .details(w)
                .is_some_and(|d| d.matches(&query, kind, Some(Role::App)))
        {
            result.push(item);
        }
    }
    result
}

pub fn role_name(role: Option<Role>) -> &'static str {
    match role {
        Some(Role::Core) => "Core",
        Some(Role::Plugin) => "Plugin",
        Some(Role::Compose) => "Compose",
        Some(Role::App) => "App",
        Some(Role::Foundation) => "Foundation",
        None => "Invalid role",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discovery::Declaration;
    use crate::model::{Layout as GraphLayout, Member};
    use ::core::prelude::v1::test;

    fn fixture() -> Workspace {
        let mut w = Workspace {
            usages: Default::default(),
            metadata: None,
            assemblies: Vec::new(),
            #[cfg(unix)]
            profiles: Vec::new(),
            entries: Vec::new(),
            root: "/work".into(),
            members: vec![],
            definitions: vec![],
            edges: vec![],
            diagnostics: vec![],
            mode: Default::default(),
            layout: GraphLayout {
                xy: vec![],
                width: 0.,
                height: 0.,
                lanes: vec![],
            },
        };
        for (path, name, r) in [
            ("/work", "root", Some(Role::App)),
            ("/work/lib", "base", Some(Role::Core)),
            ("/work/lib/a", "same", Some(Role::Plugin)),
            ("/work/lib/b", "same", Some(Role::Plugin)),
            ("/work/library", "other", None),
            ("/work2/lib/a", "same", Some(Role::Plugin)),
        ] {
            let i = w.members.len();
            w.members.push(Member {
                target_docs: vec![],
                name: name.into(),
                role: r,
                manifest: Path::new(path).join("Cargo.toml"),
                version: String::new(),
                definitions: vec![i],
                modules: vec![],
                document: None,
            });
            w.definitions.push(Declaration {
                package: name.into(),
                target: name.into(),
                target_kind: "lib".into(),
                module: "game::world".into(),
                file: "src/lib.rs".into(),
                line: 1,
                column: 1,
                kind: "System".into(),
                name: format!("Tick{i}"),
                docs: String::new(),
                shape: Default::default(),
                conditions: vec![],
                requires_listener: None,
                once: None,
                always: None,
                relations: BTreeMap::from([("reads".into(), vec!["Position".into()])]),
            });
        }
        w
    }

    #[test]
    fn compositions_share_scopes_but_not_definition_ids() {
        use std::fs;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir(root.join("src")).unwrap();
        fs::write(root.join("Cargo.toml"), "[package]\nname='same'\nversion='0.1.0'\nedition='2024'\n[lib]\nname='client'\n[package.metadata.sekaio]\nrole='compose'\n[workspace]\n").unwrap();
        fs::write(
            root.join("src/lib.rs"),
            "compose! { pub First { schedules {} } }\ncompose! { pub Second { schedules {} } }\n",
        )
        .unwrap();
        let mut w = fixture();
        w.members[2].role = Some(Role::Compose);
        w.assemblies = Workspace::load(root).unwrap().assemblies;
        assert_eq!(w.assemblies.len(), 2);
        for a in &mut w.assemblies {
            a.file = "/work/lib/a/src/lib.rs".into();
        }
        let member = Scope::Member(2);
        let dir_scope = Scope::Directory("/work/lib".into());
        let roles = Scope::Role(Some(Role::Compose));
        for (scope, n) in [
            (&Scope::All, 8),
            (&dir_scope, 5),
            (&roles, 3),
            (&member, 3),
            (&Scope::Member(3), 1),
        ] {
            assert_eq!(count(&w, scope), n);
            assert_eq!(project_items(&w, scope, "", None).len(), n);
            let rows = tree(
                &w,
                matches!(scope, Scope::Role(_)),
                std::slice::from_ref(scope),
            );
            assert_eq!(rows.iter().find(|e| &e.scope == scope).unwrap().count, n);
        }
        assert_eq!(items(&w, &member, "", None), [2]);
        assert!(items(&w, &member, "t:Compose", None).is_empty());
        assert_eq!(
            project_items(&w, &member, "", None),
            [
                Item::Definition(2),
                Item::Composition(0),
                Item::Composition(1)
            ]
        );
        assert_eq!(
            project_items(
                &w,
                &roles,
                "T:compose C:same R:compose target:CLIENT source:lib.rs:2 name:Second",
                Some("Compose")
            ),
            [Item::Composition(1)]
        );
        assert_eq!(
            project_items(&w, &dir_scope, "client lib.rs First", None),
            [Item::Composition(0)]
        );
        assert_eq!(
            project_items(&w, &member, "reads:Position", None),
            [Item::Definition(2)]
        );
        assert!(project_items(&w, &member, "t:compose", Some("System")).is_empty());
        assert!(Item::Composition(2).details(&w).is_none());
        assert!(Item::Definition(6).details(&w).is_none());
    }

    #[test]
    fn local_package_precedes_child_packages_and_directories() {
        let mut w = fixture();
        w.members[1].name = "zzz".into();
        w.members[3].manifest = "/work/lib/sub/b/Cargo.toml".into();
        let rows = tree(&w, false, &[]);
        assert_eq!(rows[0].scope, Scope::All);
        assert_eq!(rows[1].scope, Scope::Member(0));
        let lib = Scope::Directory("/work/lib".into());
        let pos = rows.iter().position(|e| e.scope == lib).unwrap();
        assert_eq!(rows[pos + 1].scope, Scope::Member(1));
    }

    #[test]
    fn physical_tree_preserves_package_boundaries() {
        let w = fixture();
        let lib = Scope::Directory("/work/lib".into());
        let all = tree(&w, false, &[]);
        let mut ids: Vec<_> = all
            .iter()
            .filter_map(|e| match &e.scope {
                Scope::Member(i) => {
                    assert!(!e.branch);
                    Some(*i)
                }
                _ => None,
            })
            .collect();
        ids.sort_unstable();
        assert_eq!(ids, [0, 1, 2, 3, 4, 5]);
        let leaf = |i| all.iter().find(|e| e.scope == Scope::Member(i)).unwrap();
        assert_eq!(leaf(0).depth, 1);
        assert_ne!(leaf(2).name, leaf(3).name);
        assert_eq!(items(&w, &lib, "", None), [1, 2, 3]);
        let trail: Vec<_> = breadcrumb(&w, &Scope::Member(2), false)
            .into_iter()
            .map(|p| p.0)
            .collect();
        assert_eq!(trail, [Scope::All, lib.clone(), Scope::Member(2)]);
        let folded = tree(&w, false, std::slice::from_ref(&lib));
        assert_eq!(folded.iter().find(|e| e.scope == lib).unwrap().count, 3);
        assert_eq!(folded.len() + 3, all.len());
        assert_eq!(tree(&w, false, &[Scope::All]).len(), 1);
    }

    #[test]
    fn role_groups_and_search_intersect() {
        let w = fixture();
        let plugins = Scope::Role(Some(Role::Plugin));
        assert_eq!(breadcrumb(&w, &Scope::Member(5), true)[1].0, plugins);
        assert_eq!(items(&w, &Scope::Role(None), "", None), [4]);
        assert_eq!(
            items(
                &w,
                &plugins,
                "T:sys c:SAME r:plug game::world reads position TicK3",
                Some("System")
            ),
            [3]
        );
        assert_eq!(items(&w, &plugins, "reads:Position tick3", None), [3]);
        assert!(items(&w, &plugins, "writes:Position", None).is_empty());
        assert!(items(&w, &plugins, "r:core", None).is_empty());
        assert!(items(&w, &Scope::Member(3), "tick", Some("Event")).is_empty());
        assert_eq!(items(&w, &Scope::All, "r:plugin", None), [2, 3, 5]);
        assert!(
            !tree(&w, true, &[plugins])
                .iter()
                .any(|e| e.scope == Scope::Member(5))
        );
    }
}
