mod components;
mod error;
mod handler;
pub mod types;

use std::sync::Arc;

use sekaio::{Entity, Resource, World};

pub use components::{Address, AddressIndex};
pub use error::AddressError;
pub use handler::{query_resources, resolve_file};
pub use types::{ParsedAddress, ResourceFile, ResourceQuery, ResourceRoots};

/// Shares the World's address index for entity registration and lookup.
#[derive(Resource)]
struct AddressRegistry(Arc<AddressIndex>);

pub trait WorldAddressExt {
    fn register_address(&mut self, entity: Entity, address: &str) -> Result<Address, AddressError>;
    fn address_index(&mut self) -> Arc<AddressIndex>;
    fn entity_by_address(&self, address: &str) -> Result<Entity, AddressError>;
    fn address_exists(&self, address: &str) -> Result<bool, AddressError>;
}

impl WorldAddressExt for World {
    fn register_address(&mut self, entity: Entity, address: &str) -> Result<Address, AddressError> {
        let address = Address::validate(address)?;
        if !self.is_alive(entity) {
            return Err(AddressError::EntityMissing);
        }
        self.address_index().register(entity, address)
    }

    fn address_index(&mut self) -> Arc<AddressIndex> {
        if let Some(registry) = self.get_resource::<AddressRegistry>() {
            return registry.0.clone();
        }
        let index = Arc::new(AddressIndex::new());
        self.insert_resource(AddressRegistry(index.clone()));
        index
    }

    fn entity_by_address(&self, address: &str) -> Result<Entity, AddressError> {
        match self.get_resource::<AddressRegistry>() {
            Some(registry) => registry.0.resolve(address),
            None => {
                Address::validate(address)?;
                Err(AddressError::EntityMissing)
            }
        }
    }

    fn address_exists(&self, address: &str) -> Result<bool, AddressError> {
        match self.entity_by_address(address) {
            Ok(_) => Ok(true),
            Err(AddressError::EntityMissing) => Ok(false),
            Err(error) => Err(error),
        }
    }
}
