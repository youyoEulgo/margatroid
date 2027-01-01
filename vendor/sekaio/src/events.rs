use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::sync::{Arc, RwLock};

/// A notification delivered to all interested systems in the next tick.
pub trait Event: Send + Sync + 'static {
    #[cfg(feature = "inspector")]
    #[doc(hidden)]
    fn __sekaio_fields(&self) -> crate::Fields {
        Vec::new()
    }

    const REQUIRES_LISTENER: bool = true;
}

pub(crate) trait ErasedEvent: Send + Sync + 'static {
    #[cfg(feature = "inspector")]
    fn pending(&self) -> crate::PendingEvent;
    fn push_into(self: Box<Self>, registry: &mut EventReadStorageRegistry);
}

impl<E: Event> ErasedEvent for E {
    #[cfg(feature = "inspector")]
    fn pending(&self) -> crate::PendingEvent {
        crate::PendingEvent {
            name: std::any::type_name::<E>(),
            id: TypeId::of::<E>(),
        }
    }
    fn push_into(self: Box<Self>, registry: &mut EventReadStorageRegistry) {
        registry.push(*self);
    }
}

trait ErasedEventReadStorage: Any + Send + Sync + 'static {
    #[cfg(feature = "inspector")]
    fn len(&self) -> usize;
    #[cfg(feature = "inspector")]
    fn trace(&self, r: &crate::Renderers, out: &mut crate::TraceBuilder) -> Option<()>;
    fn required_name(&self) -> Option<&'static str>;
    #[cfg(feature = "inspector")]
    fn inspect(&self, r: &crate::Renderers, out: &mut Vec<crate::ValueInfo>);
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
    #[cfg(feature = "inspector")]
    fn inspect(&self, r: &crate::Renderers, out: &mut Vec<crate::ValueInfo>) {
        out.extend(self.events.iter().map(|v| r.value(v, E::__sekaio_fields)));
    }
    #[cfg(feature = "inspector")]
    fn len(&self) -> usize {
        self.events.len()
    }
    #[cfg(feature = "inspector")]
    fn trace(&self, r: &crate::Renderers, out: &mut crate::TraceBuilder) -> Option<()> {
        for event in &self.events {
            out.delivered(r.value(event, E::__sekaio_fields))?;
        }
        Some(())
    }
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
    #[cfg(feature = "inspector")]
    pub(crate) fn inspect(&self, r: &crate::Renderers) -> Vec<crate::ValueInfo> {
        let mut values = Vec::new();
        for id in &self.active {
            self.storages[id].inspect(r, &mut values);
        }
        values
    }
    #[cfg(feature = "inspector")]
    pub(crate) fn occurrences(&self, id: &TypeId) -> usize {
        self.storages.get(id).map_or(0, |storage| storage.len())
    }
    #[cfg(feature = "inspector")]
    pub(crate) fn count(&self) -> usize {
        self.active.iter().map(|id| self.storages[id].len()).sum()
    }
    #[cfg(feature = "inspector")]
    pub(crate) fn trace(&self, r: &crate::Renderers, out: &mut crate::TraceBuilder) -> Option<()> {
        for id in &self.active {
            self.storages[id].trace(r, out)?;
        }
        Some(())
    }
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
    pub pending_event_count: usize,
}

pub struct EventQueue {
    #[cfg(feature = "inspector")]
    pub(crate) flow: crate::FlowSource,
    queued: Vec<Box<dyn ErasedEvent>>,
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
}

impl EventQueue {
    #[cfg(feature = "inspector")]
    pub(crate) fn pending(&self) -> impl Iterator<Item = crate::PendingEvent> + '_ {
        self.queued.iter().map(|q| q.pending())
    }
    pub(crate) fn new() -> Self {
        Self {
            #[cfg(feature = "inspector")]
            flow: Default::default(),
            queued: Vec::new(),
            snapshot: EventSnapshot::default(),
        }
    }

    pub fn snapshot(&self) -> EventSnapshot {
        self.snapshot.clone()
    }

    pub(crate) fn pull_events(&mut self, ready: &mut Vec<Box<dyn ErasedEvent>>) {
        // Freeze the batch under the queue lock. Dispatch and Drop happen after unlock.
        debug_assert!(ready.is_empty());
        std::mem::swap(&mut self.queued, ready);
        self.snapshot.pending_event_count = 0;
        self.snapshot.total_delivered = self
            .snapshot
            .total_delivered
            .saturating_add(ready.len() as u64);
    }

    /// Enqueue for the next frame boundary, never the current frame.
    pub fn send_event<E: Event>(&mut self, event: E) {
        self.queued.push(Box::new(event));
        #[cfg(feature = "inspector")]
        self.flow.emitted(std::any::type_name::<E>());
        self.snapshot.pending_event_count = self.queued.len();
        self.snapshot.total_enqueued = self.snapshot.total_enqueued.saturating_add(1);
        self.snapshot.peak_event_count = self.snapshot.peak_event_count.max(self.queued.len());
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
