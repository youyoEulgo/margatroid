use sekaio::prelude::*;
use sekaio::Kind;

#[derive(Component)]
struct Data<T>(T);
#[derive(Resource, Default)]
struct Log(Vec<u8>);
#[derive(Event)]
struct Ping;
#[derive(Event)]
#[sekaio(requires_listener = false)]
struct Other;
#[derive(Schedule)]
#[sekaio(once)]
struct Init;
#[derive(Schedule)]
#[sekaio(recurring)]
struct Loop;

#[async_task(emits(Ping))]
async fn work(value: u8) -> u8 {
    value
}

#[system(always, emits(Ping))]
fn begin(world: &mut World) {
    world.get_resource_mut::<Log>().unwrap().0.push(1);
    world.emit_event(Ping);
}

/// Handle either input exactly once per frame.
#[system(on(Ping, Other), reads(Data<u8>), resources_mut(Log), spawns(work))]
fn receive(world: &mut World) {
    let n = world.event_reader::<Ping>().len() + world.event_reader::<Other>().len();
    world.get_resource_mut::<Log>().unwrap().0.push(n as u8);
}

fn assemble(app: &mut App) {
    app.world_mut().insert_resource(Log::default());
    app.add_schedule(Init)
        .add_schedule(Loop)
        .add_system(Init, begin)
        .add_system(Loop, receive);
}

#[test]
fn definitions_do_not_auto_register_or_execute() {
    let mut app = App::new();
    assert!(!app.contains_schedule(Init));
    assert!(app.check_listener::<Ping>().is_err());
    assert!(app.check_listener::<Other>().is_ok());
    assemble(&mut app);
    app.tick();
    app.world().emit_event(Other);
    app.tick();
    app.tick();
    assert_eq!(app.world().get_resource::<Log>().unwrap().0, [1, 2]);
    let id = app.world_mut().spawn();
    app.world_mut().insert_component(id, Data(7u8));
    assert_eq!(app.world().get_component::<Data<u8>>(id).unwrap().0, 7);
}

#[test]
fn definitions_include_source_and_typed_relations() {
    assert_eq!(Data::<u8>::definition().kind, Kind::Component);
    assert_eq!(Log::definition().kind, Kind::Resource);
    assert_eq!(Ping::definition().kind, Kind::Event);
    assert_eq!(Init::definition().kind, Kind::Schedule);
    let def = receive::definition();
    assert_eq!(def.kind, Kind::System);
    assert_eq!(def.source.file, file!());
    assert_eq!(def.source.module, module_path!());
    assert_eq!(def.source.package, "sekaio");
    assert!(def.docs.contains("Handle either input"));
    assert_eq!(
        def.inputs,
        [Ping::definition().name, Other::definition().name]
    );
    assert_eq!(def.reads, [Data::<u8>::definition().name]);
    assert_eq!(def.resources_mut, [Log::definition().name]);
    assert_eq!(def.spawns, [work::definition().name]);
    assert_eq!(work::definition().kind, Kind::AsyncTask);
    assert_eq!(work::definition().emits, [Ping::definition().name]);
    drop(work(2));
}

#[cfg(feature = "inspector")]
#[test]
fn assembly_keeps_once_schedule_after_execution() {
    let mut app = App::new();
    assemble(&mut app);
    app.tick();
    let info = app.assembly();
    assert_eq!(info.schedules.len(), 2);
    assert!(info.schedules[0].once);
    assert_eq!(
        info.schedules[0].definition.as_ref().unwrap().name,
        Init::definition().name
    );
    assert!(!info.schedules[1].once);
    assert!(info.schedules[0].systems[0].always);
    let listener = &info.schedules[1].systems[0];
    assert_eq!(listener.definition.as_ref().unwrap().kind, Kind::System);
    assert_eq!(
        listener.inputs,
        [Ping::definition().name, Other::definition().name]
    );
    assert_eq!(
        listener.definition.as_ref().unwrap().spawns,
        [work::definition().name]
    );
}

#[cfg(feature = "inspector")]
#[test]
fn only_explicit_fields_are_inspectable() {
    struct Private;
    fn status(_: &Private) -> String {
        "ready".into()
    }
    #[derive(Resource)]
    struct State {
        #[sekaio(inspect)]
        count: u32,
        #[sekaio(inspect_with = status)]
        connection: Private,
        _token: Private,
    }
    let state = State {
        count: 7,
        connection: Private,
        _token: Private,
    };
    assert_eq!(
        state.inspect_fields(),
        [("count", "7".into()), ("connection", "ready".into())]
    );
}

#[test]
fn descriptors_expose_effective_policies_without_registration() {
    assert_eq!(Ping::definition().requires_listener, Some(true));
    assert_eq!(Other::definition().requires_listener, Some(false));
    assert_eq!(Loop::definition().once, Some(false));
    assert_eq!(Init::definition().once, Some(true));
    assert_eq!(begin::definition().always, Some(true));
    assert_eq!(receive::definition().always, Some(false));
    assert_eq!(work::definition().always, None);
}
