use sekaio_core::App;

use crate::resource::AsyncRuntimeHandle;
use crate::runtime::start_executor;
use crate::AsyncRuntimeError;

#[derive(Clone, Copy, Debug, Default)]
pub struct AsyncRuntime;

impl AsyncRuntime {
    /// Start the executor before the first tick. No frame driver is required.
    pub fn install(app: &mut App) {
        app.assert_configurable();
        if app.world().contains_resource::<AsyncRuntimeHandle>() {
            AsyncRuntimeError::AsyncRuntimeAlreadyInstalled.panic();
        }
        app.world_mut().insert_resource(start_executor());
    }
}
