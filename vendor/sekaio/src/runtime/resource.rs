use std::sync::mpsc::{SyncSender, TrySendError};

use crate::{Event, EventEmitter, Resource, World};

use super::RuntimeError;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuntimeMode {
    FixedFrame,
    EventDriven,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuntimeState {
    Working,
    Sleeping,
    Closed,
}

#[derive(Clone)]
pub struct RuntimeHandle {
    wake_sender: SyncSender<()>,
}

impl RuntimeHandle {
    pub fn new(wake_sender: SyncSender<()>) -> Self {
        Self { wake_sender }
    }

    /// Wake the driver without adding an event. Multiple wakeups may coalesce.
    ///
    /// # Panics
    /// Panics if the driver has already been dropped.
    pub fn wake(&self) {
        match self.wake_sender.try_send(()) {
            Ok(()) | Err(TrySendError::Full(())) => {}
            Err(TrySendError::Disconnected(())) => RuntimeError::WakeChannelDisconnected.panic(),
        }
    }
}

impl Resource for RuntimeHandle {}

#[derive(Clone)]
pub struct RuntimeEventSender {
    emitter: EventEmitter,
    runtime: RuntimeHandle,
}

impl RuntimeEventSender {
    fn new(emitter: EventEmitter, runtime: RuntimeHandle) -> Self {
        Self { emitter, runtime }
    }

    /// Queue an event and wake the driver. Finish producers before dropping the driver.
    ///
    /// # Panics
    /// Panics if the driver has already been dropped.
    pub fn send_event<E: Event>(&self, event: E) {
        self.emitter.emit_event(event);
        self.runtime.wake();
    }
}

/// Event delivery for a World with an installed runtime. Unlike `World::emit_event`,
/// these send operations also wake a sleeping driver.
pub trait WorldEventExt {
    /// Panics if the World has no runtime handle.
    fn event_sender(&self) -> RuntimeEventSender;
    /// Panics if no runtime is installed or the driver has been dropped.
    fn send_event<E: Event>(&self, event: E);
}

impl WorldEventExt for World {
    fn event_sender(&self) -> RuntimeEventSender {
        let handle = self
            .get_resource::<RuntimeHandle>()
            .unwrap_or_else(|| RuntimeError::RuntimeMissing.panic())
            .clone();
        RuntimeEventSender::new(self.event_emitter(), handle)
    }

    fn send_event<E: Event>(&self, event: E) {
        self.event_sender().send_event(event);
    }
}
