# MECS compatibility: first-stage checklist

**Not a drop-in replacement.** Assembly needs a source port. Delayed delivery and shutdown draining need a behavior decision before migration. This is a static public API audit, not a test result.

Paths below are relative to `sekaio/` (current) or `../margatroid/crates/mecs/` (old). Consumer paths are relative to `../margatroid/crates/margatroid/`.

## Public API and porting recommendations

- [ ] Use `sekaio` for ECS, `sekaio-runtime-core` for frame contracts and `sekaio-async-runtime-core` for submission and replies. Do not mix MECS and Sekaio types.
- [ ] Replace installation hooks with explicit [`compose!` declarations](architecture.md#declarative-composition), preserving phase order and system order. Only Compose depends on the runtime plugins. The host owns the driver and the executor controller.
- [ ] Review runtime errors and update tests for compile-time rejection of App registration. Handwritten assembly uses detached schedules and `App::from_parts`.

## Missing behavior: migration gate

- [ ] **Decide whether to preserve frame delays.** Sekaio has next-tick batches but no `EventQueue::send_event_after`, `EventEmitter::emit_event_after`, `World::emit_event_after`, `RuntimeEventSender::send_event_after` or `WorldEventExt::send_event_after`. `EventSnapshot::pending_event_count` counts pending events; old `normal_event_count` included delayed work and `nearest_normal_event_delay` has no equivalent. Compare old `core_plugin/src/{events,world}.rs`, `app_runtime_plugin/src/{plugin,resource}.rs` with current `crates/core/src/{events,world}.rs`, `crates/runtime-core/src/resource.rs`.
- [ ] **Resolve shutdown before replacing counters.** Old `World::fast_forward_events` advanced to the nearest due batch; `App::fast_forward_tick` combined that jump with a tick. The old event-driven loop used it after the initial frame; Sekaio uses ordinary ticks. Neither jump API remains. Preserve logical frame order and account for delayed work in the drain condition, or explicitly retire that contract. A field rename and `tick()` alone cannot drain a `u64::MAX` delay as before. See old `core_plugin/src/app.rs`, `app_runtime_plugin/src/resource.rs`; current `crates/core/src/app.rs`, `crates/runtime/src/driver.rs`; consumer `compose/src/handler.rs`.

## Tests required before migration

- [ ] Compile a downstream fixture with manual traits, setup functions, string and typed schedules, and error matches. Check default features and a core/runtime-only fixture without defaults. Verify startup runs once, phase order, duplicate installation and late registration. Start from old `core_plugin/tests/public_api.rs` and current `crates/core/tests/public_api.rs`.
- [ ] Compare event traces: delays 0 and 2 arrive on ordinary ticks 1 and 3; equal deadlines preserve insertion order; the next tick clears readers. Jump to the earliest deadline, verify remaining delays, then drain `u64::MAX` and a delayed follow-up without overflow. Port both `shutdown_fast_forwards_*` cases from consumer `compose/tests/application_shutdown.rs`, including submission during drain.
- [ ] Exercise both run modes: initially stopped then resumed, external wake from idle, next-tick startup emission and fixed-frame pacing. Verify async progress, queued/active counts, rejection during drain, replies and panic cleanup. Compare old `app_runtime_plugin/tests/run_until.rs`, `async_runtime_plugin/tests/runtime_progress.rs` with current `crates/runtime/tests/run_until.rs`, `crates/workspace-check/tests/runtime_progress.rs`.
