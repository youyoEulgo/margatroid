use std::sync::mpsc::{Receiver, SyncSender, TrySendError};
use std::time::Duration;

use sekaio_core::{App, Event, EventEmitter, EventSnapshot, Resource};

use std::sync::Mutex;

use crate::RuntimeError;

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
    pub(crate) wake_sender: SyncSender<()>,
}

impl RuntimeHandle {
    pub(crate) fn new(wake_sender: SyncSender<()>) -> Self {
        Self { wake_sender }
    }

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
    pub(crate) fn new(emitter: EventEmitter, runtime: RuntimeHandle) -> Self {
        Self { emitter, runtime }
    }

    pub fn send_event<E: Event>(&self, event: E) {
        self.emitter.emit_event(event);
        self.runtime.wake();
    }
}

#[cfg(feature = "inspector")]
use crate::inspector::Action;

pub(crate) struct RuntimeControl {
    #[cfg(feature = "inspector")]
    pub(crate) inspector: Option<crate::inspector::Port>,
    mode: RuntimeMode,
    frame_rate: Option<u64>,
    wake_receiver: Mutex<Option<Receiver<()>>>,
    event_snapshot: EventSnapshot,
}

impl RuntimeControl {
    pub(crate) fn new(
        mode: RuntimeMode,
        frame_rate: Option<u64>,
        wake_receiver: Receiver<()>,
        event_snapshot: EventSnapshot,
    ) -> Self {
        Self {
            #[cfg(feature = "inspector")]
            inspector: None,
            mode,
            frame_rate,
            wake_receiver: Mutex::new(Some(wake_receiver)),
            event_snapshot,
        }
    }

    #[inline]
    fn tick(&self, app: &mut App) {
        #[cfg(feature = "inspector")]
        if let Some(port) = &self.inspector {
            return port.tick(app);
        }
        app.tick();
    }

    pub(crate) fn frame_duration(&self) -> Option<Duration> {
        self.frame_rate
            .map(|rate| Duration::from_secs_f64(1.0 / rate as f64))
    }

    fn sync_event_snapshot(&mut self, app: &App) {
        self.event_snapshot = app.world().event_snapshot();
    }

    fn status(&self) -> RuntimeState {
        match self.mode {
            RuntimeMode::FixedFrame => RuntimeState::Working,
            RuntimeMode::EventDriven if self.event_snapshot.pending_event_count > 0 => {
                RuntimeState::Working
            }
            RuntimeMode::EventDriven => RuntimeState::Sleeping,
        }
    }

    pub(crate) fn wait(wake_receiver: &Receiver<()>) {
        wake_receiver
            .recv()
            .unwrap_or_else(|_| RuntimeError::WakeChannelDisconnected.panic());
    }

    pub(crate) fn run_until(&mut self, app: &mut App, should_stop: impl Fn() -> bool) {
        if should_stop() {
            return;
        }
        let wake_receiver = self
            .wake_receiver
            .lock()
            .expect("runtime wake receiver lock poisoned")
            .take()
            .expect("runtime wake receiver must be available before running");
        match self.mode {
            RuntimeMode::FixedFrame => self.run_fixed_frame(app, &wake_receiver, &should_stop),
            RuntimeMode::EventDriven => self.run_event_driven(app, &wake_receiver, &should_stop),
        }
        *self
            .wake_receiver
            .lock()
            .expect("runtime wake receiver lock poisoned") = Some(wake_receiver);
    }

    fn run_fixed_frame(
        &mut self,
        app: &mut App,
        wake_receiver: &Receiver<()>,
        should_stop: &impl Fn() -> bool,
    ) {
        let frame_duration = self
            .frame_duration()
            .expect("fixed-frame runtime must have a frame rate");
        #[cfg(feature = "inspector")]
        let mut deadline = None;
        loop {
            if should_stop() {
                return;
            }
            #[cfg(feature = "inspector")]
            {
                match self.boundary(app, wake_receiver) {
                    Action::Retry => continue,
                    Action::Stepped => {
                        deadline = None;
                        continue;
                    }
                    Action::Run => {}
                }
                if let Some(until) = deadline {
                    let now = std::time::Instant::now();
                    if now < until {
                        let _ = wake_receiver.recv_timeout(until - now);
                        continue;
                    }
                    deadline = None;
                }
            }
            self.sync_event_snapshot(app);
            match self.status() {
                RuntimeState::Working => {
                    self.tick(app);
                    #[cfg(feature = "inspector")]
                    if self.inspector.is_some() {
                        deadline = Some(std::time::Instant::now() + frame_duration);
                        continue;
                    }
                    std::thread::sleep(frame_duration);
                }
                RuntimeState::Sleeping => Self::wait(wake_receiver),
                RuntimeState::Closed => return,
            }
        }
    }

    fn run_event_driven(
        &mut self,
        app: &mut App,
        wake_receiver: &Receiver<()>,
        should_stop: &impl Fn() -> bool,
    ) {
        let mut initial_frame_pending = true;
        loop {
            if should_stop() {
                return;
            }
            #[cfg(feature = "inspector")]
            match self.boundary(app, wake_receiver) {
                Action::Retry => continue,
                Action::Stepped => {
                    initial_frame_pending = false;
                    continue;
                }
                Action::Run => {}
            }
            if initial_frame_pending {
                self.run_initial_frame(app);
                initial_frame_pending = false;
                continue;
            }
            self.sync_event_snapshot(app);
            match self.status() {
                RuntimeState::Working => self.tick(app),
                RuntimeState::Sleeping => {
                    #[cfg(feature = "inspector")]
                    if let Some(port) = &self.inspector {
                        port.set_idle(true);
                    }
                    Self::wait(wake_receiver);
                    #[cfg(feature = "inspector")]
                    if let Some(port) = &self.inspector {
                        port.set_idle(false);
                    }
                }
                RuntimeState::Closed => return,
            }
        }
    }

    fn run_initial_frame(&mut self, app: &mut App) {
        self.tick(app);
        self.sync_event_snapshot(app);
    }
}

impl Resource for RuntimeControl {}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::sync_channel;

    use sekaio_core::World;

    use super::*;

    fn control(mode: RuntimeMode) -> RuntimeControl {
        let (_sender, receiver) = sync_channel(1);
        RuntimeControl::new(
            mode,
            (mode == RuntimeMode::FixedFrame).then_some(60),
            receiver,
            EventSnapshot::default(),
        )
    }

    #[test]
    fn event_driven_state_distinguishes_work_from_sleep() {
        let mut control = control(RuntimeMode::EventDriven);
        assert_eq!(control.status(), RuntimeState::Sleeping);
        control.event_snapshot.pending_event_count = 1;
        assert_eq!(control.status(), RuntimeState::Working);
    }

    #[test]
    fn event_driven_initial_frame_runs_without_queued_events() {
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        };

        let calls = Arc::new(AtomicUsize::new(0));
        let startup_calls = Arc::clone(&calls);
        let mut app = App::new();
        app.add_once_schedule("startup".into()).add_system(
            "startup",
            sekaio_core::system(move |_world: &mut World| {
                startup_calls.fetch_add(1, Ordering::Relaxed);
            })
            .always(),
        );
        let mut control = control(RuntimeMode::EventDriven);

        control.run_initial_frame(&mut app);

        assert_eq!(calls.load(Ordering::Relaxed), 1);
        assert_eq!(control.status(), RuntimeState::Sleeping);
    }
}
