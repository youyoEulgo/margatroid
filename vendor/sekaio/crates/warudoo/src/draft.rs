use crate::{assembly::Slot, source::Change};
use crate::{
    assembly::{self, Assembly},
    bindings,
    model::Workspace,
};
use std::collections::{BTreeMap, BTreeSet};

use assembly::standard;

#[derive(Clone, PartialEq, Eq)]
pub struct Draft {
    pub slots: Vec<Slot>,
    pub setup: assembly::Setup,
    pub mounted: BTreeMap<String, (usize, Option<String>)>,
}
impl Draft {
    pub fn new(a: &Assembly) -> Self {
        Self {
            slots: a.schedules.clone(),
            setup: a.setup.clone(),
            mounted: BTreeMap::new(),
        }
    }
    pub fn paths(&self) -> impl Iterator<Item = &String> {
        self.slots
            .iter()
            .flat_map(|s| std::iter::once(&s.label).chain(s.systems.iter()))
    }
    pub fn add(
        &mut self,
        binding: bindings::Binding,
        id: usize,
        slot: Option<usize>,
    ) -> Result<(), String> {
        let path = binding.path;
        if self
            .paths()
            .any(|p| p.trim_start_matches("::") == path.trim_start_matches("::"))
        {
            return Err(format!("{path} is already mounted. Move its row instead."));
        }
        self.mounted.insert(path.clone(), (id, binding.dependency));
        if let Some(i) = slot {
            self.slots[i].systems.push(path);
        } else {
            self.append(path);
        }
        Ok(())
    }
    fn append(&mut self, label: String) {
        self.slots.push(Slot {
            label,
            systems: vec![],
        });
    }
    pub fn detach(&mut self, i: usize) -> Result<(), String> {
        if !self.slots[i].systems.is_empty() {
            return Err("Move or unmount all systems before removing a schedule.".into());
        }
        self.slots.remove(i);
        Ok(())
    }
    pub fn shift(&mut self, i: usize, j: usize, driver: bool) -> Result<(), String> {
        if driver && (standard(&self.slots[i].label) || standard(&self.slots[j].label)) {
            return Err("Runtime schedules have a fixed order.".into());
        }
        let slot = self.slots.remove(i);
        self.slots.insert(j, slot);
        Ok(())
    }
    pub fn relocate(&mut self, from: (usize, usize), to: (usize, usize)) {
        let value = self.slots[from.0].systems.remove(from.1);
        let dest = &mut self.slots[to.0].systems;
        dest.insert(to.1.min(dest.len()), value);
    }
    pub fn additions(&self) -> Vec<String> {
        self.paths()
            .filter_map(|p| self.mounted.get(p)?.1.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }
    pub fn plan(&self, w: &Workspace, a: &Assembly) -> Result<Plan, String> {
        for path in self.paths() {
            if let Some((id, dep)) = self.mounted.get(path) {
                let current = bindings::resolve(w, &a.package, &a.file, *id)?;
                if current.path != *path || current.dependency != *dep {
                    return Err(format!(
                        "Binding changed for {path}; refresh the workspace."
                    ));
                }
            }
        }
        Ok(Plan {
            source: assembly::plan_setup(a, &self.slots, &self.setup)?,
            manifest: bindings::plan_with_plugins(
                w,
                &a.package,
                &self.additions(),
                self.setup.driver.is_some() || self.slots.iter().any(|s| standard(&s.label)),
                self.setup.executor,
            )?,
        })
    }
}

#[derive(PartialEq, Eq)]
pub struct Plan {
    pub source: Change,
    pub manifest: Option<Change>,
}
impl Plan {
    /// The creation editor appends exactly one root compose! invocation.
    pub fn new_builder(w: &Workspace, package: &str, source: Change) -> Result<Self, String> {
        let ast = syn::parse_file(&source.after).map_err(|e| e.to_string())?;
        let Some(syn::Item::Macro(m)) = ast.items.last() else {
            return Err("Expected a composition".into());
        };
        let c = m
            .mac
            .parse_body::<sekaio_syntax::Composition>()
            .map_err(|e| e.to_string())?;
        let manifest = bindings::plan_with_plugins(
            w,
            package,
            &[],
            c.has_runtime() || c.schedules.iter().any(|s| s.is_standard()),
            c.async_runtime,
        )?;
        Ok(Self { source, manifest })
    }

    pub fn apply(&self) -> Result<(), String> {
        if let Some(m) = &self.manifest {
            m.commit()?;
        }
        if let Err(e) = self.source.commit() {
            if let Some(m) = &self.manifest {
                m.rollback()
                    .map_err(|failure| format!("{e}; Cargo rollback failed: {failure}"))?;
            }
            return Err(e);
        }
        Ok(())
    }
}

/// Each step stores only structured assembly data. Never replay a disk write.
#[derive(Default)]
pub struct History {
    pub current: Option<Draft>,
    pub past: Vec<Option<Draft>>,
    pub future: Vec<Option<Draft>>,
}
impl History {
    pub fn push(&mut self, next: Draft, a: &Assembly) {
        if self.current.as_ref().map_or(&a.schedules, |d| &d.slots) == &next.slots
            && self.current.as_ref().map_or(&a.setup, |d| &d.setup) == &next.setup
        {
            return;
        }
        if self.past.len() == 64 {
            self.past.remove(0);
        }
        self.past.push(self.current.take());
        self.current = (next.slots != a.schedules || next.setup != a.setup).then_some(next);
        self.future.clear();
    }
    pub fn step(&mut self, redo: bool) {
        let (from, to) = if redo {
            (&mut self.future, &mut self.past)
        } else {
            (&mut self.past, &mut self.future)
        };
        if let Some(step) = from.pop() {
            to.push(std::mem::replace(&mut self.current, step));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scaffold::{self, Kind};
    use std::{fs, path::Path, process::Command};

    #[test]
    fn second_write_conflict_rolls_back_first() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let file = |name: &str| Change {
            path: root.join(name),
            root: root.clone(),
            before: "original".into(),
            after: "replacement".into(),
        };
        let plan = Plan {
            source: file("lib.rs"),
            manifest: Some(file("Cargo.toml")),
        };
        fs::write(root.join("Cargo.toml"), "original").unwrap();
        fs::write(root.join("lib.rs"), "external").unwrap();
        assert!(plan.apply().is_err());
        assert_eq!(
            fs::read_to_string(root.join("Cargo.toml")).unwrap(),
            "original"
        );
        assert_eq!(fs::read_to_string(root.join("lib.rs")).unwrap(), "external");
    }

    #[test]
    #[ignore = "builds an independent business workspace with Cargo"]
    fn generated_composition_runs() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let framework = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();
        fs::write(root.join("Cargo.toml"),format!("[workspace]\nresolver='3'\nmembers=[]\n[workspace.dependencies]\nsekaio={{path={framework:?},default-features=false}}\n")).unwrap();
        for (kind, name) in [
            (Kind::Application, "client"),
            (Kind::Core, "simulation"),
            (Kind::Plugin, "motion"),
        ] {
            scaffold::create(kind, &root, Path::new(""), name).unwrap();
        }
        let initial = Workspace::load(&root).unwrap();
        for (name, once) in [("Prepare", true), ("Physics", false), ("Unused", false)] {
            crate::definition::plan(&initial, "simulation", name, once)
                .unwrap()
                .commit()
                .unwrap();
        }
        let core = root.join("crates/simulation/src/lib.rs");
        let labels = fs::read_to_string(&core).unwrap();
        fs::write(
            &core,
            format!("{labels}\n#[derive(sekaio::Resource)] pub struct Config;\n"),
        )
        .unwrap();
        let w = Workspace::load(&root).unwrap();
        let a = &w.assemblies[0];
        assert_eq!(a.schedules, initial.assemblies[0].schedules);
        let mut d = Draft::new(a);
        for (name, slot) in [
            ("Prepare", None),
            ("Physics", None),
            ("run_motion", Some(5)),
        ] {
            let id = w.definitions.iter().position(|x| x.name == name).unwrap();
            d.add(
                bindings::resolve(&w, &a.package, &a.file, id).unwrap(),
                id,
                slot,
            )
            .unwrap();
        }
        d.shift(5, 4, true).unwrap();
        d.setup.driver = Some(60);
        d.setup.resources.push("::simulation::Config".into());
        d.plan(&w, a).unwrap().apply().unwrap();
        let updated = Workspace::load(&root).unwrap();
        assert_eq!(updated.usages.paths[0].len(), 3);
        assert_eq!(updated.assemblies[0].setup, d.setup);
        let config = updated
            .definitions
            .iter()
            .position(|d| d.name == "Config")
            .unwrap();
        assert_eq!(updated.usages.initializers[config], [0]);
        let declarations = fs::read_to_string(&core).unwrap();
        assert!(!declarations.contains("compose!") && !declarations.contains("add_schedule"));
        // Both builders link the same Core crate but install different schedules.
        let mut source = fs::read_to_string(&a.file).unwrap();
        assert!(!source.contains("derive("));
        source.push_str(
            "\npub use simulation::Config;\nsekaio::compose! { pub Other { schedules { ::simulation::Physics {} } } }\n",
        );
        fs::write(&a.file, source).unwrap();
        fs::write(
            root.join("apps/client/app/src/main.rs"),
            r#"fn main() {
    let mut app = client_compose::build_app();
    assert!(app.world().contains_resource::<client_compose::Config>());
    assert!(app.contains_schedule("simulation::Prepare"));
    assert!(app.contains_schedule("simulation::Physics"));
    assert!(!app.contains_schedule("simulation::Unused"));
    assert_eq!(app.schedule_snapshot().registered_systems, 1);
    app.tick();
    app.tick();
    let other = client_compose::Other::build();
    assert!(!other.contains_schedule("simulation::Prepare"));
    assert!(!other.contains_schedule("simulation::Unused"));
    assert!(other.contains_schedule("simulation::Physics"));
    assert_eq!(other.schedule_snapshot().registered_systems, 0);
}"#,
        )
        .unwrap();
        assert!(
            Command::new(env!("CARGO"))
                .current_dir(&root)
                .args(["run", "-q", "--offline", "-p", "client_app"])
                .env("CARGO_TARGET_DIR", root.join("target"))
                .status()
                .unwrap()
                .success()
        );
    }
}
