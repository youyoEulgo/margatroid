use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use sekaio::Component;

/// Maps wrapper aliases to script paths and publishes changes to the owner's observer.
#[derive(Clone, Component)]
pub struct Wrappers {
    entries: BTreeMap<String, PathBuf>,
    updates: crate::WrapperChanged,
}

impl Wrappers {
    pub fn new(updates: crate::WrapperChanged) -> Self {
        Self {
            entries: BTreeMap::new(),
            updates,
        }
    }
    pub fn publish_current(&self) {
        (self.updates)(
            self.entries
                .iter()
                .map(|(alias, path)| (alias.clone(), path.clone()))
                .collect(),
        );
    }

    pub fn get(&self, alias: &str) -> Option<&Path> {
        self.entries.get(alias).map(PathBuf::as_path)
    }

    pub fn insert(&mut self, alias: String, path: PathBuf) -> Option<PathBuf> {
        let changed = self.entries.get(&alias) != Some(&path);
        let previous = self.entries.insert(alias, path);
        if changed {
            self.publish_current();
        }
        previous
    }

    pub fn remove(&mut self, alias: &str) -> Option<PathBuf> {
        let previous = self.entries.remove(alias);
        if previous.is_some() {
            self.publish_current();
        }
        previous
    }

    pub fn iter(&self) -> impl Iterator<Item = (&String, &PathBuf)> {
        self.entries.iter()
    }
}

/// Tracks the selected wrapper alias and notifies the observer when it changes or is cleared.
#[derive(Clone, Component)]
pub struct SelectedWrapper {
    data: SelectedWrapperData,
    updates: crate::WrapperSelectionChanged,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectedWrapperData {
    pub alias: Option<String>,
}
impl std::ops::Deref for SelectedWrapper {
    type Target = SelectedWrapperData;
    fn deref(&self) -> &Self::Target {
        &self.data
    }
}
impl SelectedWrapper {
    pub fn new(alias: Option<String>, updates: crate::WrapperSelectionChanged) -> Self {
        Self {
            data: SelectedWrapperData { alias },
            updates,
        }
    }
    pub fn set(&mut self, alias: Option<String>) {
        if self.data.alias != alias {
            self.data.alias = alias;
            (self.updates)(self.data.alias.clone());
        }
    }
    pub fn publish_current(&self) {
        (self.updates)(self.data.alias.clone());
    }
}
impl PartialEq for Wrappers {
    fn eq(&self, other: &Self) -> bool {
        self.entries == other.entries
    }
}
impl Eq for Wrappers {}
impl PartialEq for SelectedWrapper {
    fn eq(&self, other: &Self) -> bool {
        self.data == other.data
    }
}
impl Eq for SelectedWrapper {}

impl std::fmt::Debug for Wrappers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Wrappers")
            .field("entries", &self.entries)
            .finish_non_exhaustive()
    }
}
impl std::fmt::Debug for SelectedWrapper {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SelectedWrapper")
            .field("data", &self.data)
            .finish_non_exhaustive()
    }
}
