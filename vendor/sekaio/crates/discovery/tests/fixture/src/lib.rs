#[cfg(any())]
mod disabled;

#[path = "custom.rs"]
mod hidden;

#[derive(ecs::Event)]
#[sekaio(requires_listener = false)]
struct Unused;

#[derive(other::Component)]
struct Foreign;

#[ecs::system(on(Unused, Unused), reads(Data), writes(Data))]
fn incorrect(_: &mut World) {}
