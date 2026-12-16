use address::{Address, AddressError, WorldAddressExt};
use core_plugin::{Component, World};

struct Domain;
impl Component for Domain {}

#[test]
fn queries_validate_input_with_and_without_a_registry() {
    let mut world = World::new();
    let unrelated = world.spawn();
    world.insert_component(unrelated, Domain);
    assert!(!world.address_exists("/workspace/search").unwrap());
    assert!(matches!(
        world.entity_by_address("/workspace/search"),
        Err(AddressError::EntityMissing)
    ));
    assert!(matches!(
        world.address_exists("bad"),
        Err(AddressError::InvalidNodePath)
    ));
    assert!(matches!(
        world.entity_by_address("bad"),
        Err(AddressError::InvalidNodePath)
    ));
    let target = world.spawn();
    assert!(matches!(
        world.register_address(target, "bad"),
        Err(AddressError::InvalidNodePath)
    ));
    let address = world.register_address(target, "/workspace/search").unwrap();
    assert_eq!(address.as_str(), "/workspace/search");
    assert_eq!(address.entity(), target);
    assert!(world.insert_component(target, address));
    world.insert_component(target, Domain);
    assert!(world.address_exists("/workspace/search").unwrap());
    assert!(matches!(
        world.address_index().resolve("bad"),
        Err(AddressError::InvalidNodePath)
    ));
    assert_eq!(
        world.entity_by_address("/workspace/search").unwrap(),
        target
    );
}

#[test]
fn detached_and_mounted_registrations_reserve_both_keys() {
    let mut world = World::new();
    let first = world.spawn();
    let second = world.spawn();
    let address = world.register_address(first, "/a").unwrap();
    for (entity, path) in [(first, "/a"), (first, "/b"), (second, "/a")] {
        assert!(matches!(
            world.register_address(entity, path),
            Err(AddressError::DuplicateAddress)
        ));
    }
    assert_eq!(world.entity_by_address("/a").unwrap(), first);
    let other = world.register_address(second, "/b").unwrap();
    assert!(world.insert_component(first, address));
    assert!(matches!(
        world.register_address(first, "/c"),
        Err(AddressError::DuplicateAddress)
    ));
    let removed = world.remove_component::<Address>(first).unwrap();
    assert!(world.address_exists("/a").unwrap());
    drop(removed);
    assert!(!world.address_exists("/a").unwrap());
    assert_eq!(world.entity_by_address("/b").unwrap(), other.entity());
    drop(world.register_address(first, "/a").unwrap());
}

#[test]
fn shared_index_observes_registration_and_rollback_across_threads() {
    let mut world = World::new();
    let index = world.address_index();
    assert!(std::sync::Arc::ptr_eq(&index, &world.address_index()));
    let entity = world.spawn();
    let address = world.register_address(entity, "/a").unwrap();
    std::thread::spawn(move || {
        assert_eq!(index.resolve("/a").unwrap(), entity);
        drop(address);
        assert!(matches!(
            index.resolve("/a"),
            Err(AddressError::EntityMissing)
        ));
    })
    .join()
    .unwrap();
    assert!(!world.address_exists("/a").unwrap());
    drop(world.register_address(entity, "/a").unwrap());
}

#[test]
fn failed_mount_releases_old_generation_without_touching_new_one() {
    let mut world = World::new();
    let old = world.spawn();
    let pending = world.register_address(old, "/old").unwrap();
    assert!(world.despawn(old));
    let new = world.spawn();
    assert_eq!(old.index(), new.index());
    assert!(matches!(
        world.register_address(old, "/stale"),
        Err(AddressError::EntityMissing)
    ));
    let current = world.register_address(new, "/new").unwrap();
    assert!(!world.insert_component(old, pending));
    assert!(!world.address_exists("/old").unwrap());
    assert_eq!(world.entity_by_address("/new").unwrap(), current.entity());
}

#[test]
fn detached_address_does_not_keep_the_world_index_alive() {
    let mut world = World::new();
    let entity = world.spawn();
    let address = world.register_address(entity, "/").unwrap();
    let weak = std::sync::Arc::downgrade(&world.address_index());
    drop(world);
    assert!(weak.upgrade().is_none());
    drop(address);
}

#[test]
fn despawn_and_index_reuse_preserve_full_entity_generation() {
    let mut world = World::new();
    let original = world.spawn();
    let address = world
        .register_address(original, "/workspace/example")
        .unwrap();
    assert!(world.insert_component(original, address));
    let held = world.entity_by_address("/workspace/example").unwrap();
    assert!(world.despawn(original));
    assert!(matches!(
        world.entity_by_address("/workspace/example"),
        Err(AddressError::EntityMissing)
    ));
    let replacement = world.spawn();
    assert_eq!(held.index(), replacement.index());
    assert_ne!(held.generation(), replacement.generation());
    assert!(!world.is_alive(held));
    assert!(!world.address_exists("/workspace/example").unwrap());
    let address = world
        .register_address(replacement, "/workspace/example")
        .unwrap();
    assert!(world.insert_component(replacement, address));
    assert_eq!(
        world.entity_by_address("/workspace/example").unwrap(),
        replacement
    );
    assert!(world.get_component::<Address>(held).is_none());
}
