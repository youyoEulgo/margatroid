use crate::{InferenceHandle, InferenceParameters};
use sekaio::Component;
/// Tracks the Agent's current inference handle for cancellation and cleanup checks.
#[derive(Default, Component)]
pub struct ActiveInference {
    pub current: Option<InferenceHandle>,
}
/// Stores the Agent's inference parameters and publishes its selected model's public details.
#[derive(Clone, Component)]
pub struct AgentInferenceConfig {
    data: AgentInferenceData,
    updates: crate::ModelChanged,
}
#[derive(Clone, Debug)]
pub struct AgentInferenceData {
    pub parameters: InferenceParameters,
}
impl std::ops::Deref for AgentInferenceConfig {
    type Target = AgentInferenceData;
    fn deref(&self) -> &Self::Target {
        &self.data
    }
}
impl AgentInferenceConfig {
    pub fn new(parameters: InferenceParameters, updates: crate::ModelChanged) -> Self {
        Self {
            data: AgentInferenceData { parameters },
            updates,
        }
    }
    pub fn set(&mut self, parameters: InferenceParameters, routes: &crate::ModelRoutes) {
        self.data.parameters = parameters;
        self.publish_current(routes);
    }
    pub fn publish_current(&self, routes: &crate::ModelRoutes) {
        (self.updates)(
            routes
                .get(&self.parameters.model)
                .map(|route| PublicModelInfo {
                    id: self.parameters.model.clone(),
                    model: route.model.clone(),
                    provider: route.provider.clone(),
                    api_type: route.api_type.clone(),
                    context_window_tokens: route.context_window_tokens,
                    thinking: route.thinking.clone(),
                    reasoning_effort: route.reasoning_effort.clone(),
                }),
        );
    }
}
#[derive(Clone, Debug)]
pub struct PublicModelInfo {
    pub id: String,
    pub model: String,
    pub provider: String,
    pub api_type: String,
    pub context_window_tokens: u64,
    pub thinking: Option<String>,
    pub reasoning_effort: Option<String>,
}

impl std::fmt::Debug for AgentInferenceConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AgentInferenceConfig")
            .field("data", &self.data)
            .finish_non_exhaustive()
    }
}
