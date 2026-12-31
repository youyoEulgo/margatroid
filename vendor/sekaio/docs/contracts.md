# Macro contract checks

A definition does not install a system. Use a single activation mode, with at least one input for an event-driven system.

```compile_fail
use sekaio::prelude::*;
#[derive(Event)] struct Ping;
#[system(always, on(Ping))]
fn conflicting(_: &mut World) {}
```

```compile_fail
use sekaio::prelude::*;
#[system(on())]
fn empty(_: &mut World) {}
```

Declared outputs must implement the right trait, even without the inspector.

```compile_fail
use sekaio::prelude::*;
#[derive(Component)] struct Position;
#[system(always, emits(Position))]
fn invalid(_: &mut World) {}
```

```compile_fail
use sekaio::prelude::*;
#[derive(Event)] struct Ping;
#[system(always, spawns(Ping))]
fn invalid(_: &mut World) {}
```

Schedules require an explicit lifetime.

```compile_fail
use sekaio::prelude::*;
#[derive(Schedule)] struct Ambiguous;
```

Only asynchronous functions may define tasks.

```compile_fail
use sekaio::prelude::*;
#[async_task]
fn sync_work() {}
```

Runtime setup and system registration are separate assembly operations.

```rust
use sekaio::prelude::*;
#[system(always)]
fn update(_world: &mut World) {}
let mut app = App::new();
Runtime::default().install(&mut app);
#[cfg(feature = "async")]
AsyncRuntime::install(&mut app);
app.add_system(Update, update);
app.tick();
```

List each type once per relation. Mutable access subsumes shared access to the same type.

```compile_fail
use sekaio::prelude::*;
#[derive(Event)] struct Ping;
#[system(on(Ping, Ping))]
fn repeated(_: &mut World) {}
```

```compile_fail
use sekaio::prelude::*;
#[derive(Component)] struct Position;
#[system(always, reads(Position), writes(Position))]
fn overlapping(_: &mut World) {}
```

```compile_fail
use sekaio::prelude::*;
#[derive(Resource)] struct Log;
#[system(always, resources(Log), resources_mut(Log))]
fn overlapping(_: &mut World) {}
```

```compile_fail
use sekaio::prelude::*;
#[derive(Event)] struct Ping;
#[async_task(emits(Ping, Ping))]
async fn duplicate_output() {}
```
