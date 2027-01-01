mod block;
mod control;
mod data;
mod evaluate;
mod gateway;
mod handler;
pub use evaluate::{evaluate, evaluate_storage};
mod system;

pub use control::finish_system;
pub use gateway::execution_gateway;
pub use system::execution_system;

#[cfg(test)]
#[path = "../../../test_runtime.rs"]
mod test_runtime;

#[cfg(test)]
mod tests {
    use super::*;
    use test_runtime::TestApp;

    #[test]
    fn execution_and_finish_listeners_are_registered_together() {
        let mut update = sekaio::Schedule::new(sekaio_runtime_core::Update);
        update
            .add_system(execution_system)
            .add_system(finish_system);
        let app = TestApp::new(vec![update]);
        assert!(app.has_listener::<gateway::Incoming>());
        assert!(app.has_listener::<gateway::QueueUnlocked>());
        assert!(app.has_listener::<control::Finish>());
    }
}
