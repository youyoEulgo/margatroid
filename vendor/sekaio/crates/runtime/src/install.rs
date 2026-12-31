use std::sync::mpsc::sync_channel;

use sekaio_core::{App, Event, World};

use crate::resource::RuntimeControl;
use crate::{RuntimeError, RuntimeEventSender, RuntimeHandle, RuntimeMode};

#[derive(Clone, Copy, Debug)]
pub struct Runtime {
    mode: RuntimeMode,
    frame_rate: Option<u64>,
}

impl Runtime {
    pub const STARTUP: &'static str = "startup";
    pub const PRE_UPDATE: &'static str = "pre_update";
    pub const UPDATE: &'static str = "update";
    pub const POST_UPDATE: &'static str = "post_update";

    pub fn fixed(frame_rate: u64) -> Self {
        if frame_rate == 0 {
            RuntimeError::InvalidFrameRate { frame_rate }.panic();
        }
        Self {
            mode: RuntimeMode::FixedFrame,
            frame_rate: Some(frame_rate),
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

impl Runtime {
    /// Install the four standard schedules and frame driver before the first tick.
    pub fn install(self, app: &mut App) {
        app.assert_configurable();
        if app.world().contains_resource::<RuntimeHandle>()
            || app.world().contains_resource::<RuntimeControl>()
        {
            RuntimeError::RuntimeAlreadyInstalled.panic();
        }
        app.add_schedule(crate::Startup)
            .add_schedule(crate::PreUpdate)
            .add_schedule(crate::Update)
            .add_schedule(crate::PostUpdate);

        let (wake_sender, wake_receiver) = sync_channel(1);
        let handle = RuntimeHandle::new(wake_sender);
        let control = RuntimeControl::new(
            self.mode,
            self.frame_rate,
            wake_receiver,
            app.world().event_snapshot(),
        );
        app.world_mut().insert_resource(handle);
        app.world_mut().insert_resource(control);
    }
}

pub trait AppRunExt {
    fn run(&mut self);
    fn run_until(&mut self, should_stop: impl Fn() -> bool);
}

impl AppRunExt for App {
    fn run(&mut self) {
        self.run_until(|| false);
    }

    fn run_until(&mut self, should_stop: impl Fn() -> bool) {
        let Some(mut runtime) = self.world_mut().remove_resource::<RuntimeControl>() else {
            if self.world().contains_resource::<RuntimeHandle>() {
                RuntimeError::RuntimeAlreadyRunning.panic();
            }
            RuntimeError::RuntimeMissing.panic();
        };
        runtime.run_until(self, should_stop);
        self.world_mut().insert_resource(runtime);
    }
}

pub trait WorldEventExt {
    fn event_sender(&self) -> RuntimeEventSender;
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

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    use sekaio_core::Event;

    use super::*;

    struct Notice;
    impl Event for Notice {}

    #[test]
    fn run_until_restores_control_and_receiver_even_when_initially_stopped() {
        let mut app = App::new();
        Runtime::default().install(&mut app);

        app.run_until(|| true);

        assert!(app.world().contains_resource::<RuntimeControl>());
        app.world().get_resource::<RuntimeHandle>().unwrap().wake();
        let calls = Arc::new(AtomicBool::new(false));
        let startup_calls = Arc::clone(&calls);
        app.add_system(
            Runtime::STARTUP,
            sekaio_core::system(move |_world: &mut World| {
                startup_calls.store(true, Ordering::Release);
            })
            .always(),
        );
        app.run_until(|| calls.load(Ordering::Acquire));
        assert!(app.world().contains_resource::<RuntimeControl>());
        app.world().get_resource::<RuntimeHandle>().unwrap().wake();
        app.run_until(|| true);
    }

    #[test]
    fn default_runtime_is_event_driven() {
        let runtime = Runtime::default();
        assert_eq!(runtime.mode, RuntimeMode::EventDriven);
        assert_eq!(runtime.frame_rate, None);
    }

    #[test]
    fn event_extensions_send_through_the_core_queue() {
        let mut app = App::new();
        Runtime::default().install(&mut app);

        app.world().send_event(Notice);

        assert_eq!(app.world().event_snapshot().pending_event_count, 1);
    }

    #[test]
    fn runtime_installs_default_schedules_in_execution_order() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let mut app = App::new();
        Runtime::default().install(&mut app);

        for (schedule, label) in [
            (Runtime::STARTUP, "startup"),
            (Runtime::PRE_UPDATE, "pre_update"),
            (Runtime::UPDATE, "update"),
            (Runtime::POST_UPDATE, "post_update"),
        ] {
            let calls = Arc::clone(&calls);
            app.add_system(
                schedule,
                sekaio_core::system(move |_world: &mut World| {
                    calls.lock().unwrap().push(label);
                })
                .always(),
            );
        }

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
        let mut app = App::new();
        Runtime::default().install(&mut app);
        Runtime::default().install(&mut app);
    }

    #[test]
    #[should_panic(expected = "Runtime is not installed")]
    fn event_extensions_require_the_runtime() {
        World::new().send_event(Notice);
    }
}
