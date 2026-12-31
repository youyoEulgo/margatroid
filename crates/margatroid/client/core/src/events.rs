use crate::ConnectionId;
use crate::{ClientError, RegisteredClient};
use sekaio::Event;

pub type ClientRegistrationReply = std::sync::Arc<
    std::sync::Mutex<Option<tokio::sync::oneshot::Sender<Result<RegisteredClient, ClientError>>>>,
>;

#[derive(Clone, Debug, Event)]
pub struct RegisterClient {
    pub id: String,
    pub connection_id: ConnectionId,
    pub client_type: String,
    pub name: Option<String>,
    pub reply: ClientRegistrationReply,
}
#[derive(Clone, Debug, Event)]
pub struct ClientDisconnected {
    pub connection_id: ConnectionId,
}
