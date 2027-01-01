use std::panic::AssertUnwindSafe;

use axum::{
    serve::{ListenerExt, TapIo},
    Extension,
};
use futures_util::FutureExt;
use tokio::net::{TcpListener, TcpStream};

use crate::types::AxumContext;
use axum_core::{AxumError, AxumErrorKind, AxumHandle};

pub(crate) async fn run_axum(mut context: AxumContext) {
    let owner = context.owner.take().unwrap();
    let result = AssertUnwindSafe(serve(context)).catch_unwind().await;
    let result = match result {
        Ok(result) => result,
        Err(payload) => {
            let message = payload
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| {
                    payload
                        .downcast_ref::<&str>()
                        .map(|value| (*value).to_owned())
                })
                .unwrap_or_else(|| "non-string panic payload".into());
            Err(AxumError::new(AxumErrorKind::Panicked, message))
        }
    };
    owner.0.request_shutdown();
    owner.0.drain_work().await;
    if let Err(error) = &result {
        tracing::error!(%error, "Axum service stopped with error");
    }
    owner.0.complete(result);
}

// Configure the server side before HTTP handling or a WebSocket upgrade.
// A failed latency optimization must not terminate the listener.
fn low_latency(listener: TcpListener) -> TapIo<TcpListener, impl FnMut(&mut TcpStream)> {
    listener.tap_io(|stream| {
        if let Err(error) = stream.set_nodelay(true) {
            tracing::warn!(%error, "failed to set TCP_NODELAY on incoming connection");
        }
    })
}

async fn serve(context: AxumContext) -> Result<(), AxumError> {
    let listener = TcpListener::bind(context.bind)
        .await
        .map_err(|error| AxumError::new(AxumErrorKind::Bind, error.to_string()))?;
    let address = listener
        .local_addr()
        .map_err(|error| AxumError::new(AxumErrorKind::Bind, error.to_string()))?;
    context.handle.publish_address(address);
    // The host reads the shared handle in run_until; no World mutation is needed.
    context.runtime.wake();
    let lifetime = context.handle.lifetime();
    let shutdown = lifetime.clone();
    axum::serve(
        low_latency(listener),
        context
            .router
            .layer(Extension(lifetime))
            .into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(async move { shutdown.cancelled().await })
    .await
    .map_err(|error| AxumError::new(AxumErrorKind::Serve, error.to_string()))
}

pub(crate) struct CompletionOwner(pub(crate) AxumHandle);
impl Drop for CompletionOwner {
    fn drop(&mut self) {
        self.0.request_shutdown();
        if !self.0.is_stopped() {
            self.0.complete(Err(AxumError::new(
                AxumErrorKind::Cancelled,
                "Axum service task dropped before cleanup completed",
            )));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::serve::Listener;

    #[tokio::test]
    async fn nodelay_is_enabled_on_every_accepted_socket() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let mut listener = low_latency(listener);
        for _ in 0..3 {
            let client = TcpStream::connect(address).await.unwrap();
            let (server, peer) = listener.accept().await;
            assert_eq!(peer, client.local_addr().unwrap());
            assert!(server.nodelay().unwrap());
        }
    }
}
