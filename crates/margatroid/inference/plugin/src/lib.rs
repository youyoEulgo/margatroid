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

use app_runtime_plugin::{RuntimeHandle, RuntimePlugin};
use async_runtime_plugin::AsyncRuntimeHandle;
use closure_plugin::WorldClosureExt;
use core_plugin::{App, Plugin};
use inference_core::{InferenceError, ModelRoutes};

use types::HttpRuntime;

pub struct InferencePlugin {
    schedule: String,
    routes: ModelRoutes,
    path: Option<std::path::PathBuf>,
}

impl InferencePlugin {
    pub fn open(path: &Path) -> Result<Self, InferenceError> {
        Ok(Self {
            schedule: RuntimePlugin::UPDATE.into(),
            routes: handler::load_model_routes(path)?,
            path: Some(std::path::absolute(path).map_err(|_| {
                InferenceError::new(
                    inference_core::InferenceErrorKind::InvalidModelRoute,
                    "model configuration path unavailable",
                )
            })?),
        })
    }

    pub fn with_schedule(mut self, schedule: impl Into<String>) -> Self {
        self.schedule = schedule.into();
        self
    }
}

impl Plugin for InferencePlugin {
    fn build(self, app: &mut App) {
        if !app.world().contains_resource::<client_core::Clients>() {
            app.world_mut()
                .insert_resource(client_core::Clients::default());
        }

        assert!(
            app.world().contains_resource::<RuntimeHandle>(),
            "RuntimePlugin required by InferencePlugin"
        );
        assert!(
            app.world().contains_resource::<AsyncRuntimeHandle>(),
            "AsyncRuntimePlugin required by InferencePlugin"
        );
        assert!(
            !app.world().contains_resource::<HttpRuntime>(),
            "InferencePlugin already installed"
        );
        assert!(
            app.contains_schedule(&self.schedule),
            "InferencePlugin schedule missing"
        );
        assert!(
            matches!(
                self.schedule.as_str(),
                RuntimePlugin::UPDATE | RuntimePlugin::POST_UPDATE
            ),
            "InferencePlugin must run in UPDATE or POST_UPDATE after abort control"
        );
        app.world().send_closure(&self.schedule, |_| {});
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(30))
            .build()
            .expect("inference HTTP client creation failed");
        if let Some(path) = self.path {
            app.world_mut()
                .insert_resource(handler::model_config_file(path));
        }
        app.world_mut().insert_resource(self.routes);
        let world = std::sync::Arc::new(app.world().closure_sender(&self.schedule));
        app.world_mut().insert_resource(HttpRuntime {
            world,
            client,
            schedule: self.schedule.clone(),
        });
        app.add_system(&self.schedule, system::init_inference_system);
        app.add_system(&self.schedule, system::inference_system);
    }
}
