use std::{
    net::SocketAddr,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::Duration,
};

#[path = "../../test_runtime.rs"]
mod test_runtime;
use axum::{extract::ws::WebSocketUpgrade, routing::get, Extension, Router};
use axum_core::{AxumErrorKind, AxumHandle, AxumLifetime};
use axum_plugin::{start_axum_system, AxumServer};
use sekaio::Schedule;
use sekaio::{App, World};
use sekaio_runtime_core::{Startup, Update};
use test_runtime::TestApp;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    sync::Notify,
};

fn app(bind: SocketAddr) -> (TestApp, AxumHandle) {
    with_routes(bind, Router::new(), Schedule::new(Update))
}

fn with_routes(bind: SocketAddr, router: Router, update: Schedule) -> (TestApp, AxumHandle) {
    let mut startup = Schedule::new(Startup);
    startup.add_system(start_axum_system);
    let mut app = TestApp::new(vec![startup, update]);
    let handle = AxumHandle::new();
    app.world_mut().insert_resource(handle.clone());
    app.world_mut()
        .insert_resource(AxumServer::new(bind, router, &handle));
    (app, handle)
}

async fn start(app: &mut App, handle: &AxumHandle) -> SocketAddr {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            app.tick();
            if let Some(address) = handle.local_address() {
                return address;
            }
            assert!(!handle.is_stopped());
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
    .await
    .unwrap()
}

async fn stopped(handle: &AxumHandle) {
    tokio::time::timeout(Duration::from_secs(5), handle.wait_stopped())
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn listener_publishes_start_and_stop_without_follow_up_events() {
    let (mut app, handle) = app("127.0.0.1:0".parse().unwrap());
    app.tick();
    tokio::time::timeout(Duration::from_secs(5), async {
        while handle.local_address().is_none() {
            assert!(!handle.is_stopped());
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    handle.request_shutdown();
    stopped(&handle).await;
    assert_eq!(app.schedule_snapshot().total_frames, 1);
    assert_eq!(app.world().event_snapshot().pending_event_count, 0);
}

#[tokio::test]
async fn native_http_and_ecs_keep_running_without_request_events() {
    let router = Router::new().route(
        "/native",
        get(|| async { ([("x-native", "yes")], "native response") }),
    );
    let ticks = Arc::new(AtomicUsize::new(0));
    let observed = ticks.clone();
    let mut update = Schedule::new(Update);
    update.add_system(
        sekaio::system(move |_: &mut World| {
            observed.fetch_add(1, Ordering::Relaxed);
        })
        .always(),
    );
    let (mut app, handle) = with_routes("127.0.0.1:0".parse().unwrap(), router, update);
    let address = start(&mut app, &handle).await;
    let mut stream = TcpStream::connect(address).await.unwrap();
    stream
        .write_all(b"GET /native HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    assert!(response.starts_with("HTTP/1.1 200"));
    assert!(response.contains("x-native: yes"));
    assert!(response.ends_with("native response"));
    let before = ticks.load(Ordering::Relaxed);
    app.tick();
    assert!(ticks.load(Ordering::Relaxed) > before);
    handle.request_shutdown();
    stopped(&handle).await;
    assert_eq!(handle.result(), Some(Ok(())));
}

#[tokio::test]
async fn upgraded_work_is_registered_before_upgrade_and_delays_completion() {
    let entered = Arc::new(Notify::new());
    let cancelled = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let route_entered = entered.clone();
    let route_cancelled = cancelled.clone();
    let route_release = release.clone();
    let router = Router::new().route(
        "/ws",
        get(
            move |upgrade: WebSocketUpgrade, Extension(lifetime): Extension<AxumLifetime>| {
                let guard = lifetime.track();
                let entered = route_entered.clone();
                let cancelled = route_cancelled.clone();
                let release = route_release.clone();
                async move {
                    upgrade.on_upgrade(move |socket| async move {
                        let _guard = guard;
                        entered.notify_one();
                        lifetime.cancelled().await;
                        cancelled.notify_one();
                        release.notified().await;
                        drop(socket);
                    })
                }
            },
        ),
    );
    let (mut app, handle) = with_routes(
        "127.0.0.1:0".parse().unwrap(),
        router,
        Schedule::new(Update),
    );
    let address = start(&mut app, &handle).await;
    let (socket, _) = tokio_tungstenite::connect_async(format!("ws://{address}/ws"))
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), entered.notified())
        .await
        .unwrap();
    handle.request_shutdown();
    tokio::time::timeout(Duration::from_secs(5), cancelled.notified())
        .await
        .unwrap();
    assert!(handle.lifetime().is_cancelled());
    assert!(!handle.is_stopped());
    release.notify_one();
    stopped(&handle).await;
    drop(socket);
}

#[tokio::test]
async fn rejected_startup_cancels_lifetime_and_completes_without_another_tick() {
    let (mut app, handle) = app("127.0.0.1:0".parse().unwrap());
    app.begin_drain();
    app.tick();
    assert!(handle.lifetime().is_cancelled());
    assert_eq!(
        handle.result().unwrap().unwrap_err().kind,
        AxumErrorKind::Cancelled
    );
}

#[tokio::test]
async fn bind_failure_completes_without_more_ecs_ticks() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let (mut app, handle) = app(listener.local_addr().unwrap());
    app.tick();
    let error = tokio::time::timeout(Duration::from_secs(5), handle.wait_stopped())
        .await
        .unwrap()
        .unwrap_err();
    assert_eq!(error.kind, AxumErrorKind::Bind);
    assert!(handle.is_stopped());
    assert!(handle.local_address().is_none());
}

#[tokio::test]
async fn startup_consumes_the_router_only_once() {
    let (mut app, handle) = app("127.0.0.1:0".parse().unwrap());
    let address = start(&mut app, &handle).await;
    app.tick();
    assert_eq!(handle.local_address(), Some(address));
    handle.request_shutdown();
    stopped(&handle).await;
}

#[tokio::test]
async fn ordinary_request_finishes_before_shutdown_completion() {
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let route_entered = entered.clone();
    let route_release = release.clone();
    let router = Router::new().route(
        "/slow",
        get(move || {
            let entered = route_entered.clone();
            let release = route_release.clone();
            async move {
                entered.notify_one();
                release.notified().await;
                "finished"
            }
        }),
    );
    let (mut app, handle) = with_routes(
        "127.0.0.1:0".parse().unwrap(),
        router,
        Schedule::new(Update),
    );
    let address = start(&mut app, &handle).await;
    let mut stream = TcpStream::connect(address).await.unwrap();
    stream
        .write_all(b"GET /slow HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), entered.notified())
        .await
        .unwrap();
    handle.request_shutdown();
    assert!(!handle.is_stopped());
    release.notify_one();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    assert!(response.ends_with("finished"));
    stopped(&handle).await;
}

#[tokio::test]
async fn dropping_app_immediately_after_startup_preserves_completion() {
    let (mut app, handle) = app("127.0.0.1:0".parse().unwrap());
    app.tick();
    drop(app);
    assert!(handle.lifetime().is_cancelled());
    if let Err(error) = tokio::time::timeout(Duration::from_secs(5), handle.wait_stopped())
        .await
        .unwrap()
    {
        assert_eq!(error.kind, AxumErrorKind::Cancelled);
    }
}

#[tokio::test]
async fn app_drop_requests_shutdown_without_blocking_join_in_plugin() {
    let (mut app, handle) = app("127.0.0.1:0".parse().unwrap());
    start(&mut app, &handle).await;
    drop(app);
    assert!(handle.lifetime().is_cancelled());
    let _result = tokio::time::timeout(Duration::from_secs(5), handle.wait_stopped())
        .await
        .unwrap();
    assert!(handle.is_stopped());
}
