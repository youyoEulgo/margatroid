use std::any::{type_name, TypeId};
use std::sync::{Arc, RwLock};

use crate::component::ComponentRegistry;
use crate::entity::EntityAllocator;
use crate::events::{ErasedEvent, EventReadStorageRegistry};
use crate::query::Query;
use crate::resource::ResourceRegistry;
use crate::{
    Component, Entity, Event, EventEmitter, EventQueue, EventReader, EventSnapshot, QueryResult,
    Resource, System,
};

pub struct World {
    entities: EntityAllocator,
    components: ComponentRegistry,
    resources: ResourceRegistry,
    query: Query,
    event_queue: Arc<RwLock<EventQueue>>,
    ready_events: Vec<Box<dyn ErasedEvent>>,
    event_registry: EventReadStorageRegistry,
    system_reads: Option<Arc<[TypeId]>>,
}

impl World {
    pub fn new() -> Self {
        Self {
            entities: EntityAllocator::new(),
            components: ComponentRegistry::new(),
            resources: ResourceRegistry::new(),
            query: Query::new(),
            event_queue: Arc::new(RwLock::new(EventQueue::new())),
            ready_events: Vec::new(),
            event_registry: EventReadStorageRegistry::new(),
            system_reads: None,
        }
    }

    pub fn spawn(&mut self) -> Entity {
        self.entities.allocate()
    }

    pub fn despawn(&mut self, entity: Entity) -> bool {
        if !self.entities.is_alive(entity) {
            return false;
        }
        self.components.remove_entity(entity);
        self.entities.release(entity)
    }

    pub fn is_alive(&self, entity: Entity) -> bool {
        self.entities.is_alive(entity)
    }

    pub fn entity_count(&self) -> usize {
        self.entities.len()
    }

    pub(crate) fn entity_iter(&self) -> impl Iterator<Item = Entity> + '_ {
        self.entities.iter_alive()
    }

    pub fn insert_component<C: Component>(&mut self, entity: Entity, component: C) -> bool {
        if !self.entities.is_alive(entity) {
            return false;
        }
        self.components.insert(entity, component);
        true
    }

    pub fn get_component<C: Component>(&self, entity: Entity) -> Option<&C> {
        self.entities
            .is_alive(entity)
            .then(|| self.components.get(entity))
            .flatten()
    }

    pub fn get_component_mut<C: Component>(&mut self, entity: Entity) -> Option<&mut C> {
        self.entities
            .is_alive(entity)
            .then(|| self.components.get_mut(entity))
            .flatten()
    }

    pub fn remove_component<C: Component>(&mut self, entity: Entity) -> Option<C> {
        self.entities
            .is_alive(entity)
            .then(|| self.components.remove(entity))
            .flatten()
    }

    pub fn contains_component<C: Component>(&self, entity: Entity) -> bool {
        self.entities.is_alive(entity) && self.components.contains::<C>(entity)
    }

    pub(crate) fn query_iter<C: Component>(&self) -> impl Iterator<Item = (&Entity, &C)> {
        self.components.iter::<C>()
    }

    pub fn query_with<C: Component>(&self) -> QueryResult<'_> {
        self.query.with::<C>(self)
    }

    pub fn query_without<C: Component>(&self) -> QueryResult<'_> {
        self.query.without::<C>(self)
    }

    pub fn insert_resource<R: Resource>(&mut self, resource: R) {
        self.resources.insert(resource);
    }

    pub fn get_resource<R: Resource>(&self) -> Option<&R> {
        self.resources.get()
    }

    pub fn get_resource_mut<R: Resource>(&mut self) -> Option<&mut R> {
        self.resources.get_mut()
    }

    pub fn remove_resource<R: Resource>(&mut self) -> Option<R> {
        self.resources.remove()
    }

    pub fn contains_resource<R: Resource>(&self) -> bool {
        self.resources.contains::<R>()
    }

    pub fn emit_event<E: Event>(&self, event: E) {
        self.event_queue
            .write()
            .expect("event queue lock poisoned")
            .send_event(event);
    }

    pub fn event_emitter(&self) -> EventEmitter {
        EventEmitter::new(Arc::clone(&self.event_queue))
    }

    pub fn emit_event_after<E: Event>(&self, event: E, delay: u64) {
        self.event_queue
            .write()
            .expect("event queue lock poisoned")
            .send_event_after(event, delay);
    }

    pub fn event_reader<E: Event>(&self) -> EventReader<'_, E> {
        if let Some(types) = &self.system_reads {
            assert!(
                types.contains(&TypeId::of::<E>()),
                "undeclared event input: {}",
                type_name::<E>()
            );
        }
        self.event_registry.reader()
    }

    pub(crate) fn active_events(&self) -> &[TypeId] {
        &self.event_registry.active
    }

    pub(crate) fn required_event_name(&self, id: &TypeId) -> Option<&'static str> {
        self.event_registry.required_name(id)
    }

    pub(crate) fn run_system(&mut self, system: &mut dyn System, reads: Arc<[TypeId]>) {
        struct Scope<'a> {
            world: &'a mut World,
            previous: Option<Arc<[TypeId]>>,
        }
        impl Drop for Scope<'_> {
            fn drop(&mut self) {
                self.world.system_reads = self.previous.take();
            }
        }
        let previous = self.system_reads.replace(reads);
        let scope = Scope {
            world: self,
            previous,
        };
        system.run(scope.world);
    }

    pub fn event_snapshot(&self) -> EventSnapshot {
        self.event_queue
            .read()
            .expect("event queue lock poisoned")
            .snapshot()
    }

    pub fn fast_forward_events(&self) {
        self.event_queue
            .write()
            .expect("event queue lock poisoned")
            .fast_forward();
    }

    pub fn advance_event_frame(&mut self) {
        assert!(
            self.system_reads.is_none(),
            "cannot advance event frame inside a system"
        );
        self.tick();
    }

    pub(crate) fn tick(&mut self) {
        {
            let mut queue = self.event_queue.write().expect("event queue lock poisoned");
            queue.pull_events(&mut self.ready_events);
        }
        // Old events may emit from Drop. Freeze this frame before running destructors.
        self.event_registry.clear();
        for event in self.ready_events.drain(..) {
            event.push_into(&mut self.event_registry);
        }
    }
}

impl Default for World {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drop_can_emit_without_reentering_the_queue_lock_or_the_current_frame() {
        struct Notice(u32);
        impl Event for Notice {}
        struct OnDrop(EventEmitter, Arc<RwLock<EventQueue>>);
        impl Event for OnDrop {}
        impl Drop for OnDrop {
            fn drop(&mut self) {
                // Fail immediately instead of hanging on a lock regression.
                assert!(self.1.try_write().is_ok());
                self.0.emit_event(Notice(2));
                self.0.emit_event_after(Notice(3), 1);
            }
        }
        let mut world = World::new();
        world.emit_event(OnDrop(world.event_emitter(), world.event_queue.clone()));
        world.tick();
        world.emit_event(Notice(1));
        for expected in 1..=3 {
            world.tick();
            let values: Vec<_> = world
                .event_reader::<Notice>()
                .into_iter()
                .map(|v| v.0)
                .collect();
            assert_eq!(values, [expected]);
            assert_eq!(
                world.event_snapshot().normal_event_count,
                3 - expected as usize
            );
        }
    }

    #[derive(Debug, PartialEq)]
    struct Health(u32);
    impl Component for Health {}

    struct Selected;
    impl Component for Selected {}

    struct Config(u32);
    impl Resource for Config {}

    #[test]
    fn entity_component_and_resource_operations_round_trip() {
        let mut world = World::new();
        let entity = world.spawn();
        assert!(world.insert_component(entity, Health(10)));
        world.insert_resource(Config(3));

        world.get_component_mut::<Health>(entity).unwrap().0 += 1;
        world.get_resource_mut::<Config>().unwrap().0 += 1;

        assert_eq!(world.get_component::<Health>(entity), Some(&Health(11)));
        assert_eq!(world.get_resource::<Config>().unwrap().0, 4);
        assert!(world.despawn(entity));
        assert!(!world.is_alive(entity));
        assert!(world.get_component::<Health>(entity).is_none());
    }

    #[test]
    fn query_filters_entities_and_releases_the_world_borrow() {
        let mut world = World::new();
        let selected = world.spawn();
        world.insert_component(selected, Health(1));
        world.insert_component(selected, Selected);
        let other = world.spawn();
        world.insert_component(other, Health(2));

        let entities = world.query_with::<Health>().with::<Selected>().result();
        world.get_component_mut::<Health>(entities[0]).unwrap().0 = 9;

        assert_eq!(entities, [selected]);
        assert_eq!(world.get_component::<Health>(selected), Some(&Health(9)));
    }

    #[test]
    fn query_without_starts_from_all_alive_entities() {
        let mut world = World::new();
        let with_health = world.spawn();
        world.insert_component(with_health, Health(1));
        let without_health = world.spawn();

        assert_eq!(world.query_without::<Health>().result(), [without_health]);
    }
}
