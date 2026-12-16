use std::collections::HashMap;
use std::sync::{Arc, RwLock, Weak};

use core_plugin::{Component, Entity};

use crate::AddressError;

/// Owns one registration, including while detached from the World.
///
/// ```compile_fail
/// fn require_clone<T: Clone>() {}
/// require_clone::<address::Address>();
/// ```
#[derive(Debug)]
pub struct Address {
    value: Arc<str>,
    entity: Entity,
    index: Weak<AddressIndex>,
}

impl Address {
    pub fn validate(value: &str) -> Result<&str, AddressError> {
        if !value.starts_with('/')
            || value.contains(['\\', ':'])
            || value.chars().any(char::is_control)
            || (value != "/"
                && value[1..]
                    .split('/')
                    .any(|segment| segment.is_empty() || matches!(segment, "." | "..")))
        {
            return Err(AddressError::InvalidNodePath);
        }
        Ok(value)
    }

    pub fn as_str(&self) -> &str {
        &self.value
    }

    pub fn entity(&self) -> Entity {
        self.entity
    }
}

impl Component for Address {}

impl Drop for Address {
    fn drop(&mut self) {
        let Some(index) = self.index.upgrade() else {
            return;
        };
        let mut entries = index.entries.write().unwrap_or_else(|e| e.into_inner());
        if entries.by_address.get(&self.value) == Some(&self.entity)
            && entries.by_entity.get(&self.entity) == Some(&self.value)
        {
            entries.by_address.remove(&self.value);
            entries.by_entity.remove(&self.entity);
        }
    }
}

#[derive(Default)]
struct Entries {
    by_address: HashMap<Arc<str>, Entity>,
    by_entity: HashMap<Entity, Arc<str>>,
}

/// Shared read access to registrations in one World.
pub struct AddressIndex {
    entries: RwLock<Entries>,
}

impl AddressIndex {
    pub(super) fn new() -> Self {
        Self {
            entries: RwLock::default(),
        }
    }

    pub(super) fn register(
        self: &Arc<Self>,
        entity: Entity,
        address: &str,
    ) -> Result<Address, AddressError> {
        let mut entries = self.entries.write().unwrap_or_else(|e| e.into_inner());
        if entries.by_address.contains_key(address) || entries.by_entity.contains_key(&entity) {
            return Err(AddressError::DuplicateAddress);
        }
        let value: Arc<str> = Arc::from(address);
        entries.by_address.insert(value.clone(), entity);
        entries.by_entity.insert(entity, value.clone());
        Ok(Address {
            value,
            entity,
            index: Arc::downgrade(self),
        })
    }

    pub fn resolve(&self, address: &str) -> Result<Entity, AddressError> {
        let address = Address::validate(address)?;
        let entries = self.entries.read().unwrap_or_else(|e| e.into_inner());
        entries
            .by_address
            .get(address)
            .copied()
            .ok_or(AddressError::EntityMissing)
    }
}
