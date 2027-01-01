#[cfg(feature = "inspector")]
use crate::inspector::Action;
use crate::{RuntimeError, RuntimeHandle, RuntimeMode, RuntimeState};
use sekaio::{App, EventSnapshot, World};
use std::sync::mpsc::{sync_channel, Receiver};
use std::time::Duration;

#[derive(Clone, Copy, Debug)]
pub struct Runtime {
    mode: RuntimeMode,
    frame_rate: Option<u64>,
}

impl Runtime {
    pub const STARTUP: &'static str = crate::Startup::NAME;
    pub const PRE_UPDATE: &'static str = crate::PreUpdate::NAME;
    pub const UPDATE: &'static str = crate::Update::NAME;
    pub const POST_UPDATE: &'static str = crate::PostUpdate::NAME;

    /// Select fixed-rate ticks instead of sleeping when the event queue is empty.
    ///
    /// # Panics
    /// Panics if `frame_rate` is zero.
    pub fn fixed(frame_rate: u64) -> Self {
        if frame_rate == 0 {
            panic!("{}", RuntimeError::InvalidFrameRate { frame_rate });
        }
        Self {
            mode: RuntimeMode::FixedFrame,
            frame_rate: Some(frame_rate),
        }
    }

    /// Connect this world to a new driver. The caller supplies the app's schedules.
    ///
    /// # Panics
    /// Panics if this World already has a runtime handle.
    #[must_use = "dropping the driver disconnects the world’s runtime handle"]
    pub fn start(self, world: &mut World) -> FrameDriver {
        if world.contains_resource::<RuntimeHandle>() {
            panic!("{}", RuntimeError::RuntimeAlreadyInstalled);
        }
        let (wake_sender, wake_receiver) = sync_channel(1);
        #[cfg(feature = "inspector")]
        let inspector_wake = wake_sender.clone();
        world.insert_resource(RuntimeHandle::new(wake_sender));
        FrameDriver {
            #[cfg(feature = "inspector")]
            inspector: None,
            #[cfg(feature = "inspector")]
            inspector_wake,
            mode: self.mode,
            frame_rate: self.frame_rate,
            wake_receiver,
            event_snapshot: world.event_snapshot(),
        }
    }
}

impl Default for Runtime {
    fn default() -> Self {
        Self {
            mode: RuntimeMode::EventDriven,
            frame_rate: None,
        }
    }
}

/// Owns the frame loop for the world passed to [`Runtime::start`].
pub struct FrameDriver {
    #[cfg(feature = "inspector")]
    pub(crate) inspector: Option<crate::inspector::Port>,
    #[cfg(feature = "inspector")]
    pub(crate) inspector_wake: std::sync::mpsc::SyncSender<()>,
    mode: RuntimeMode,
    frame_rate: Option<u64>,
    wake_receiver: Receiver<()>,
    event_snapshot: EventSnapshot,
}

impl FrameDriver {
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

    pub(crate) fn wait(&self) {
        self.wake_receiver
            .recv()
            .unwrap_or_else(|_| panic!("{}", RuntimeError::WakeChannelDisconnected));
    }

    /// Run the app assembled from the world passed to [`Runtime::start`].
    /// An idle event-driven loop checks the stop condition again when woken
    /// with [`RuntimeHandle::wake`] or by a runtime event sender.
    pub fn run_until(&mut self, app: &mut App, should_stop: impl Fn() -> bool) {
        if should_stop() {
            return;
        }
        match self.mode {
            RuntimeMode::FixedFrame => self.run_fixed_frame(app, &should_stop),
            RuntimeMode::EventDriven => self.run_event_driven(app, &should_stop),
        }
    }

    fn run_fixed_frame(&mut self, app: &mut App, should_stop: &impl Fn() -> bool) {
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
                match self.boundary(app) {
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
                        let _ = self.wake_receiver.recv_timeout(until - now);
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
                RuntimeState::Sleeping => self.wait(),
                RuntimeState::Closed => return,
            }
        }
    }

    fn run_event_driven(&mut self, app: &mut App, should_stop: &impl Fn() -> bool) {
        let mut initial_frame_pending = true;
        loop {
            if should_stop() {
                return;
            }
            #[cfg(feature = "inspector")]
            match self.boundary(app) {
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
                    self.wait();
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

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    use crate::{PostUpdate, PreUpdate, Startup, Update, WorldEventExt};
    use sekaio::{Event, Schedule};

    use super::*;

    struct Notice;
    impl Event for Notice {}

    #[test]
    fn driver_can_resume_after_an_initial_stop() {
        let mut world = World::new();
        let mut driver = Runtime::default().start(&mut world);
        let mut startup = Schedule::new(Startup);
        let calls = Arc::new(AtomicBool::new(false));
        let startup_calls = Arc::clone(&calls);
        startup.add_system(
            sekaio::system(move |_world: &mut World| {
                startup_calls.store(true, Ordering::Release);
            })
            .always(),
        );
        let mut app = App::from_parts(world, vec![startup]);
        driver.run_until(&mut app, || true);
        assert!(!calls.load(Ordering::Acquire));
        app.world().get_resource::<RuntimeHandle>().unwrap().wake();
        driver.run_until(&mut app, || calls.load(Ordering::Acquire));
        app.world().get_resource::<RuntimeHandle>().unwrap().wake();
        driver.run_until(&mut app, || true);
    }

    #[test]
    fn default_runtime_is_event_driven() {
        let runtime = Runtime::default();
        assert_eq!(runtime.mode, RuntimeMode::EventDriven);
        assert_eq!(runtime.frame_rate, None);
    }

    #[test]
    fn event_extensions_send_through_the_core_queue() {
        let mut world = World::new();
        let _driver = Runtime::default().start(&mut world);

        world.send_event(Notice);

        assert_eq!(world.event_snapshot().pending_event_count, 1);
    }

    #[test]
    fn standard_schedules_respect_order_and_run_startup_once() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let mut world = World::new();
        let _driver = Runtime::default().start(&mut world);

        let mut schedules = vec![
            Schedule::new(Startup),
            Schedule::new(PreUpdate),
            Schedule::new(Update),
            Schedule::new(PostUpdate),
        ];
        for (schedule, label) in schedules.iter_mut().zip([
            Runtime::STARTUP,
            Runtime::PRE_UPDATE,
            Runtime::UPDATE,
            Runtime::POST_UPDATE,
        ]) {
            let calls = Arc::clone(&calls);
            schedule.add_system(
                sekaio::system(move |_world: &mut World| {
                    calls.lock().unwrap().push(label);
                })
                .always(),
            );
        }

        let mut app = App::from_parts(world, schedules);
        app.tick();
        assert_eq!(
            *calls.lock().unwrap(),
            ["startup", "pre_update", "update", "post_update"]
        );

        calls.lock().unwrap().clear();
        app.tick();
        assert_eq!(
            *calls.lock().unwrap(),
            ["pre_update", "update", "post_update"]
        );
    }

    #[test]
    #[should_panic(expected = "Runtime is already installed")]
    fn runtime_cannot_be_installed_twice() {
        let mut world = World::new();
        let _driver = Runtime::default().start(&mut world);
        let _driver = Runtime::default().start(&mut world);
    }

    #[test]
    #[should_panic(expected = "Runtime is not installed")]
    fn event_extensions_require_the_runtime() {
        World::new().send_event(Notice);
    }

    #[test]
    fn event_driven_state_distinguishes_work_from_sleep() {
        let mut control = Runtime::default().start(&mut World::new());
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
        let mut startup = Schedule::new(Startup);
        startup.add_system(
            sekaio::system(move |_world: &mut World| {
                startup_calls.fetch_add(1, Ordering::Relaxed);
            })
            .always(),
        );
        let mut world = World::new();
        let mut control = Runtime::default().start(&mut world);
        let mut app = App::from_parts(world, vec![startup]);

        control.run_initial_frame(&mut app);

        assert_eq!(calls.load(Ordering::Relaxed), 1);
        assert_eq!(control.status(), RuntimeState::Sleeping);
    }
}
