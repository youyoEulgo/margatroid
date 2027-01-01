use crate::{InferenceError, InferenceMessage, InferenceParameters, InferenceResponse};
use sekaio::{Entity, Event};
use std::sync::{Arc, Mutex};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;
pub type InferenceReply<T> = Arc<Mutex<Option<oneshot::Sender<Result<T, InferenceError>>>>>;
/// Submits messages and model parameters for one cancellable inference with a one-shot reply.
#[derive(Clone, Event)]
pub struct InferenceRequest {
    pub id: String,
    pub agent: Entity,
    pub turn: Option<String>,
    pub tag: Option<serde_json::Value>,
    pub messages: Vec<InferenceMessage>,
    pub config: InferenceParameters,
    pub cancel: CancellationToken,
    pub reply: InferenceReply<InferenceResponse>,
}
