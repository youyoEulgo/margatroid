mod bedrock;
mod google;
mod handler;
mod mistral;
mod pi;
mod responses_providers;
mod system;
mod types;

use std::path::Path;
use std::time::Duration;

use inference_core::{InferenceError, InputPreparation, ModelConfigFile, ModelRoutes};
use sekaio::World;
use sekaio_runtime_core::WorldEventExt;

pub use system::inference_system;
pub use types::HttpRuntime;

pub struct InferencePlugin {
    pub routes: ModelRoutes,
    pub config_file: ModelConfigFile,
}

impl InferencePlugin {
    pub fn open(path: &Path) -> Result<Self, InferenceError> {
        let routes = handler::load_model_routes(path)?;
        let path = std::path::absolute(path).map_err(|_| {
            InferenceError::new(
                inference_core::InferenceErrorKind::InvalidModelRoute,
                "model configuration path unavailable",
            )
        })?;
        Ok(Self {
            routes,
            config_file: handler::model_config_file(path),
        })
    }
}

pub fn input_preparation() -> InputPreparation {
    InputPreparation(types::compact_input)
}

impl HttpRuntime {
    pub fn new(world: &World) -> Self {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(30))
            .build()
            .expect("inference HTTP client creation failed");
        Self {
            world: std::sync::Arc::new(world.event_sender()),
            client,
        }
    }
}

#[cfg(test)]
#[path = "../../../test_runtime.rs"]
mod test_runtime;
