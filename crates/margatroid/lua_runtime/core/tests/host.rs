use lua_runtime_core::host::{
    self, HostDefinition, HostKind, LuaFailureClass, LuaFailureDiagnostic, Margatroid,
};
use mlua::{AnyUserData, Lua};
use serde_json::json;

fn host(kind: HostKind) -> (Lua, AnyUserData) {
    let lua = Lua::new();
    let object = Margatroid::install(
        &lua,
        HostDefinition {
            kind,
            context: json!({"kind":"spoof", "identity":"trusted", "object":{},"array":[],"null":null}),
        },
    )
    .unwrap();
    (lua, object)
}

#[test]
fn platform_is_a_fresh_host_snapshot_for_both_entry_kinds() {
    for kind in [HostKind::Driver, HostKind::Tool] {
        let (lua, _) = host(kind);
        let fields: (String, String, String, String) = lua.load(r#"
            margatroid.context.platform.family = 'spoof'
            local p = margatroid.context.platform
            return p.os, p.arch, p.family, p.separator
        "#).eval().unwrap();
        assert_eq!(fields.0, std::env::consts::OS);
        assert_eq!(fields.1, std::env::consts::ARCH);
        assert_eq!(fields.2, std::env::consts::FAMILY);
        assert_eq!(fields.3, std::path::MAIN_SEPARATOR_STR);
    }
}

#[test]
fn task_send_requires_explicit_source_and_pins_only_trusted_peers() {
    let (lua, _) = host(HostKind::Tool);
    let peer = |execution| json!({"agent":"/a","task_id":"t","execution_id":execution});
    for (name, id) in [("first", "1"), ("same", "1"), ("next_peer", "2")] {
        lua.globals()
            .set(name, host::peer_value(&lua, peer(id)).unwrap())
            .unwrap();
    }
    assert!(host::peer_value(&lua, json!(["/a", "t", "1"])).is_err());
    assert!(host::peer_value(&lua, json!({"agent":"/a","task_id":"t"})).is_err());
    lua.load(r#"
        assert(first == same and first ~= next_peer and first ~= margatroid.task.self)
        assert(first.agent=='/a' and first.task_id=='t')
        assert(not pcall(function() return first.execution_id end))
        assert(not pcall(function() first.agent='/b' end))
        assert(type(margatroid.task.self)=='userdata' and margatroid.task.self==margatroid.task.self)
        assert(not pcall(function() return margatroid.agent.self end))
    "#).exec().unwrap();
    let send = |source: &str| host::send_arguments(&lua, lua.load(source).eval().unwrap());
    assert_eq!(send("return first, {margatroid.data.null,margatroid.context.object,margatroid.context.array}, margatroid.task.self").unwrap(),
        json!({"target":{"agent":"/a","task_id":"t"},"value":[null,{},[]],"with_source":true,"expected":"1"}));
    assert_eq!(
        send("return 't', nil, nil").unwrap(),
        json!({"target":"t","value":null,"with_source":false,"expected":null})
    );
    assert_eq!(
        send("return {agent='/a',task_id='t'}, false, nil").unwrap(),
        json!({"target":{"agent":"/a","task_id":"t"},"value":false,"with_source":false,"expected":null})
    );
    for invalid in [
        "'t',1",
        "'t',1,nil,nil",
        "'t',1,false",
        "'t',1,first",
        "'t',first,nil",
        "margatroid.task.self,1,nil",
        "{agent='/a',task_id='t',execution_id='1'},1,nil",
        "{task_id=1},1,nil",
        "{agent=false,task_id='t'},1,nil",
        "1,1,nil",
    ] {
        assert!(send(&format!("return {invalid}")).is_err(), "{invalid}");
    }
}

#[tokio::test]
async fn peer_methods_reject_bad_inputs_before_dispatch() {
    let (lua, object) = host(HostKind::Tool);
    let callbacks = lua.create_table().unwrap();
    host::install_peer_operations(&lua, &callbacks, |_, _| async {
        panic!("invalid call reached service")
    })
    .unwrap();
    Margatroid::enable(&object, callbacks).unwrap();
    lua.load(
        r#"
        local a,t = margatroid.agent,margatroid.task
        assert(not pcall(a.creator,a,42))
        assert(not pcall(a.creator,a,'/a',nil))
        assert(not pcall(t.wait_closed,t,{agent='/a',task_id='t',execution_id='1'}))
        assert(not pcall(t.wait_closed,t,t.self))
        assert(not pcall(a.get_data,a,'x',{agent=42}))
        assert(not pcall(a.list_data,a,{unknown='bad'}))
        assert(not pcall(a.set_data,a,'x'))
        assert(not pcall(a.set_data,a,{'x'}))
        assert(not pcall(a.set_data,a,{x=true},{visibility='bad'}))
        assert(not pcall(a.set_data,a,'x',true,{agent='/b'}))
        assert(not pcall(a.delete_data,a,'x',{}))
    "#,
    )
    .exec_async()
    .await
    .unwrap();
}

#[test]
fn table_result_unwrap_is_explicit_and_repeatable() {
    let lua = Lua::new();
    let good = host::table_outcome(&lua, Ok(json!([{"content":"ok"}]))).unwrap();
    let bad = host::table_outcome(&lua, Err(mlua::Error::runtime("missing page"))).unwrap();
    lua.globals().set("good", good).unwrap();
    lua.globals().set("bad", bad).unwrap();
    lua.load(
        r#"
        for i=1,2 do
            local rows,err=good:unwrap()
            assert(rows[1].content=='ok' and err==nil)
            local v,e=bad:unwrap()
            assert(v==nil and e.stage=='to_table' and e.message:find('missing page'))
        end
        assert(not pcall(function() good:unwrap(1) end))
    "#,
    )
    .exec()
    .unwrap();
}

#[test]
fn entry_inputs_are_fresh_and_cannot_be_host_metadata() {
    let (lua, _) = host(HostKind::Tool);
    let argument = json!({"object":{}, "array":[], "nested":{"value":42},"null":null});
    let binding = json!({"nested":{"value":7},"task_id":"registered"});
    let check = lua
        .load(
            r#"function(argument, binding)
        assert(argument.nested.value == 42 and binding.nested.value == 7)
        assert(argument.null == margatroid.data.null)
        assert(binding.task_id == 'registered' and margatroid.context.task_id == nil)
        argument.nested.value = 0
        binding.nested.value = 0
        return argument.object, argument.array
    end"#,
        )
        .eval::<mlua::Function>()
        .unwrap();
    for _ in 0..2 {
        let inputs = host::entry_arguments(&lua, &argument, Some(&binding)).unwrap();
        let (object, array): (mlua::Value, mlua::Value) = check.call(inputs).unwrap();
        assert_eq!(host::data::from_lua(&lua, object).unwrap(), json!({}));
        assert_eq!(host::data::from_lua(&lua, array).unwrap(), json!([]));
    }
    assert!(
        host::entry_arguments(&lua, &argument, None)
            .unwrap()
            .1
            .is_nil()
    );
    assert_eq!(
        host::entry_arguments(&lua, &argument, Some(&json!(false)))
            .unwrap()
            .1,
        mlua::Value::Boolean(false)
    );
    for key in ["argument", "arguments", "binding"] {
        let definition = HostDefinition {
            kind: HostKind::Driver,
            context: json!({(key): {}}),
        };
        assert!(Margatroid::install(&Lua::new(), definition).is_err());
    }
}

#[tokio::test]
async fn configure_is_metadata_only_and_identity_fields_are_readonly_copies() {
    let (lua, _) = host(HostKind::Tool);
    lua.load(r#"
        assert(type(margatroid)=='userdata')
        assert(margatroid.context.kind=='tool')
        local loaded_context=margatroid.context; loaded_context.kind='driver'; loaded_context.identity='tampered'
        assert(margatroid.context.argument==nil and margatroid.context.arguments==nil and margatroid.context.binding==nil)
        assert(margatroid.context.kind=='tool' and margatroid.context.identity=='trusted')
        assert(margatroid.context.null == margatroid.data.null)
        for _,field in ipairs({'context','files','data','text','process','mcl','message','block','config','turn','inference','agent','workspace','tools','task'}) do
            assert(not pcall(function() margatroid[field]={} end))
        end
        assert(not pcall(function() margatroid() end))
        assert(not pcall(function() margatroid:task_write('old alias') end))
        assert(task_write==nil and process_open==nil and args==nil and context==nil)
        assert(margatroid.data.null ~= nil)
        assert(not pcall(function() margatroid.data.null = 'changed' end))
        for _, old in ipairs({'history','version','arguments','null','tool','process_open','await_any',
            'read_file','write_file','read_dir','metadata','canonicalize','json_encode',
            'json_decode','yaml_encode','yaml_decode','toml_encode','toml_decode',
            'base64_encode','base64_decode'}) do
            local ok, value = pcall(function() return margatroid[old] end)
            assert(not ok or value == nil, old)
        end
        assert(not pcall(function() margatroid.agent:wake() end))
        for _, name in ipairs({'files','data','text','process','mcl','message','block','config','turn','inference','agent','workspace','tools','task'}) do
            assert(type(margatroid[name]) == 'userdata')
            assert(margatroid[name] == margatroid[name])
            assert(not pcall(function() margatroid[name].extra = true end))
        end
    "#).exec().unwrap();
    for expression in [
        "margatroid:log('info','x')",
        "margatroid.data:encode('json', {})",
        "margatroid.data:decode('json', '{}')",
        "margatroid.files:read('x')",
        "margatroid.text:search('x', 'x')",
        "margatroid.tools:register({})",
        "margatroid.process:start('/bin/true', {})",
        "margatroid.task:append_output('x')",
        "margatroid.task:list()",
    ] {
        let error = lua.load(expression).exec_async().await.unwrap_err();
        assert!(
            error.to_string().contains("unavailable during configure"),
            "{error}"
        );
    }
}

#[tokio::test]
async fn enable_freezes_callbacks_and_retains_only_current_identity() {
    for kind in [HostKind::Driver, HostKind::Tool] {
        let (lua, object) = host(kind);
        let callbacks = lua.create_table().unwrap();
        host::data::install(&lua, &callbacks, std::path::PathBuf::new()).unwrap();
        callbacks
            .set(
                "mcl_expression",
                lua.create_function(|_, block: String| Ok(block)).unwrap(),
            )
            .unwrap();
        callbacks
            .set(
                "task_read_output",
                lua.create_async_function(|_, (): ()| async { Ok("tool") })
                    .unwrap(),
            )
            .unwrap();
        callbacks
            .set(
                "log",
                lua.create_async_function(|_, (_level, _text): (String, String)| async {
                    tokio::task::yield_now().await;
                    Ok(())
                })
                .unwrap(),
            )
            .unwrap();
        Margatroid::enable(&object, callbacks.clone()).unwrap();
        callbacks
            .set(
                "task_read_output",
                lua.create_async_function(|_, (): ()| async { Ok("tampered") })
                    .unwrap(),
            )
            .unwrap();
        callbacks
            .set(
                "mcl_expression",
                lua.create_function(|_, _: String| Ok("tampered")).unwrap(),
            )
            .unwrap();
        lua.load(
            r#"
            assert(margatroid.data:encode('json', margatroid.context.object)=='{}')
            assert(margatroid.data:encode('json', margatroid.context.array)=='[]')
            margatroid:log('info','hello')
            assert(margatroid.mcl:expression('driver')=='driver')
            assert(margatroid.task:read_output()=='tool')
        "#,
        )
        .exec_async()
        .await
        .unwrap();
        assert!(Margatroid::enable(&object, callbacks).is_err());
    }
}

#[tokio::test]
async fn every_group_dispatches_plain_callbacks_and_rejects_wrong_capabilities() {
    let groups: &[(&str, &[&str])] = &[
        (
            "files",
            &[
                "read",
                "write",
                "list",
                "info",
                "create_directory",
                "matches",
            ],
        ),
        ("data", &["encode", "decode", "image_prepare"]),
        ("text", &["search"]),
        ("process", &["start"]),
        ("http", &["request"]),
        ("mcl", &["expression", "effect"]),
        ("message", &["from_table"]),
        (
            "block",
            &[
                "create",
                "append",
                "set",
                "insert",
                "remove",
                "move",
                "clear",
                "take",
                "snapshot",
                "snapshots",
                "restore",
            ],
        ),
        ("config", &["get", "set", "delete"]),
        ("inference", &["set_model"]),
        ("turn", &["start", "finish"]),
        (
            "agent",
            &[
                "create",
                "stop",
                "data_dir",
                "info",
                "ready",
                "set_driver_state",
                "notify",
            ],
        ),
        ("workspace", &["agents"]),
        (
            "tools",
            &["register", "import", "import_wrapper", "set_wrapper"],
        ),
        (
            "task",
            &[
                "return_result",
                "finish",
                "list",
                "append_output",
                "replace_output",
                "read_output",
                "send",
                "receive",
            ],
        ),
    ];
    assert_eq!(groups.len(), 15);
    assert_eq!(
        groups
            .iter()
            .map(|(_, methods)| methods.len())
            .sum::<usize>(),
        52
    );
    for kind in [HostKind::Driver, HostKind::Tool] {
        let (lua, object) = host(kind);
        let callbacks = lua.create_table().unwrap();
        for &(group, names) in groups {
            for &name in names {
                let key = format!("{group}_{name}");
                let expected = key.clone();
                callbacks
                    .set(
                        key,
                        lua.create_function(move |_, (text, number): (String, i64)| {
                            assert_eq!(text, "literal");
                            assert_eq!(number, 42);
                            Ok(expected.clone())
                        })
                        .unwrap(),
                    )
                    .unwrap();
            }
        }
        for &(group, names) in groups {
            let allowed = true;
            for &name in names {
                let error = lua
                    .load(format!("margatroid.{group}:{name}('literal', 42)"))
                    .exec_async()
                    .await
                    .unwrap_err();
                let cause = error
                    .chain()
                    .find_map(|cause| cause.downcast_ref::<host::SharedHostError>())
                    .unwrap();
                assert_eq!(
                    cause.kind,
                    if allowed {
                        host::SharedHostErrorKind::Unavailable
                    } else {
                        host::SharedHostErrorKind::InvalidExecutionContext
                    }
                );
            }
        }
        // The callback selection must also survive clearing the source table.
        Margatroid::enable(&object, callbacks.clone()).unwrap();
        callbacks.clear().unwrap();
        for &(group, names) in groups {
            let allowed = true;
            for &name in names {
                let result = lua
                    .load(format!("return margatroid.{group}:{name}('literal', 42)"))
                    .eval_async::<String>()
                    .await;
                if allowed {
                    assert_eq!(result.unwrap(), format!("{group}_{name}"));
                } else {
                    let error = result.unwrap_err();
                    let cause = error
                        .chain()
                        .find_map(|cause| cause.downcast_ref::<host::SharedHostError>())
                        .unwrap();
                    assert_eq!(
                        cause.kind,
                        host::SharedHostErrorKind::InvalidExecutionContext
                    );
                }
            }
        }
        for expression in [
            "margatroid.files:encode()",
            "margatroid.data:read()",
            "margatroid.text:start()",
        ] {
            let error = lua.load(expression).exec_async().await.unwrap_err();
            let cause = error
                .chain()
                .find_map(|cause| cause.downcast_ref::<host::SharedHostError>())
                .unwrap();
            assert_eq!(
                cause.kind,
                host::SharedHostErrorKind::InvalidExecutionContext
            );
        }
    }
}

#[derive(Debug)]
struct DomainError;
impl std::fmt::Display for DomainError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DomainKind: actual business message")
    }
}
impl std::error::Error for DomainError {}

#[test]
fn diagnostics_preserve_actual_external_class_and_message_without_wrapper() {
    let lua = Lua::new();
    lua.globals()
        .set(
            "fail",
            lua.create_function(|_, (): ()| -> mlua::Result<()> {
                Err(mlua::Error::external(DomainError))
            })
            .unwrap(),
        )
        .unwrap();
    let error = lua
        .load("fail()")
        .set_name("diagnostic.lua")
        .exec()
        .unwrap_err();
    let diagnostic = LuaFailureDiagnostic::capture_with(&error, |cause| {
        cause
            .downcast_ref::<DomainError>()
            .map(|_| "actual business message".into())
    });
    assert_eq!(diagnostic.class, LuaFailureClass::External);
    assert_eq!(diagnostic.message, "actual business message");
    assert!(diagnostic.traceback.unwrap().contains("diagnostic.lua"));
    let message = "business prefix:42: retain\nstack traceback: authored details";
    let diagnostic = LuaFailureDiagnostic::capture(&mlua::Error::external(message));
    assert_eq!(diagnostic.message, message);
}

#[tokio::test]
async fn concurrent_namespace_dispatch_releases_userdata_borrows_before_await() {
    let (lua, object) = host(HostKind::Tool);
    let callbacks = lua.create_table().unwrap();
    callbacks
        .set("wait_any", host::install_wait_any(&lua).unwrap())
        .unwrap();
    let (entered, waiting) = tokio::sync::oneshot::channel();
    let entered = std::sync::Arc::new(std::sync::Mutex::new(Some(entered)));
    callbacks
        .set(
            "task_receive",
            lua.create_async_function(move |lua, ()| {
                let entered = entered.clone();
                async move {
                    let object: AnyUserData = lua.globals().get("margatroid")?;
                    drop(object.borrow_mut::<Margatroid>()?);
                    entered.lock().unwrap().take().unwrap().send(()).unwrap();
                    std::future::pending::<mlua::Result<()>>().await
                }
            })
            .unwrap(),
        )
        .unwrap();
    let waiting = std::sync::Arc::new(tokio::sync::Mutex::new(Some(waiting)));
    callbacks
        .set(
            "task_append_output",
            lua.create_async_function(move |lua, ()| {
                let waiting = waiting.clone();
                async move {
                    waiting.lock().await.take().unwrap().await.unwrap();
                    let object: AnyUserData = lua.globals().get("margatroid")?;
                    drop(object.borrow_mut::<Margatroid>()?);
                    Ok("written")
                }
            })
            .unwrap(),
        )
        .unwrap();
    Margatroid::enable(&object, callbacks).unwrap();
    let result: (String, String) = lua
        .load(
            r#"return margatroid:wait_any({
        receive=function() return margatroid.task:receive() end,
        write=function() return margatroid.task:append_output() end,
    })"#,
        )
        .eval_async()
        .await
        .unwrap();
    assert_eq!(result, ("write".into(), "written".into()));
}

#[test]
fn diagnostic_file_origins_preserve_full_raw_trace_and_clean_message() {
    let lua = Lua::new();
    for origin in [
        "@/some dir/resource/main.lua",
        "@C:/some dir/resource/main.lua",
        "@protocol-fixture.lua",
        "@Directory file.lua",
    ] {
        let error = lua
            .load("error('specific failure')")
            .set_name(origin)
            .exec()
            .unwrap_err();
        let raw = error.to_string();
        let captured = LuaFailureDiagnostic::capture(&error);
        assert_eq!(captured.message, "specific failure");
        let location = format!("{}:1", origin.trim_start_matches('@'));
        assert!(raw.contains(&location));
        assert!(captured.traceback.unwrap().contains(&location));
        let external = LuaFailureDiagnostic::capture(&mlua::Error::external(format!(
            "{location}: business message"
        )));
        assert_eq!(external.message, format!("{location}: business message"));
        let syntax = lua.load("local =").set_name(origin).exec().unwrap_err();
        let captured = LuaFailureDiagnostic::capture(&syntax);
        assert_eq!(captured.class, LuaFailureClass::Syntax);
        assert!(!captured.message.contains(origin.trim_start_matches('@')));
    }
}

#[test]
fn diagnostics_split_real_traceback_and_strip_only_anchored_lua_location() {
    let lua = Lua::new();
    let error = lua.load("error('specific failure')").exec().unwrap_err();
    let captured = LuaFailureDiagnostic::capture(&error);
    assert_eq!(captured.class, LuaFailureClass::Runtime);
    assert_eq!(captured.message, "specific failure");
    assert!(captured.traceback.unwrap().contains("stack traceback:"));
    let captured = LuaFailureDiagnostic::capture(&mlua::Error::RuntimeError(
        "business report:12: preserve".into(),
    ));
    assert_eq!(captured.message, "business report:12: preserve");
}

#[tokio::test]
async fn sleep_is_execute_only_and_accepts_one_nonnegative_integer() {
    for kind in [HostKind::Driver, HostKind::Tool] {
        let (lua, object) = host(kind);
        let callbacks = lua.create_table().unwrap();
        callbacks
            .set("time_sleep", host::install_sleep(&lua).unwrap())
            .unwrap();
        let call = "margatroid.time:sleep(0)";
        assert!(lua.load(call).exec_async().await.is_err());
        Margatroid::enable(&object, callbacks).unwrap();
        lua.load(call).exec_async().await.unwrap();
        for args in ["", "nil", "-1", "1.5", "'5'", "true", "0, 1"] {
            let code = format!("margatroid.time:sleep({args})");
            assert!(lua.load(code).exec_async().await.is_err(), "{args}");
        }
        let start = tokio::time::Instant::now();
        lua.load("assert(select('#', margatroid.time:sleep(20)) == 0)")
            .exec_async()
            .await
            .unwrap();
        assert!(start.elapsed() >= std::time::Duration::from_millis(20));
    }
}

#[tokio::test]
async fn wait_any_can_cancel_a_long_sleep_without_blocking_the_runtime() {
    let (lua, object) = host(HostKind::Driver);
    let callbacks = lua.create_table().unwrap();
    callbacks
        .set("time_sleep", host::install_sleep(&lua).unwrap())
        .unwrap();
    callbacks
        .set("wait_any", host::install_wait_any(&lua).unwrap())
        .unwrap();
    Margatroid::enable(&object, callbacks).unwrap();
    let race = lua.load(
        r#"local winner = margatroid:wait_any({
            slow = function() margatroid.time:sleep(10000) end,
            fast = function() margatroid.time:sleep(5) end,
        })
        assert(winner == 'fast')
        margatroid.time:sleep(1)"#,
    );
    tokio::time::timeout(std::time::Duration::from_secs(2), race.exec_async())
        .await
        .unwrap()
        .unwrap();
}
