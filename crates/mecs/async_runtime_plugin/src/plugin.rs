use core_plugin::{App, Plugin};

use crate::resource::AsyncRuntimeHandle;
use crate::runtime::start_executor;
use crate::AsyncRuntimeError;

#[derive(Clone, Copy, Debug, Default)]
pub struct AsyncRuntimePlugin;

impl Plugin for AsyncRuntimePlugin {
    fn build(self, app: &mut App) {
        if app.world().contains_resource::<AsyncRuntimeHandle>() {
            AsyncRuntimeError::AsyncRuntimePluginAlreadyInstalled.panic();
        }
        app.world_mut().insert_resource(start_executor());
    }
}
