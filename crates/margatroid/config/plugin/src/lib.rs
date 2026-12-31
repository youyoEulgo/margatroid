mod handler;

pub use config_core::{ConfigError, MargatroidConfig};

use sekaio::App;
use std::path::Path;

#[derive(Clone, Debug)]
pub struct ConfigPlugin {
    config: MargatroidConfig,
}

impl ConfigPlugin {
    pub fn new(config: MargatroidConfig) -> Self {
        Self { config }
    }

    pub fn open(path: impl AsRef<Path>) -> Result<Self, ConfigError> {
        Ok(Self {
            config: handler::read_config(path.as_ref())?,
        })
    }

    pub fn config(&self) -> &MargatroidConfig {
        &self.config
    }
}

impl ConfigPlugin {
    pub fn install(self, app: &mut App) {
        app.assert_configurable();
        assert!(
            !app.world().contains_resource::<MargatroidConfig>(),
            "ConfigPlugin is already installed"
        );
        app.world_mut().insert_resource(self.config);
    }
}
