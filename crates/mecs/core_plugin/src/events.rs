use std::any::{Any, TypeId};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, RwLock};

pub trait Event: Send + Sync + 'static {
    const REQUIRES_LISTENER: bool = true;
}

struct QueuedEvent {
    body: Box<dyn ErasedEvent>,
    remaining_delay_frames: u64,
}

pub(crate) trait ErasedEvent: Send + Sync + 'static {
    fn push_into(self: Box<Self>, registry: &mut EventReadStorageRegistry);
}

impl<E: Event> ErasedEvent for E {
    fn push_into(self: Box<Self>, registry: &mut EventReadStorageRegistry) {
        registry.push(*self);
    }
}

trait ErasedEventReadStorage: Any + Send + Sync + 'static {
    fn required_name(&self) -> Option<&'static str>;
    fn clear(&mut self);
    fn as_any(&self) -> &dyn Any;
    fn as_any_mut(&mut self) -> &mut dyn Any;
}

struct EventReadStorage<E: Event> {
    events: Vec<E>,
}

impl<E: Event> EventReadStorage<E> {
    fn new() -> Self {
        Self { events: Vec::new() }
    }

    fn push(&mut self, event: E) {
        self.events.push(event);
    }
}

impl<E: Event> ErasedEventReadStorage for EventReadStorage<E> {
    fn required_name(&self) -> Option<&'static str> {
        E::REQUIRES_LISTENER.then_some(std::any::type_name::<E>())
    }
    fn clear(&mut self) {
        self.events.clear();
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

pub(crate) struct EventReadStorageRegistry {
    pub(crate) active: Vec<TypeId>,
    storages: HashMap<TypeId, Box<dyn ErasedEventReadStorage>>,
}

impl EventReadStorageRegistry {
    pub(crate) fn required_name(&self, id: &TypeId) -> Option<&'static str> {
        self.storages.get(id)?.required_name()
    }
    pub(crate) fn new() -> Self {
        Self {
            active: Vec::new(),
            storages: HashMap::new(),
        }
    }

    pub(crate) fn reader<E: Event>(&self) -> EventReader<'_, E> {
        let events = self
            .storages
            .get(&TypeId::of::<E>())
            .map(|storage| {
                &storage
                    .as_any()
                    .downcast_ref::<EventReadStorage<E>>()
                    .expect("event storage type must match its TypeId")
                    .events[..]
            })
            .unwrap_or(&[]);
        EventReader { events }
    }

    fn push<E: Event>(&mut self, event: E) {
        let storage = self
            .storages
            .entry(TypeId::of::<E>())
            .or_insert_with(|| Box::new(EventReadStorage::<E>::new()));
        let storage = storage
            .as_any_mut()
            .downcast_mut::<EventReadStorage<E>>()
            .expect("event storage type must match its TypeId");
        if storage.events.is_empty() {
            self.active.push(TypeId::of::<E>());
        }
        storage.push(event);
    }

    pub(crate) fn clear(&mut self) {
        for id in self.active.drain(..) {
            self.storages.get_mut(&id).unwrap().clear();
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EventSnapshot {
    pub peak_event_count: usize,
    pub total_enqueued: u64,
    pub total_delivered: u64,
    pub normal_event_count: usize,
    pub nearest_normal_event_delay: Option<u64>,
}

pub struct EventQueue {
    queued: VecDeque<QueuedEvent>,
    snapshot: EventSnapshot,
}

#[derive(Clone)]
pub struct EventEmitter {
    queue: Arc<RwLock<EventQueue>>,
}

impl EventEmitter {
    pub(crate) fn new(queue: Arc<RwLock<EventQueue>>) -> Self {
        Self { queue }
    }

    pub fn emit_event<E: Event>(&self, event: E) {
        self.queue
            .write()
            .expect("event queue lock poisoned")
            .send_event(event);
    }

    pub fn emit_event_after<E: Event>(&self, event: E, delay: u64) {
        self.queue
            .write()
            .expect("event queue lock poisoned")
            .send_event_after(event, delay);
    }
}

impl EventQueue {
    pub(crate) fn new() -> Self {
        Self {
            queued: VecDeque::new(),
            snapshot: EventSnapshot::default(),
        }
    }

    pub fn snapshot(&self) -> EventSnapshot {
        self.snapshot.clone()
    }

    pub(crate) fn pull_events(&mut self, ready: &mut Vec<Box<dyn ErasedEvent>>) {
        self.snapshot.nearest_normal_event_delay = None;
        let count = self.queued.len();
        for _ in 0..count {
            let mut queued = self
                .queued
                .pop_front()
                .expect("event queue length must match its bounded iteration");
            if queued.remaining_delay_frames == 0 {
                ready.push(queued.body);
                self.snapshot.normal_event_count -= 1;
                self.snapshot.total_delivered = self.snapshot.total_delivered.saturating_add(1);
            } else {
                queued.remaining_delay_frames -= 1;
                if self
                    .snapshot
                    .nearest_normal_event_delay
                    .is_none_or(|nearest| queued.remaining_delay_frames < nearest)
                {
                    self.snapshot.nearest_normal_event_delay = Some(queued.remaining_delay_frames);
                }
                self.queued.push_back(queued);
            }
        }
    }

    pub fn send_event<E: Event>(&mut self, event: E) {
        self.send_event_after(event, 0);
    }

    pub fn send_event_after<E: Event>(&mut self, event: E, extra_delay_frames: u64) {
        self.queued.push_back(QueuedEvent {
            body: Box::new(event),
            remaining_delay_frames: extra_delay_frames,
        });
        self.snapshot.normal_event_count += 1;
        self.snapshot.total_enqueued = self.snapshot.total_enqueued.saturating_add(1);
        self.snapshot.peak_event_count = self.snapshot.peak_event_count.max(self.queued.len());
        if self
            .snapshot
            .nearest_normal_event_delay
            .is_none_or(|nearest| extra_delay_frames < nearest)
        {
            self.snapshot.nearest_normal_event_delay = Some(extra_delay_frames);
        }
    }

    pub(crate) fn fast_forward(&mut self) {
        let Some(nearest_delay) = self.snapshot.nearest_normal_event_delay else {
            return;
        };
        if nearest_delay == 0 {
            return;
        }
        for queued in &mut self.queued {
            queued.remaining_delay_frames -= nearest_delay;
        }
        self.snapshot.nearest_normal_event_delay = Some(0);
    }
}

pub struct EventReader<'a, E: Event> {
    events: &'a [E],
}

impl<E: Event> EventReader<'_, E> {
    pub fn len(&self) -> usize {
        self.events.len()
    }

    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }
}

impl<'a, E: Event> IntoIterator for EventReader<'a, E> {
    type Item = &'a E;
    type IntoIter = std::slice::Iter<'a, E>;

    fn into_iter(self) -> Self::IntoIter {
        self.events.iter()
    }
}

impl<'reader, 'storage, E: Event> IntoIterator for &'reader EventReader<'storage, E> {
    type Item = &'reader E;
    type IntoIter = std::slice::Iter<'reader, E>;

    fn into_iter(self) -> Self::IntoIter {
        self.events.iter()
    }
}
