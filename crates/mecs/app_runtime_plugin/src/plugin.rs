use std::sync::mpsc::sync_channel;

use core_plugin::{App, Event, Plugin, World};

use crate::resource::RuntimeControl;
use crate::{RuntimeError, RuntimeEventSender, RuntimeHandle, RuntimeMode};

#[derive(Clone, Copy, Debug)]
pub struct RuntimePlugin {
    mode: RuntimeMode,
    frame_rate: Option<u64>,
}

impl RuntimePlugin {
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

impl Default for RuntimePlugin {
    fn default() -> Self {
        Self {
            mode: RuntimeMode::EventDriven,
            frame_rate: None,
        }
    }
}

impl Plugin for RuntimePlugin {
    fn build(self, app: &mut App) {
        if app.world().contains_resource::<RuntimeHandle>()
            || app.world().contains_resource::<RuntimeControl>()
        {
            RuntimeError::RuntimePluginAlreadyInstalled.panic();
        }
        app.add_once_schedule(Self::STARTUP.into())
            .add_schedule(Self::PRE_UPDATE.into())
            .add_schedule(Self::UPDATE.into())
            .add_schedule(Self::POST_UPDATE.into());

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
            RuntimeError::RuntimePluginMissing.panic();
        };
        runtime.run_until(self, should_stop);
        self.world_mut().insert_resource(runtime);
    }
}

pub trait WorldEventExt {
    fn event_sender(&self) -> RuntimeEventSender;
    fn send_event<E: Event>(&self, event: E);
    fn send_event_after<E: Event>(&self, event: E, delay: u64);
}

impl WorldEventExt for World {
    fn event_sender(&self) -> RuntimeEventSender {
        let handle = self
            .get_resource::<RuntimeHandle>()
            .unwrap_or_else(|| RuntimeError::RuntimePluginMissing.panic())
            .clone();
        RuntimeEventSender::new(self.event_emitter(), handle)
    }

    fn send_event<E: Event>(&self, event: E) {
        self.event_sender().send_event(event);
    }

    fn send_event_after<E: Event>(&self, event: E, delay: u64) {
        self.event_sender().send_event_after(event, delay);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    use core_plugin::Event;

    use super::*;

    struct Notice;
    impl Event for Notice {}

    #[test]
    fn run_until_restores_control_and_receiver_even_when_initially_stopped() {
        let mut app = App::new();
        app.add_plugin(RuntimePlugin::default());

        app.run_until(|| true);

        assert!(app.world().contains_resource::<RuntimeControl>());
        app.world().get_resource::<RuntimeHandle>().unwrap().wake();
        let calls = Arc::new(AtomicBool::new(false));
        let startup_calls = Arc::clone(&calls);
        app.add_system(
            RuntimePlugin::STARTUP,
            core_plugin::system(move |_world: &mut World| {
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
        let plugin = RuntimePlugin::default();
        assert_eq!(plugin.mode, RuntimeMode::EventDriven);
        assert_eq!(plugin.frame_rate, None);
    }

    #[test]
    fn event_extensions_send_through_the_core_queue() {
        let mut app = App::new();
        app.add_plugin(RuntimePlugin::default());

        app.world().send_event(Notice);

        assert_eq!(app.world().event_snapshot().normal_event_count, 1);
    }

    #[test]
    fn runtime_installs_default_schedules_in_execution_order() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let mut app = App::new();
        app.add_plugin(RuntimePlugin::default());

        for (schedule, label) in [
            (RuntimePlugin::STARTUP, "startup"),
            (RuntimePlugin::PRE_UPDATE, "pre_update"),
            (RuntimePlugin::UPDATE, "update"),
            (RuntimePlugin::POST_UPDATE, "post_update"),
        ] {
            let calls = Arc::clone(&calls);
            app.add_system(
                schedule,
                core_plugin::system(move |_world: &mut World| {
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
    #[should_panic(expected = "RuntimePlugin is already installed")]
    fn runtime_plugin_cannot_be_installed_twice() {
        let mut app = App::new();
        app.add_plugin(RuntimePlugin::default())
            .add_plugin(RuntimePlugin::default());
    }

    #[test]
    #[should_panic(expected = "RuntimePlugin is not installed")]
    fn event_extensions_require_the_runtime_plugin() {
        World::new().send_event(Notice);
    }
}
