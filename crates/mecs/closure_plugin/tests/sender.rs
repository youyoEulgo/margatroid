use app_runtime_plugin::RuntimePlugin;
use app_runtime_plugin::WorldEventExt;
use closure_plugin::{ClosureEvent, ClosureSystem};
use core_plugin::{App, Resource};

struct Counter(u32);
impl Resource for Counter {}

#[test]
fn a_cloned_runtime_event_sender_can_submit_closures_from_another_thread() {
    let mut app = App::new();
    app.add_plugin(RuntimePlugin::default())
        .add_system(RuntimePlugin::UPDATE, ClosureSystem);
    app.world_mut().insert_resource(Counter(0));
    let sender = app.world().event_sender();
    let another = sender.clone();
    std::thread::spawn(move || {
        sender.send_event(ClosureEvent::new(|world| {
            world.get_resource_mut::<Counter>().unwrap().0 += 1
        }));
        another.send_event(ClosureEvent::new(|world| {
            world.get_resource_mut::<Counter>().unwrap().0 += 2
        }));
    })
    .join()
    .unwrap();
    assert_eq!(app.world().get_resource::<Counter>().unwrap().0, 0);
    app.tick();
    assert_eq!(app.world().get_resource::<Counter>().unwrap().0, 3);
    app.tick();
    assert_eq!(app.world().get_resource::<Counter>().unwrap().0, 3);
}
