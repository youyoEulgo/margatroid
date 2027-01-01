use client_plugin::{
    ClientDisconnected, ClientError, ClientFrame, ClientSelector, ClientSender, Clients,
    ConnectionId, RegisterClient, RegisteredClient,
};
use sekaio::App;
use std::collections::BTreeMap;
struct Harness {
    app: App,
    next: u64,
    senders: BTreeMap<ConnectionId, ClientSender>,
}
impl Harness {
    fn new() -> Self {
        let mut world = sekaio::World::new();
        world.insert_resource(Clients::default());
        let mut update = sekaio::Schedule::new("update");
        update.add_system(client_plugin::client_lifecycle_system);
        let app = App::from_parts(world, vec![update]);
        Self {
            app,
            next: 0,
            senders: BTreeMap::new(),
        }
    }
    fn clients(&self) -> Clients {
        self.app.world().get_resource::<Clients>().unwrap().clone()
    }
    fn connect(&mut self) -> (client_core::ClientReceiver, ConnectionId) {
        self.next += 1;
        let id = ConnectionId::new(self.next);
        let (sender, rx) = ClientSender::channel(8);
        self.clients().adopt(id, sender.clone()).unwrap();
        self.senders.insert(id, sender);
        (rx, id)
    }
    fn register(
        &mut self,
        connection: ConnectionId,
        id: &str,
        kind: &str,
        name: Option<&str>,
    ) -> Result<RegisteredClient, ClientError> {
        let (sender, mut receiver) = tokio::sync::oneshot::channel();
        self.app.world().emit_event(RegisterClient {
            id: id.into(),
            connection_id: connection,
            client_type: kind.into(),
            name: name.map(str::to_owned),
            reply: std::sync::Arc::new(std::sync::Mutex::new(Some(sender))),
        });
        self.app.tick();
        self.app.tick();
        receiver.try_recv().unwrap()
    }
    fn disconnect(&mut self, receiver: client_core::ClientReceiver, connection: ConnectionId) {
        drop(receiver);
        self.app.world().emit_event(ClientDisconnected {
            connection_id: connection,
        });
        self.app.tick();
        self.app.tick();
    }
}

#[test]
fn disconnect_wins_when_both_events_arrive_in_one_frame() {
    let mut harness = Harness::new();
    let (_socket, connection_id) = harness.connect();
    let (sender, mut reply) = tokio::sync::oneshot::channel();
    let world = harness.app.world();
    world.emit_event(ClientDisconnected { connection_id });
    world.emit_event(RegisterClient {
        id: "register".into(),
        connection_id,
        client_type: "webui".into(),
        name: Some("console".into()),
        reply: std::sync::Arc::new(std::sync::Mutex::new(Some(sender))),
    });
    harness.app.tick();
    assert_eq!(reply.try_recv().unwrap().unwrap().name, "console");
    assert!(harness.clients().get(connection_id).is_none());
    assert!(harness.senders[&connection_id].cancel_token().is_cancelled());
}

#[test]
fn registration_and_disconnect_only_update_the_shared_registry() {
    let mut harness = Harness::new();
    let (socket, connection) = harness.connect();
    let entity_count = harness.app.world().entity_count();
    let shared = harness.clients();
    let registered = harness
        .register(connection, "register", "webui", Some("console"))
        .unwrap();
    assert_eq!(
        registered,
        RegisteredClient {
            name: "console".into(),
            client_type: "webui".into()
        }
    );
    let identity = shared.registered(connection).unwrap();
    assert_eq!(identity.connection_id, connection);
    assert_eq!(identity.name, "console");
    assert!(shared.same_instance(&harness.clients()));
    assert_eq!(harness.app.world().entity_count(), entity_count);
    harness.disconnect(socket, connection);
    assert!(shared.registered(connection).is_none());
    assert!(shared.get(connection).is_none());
    assert!(harness.senders[&connection].cancel_token().is_cancelled());
    assert_eq!(harness.app.world().entity_count(), entity_count);
}

#[test]
fn failed_registration_preserves_connections_without_creating_entities() {
    let mut harness = Harness::new();
    let (socket, connection) = harness.connect();
    let count = harness.app.world().entity_count();
    for (id, kind, name, error) in [
        ("", "webui", "valid", ClientError::InvalidRequest),
        ("type", "WebUI", "valid", ClientError::InvalidClientType),
        ("type-cli", "cli", "valid", ClientError::InvalidClientType),
        (
            "type-future",
            "driver",
            "valid",
            ClientError::InvalidClientType,
        ),
        ("name", "webui", "../invalid", ClientError::InvalidName),
        ("empty", "webui", "", ClientError::InvalidName),
    ] {
        assert_eq!(
            harness.register(connection, id, kind, Some(name)),
            Err(error)
        );
        assert!(harness.clients().registered(connection).is_none());
        assert!(harness.clients().get(connection).is_some());
        assert_eq!(harness.app.world().entity_count(), count);
    }
    harness.disconnect(socket, connection);
}

#[test]
fn unrelated_world_entity_does_not_participate_in_registration() {
    let mut harness = Harness::new();
    let entity = harness.app.world_mut().spawn();
    let count = harness.app.world().entity_count();
    let (socket, connection) = harness.connect();
    harness
        .register(connection, "register", "webui", Some("console"))
        .unwrap();
    assert_eq!(harness.app.world().entity_count(), count);
    harness.disconnect(socket, connection);
    assert!(harness.app.world().is_alive(entity));
    assert_eq!(harness.app.world().entity_count(), count);
}

#[test]
fn default_name_and_duplicate_registration_use_current_connection() {
    let mut harness = Harness::new();
    let (socket, connection) = harness.connect();
    let registered = harness
        .register(connection, "register", "webui", None)
        .unwrap();
    assert_eq!(registered.name, connection.get().to_string());
    assert_eq!(
        harness.register(connection, "again", "webui", Some("other")),
        Err(ClientError::DuplicateClient)
    );
    assert_eq!(
        harness.clients().registered(connection).unwrap().name,
        registered.name
    );
    harness.disconnect(socket, connection);
}

#[test]
fn closed_receiver_rejects_registration_and_sender_reports_capacity() {
    let mut harness = Harness::new();
    let (mut receiver, id) = harness.connect();
    let sender = harness.senders[&id].clone();
    for _ in 0..8 {
        sender.try_send(ClientFrame::Text("test".into())).unwrap();
    }
    assert_eq!(
        sender.try_send(ClientFrame::Binary(vec![])),
        Err(client_plugin::ClientSendError::Full)
    );
    assert!(receiver.try_recv().is_err());
    assert_eq!(
        sender.try_send(ClientFrame::Close {
            code: 1000,
            reason: String::new()
        }),
        Err(client_plugin::ClientSendError::Closed)
    );
    drop(receiver);
    assert!(sender.is_closed());
    assert_eq!(
        harness.register(id, "closed", "webui", None),
        Err(ClientError::ConnectionMissing)
    );
}

#[test]
fn duplicate_names_are_atomic_and_disconnect_releases_the_name() {
    let mut harness = Harness::new();
    let (first_rx, first) = harness.connect();
    let (second_rx, second) = harness.connect();
    harness
        .register(first, "first", "webui", Some("shared"))
        .unwrap();
    assert_eq!(
        harness.register(second, "second", "webui", Some("shared")),
        Err(ClientError::DuplicateName)
    );
    assert_eq!(harness.clients().registered(first).unwrap().name, "shared");
    assert!(harness.clients().registered(second).is_none());
    harness.disconnect(first_rx, first);
    harness.app.world().emit_event(ClientDisconnected {
        connection_id: first,
    });
    harness.app.tick();
    harness.app.tick();
    harness
        .register(second, "retry", "webui", Some("shared"))
        .unwrap();
    harness.disconnect(second_rx, second);
}

#[test]
fn selectors_read_current_registered_slots_and_skip_closed_connections() {
    let mut harness = Harness::new();
    let (receiver, connection) = harness.connect();
    harness
        .register(connection, "register", "webui", Some("console"))
        .unwrap();
    let clients = harness.clients();
    assert_eq!(
        clients
            .select(&[
                ClientSelector::Broadcast,
                ClientSelector::Type("webui".into()),
                ClientSelector::Name("console".into())
            ])
            .len(),
        1
    );
    assert!(clients
        .select(&[ClientSelector::Type("cli".into())])
        .is_empty());
    let snapshot = clients.select(&[ClientSelector::Type("webui".into())]);
    drop(receiver);
    assert!(snapshot[0].1.is_closed());
    assert!(clients.select(&[ClientSelector::Broadcast]).is_empty());
}

#[test]
fn cancelled_registration_reply_leaves_the_connection_unregistered() {
    let mut harness = Harness::new();
    let (receiver, connection) = harness.connect();
    let (sender, result) = tokio::sync::oneshot::channel();
    drop(result);
    harness.app.world().emit_event(RegisterClient {
        id: "cancelled".into(),
        connection_id: connection,
        client_type: "webui".into(),
        name: Some("unused".into()),
        reply: std::sync::Arc::new(std::sync::Mutex::new(Some(sender))),
    });
    harness.app.tick();
    harness.app.tick();
    assert!(harness.clients().registered(connection).is_none());
    assert!(harness.clients().get(connection).is_some());
    harness.disconnect(receiver, connection);
}
