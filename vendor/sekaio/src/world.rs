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

/// Owns the entities, components, resources and event queues of one application.
pub struct World {
    #[cfg(feature = "inspector")]
    flow: crate::FlowSource,
    #[cfg(feature = "inspector")]
    renderers: crate::Renderers,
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
        let queue = EventQueue::new();
        Self {
            #[cfg(feature = "inspector")]
            flow: queue.flow.clone(),
            #[cfg(feature = "inspector")]
            renderers: Default::default(),
            entities: EntityAllocator::new(),
            components: ComponentRegistry::new(),
            resources: ResourceRegistry::new(),
            query: Query::new(),
            event_queue: Arc::new(RwLock::new(queue)),
            ready_events: Vec::new(),
            event_registry: EventReadStorageRegistry::new(),
            system_reads: None,
        }
    }

    #[cfg(feature = "inspector")]
    pub fn flow_source(&self) -> crate::FlowSource {
        self.flow.clone()
    }

    /// Clone the optional executor observer at a safe World boundary.
    #[cfg(feature = "inspector")]
    pub fn task_source(&self) -> Option<crate::TaskSource> {
        self.resources
            .tasks
            .as_ref()
            .map(|(_, source)| source.clone())
    }

    /// Register a concrete generic instantiation or a handwritten Inspect implementation.
    #[cfg(feature = "inspector")]
    pub fn inspect_type<T: crate::Inspect + 'static>(&mut self) {
        self.renderers.register::<T>();
    }

    #[cfg(feature = "inspector")]
    pub(crate) fn inspect(&self, plan: &crate::schedule::SchedulePlan) -> crate::FrameInspection {
        // Never call user renderers under the queue lock (they may emit events).
        let entities = self
            .entity_iter()
            .map(|id| self.components.inspect(id, &self.renderers))
            .collect();
        let resources = self.resources.inspect(&self.renderers);
        let delivered = self.event_registry.inspect(&self.renderers);
        let (events, pending) = {
            let queue = self.event_queue.read().expect("event queue lock poisoned");
            (queue.snapshot(), queue.pending().collect::<Vec<_>>())
        };
        let mut next_tick = Vec::new();
        plan.predict(
            pending.iter().map(|e| e.id).collect(),
            |schedule, index, name| {
                next_tick.push(crate::SystemSlot {
                    schedule: schedule.into(),
                    index,
                    name,
                });
            },
        );
        crate::FrameInspection {
            schedule: plan.snapshot,
            entities,
            resources,
            delivered,
            events,
            pending,
            executed: plan.executed.clone(),
            next_tick,
        }
    }

    #[cfg(feature = "inspector")]
    pub(crate) fn inspect_tick(
        &self,
        plan: &crate::schedule::SchedulePlan,
        remaining: usize,
    ) -> crate::TickInspection {
        let mut builder = Some(crate::TraceBuilder {
            remaining,
            trace: Default::default(),
        });
        let mut types = std::collections::HashSet::new();
        let pending = {
            let queue = self.event_queue.read().expect("event queue lock poisoned");
            for event in queue.pending() {
                types.insert(event.id);
                if let Some(b) = &mut builder {
                    if b.pending(event.name).is_none() {
                        builder = None;
                    }
                }
            }
            queue.snapshot().pending_event_count
        };
        let pending_types = types.len();
        let expected = plan.predict(types, |schedule, index, name| {
            if let Some(b) = &mut builder {
                let slot = crate::SystemSlot {
                    schedule: schedule.into(),
                    index,
                    name,
                };
                if b.slot(&slot).is_some() {
                    b.trace.next_tick.push(slot);
                } else {
                    builder = None;
                }
            }
        });
        let trace = builder.and_then(|mut b| {
            for execution in &plan.executed {
                b.slot(&execution.system)?;
            }
            self.event_registry.trace(&self.renderers, &mut b)?;
            b.trace.executed.clone_from(&plan.executed);
            Some(Arc::new(b.trace))
        });
        crate::TickInspection {
            schedule: plan.snapshot,
            entities: self.entity_count(),
            events: self.event_registry.count(),
            event_types: self.active_events().len(),
            pending,
            pending_types,
            expected,
            slowest: plan
                .executed
                .iter()
                .map(|e| e.elapsed)
                .max()
                .unwrap_or_default(),
            trace,
        }
    }

    /// Allocate a live entity with no components.
    pub fn spawn(&mut self) -> Entity {
        self.entities.allocate()
    }

    /// Remove a live entity and its components. Return `false` for a stale handle.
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

    /// Insert or replace a component. Return `false` if the entity is not alive.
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

    /// Insert or replace the resource of type `R`.
    pub fn insert_resource<R: Resource>(&mut self, resource: R) {
        #[cfg(feature = "inspector")]
        let resource = {
            let mut resource = resource;
            resource.__sekaio_attach_flow(&self.flow);
            resource
        };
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

    /// Queue a notification for the next tick. This does not wake a sleeping runtime.
    pub fn emit_event<E: Event>(&self, event: E) {
        self.event_queue
            .write()
            .expect("event queue lock poisoned")
            .send_event(event);
    }

    pub fn event_emitter(&self) -> EventEmitter {
        EventEmitter::new(Arc::clone(&self.event_queue))
    }

    /// Borrow this tick’s batch of `E` without consuming it.
    ///
    /// # Panics
    /// Panics inside a system that did not declare `E` as an input.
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

    pub(crate) fn run_system(
        &mut self,
        system: &mut dyn System,
        reads: Arc<[TypeId]>,
        #[cfg(feature = "inspector")] info: &crate::SystemInfo,
    ) {
        struct Scope<'a> {
            world: &'a mut World,
            previous: Option<Arc<[TypeId]>>,
        }
        impl Drop for Scope<'_> {
            fn drop(&mut self) {
                self.world.system_reads = self.previous.take();
            }
        }
        #[cfg(feature = "inspector")]
        for (id, &event) in reads.iter().zip(&info.inputs) {
            let count = self.event_registry.occurrences(id);
            if count != 0 {
                self.flow.activated(event, info.name, count as u64);
            }
        }
        let previous = self.system_reads.replace(reads);
        let scope = Scope {
            world: self,
            previous,
        };
        #[cfg(feature = "inspector")]
        scope
            .world
            .flow_source()
            .system(info.name, || system.run(scope.world));
        #[cfg(not(feature = "inspector"))]
        system.run(scope.world);
    }

    pub fn event_snapshot(&self) -> EventSnapshot {
        self.event_queue
            .read()
            .expect("event queue lock poisoned")
            .snapshot()
    }

    /// Advance events without running schedules. Normally use [`crate::App::tick`] instead.
    ///
    /// # Panics
    /// Panics if called from a running system.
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
                self.0.emit_event(Notice(3));
            }
        }
        let mut world = World::new();
        world.emit_event(OnDrop(world.event_emitter(), world.event_queue.clone()));
        world.tick();
        world.emit_event(Notice(1));
        for (expected, pending) in [(vec![1], 2), (vec![2, 3], 0), (vec![], 0)] {
            world.tick();
            let values: Vec<_> = world
                .event_reader::<Notice>()
                .into_iter()
                .map(|v| v.0)
                .collect();
            assert_eq!(values, expected);
            assert_eq!(world.event_snapshot().pending_event_count, pending);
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
