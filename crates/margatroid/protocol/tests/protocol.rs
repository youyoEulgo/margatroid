use margatroid_protocol::*;
use serde_json::{Value, json};

fn absolute(path: &str) -> String {
    if cfg!(windows) {
        format!(r"C:\{}", path.replace('/', r"\"))
    } else {
        format!("/{path}")
    }
}

const WRAPPER_ENTRY: &str = if cfg!(windows) { "main.cmd" } else { "main.sh" };

fn parse(kind: &str, message: Value) -> Result<ClientMessage, ProtocolError> {
    parse_client_message(&json!({"type":kind,"id":"request-1","message":message}).to_string())
}
fn target() -> Value {
    json!({"address":"/demo/coder"})
}
fn error() -> Value {
    json!({"code":"Rejected","message":"safe failure"})
}

#[test]
fn all_client_types_round_trip_and_keep_request_ids() {
    let cases = vec![
        (
            "connection.register",
            json!({"client_type":"webui","name":"browser"}),
        ),
        ("model.config.req", json!({})),
        ("model.config.update", json!({"content":"[[models]]"})),
        ("workspace.req", json!({})),
        ("resource.req", json!({})),
        (
            "workspace.create",
            json!({"address":"/demo","alias":"Demo","project_root":absolute("project")}),
        ),
        ("workspace.delete", json!({"address":"/demo"})),
        (
            "workspace.rename",
            json!({"address":"/demo","alias":"Demo renamed"}),
        ),
        (
            "agent.rename",
            json!({"workspace":"/demo","agent_id":"opaque-agent-record","alias":null}),
        ),
        (
            "agent.start",
            json!({"mode":"existing","workspace":"/demo","node_name":"coder"}),
        ),
        ("agent.stop", target()),
        (
            "agent.archive",
            json!({"workspace":"/demo","node_name":"coder"}),
        ),
        (
            "agent.database.upgrade",
            json!({"workspace":"/demo","agent_id":"record-1","from_version":1,"to_version":2}),
        ),
        ("agent.req", json!({})),
        ("agent.ui.req", target()),
        ("agent.turn.req", target()),
        (
            "agent.turn.abort",
            json!({"address":"/demo/coder","turn":"turn-1"}),
        ),
        ("agent.task.req", target()),
        ("agent.usage.req", target()),
        ("agent.log.req", target()),
        ("agent.config.get", target()),
        ("agent.config.read", target()),
        (
            "agent.config.update",
            json!({"address":"/demo/coder","content":"","revision":"ab01".repeat(16)}),
        ),
        (
            "agent.wrapper.set",
            json!({"address":"/demo/coder","alias":null}),
        ),
        (
            "agent.config.set",
            json!({"address":"/demo/coder","path":"key","value":false}),
        ),
        (
            "agent.config.delete",
            json!({"address":"/demo/coder","path":"key"}),
        ),
        (
            "agent.model.set",
            json!({"address":"/demo/coder","parameters":{"model":"demo"}}),
        ),
        (
            "agent.evaluate",
            json!({"address":"/demo/coder","expression":"block"}),
        ),
        (
            "agent.message.send",
            json!({"address":"/demo/coder","messages":[{"type":"user","content":"hi"}]}),
        ),
        ("agent.turn.start", target()),
        (
            "agent.turn.finish",
            json!({"address":"/demo/coder","turn":"one"}),
        ),
        (
            "agent.driver.send",
            json!({"address":"/demo/coder","value":null}),
        ),
        (
            "agent.tool.import",
            json!({"address":"/demo/coder","alias":"demo","locator":"tool:margatroid/demo:dev"}),
        ),
        (
            "agent.tool.call",
            json!({"address":"/demo/coder","messages":[{"type":"assistant","tool_calls":[{"id":"x","tool_name":"demo","arguments":"{}"}]}],"turn":"t"}),
        ),
        (
            "agent.block.create",
            json!({"address":"/demo/coder","block":"b"}),
        ),
        (
            "agent.block.set",
            json!({"address":"/demo/coder","block":"b","messages":[]}),
        ),
        (
            "agent.block.append",
            json!({"address":"/demo/coder","block":"b","messages":[]}),
        ),
        (
            "agent.block.read",
            json!({"address":"/demo/coder","block":"b"}),
        ),
        (
            "agent.block.edit",
            json!({"address":"/demo/coder","block":"b","index":u64::MAX,
                   "revision":"ab01".repeat(16),"messages":[]}),
        ),
        (
            "agent.block.snapshot",
            json!({"address":"/demo/coder","name":"saved"}),
        ),
        ("agent.block.snapshots", target()),
        (
            "agent.block.restore",
            json!({"address":"/demo/coder","id":1}),
        ),
    ];
    assert_eq!(cases.len(), 42);
    for (kind, payload) in cases {
        let request = parse(kind, payload).unwrap();
        assert_eq!(request.id(), "request-1");
        let encoded = serde_json::to_value(&request).unwrap();
        assert_eq!(encoded["type"], kind);
        assert_eq!(parse_client_message(&encoded.to_string()).unwrap(), request);
    }
}

#[test]
fn operations_require_their_own_fields_and_standard_messages() {
    for (kind, mut fields) in [
        ("agent.evaluate", json!({"expression":" "})),
        ("agent.config.get", json!({"path":"ignored"})),
        ("agent.config.read", json!({"path":"ignored"})),
        ("agent.config.update", json!({"content":""})),
        ("agent.config.update", json!({"revision":"a".repeat(64)})),
        ("agent.wrapper.set", json!({})),
        ("agent.wrapper.set", json!({"alias":""})),
        ("agent.wrapper.set", json!({"alias":false})),
        ("agent.config.set", json!({"path":"missing-value"})),
        ("agent.config.delete", json!({"path":""})),
        ("agent.model.set", json!({"parameters":[]})),
        ("agent.block.create", json!({"block":"../bad"})),
        ("agent.block.read", json!({"block":"../bad"})),
        ("agent.block.read", json!({"block":"b","index":0})),
        (
            "agent.block.append",
            json!({"block":"b","messages":[{"type":"tag","tag":{}}]}),
        ),
        ("agent.history.req", json!({})),
        ("agent.driver.send", json!({})),
        ("agent.block.create", json!({"block":"b","temporary":false})),
        ("agent.block.snapshot", json!({"block":"b"})),
        ("agent.block.snapshot", json!({"name":null})),
        ("agent.block.snapshots", json!({"block":"b"})),
        ("agent.block.restore", json!({"block":"b","id":1})),
        ("agent.block.restore", json!({"id":-1})),
        ("agent.turn.finish", json!({"turn":""})),
        (
            "agent.tool.import",
            json!({"alias":"a","locator":"message:team/msg:dev"}),
        ),
        ("agent.tool.call", json!({"messages":[],"turn":null})),
        ("agent.tool.call", json!({"messages":[]})),
        (
            "agent.tool.call",
            json!({"messages":[{"type":"user","content":"hi"}]}),
        ),
        ("agent.message.send", json!({"messages":[]})),
        (
            "agent.message.send",
            json!({"messages":[{"type":"assistant","content":"answer"}]}),
        ),
        (
            "agent.block.append",
            json!({"block":"b","messages":[{"type":"user","content":"hi","sequence":1}]}),
        ),
        (
            "agent.tool.call",
            json!({"messages":[{"id":"call","tool_name":"lookup","arguments":"{}"}]}),
        ),
        (
            "agent.message.send",
            json!({"messages":[{"type":"user","content":"a","sequence":0}]}),
        ),
        (
            "agent.message.send",
            json!({"messages":[{"type":"user","content":"a","images":[]}]}),
        ),
        (
            "agent.message.send",
            json!({"messages":[{"type":"error","message":"x"}]}),
        ),
        ("agent.wake", json!({})),
    ] {
        fields["address"] = json!("/demo/coder");
        assert!(parse(kind, fields).is_err(), "{kind}");
    }
}

#[test]
fn block_edit_and_read_enforce_message_and_revision_contracts() {
    let revision = "0123456789abcdef".repeat(4);
    let row = json!({"type":"system","content":"new"});
    let edit = json!({"address":"/demo/coder","block":"b","index":0,
                      "revision":revision,"messages":[row]});
    assert!(parse("agent.block.edit", edit.clone()).is_ok());
    for key in ["address", "block", "index", "revision", "messages"] {
        let mut bad = edit.clone();
        bad.as_object_mut().unwrap().remove(key);
        assert!(parse("agent.block.edit", bad).is_err(), "{key}");
    }
    for (key, value) in [
        ("block", json!("../bad")),
        ("index", json!(-1)),
        ("index", json!(0.5)),
        ("extra", json!(true)),
        ("messages", json!([row, row])),
        ("messages", json!([{"type":"tag","tag":{}}])),
        (
            "messages",
            json!([{"type":"user","content":"x","sequence":1}]),
        ),
        (
            "messages",
            json!([{"type":"user","content":"x","sequence":null}]),
        ),
    ] {
        let mut bad = edit.clone();
        bad[key] = value;
        assert!(parse("agent.block.edit", bad).is_err(), "{key}");
    }
    let read = |data: Value| {
        serde_json::from_value::<ServerMessage>(
            json!({"type":"agent.block.read.result","id":"r","success":true,"data":data}),
        )
    };
    for bad in ["0".repeat(63), "A".repeat(64), "g".repeat(64)] {
        let mut request = edit.clone();
        request["revision"] = json!(bad);
        assert!(parse("agent.block.edit", request).is_err());
        assert!(read(json!({"messages":[],"revision":bad})).is_err());
    }
    for data in [
        json!({"messages":[]}),
        json!({"revision":revision}),
        json!({"revision":revision,"messages":[],"extra":true}),
        json!({"revision":revision,"messages":[{"type":"user"}]}),
        json!({"revision":revision,"messages":[{"type":"tag","tag":{}}]}),
        json!({"revision":revision,"messages":[{"type":"system","content":"x","sequence":0}]}),
    ] {
        assert!(read(data).is_err());
    }
    assert!(
        serde_json::from_value::<ServerMessage>(
            json!({"type":"agent.block.edit.result","id":"r","success":true,"data":false})
        )
        .is_err()
    );
}

#[test]
fn config_text_budget_is_update_only_and_revisions_are_lowercase_hex() {
    let update = |content: &str, revision: &str| {
        parse(
            "agent.config.update",
            json!({"address":"/demo/coder","content":content,"revision":revision}),
        )
    };
    let read = |data: Value| {
        serde_json::from_value::<ServerMessage>(
            json!({"type":"agent.config.read.result","id":"r","success":true,"data":data}),
        )
    };
    for bad in [
        "0".repeat(63),
        "a".repeat(65),
        "A".repeat(64),
        "g".repeat(64),
    ] {
        assert!(update("", &bad).is_err());
        assert!(read(json!({"content":"","revision":bad})).is_err());
    }
    let revision = "0123456789abcdef".repeat(4);
    for bad in [
        json!({"content":""}),
        json!({"content":null,"revision":revision}),
        json!({"content":"","revision":revision,"path":"extra"}),
    ] {
        assert!(read(bad).is_err());
    }
    let mut content = "é".repeat(512 * 1024);
    assert!(update(&content, &revision).is_ok());
    content.push('x');
    assert!(update(&content, &revision).is_err());
    assert!(read(json!({"content":content,"revision":revision})).is_ok());
}

#[test]
fn operation_results_are_strict_and_unwrapped() {
    for (kind, data) in [
        (
            "agent.config.get",
            json!({"user_setting":{"type":"assistant","replay":true}}),
        ),
        (
            "agent.block.snapshots",
            json!({"timeline":{},"snapshots":[]}),
        ),
        ("agent.turn.start", json!("one")),
        ("agent.evaluate", json!([{"type":"user","content":"test"}])),
        ("agent.tool.call", json!([])),
        ("agent.message.send", json!(true)),
        ("agent.block.create", json!(true)),
        ("agent.block.set", json!(true)),
        ("agent.block.append", json!(true)),
        (
            "agent.block.read",
            json!({"revision":"a".repeat(64),"messages":[
                {"type":"system","content":"one"},
                {"type":"user","content":"two"}
            ]}),
        ),
        ("agent.block.edit", json!(true)),
        ("agent.block.snapshot", json!(true)),
        ("agent.block.restore", json!(true)),
        ("agent.config.set", json!(true)),
        ("agent.config.delete", json!(true)),
        (
            "agent.config.read",
            json!({"content":"","revision":"0".repeat(64)}),
        ),
        ("agent.config.update", json!(true)),
        ("agent.wrapper.set", json!(true)),
        ("agent.model.set", json!(true)),
        ("agent.turn.finish", json!(true)),
        ("agent.driver.send", json!(true)),
        ("agent.tool.import", json!(true)),
    ] {
        let result = format!("{kind}.result");
        let success = json!({"type":result,"id":"x","success":true,"data":data});
        let failure = json!({"type":result,"id":"x","success":false,"error":error()});
        for frame in [success, failure] {
            let parsed: ServerMessage = serde_json::from_value(frame.clone()).unwrap();
            assert_eq!(parsed.id(), Some("x"));
            assert_eq!(encode_server_message(&parsed).unwrap(), frame.to_string());
            assert_eq!(json!(parsed), frame);
        }
        for invalid in [
            json!({"type":result,"id":"x","success":true}),
            json!({"type":result,"id":"x","success":true,"data":null}),
            json!({"type":result,"id":"x","success":false,"data":data,"error":error()}),
            json!({"type":result,"id":"x","success":true,"data":data,"instance":"private"}),
        ] {
            assert!(serde_json::from_value::<ServerMessage>(invalid).is_err());
        }
    }
    for data in [
        json!({"kind":"messages","value":[]}),
        json!([{"type":"user"}]),
        json!([{"type":"tag","tag":{}}]),
    ] {
        assert!(
            serde_json::from_value::<ServerMessage>(
                json!({"type":"agent.evaluate.result","id":"x","success":true,"data":data})
            )
            .is_err()
        );
    }
}

#[test]
fn retired_types_fields_and_invalid_envelopes_are_not_accepted() {
    assert!(
        parse(
            "mcl.execute",
            json!({"address":"/demo/coder","command":"CONFIG GET"})
        )
        .is_err()
    );
    assert!(
        serde_json::from_value::<ServerMessage>(
            json!({"type":"mcl.execute.result","id":"x","success":true})
        )
        .is_err()
    );
    for kind in [
        "state.query",
        "workspace.definitions.query",
        "history.query",
        "mcl.command",
        "log.req",
        "log.append",
    ] {
        assert!(parse(kind, json!({})).is_err());
    }
    for raw in [
        json!({"type":"workspace.req","id":"x"}),
        json!({"type":"workspace.req","id":"x","message":null}),
        json!({"type":"workspace.req","id":"","message":{}}),
        json!({"type":"workspace.req","id":"x\ny","message":{}}),
        json!({"type":"workspace.req","id":"x","message":{},"extra":"PRIVATE"}),
        json!({"type":"workspace.req","id":"x","message":{"extra":"PRIVATE"}}),
    ] {
        let failure = parse_client_message(&raw.to_string()).unwrap_err();
        assert!(!failure.to_string().contains("PRIVATE"));
    }
    assert!(parse("workspace.stop", json!({"workspace":"/demo"})).is_err());
    assert!(parse("agent.start",json!({"workspace":"/demo","name":"coder","parameters":{"driver":"driver:margatroid/coder:dev","home_root":absolute("tmp")}})).is_err());
    for name in ["", ".", "..", "../x", "a\\b", "a:b"] {
        assert!(parse("agent.start", json!({"workspace":"/demo","name":name})).is_err());
    }
    assert!(parse("agent.stop", json!({"address":"tool:demo/coder:dev"})).is_err());
    assert!(
        parse(
            "agent.turn.abort",
            json!({"address":"/demo/coder","turn":""})
        )
        .is_err()
    );
}

#[test]
fn record_queries_use_exclusive_bounds_and_positive_limits() {
    {
        let kind = "agent.log.req";
        let mut request = target();
        request["after_sequence"] = json!(10);
        request["before_sequence"] = json!(21);
        request["limit"] = json!(50);
        assert!(parse(kind, request.clone()).is_ok());
        for patch in [
            json!({"after_sequence":21}),
            json!({"after_sequence":22}),
            json!({"limit":0}),
            json!({"limit":-1}),
            json!({"before_sequence":u64::MAX}),
        ] {
            let mut invalid = request.clone();
            invalid
                .as_object_mut()
                .unwrap()
                .extend(patch.as_object().unwrap().clone());
            assert!(parse(kind, invalid).is_err());
        }
    }
}

#[test]
fn agent_usage_requires_complete_snapshots_or_an_addressed_error() {
    assert!(parse("agent.usage.req", json!({"address":"relative"})).is_err());
    let usage = json!({"input_tokens":10,"output_tokens":5,"cache_hit_tokens":3,
        "cache_reported_input_tokens":8,"inference_count":2});
    let failure = json!({"type":"agent.usage.res","id":"u","address":"/demo/coder",
        "success":false,"error":error()});
    let message: ServerMessage = serde_json::from_value(failure.clone()).unwrap();
    assert_eq!(serde_json::to_value(message).unwrap(), failure);
    let mut missing = failure.clone();
    missing.as_object_mut().unwrap().remove("address");
    assert!(serde_json::from_value::<ServerMessage>(missing).is_err());
    for (key, value) in [
        ("revision", json!(1)),
        ("usage", usage.clone()),
        ("revision", Value::Null),
        ("usage", Value::Null),
    ] {
        let mut bad = failure.clone();
        bad[key] = value;
        assert!(serde_json::from_value::<ServerMessage>(bad).is_err());
    }
    for raw in [
        json!({"type":"agent.usage.res","id":"u","success":true,"address":"/demo/coder","revision":7,"usage":usage}),
        json!({"type":"agent.usage.sync","address":"/demo/coder","revision":7,"usage":usage}),
    ] {
        for key in ["usage", "revision", "address"] {
            let mut bad = raw.clone();
            bad.as_object_mut().unwrap().remove(key);
            assert!(serde_json::from_value::<ServerMessage>(bad).is_err());
        }
        for revision in [json!(0), json!(-1), json!(i64::MAX as u64 + 1)] {
            let mut bad = raw.clone();
            bad["revision"] = revision;
            assert!(serde_json::from_value::<ServerMessage>(bad).is_err());
        }
        let mut bad = raw.clone();
        bad["usage"]
            .as_object_mut()
            .unwrap()
            .remove("inference_count");
        assert!(serde_json::from_value::<ServerMessage>(bad).is_err());
    }
}

#[test]
fn all_server_types_round_trip_and_distinguish_sync_ids() {
    let mut cases = Vec::new();
    for kind in [
        "agent.start.result",
        "agent.stop.result",
        "agent.archive.result",
        "agent.database.upgrade.result",
        "workspace.create.result",
        "workspace.delete.result",
        "workspace.rename.result",
        "agent.rename.result",
        "agent.turn.abort.result",
    ] {
        cases.push(json!({"type":kind,"id":"request-1","success":true}));
    }
    cases.extend([
        json!({"type":"agent.driver.send.result","id":"request-1","success":true,"data":true}),
        json!({"type":"model.config.res","id":"request-1","success":true,"content":"models=[]"}),
        json!({"type":"model.config.sync","content":null,"error":null}),
        json!({"type":"model.config.update.result","id":"request-1","success":true}),
        json!({"type":"connection.register.result","id":"request-1","success":true,"client":{"name":"browser","client_type":"webui"}}),
        json!({"type":"workspace.res","id":"request-1","success":true,"workspaces":[]}),
        json!({"type":"workspace.sync","workspaces":[]}),
        json!({"type":"agent.res","id":"request-1","success":true,"agents":[]}),
        json!({"type":"agent.sync","agents":[]}),
        json!({"type":"agent.ui.res","id":"request-1","address":"/demo/coder","success":true,"ui":null}),
        json!({"type":"agent.ui.sync","address":"/demo/coder","ui":null,"error":null}),
        json!({"type":"agent.turn.res","id":"request-1","success":true,"state":{"address":"/demo/coder","turn":null}}),
        json!({"type":"agent.turn.sync","address":"/demo/coder","turn":null}),
        json!({"type":"agent.task.res","id":"request-1","success":true,"address":"/demo/coder","tasks":[]}),
        json!({"type":"agent.task.sync","address":"/demo/coder","tasks":[]}),
        json!({"type":"agent.usage.res","id":"request-1","success":true,"address":"/demo/coder","revision":0,"usage":{"input_tokens":0,"output_tokens":0,"cache_hit_tokens":0,"cache_reported_input_tokens":0,"inference_count":0}}),
        json!({"type":"agent.usage.sync","address":"/demo/coder","revision":i64::MAX,"usage":{"input_tokens":u64::MAX,"output_tokens":5,"cache_hit_tokens":3,"cache_reported_input_tokens":8,"inference_count":2}}),
        json!({"type":"agent.message.chunk.sync","sequence":1,"tag":null,"address":"/demo/coder","turn":"turn-1","generation":"gen-1","content":"","reasoning":"think"}),
        json!({"type":"agent.message.full.sync","tag":null,"address":"/demo/coder","turn":null,"generation":"g","message":{"type":"assistant","content":"hello","tool_calls":[]}}),
        json!({"type":"agent.driver.notify","address":"/demo/coder","value":{"type":"compact","images":true}}),
        json!({"type":"agent.block.sync","address":"/demo/coder","revision":u64::MAX}),
    ]);
    {
        let kind = "agent.log.res";
        cases.push(json!({"type":kind,"id":"request-1","success":true,"address":"/demo/coder","records":[],"next_before_sequence":null,"next_after_sequence":null}));
    }
    cases.push(json!({"type":"agent.log.sync","address":"/demo/coder","records":[{"sequence":1,"created_at_ms":0,"level":"info","source":"driver","stage":"execute","message":"ready","details_json":null,"context_json":null,"origin":null,"raw_error":null,"traceback":null}]}));
    cases.push(json!({"type":"resource.res","id":"query","success":true,"resources":[]}));
    assert_eq!(cases.len(), 33);
    for raw in cases {
        let message: ServerMessage =
            serde_json::from_value(raw.clone()).unwrap_or_else(|e| panic!("{}: {e}", raw["type"]));
        assert_eq!(message.id(), raw.get("id").and_then(Value::as_str));
        let encoded: Value =
            serde_json::from_str(&encode_server_message(&message).unwrap()).unwrap();
        assert_eq!(encoded["type"], raw["type"]);
        assert_eq!(
            serde_json::from_value::<ServerMessage>(encoded).unwrap(),
            message
        );
    }
}

#[test]
fn result_success_error_and_page_cursor_presence_are_strict() {
    for kind in ["agent.start.result", "agent.turn.abort.result"] {
        for raw in [
            json!({"type":kind,"id":"r","success":false}),
            json!({"type":kind,"id":"r","success":true,"error":error()}),
            json!({"type":kind,"id":"r","success":true,"workspace":{}}),
        ] {
            assert!(serde_json::from_value::<ServerMessage>(raw).is_err());
        }
        let failed: ServerMessage =
            serde_json::from_value(json!({"type":kind,"id":"r","success":false,"error":error()}))
                .unwrap();
        assert!(serde_json::to_value(failed).unwrap().get("data").is_none());
    }
    let result = ServerMessage::AgentLogRes {
        id: "r".into(),
        success: true,
        address: "/demo/coder".into(),
        records: Some(vec![]),
        next_before_sequence: None,
        next_after_sequence: None,
        error: None,
    };
    let raw = serde_json::to_value(result).unwrap();
    assert!(raw.get("next_before_sequence").unwrap().is_null());
    assert!(raw.get("next_after_sequence").unwrap().is_null());
    for key in ["next_before_sequence", "next_after_sequence"] {
        let mut bad = raw.clone();
        bad.as_object_mut().unwrap().remove(key);
        assert!(serde_json::from_value::<ServerMessage>(bad).is_err());
    }
    let failed = ServerMessage::AgentLogRes {
        id: "r".into(),
        success: false,
        address: "/demo/coder".into(),
        records: None,
        next_before_sequence: None,
        next_after_sequence: None,
        error: Some(ProtocolErrorDto::new("Failed", "no")),
    };
    let raw = serde_json::to_value(failed).unwrap();
    assert!(raw.get("records").is_none());
    assert!(raw.get("next_before_sequence").is_none());
    let impossible = ServerMessage::AgentStartResult {
        id: "r".into(),
        success: true,
        error: Some(ProtocolErrorDto::new("Failed", "no")),
    };
    assert!(encode_server_message(&impossible).is_err());
}

#[test]
fn complete_workspace_agent_tool_and_execution_business_data_are_preserved() {
    let workspace = workspace_snapshot();
    let message: ServerMessage = serde_json::from_value(workspace.clone()).unwrap();
    assert_eq!(serde_json::to_value(message).unwrap(), workspace);
    let agent = json!({"type":"agent.sync","agents":[{"address":"/demo/coder","workspace":"/demo","sync_payload":null,"creator":{"address":"/demo","task_id":"driver-fixture"},"status":"running","wrappers":[],"wrapper":null,"model":null,"tools":[{"alias":"read","description":"Read","input_schema":{"type":"object"},"script_path":absolute("tools/read/main.lua"),"owner_task_id":null,"binding":{"opaque":true}}],"error":null}]});
    let message: ServerMessage = serde_json::from_value(agent.clone()).unwrap();
    assert_eq!(serde_json::to_value(message).unwrap(), agent);
    for path in [
        json!(null),
        json!("relative/main.lua"),
        json!(absolute("tools/../main.lua")),
    ] {
        let mut bad = agent.clone();
        bad["agents"][0]["tools"][0]["script_path"] = path;
        assert!(serde_json::from_value::<ServerMessage>(bad).is_err());
    }
    let mut legacy_path = agent.clone();
    let tool = legacy_path["agents"][0]["tools"][0]
        .as_object_mut()
        .unwrap();
    let script_path = tool.remove("script_path").unwrap();
    tool.insert("path".into(), script_path);
    assert!(serde_json::from_value::<ServerMessage>(legacy_path).is_err());
    let result = json!({"type":"agent.block.snapshots.result","id":"r","success":true,"data":{"timeline":{},"snapshots":[]}});
    let message: ServerMessage = serde_json::from_value(result.clone()).unwrap();
    assert_eq!(serde_json::to_value(message).unwrap(), result);
    let mut wrong = result;
    wrong["data"] = json!("unknown");
    assert!(serde_json::from_value::<ServerMessage>(wrong).is_err());
}

#[test]
fn message_sync_uses_one_reasoning_field_and_rejects_history_identity() {
    let full = json!({"type":"agent.message.full.sync","tag":null,"address":"/demo/coder","turn":"t","generation":"g","message":{"type":"assistant","content":"answer","reasoning":"thought","tool_calls":[]}});
    let parsed: ServerMessage = serde_json::from_value(full.clone()).unwrap();
    assert!(parsed.id().is_none());
    for (key, value) in [
        ("replay", json!({})),
        ("images", json!([])),
        ("api_format", json!("messages")),
        ("sequence", json!(0)),
    ] {
        let mut bad = full.clone();
        bad["message"][key] = value;
        assert!(serde_json::from_value::<ServerMessage>(bad).is_err());
    }
    let mut bad = full;
    bad["history_sequence"] = json!(43);
    assert!(serde_json::from_value::<ServerMessage>(bad).is_err());
    for kind in [
        "state.sync",
        "log",
        "agent.message.finished",
        "agent.message.delta",
    ] {
        assert!(serde_json::from_value::<ServerMessage>(json!({"type":kind})).is_err());
    }
}

#[test]
fn media_validation_does_not_echo_payloads() {
    let message = |image| json!({"address":"/demo/coder","messages":[{"type":"user","content":"image","data":[image]}]});
    assert!(
        parse(
            "agent.message.send",
            message(json!({"media_type":"image/png","data":"iVBORw0KGgo="}))
        )
        .is_ok()
    );
    let secret = "PRIVATE-NOT-BASE64";
    assert!(
        !parse(
            "agent.message.send",
            message(json!({"media_type":"image/png","data":secret}))
        )
        .unwrap_err()
        .to_string()
        .contains(secret)
    );
    let args = json!(["path",0.8,true,[1,2],{"$__toml_private_datetime":"1979-05-27T07:32:00Z"}]);
    let parsed = parse(
        "agent.config.set",
        json!({"address":"/demo/coder","path":"key","value":args}),
    )
    .unwrap();
    let ClientMessage::AgentConfigSet { message, .. } = parsed else {
        panic!()
    };
    assert_eq!(message.value, args);
    let error = ProtocolErrorDto::new("Invalid", "界".repeat(300));
    assert_eq!(error.message.chars().count(), 170);
    let value = serde_json::to_value(error).unwrap();
    assert_eq!(value["code"], "Invalid");
    assert!(value.get("kind").is_none());
    assert!(value.get("details").is_none());
}

#[test]
fn required_nullable_fields_and_type_constants_are_not_optional() {
    let base = json!({"type":"agent.message.full.sync","tag":null,"address":"/demo/coder","turn":null,"generation":"g","message":{"type":"assistant","content":"safe"}});
    for key in ["turn", "generation"] {
        let mut bad = base.clone();
        bad.as_object_mut().unwrap().remove(key);
        assert!(
            serde_json::from_value::<ServerMessage>(bad).is_err(),
            "{key}"
        );
    }
    let valid = workspace_snapshot();
    for key in ["address", "alias", "project_root", "status", "agents"] {
        let mut bad = valid.clone();
        bad["workspaces"][0].as_object_mut().unwrap().remove(key);
        assert!(serde_json::from_value::<ServerMessage>(bad).is_err());
    }
    let mut bad = base;
    bad["message"]["type"] = json!("assistant_compat");
    assert!(serde_json::from_value::<ServerMessage>(bad).is_err());
    assert!(
        serde_json::from_value::<ProtocolErrorDto>(
            json!({"kind":"Old","code":"New","message":"safe"})
        )
        .is_err()
    );
}

#[test]
fn public_targets_reject_internal_vm_identity_fields() {
    for key in ["instance", "agent_instance", "start_id", "vm_id"] {
        let mut value = target();
        value[key] = json!("private-vm");
        assert!(parse("agent.turn.req", value).is_err());
        let mut value = json!({"type":"agent.turn.sync","address":"/demo/coder","turn":null});
        value[key] = json!("private-vm");
        assert!(serde_json::from_value::<ServerMessage>(value).is_err());
    }
}

#[test]
fn agent_resources_and_public_model_fields_are_strict_and_nullable() {
    let mut value = json!({"type":"agent.sync","agents":[{"address":"/demo/coder","workspace":"/demo","sync_payload":null,"creator":{"address":"/demo","task_id":"driver-fixture"},"status":"running","tools":[],"wrappers":[{"alias":"read_only","path":absolute(&format!("wrappers/example/read-only/dev/{WRAPPER_ENTRY}"))}],"wrapper":"read_only","model":{"id":"model-route","model":"model-name","provider":"openai","api_type":"responses","context_window_tokens":131072,"thinking":null,"reasoning_effort":"high"},"error":null}]});
    let message: ServerMessage = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(message).unwrap(), value);
    let mut state = value["agents"][0].clone();
    state.as_object_mut().unwrap().remove("sync_payload");
    assert!(serde_json::from_value::<margatroid_protocol::AgentStateDto>(state).is_err());
    value["agents"][0]["sync_payload"] = json!({"type":"compact","images":true});
    assert_eq!(
        json!(serde_json::from_value::<ServerMessage>(value.clone()).unwrap()),
        value
    );
    for (new, old) in [("wrappers", "sandboxes"), ("wrapper", "sandbox")] {
        let mut legacy = value.clone();
        let agent = legacy["agents"][0].as_object_mut().unwrap();
        let field = agent.remove(new).unwrap();
        agent.insert(old.into(), field);
        assert!(serde_json::from_value::<ServerMessage>(legacy).is_err());
    }
    for field in ["creator", "sync_payload", "wrappers", "wrapper", "model"] {
        let mut missing = value.clone();
        missing["agents"][0].as_object_mut().unwrap().remove(field);
        assert!(serde_json::from_value::<ServerMessage>(missing).is_err());
    }
    for field in ["api_key", "base_url", "instance"] {
        let mut internal = value.clone();
        internal["agents"][0]["model"][field] = json!("private");
        assert!(serde_json::from_value::<ServerMessage>(internal).is_err());
    }
    value["agents"][0]["wrapper"] = Value::Null;
    value["agents"][0]["model"] = Value::Null;
    value["agents"][0]["wrappers"] = json!([]);
    assert!(serde_json::from_value::<ServerMessage>(value).is_ok());
}

#[test]
fn direct_operation_encoding_rejects_invalid_shapes_without_echoing_data() {
    use AgentOperationResultKind::*;
    for (kind, id, data) in [
        (ToolCall, "", json!([])),
        (ToolCall, "r", json!([{"type":"assistant","tag":null}])),
        (
            ToolCall,
            "r",
            json!([{"type":"assistant","stop_reason":"secret"}]),
        ),
        (
            ToolCall,
            "r",
            json!([{"type":"assistant","tool_calls":[{"id":"secret"}]}]),
        ),
        (Evaluate, "r", json!([{"type":"user","content":false}])),
        (
            Evaluate,
            "r",
            json!([{"type":"user","content":"secret","reasoning":"x"}]),
        ),
        (
            Evaluate,
            "r",
            json!([{"type":"user","content":"secret","extension":[]}]),
        ),
        (Evaluate, "r", json!([{"type":"assistant","sequence":null}])),
        (
            BlockRead,
            "r",
            json!({"revision":"A".repeat(64),"messages":[]}),
        ),
        (
            BlockRead,
            "r",
            json!({"revision":"a".repeat(64),"messages":[{"type":"system","content":"secret","unknown":true}]}),
        ),
    ] {
        let raw = json!({"type":kind,"id":id,"success":true,"data":data});
        let message =
            ServerMessage::AgentOperationResult(serde_json::from_value(raw.clone()).unwrap());
        assert!(
            !encode_server_message(&message)
                .unwrap_err()
                .to_string()
                .contains("secret")
        );
        assert!(
            !serde_json::from_value::<ServerMessage>(raw)
                .unwrap_err()
                .to_string()
                .contains("secret")
        );
    }
}

#[test]
fn ui_encoding_matches_sorted_json_and_checks_base64_across_chunks() {
    let mut bundle = AgentUiBundleDto {
        revision: format!("sha256:{}", "b".repeat(64)),
        entry: "index.html".into(),
        files: vec![AgentUiFileDto {
            path: "index.html".into(),
            media_type: "text/html".into(),
            data: format!("{}YQ==", "A".repeat(1024 * 1024)),
        }],
    };
    for ui in [Some(bundle.clone()), None] {
        for raw in [
            json!({"type":"agent.ui.res","address":"/demo","id":"a\"\\b","success":true,"ui":ui}),
            json!({"type":"agent.ui.sync","address":"/demo","error":null,"ui":ui}),
        ] {
            let message: ServerMessage = serde_json::from_value(raw.clone()).unwrap();
            assert!(encode_server_message(&message).unwrap() == raw.to_string());
        }
    }
    for data in [
        format!("{}YQ==AAAA", "A".repeat(4092)),
        format!("{}YR==", "A".repeat(4096)),
        format!("{}YQ", "A".repeat(4096)),
        format!("{}secret!", "A".repeat(4095)),
    ] {
        bundle.files[0].data = data;
        let message = ServerMessage::AgentUiSync {
            address: "/demo".into(),
            ui: Some(bundle.clone()),
            error: None,
        };
        assert!(
            !encode_server_message(&message)
                .unwrap_err()
                .to_string()
                .contains("secret")
        );
    }
    let invalid = ServerMessage::AgentUiRes {
        id: "r".into(),
        success: true,
        address: "relative".into(),
        ui: None,
        error: None,
    };
    assert!(encode_server_message(&invalid).is_err());
}

#[test]
fn driver_ui_messages_enforce_complete_resource_and_nullable_contracts() {
    let bundle = json!({"revision":format!("sha256:{}","0".repeat(64)),"entry":"index.html","files":[{"path":"index.html","media_type":"text/html; charset=utf-8","data":"aGk="}]});
    let value =
        json!({"type":"agent.ui.res","id":"ui","address":"/demo/coder","success":true,"ui":bundle});
    let message: ServerMessage = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(message).unwrap(), value);
    let absent = ServerMessage::AgentUiRes {
        id: "missing".into(),
        success: true,
        address: "/demo/coder".into(),
        ui: None,
        error: None,
    };
    assert!(
        serde_json::to_value(absent)
            .unwrap()
            .get("ui")
            .unwrap()
            .is_null()
    );
    for patch in [
        json!({"entry":"other.html"}),
        json!({"revision":"wrong"}),
        json!({"files":[]}),
        json!({"files":[{"path":"../index.html","media_type":"text/html","data":"aGk="}]}),
        json!({"files":[{"path":"index.html","media_type":"text/html","data":"%%%"}]}),
    ] {
        let mut invalid = value.clone();
        invalid["ui"]
            .as_object_mut()
            .unwrap()
            .extend(patch.as_object().unwrap().clone());
        assert!(serde_json::from_value::<ServerMessage>(invalid).is_err());
    }
    let mut duplicate = value.clone();
    duplicate["ui"]["files"]
        .as_array_mut()
        .unwrap()
        .push(bundle["files"][0].clone());
    assert!(serde_json::from_value::<ServerMessage>(duplicate).is_err());
    for value in [
        json!({"type":"agent.ui.res","id":"ui","address":"/demo/coder","success":true}),
        json!({"type":"agent.ui.res","id":"ui","address":"/demo/coder","success":false,"ui":null,"error":error()}),
        json!({"type":"agent.ui.sync","address":"/demo/coder","ui":bundle,"error":error()}),
        json!({"type":"agent.ui.sync","address":"/demo/coder","ui":null}),
    ] {
        assert!(serde_json::from_value::<ServerMessage>(value).is_err());
    }
    assert!(
        serde_json::from_value::<ServerMessage>(
            json!({"type":"agent.ui.sync","address":"/demo/coder","ui":null,"error":error()})
        )
        .is_ok()
    );
}

#[test]
fn cumulative_chunk_requires_complete_text_pair_and_rejects_delta() {
    let base = json!({"type":"agent.message.chunk.sync","sequence":1,"tag":null,"address":"/demo/coder","turn":"turn-1","generation":"gen-1","content":"你好","reasoning":"思考"});
    let message: ServerMessage = serde_json::from_value(base.clone()).unwrap();
    assert!(encode_server_message(&message).is_ok());
    for field in ["content", "reasoning"] {
        let mut value = base.clone();
        value.as_object_mut().unwrap().remove(field);
        assert!(serde_json::from_value::<ServerMessage>(value).is_err());
    }
    let mut numbered = base.clone();
    numbered["sequence"] = json!(0);
    assert!(serde_json::from_value::<ServerMessage>(numbered).is_err());
    let mut old = base.clone();
    old["delta"] = json!({"content":"x"});
    assert!(serde_json::from_value::<ServerMessage>(old).is_err());
    let mut empty = base;
    empty["content"] = json!("");
    empty["reasoning"] = json!("");
    assert!(serde_json::from_value::<ServerMessage>(empty).is_err());
}

#[test]
fn returned_turn_and_free_generation_chunk_preserve_explicit_optional_association() {
    let response = ServerMessage::AgentOperationResult(AgentOperationResultDto {
        kind: AgentOperationResultKind::TurnStart,
        id: "turn-request".into(),
        success: true,
        data: Some(json!("turn:one")),
        error: None,
    });
    let value: Value = serde_json::from_str(&encode_server_message(&response).unwrap()).unwrap();
    assert_eq!(value["data"], json!("turn:one"));
    let raw = json!({"type":"agent.message.chunk.sync","sequence":1,"tag":null,"address":"/demo/coder","turn":null,"generation":"free-request","content":"summary","reasoning":""});
    let parsed: ServerMessage = serde_json::from_value(raw.clone()).unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&encode_server_message(&parsed).unwrap()).unwrap(),
        raw
    );
    let mut missing = raw.clone();
    missing.as_object_mut().unwrap().remove("turn");
    assert!(serde_json::from_value::<ServerMessage>(missing).is_err());
    let invalid =
        json!({"type":"agent.turn.start.result","id":"turn-request","success":true,"data":""});
    assert!(serde_json::from_value::<ServerMessage>(invalid).is_err());
}

#[test]
fn four_messages_accept_object_tags_and_reject_removed_variants() {
    let tag = json!({"token":"group","custom":{"arbitrary":[true,null,{"type":"error","media_type":4,"data":[]}]}});
    let messages = vec![
        json!({"type":"system","content":"system","tag":tag}),
        json!({"type":"user","content":"question","tag":tag}),
        json!({"type":"assistant","content":"answer","tag":tag}),
        json!({"type":"tool_call","tool_call_id":"id","tool_name":"tool","content":"result","failed":false,"tag":tag}),
    ];
    for mut message in messages {
        assert!(serde_json::from_value::<AgentMessageDto>(message.clone()).is_ok());
        message["tag"] = Value::Null;
        assert!(serde_json::from_value::<AgentMessageDto>(message).is_err());
    }
    for invalid in [
        json!({"type":"inject","messages":[]}),
        json!({"type":"tag","tag":{}}),
        json!({"type":"error","message":"failure"}),
        json!({"type":"compact","content":"old"}),
        json!({"type":"tag"}),
        json!({"type":"tag","tag":null}),
        json!({"type":"tag","tag":{},"content":"text"}),
        json!({"type":"inject"}),
    ] {
        assert!(serde_json::from_value::<AgentMessageDto>(invalid).is_err());
    }
}

#[test]
fn generation_tags_are_objects_and_full_messages_keep_the_same_tag() {
    let tag = json!({"token":"group","retry":{"attempt":1,"total":5}});
    let raw = json!({"type":"agent.message.full.sync","tag":tag,"address":"/demo/coder","turn":"turn","generation":"generation","message":{"type":"assistant","tag":tag,"content":"success"}});
    assert!(serde_json::from_value::<ServerMessage>(raw.clone()).is_ok());
    let mut invalid = raw.clone();
    invalid["message"]["tag"] = json!({"token":"different"});
    assert!(serde_json::from_value::<ServerMessage>(invalid).is_err());
    for value in [json!("inference"), json!([]), json!(1), json!(true)] {
        let mut invalid = raw.clone();
        invalid["tag"] = value;
        assert!(serde_json::from_value::<ServerMessage>(invalid).is_err());
    }
}

#[test]
fn incremental_message_results_match_typed_encoding_and_check_rows() {
    use margatroid_protocol::{AgentOperationResultKind as K, MessageResultEncoder};
    for kind in [K::Evaluate, K::ToolCall] {
        for data in [
            json!([]),
            json!([{"type":"user","content":"你好"},{"type":"assistant","extension":{"segments":[[0,2]]},"content":"text"}]),
        ] {
            let mut rows = MessageResultEncoder::default();
            for row in data.as_array().unwrap() {
                rows.push(row.clone()).unwrap();
            }
            let id = "a\"b";
            let expected = json!({"type":kind,"success":true,"data":data,"id":id});
            assert_eq!(rows.finish(kind, id).unwrap(), expected.to_string());
        }
    }
    assert!(
        MessageResultEncoder::default()
            .push(json!({"type":"assistant","extension":null}))
            .is_err()
    );
    assert!(
        MessageResultEncoder::default()
            .finish(K::Evaluate, "")
            .is_err()
    );
    assert!(
        MessageResultEncoder::default()
            .finish(K::BlockRead, "a")
            .is_err()
    );
}

#[test]
fn model_file_requests_and_replies_keep_content_and_do_not_accept_a_client_path() {
    assert!(matches!(
        parse("model.config.req", json!({})).unwrap(),
        ClientMessage::ModelConfigReq { .. }
    ));
    assert!(matches!(
        parse("model.config.update", json!({"content":"[[models]]"})).unwrap(),
        ClientMessage::ModelConfigUpdate { .. }
    ));
    assert!(
        parse(
            "model.config.req",
            json!({"path":absolute("tmp/other.toml")})
        )
        .is_err()
    );
    assert!(
        parse(
            "model.config.update",
            json!({"content":"text","path":absolute("tmp/other.toml")})
        )
        .is_err()
    );
    assert!(
        parse(
            "model.config.update",
            json!({"content":"x".repeat(1024*1024+1)})
        )
        .is_err()
    );
    for raw in [
        json!({"type":"model.config.res","id":"read","success":true,"content":"[[models]]"}),
        json!({"type":"model.config.res","id":"read-failed","success":false,"error":{"code":"InvalidModelRoute","message":"unreadable"}}),
        json!({"type":"model.config.sync","content":"[[models]]","error":null}),
        json!({"type":"model.config.sync","content":null,"error":{"code":"InvalidModelRoute","message":"unreadable"}}),
        json!({"type":"model.config.update.result","id":"write","success":true}),
    ] {
        let value: ServerMessage = serde_json::from_value(raw.clone()).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&encode_server_message(&value).unwrap()).unwrap(),
            raw
        );
    }
    assert!(
        serde_json::from_value::<ServerMessage>(
            json!({"type":"model.config.res","id":"missing-content","success":true})
        )
        .is_err()
    );
    assert!(
        serde_json::from_value::<ServerMessage>(
            json!({"type":"model.config.sync","content":"source"})
        )
        .is_err()
    );
}

#[test]
fn agent_creator_is_a_workspace_or_agent_address_and_a_real_task_reference() {
    let mut raw = json!({"type":"agent.sync","agents":[{"address":"/demo/parent/child","workspace":"/demo","sync_payload":null,"creator":{"address":"/demo/parent","task_id":"tool:1:2:0"},"status":"running","tools":[],"wrappers":[],"wrapper":null,"model":null,"error":null}]});
    let message: ServerMessage = serde_json::from_value(raw.clone()).unwrap();
    assert_eq!(serde_json::to_value(message).unwrap(), raw);
    raw["agents"][0]["creator"] = json!({"address":"/demo","task_id":"driver-task"});
    assert!(serde_json::from_value::<ServerMessage>(raw.clone()).is_ok());
    for creator in [
        json!({"address":"execution:1/driver:dev","task_id":"x"}),
        json!({"address":"/demo/parent","task_id":""}),
        json!({"address":"/demo/parent","task_id":"task","instance":"internal"}),
    ] {
        let mut invalid = raw.clone();
        invalid["agents"][0]["creator"] = creator;
        assert!(serde_json::from_value::<ServerMessage>(invalid).is_err());
    }
}

#[test]
fn creator_cannot_be_null_or_missing() {
    let valid = json!({"type":"agent.sync","agents":[{"address":"/demo/coder","workspace":"/demo","sync_payload":null,"creator":{"address":"/demo","task_id":"driver-task"},"status":"starting","tools":[],"wrappers":[],"wrapper":null,"model":null,"error":null}]});
    assert!(serde_json::from_value::<ServerMessage>(valid.clone()).is_ok());
    let mut null = valid.clone();
    null["agents"][0]["creator"] = Value::Null;
    assert!(serde_json::from_value::<ServerMessage>(null).is_err());
    let mut missing = valid;
    missing["agents"][0]
        .as_object_mut()
        .unwrap()
        .remove("creator");
    assert!(serde_json::from_value::<ServerMessage>(missing).is_err());
}

fn workspace_snapshot() -> Value {
    json!({"type":"workspace.sync","workspaces":[{
        "address":"/demo","alias":"Demo","project_root":absolute("project"),"status":"running",
        "agents":[{"id":"agent-1","parent_node":"/demo","node_name":"coder","alias":"Coder",
        "category":"normal","tool_path":absolute("tools/coder/main.lua"),"tool_arguments":{"node_name":"coder","path":"."},
        "previous_node_name":null,"previous_alias":null,
        "database":{"version":1,"current_version":2,"status":"upgrade_required"}}]
    }]})
}

#[test]
fn node_addresses_replace_entity_resource_tags_without_normalization() {
    for value in [
        "/",
        "/demo",
        "/demo/coder/reviewer",
        "/Demo/Some name",
        "/工作区/代理",
    ] {
        assert!(
            parse("agent.turn.req", json!({"address":value})).is_ok(),
            "{value}"
        );
    }
    for value in [
        "",
        "demo",
        "//demo",
        "/demo/",
        "/demo//coder",
        "/demo/../coder",
        "/demo/.",
        "/demo\\coder",
        "/demo:dev",
        "agent:scope/name:dev",
        "workspace:scope/name:dev",
        "/demo\n",
    ] {
        assert!(
            parse("agent.turn.req", json!({"address":value})).is_err(),
            "{value}"
        );
    }
}

#[test]
fn retired_workspace_lifecycle_requests_and_results_are_rejected() {
    for operation in ["start", "stop", "restart", "update"] {
        assert!(
            parse(
                &format!("workspace.{operation}"),
                json!({"address":"/demo"})
            )
            .is_err()
        );
        assert!(
            serde_json::from_value::<ServerMessage>(
                json!({"type":format!("workspace.{operation}.result"),"id":"r","success":true})
            )
            .is_err()
        );
    }
    assert!(parse("agent.restart", target()).is_err());
    assert!(
        serde_json::from_value::<ServerMessage>(
            json!({"type":"agent.restart.result","id":"r","success":true})
        )
        .is_err()
    );
}

#[test]
fn agent_start_variants_are_mutually_exclusive_and_driver_arguments_are_opaque() {
    let existing = json!({"mode":"existing","workspace":"/demo","node_name":"coder"});
    let new = json!({"mode":"new","workspace":"/demo","tool_path":absolute("tools/coder/main.lua"),"arguments":{"node_name":"coder","alias":"Coder","path":".","custom":{"type":"assistant","replay":"driver-owned"}}});
    assert!(matches!(
        parse("agent.start", existing.clone()).unwrap(),
        ClientMessage::AgentStart {
            message: AgentStartInputDto::Existing { .. },
            ..
        }
    ));
    let parsed = parse("agent.start", new.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap()["message"], new);
    for invalid in [
        json!({"mode":"existing","workspace":"/demo","node_name":"coder","arguments":{}}),
        json!({"mode":"new","workspace":"/demo","tool_path":absolute("tools/coder"),"arguments":{},"node_name":"coder"}),
        json!({"mode":"new","workspace":"/demo","tool_path":"relative","arguments":{}}),
        json!({"mode":"new","workspace":"/demo","tool_path":absolute("tools/coder"),"arguments":[]}),
        json!({"mode":"existing","workspace":"/demo","node_name":"/demo/coder"}),
        json!({"mode":"existing","workspace":"/demo","node_name":"~temporary-id"}),
        json!({"mode":"new","workspace":"/demo","tool_path":absolute("tools/coder"),"arguments":{"node_name":""}}),
        json!({"mode":"unknown","workspace":"/demo","node_name":"coder"}),
    ] {
        assert!(parse("agent.start", invalid.clone()).is_err(), "{invalid}");
    }
    assert!(
        parse(
            "agent.start",
            json!({"mode":"new","workspace":"/demo","tool_path":absolute("tools/coder"),"arguments":{}})
        )
        .is_ok()
    );
}

#[test]
fn workspace_creation_is_a_single_root_node_and_rejects_old_definition_shape() {
    assert!(
        parse(
            "workspace.create",
            json!({"address":"/demo","alias":"Demo","project_root":absolute("project")})
        )
        .is_ok()
    );
    for message in [
        json!({"address":"/demo","definition":{"project_root":absolute("project"),"agents":[]}}),
        json!({"address":"/demo/child","alias":"Demo","project_root":absolute("project")}),
        json!({"address":"/","alias":"Demo","project_root":absolute("project")}),
        json!({"address":"/demo","alias":"Demo","project_root":"project"}),
    ] {
        assert!(parse("workspace.create", message).is_err());
    }
}

#[test]
fn database_upgrade_targets_a_registration_and_returns_a_minimal_result() {
    let kind = "agent.database.upgrade";
    let valid = json!({"workspace":"/demo","agent_id":"record-1","from_version":1,"to_version":2});
    for key in ["workspace", "agent_id", "from_version", "to_version"] {
        let mut bad = valid.clone();
        bad.as_object_mut().unwrap().remove(key);
        assert!(parse(kind, bad).is_err());
    }
    for (key, value) in [
        ("workspace", json!("demo")),
        ("agent_id", json!(" ")),
        ("node_name", json!("coder")),
        ("from_version", Value::Null),
        ("from_version", json!(1.5)),
        ("to_version", json!(i64::MAX as u64 + 1)),
    ] {
        let mut bad = valid.clone();
        bad[key] = value;
        assert!(parse(kind, bad).is_err());
    }
    let failure =
        json!({"type":"agent.database.upgrade.result","id":"r","success":false,"error":error()});
    let response: ServerMessage = serde_json::from_value(failure.clone()).unwrap();
    assert_eq!(serde_json::to_value(response).unwrap(), failure);
    let mut bad = failure;
    bad["success"] = json!(true);
    assert!(serde_json::from_value::<ServerMessage>(bad.clone()).is_err());
    bad.as_object_mut().unwrap().remove("error");
    bad["data"] = json!({});
    assert!(serde_json::from_value::<ServerMessage>(bad).is_err());
}

#[test]
fn workspace_database_version_is_required_but_nullable() {
    let mut snapshot = workspace_snapshot();
    for (status, version) in [
        ("compatible", Some(2)),
        ("upgrade_required", Some(1)),
        ("newer", Some(3)),
        ("unsupported", Some(0)),
        ("unavailable", None),
    ] {
        snapshot["workspaces"][0]["agents"][0]["database"] =
            json!({"version":version,"current_version":2,"status":status});
        let response = json!({"type":"workspace.res","id":"r","success":true,"workspaces":snapshot["workspaces"]});
        for raw in [snapshot.clone(), response] {
            let msg: ServerMessage = serde_json::from_value(raw.clone()).unwrap();
            assert_eq!(serde_json::to_value(msg).unwrap(), raw);
        }
    }
    for key in ["version", "current_version", "status"] {
        let mut bad = snapshot.clone();
        bad["workspaces"][0]["agents"][0]["database"]
            .as_object_mut()
            .unwrap()
            .remove(key);
        assert!(serde_json::from_value::<ServerMessage>(bad).is_err());
    }
    for (key, value) in [
        ("version", json!("1")),
        ("current_version", Value::Null),
        ("status", json!("unknown")),
        ("extra", Value::Null),
    ] {
        let mut bad = snapshot.clone();
        bad["workspaces"][0]["agents"][0]["database"][key] = value;
        assert!(serde_json::from_value::<ServerMessage>(bad).is_err());
    }
}

#[test]
fn workspace_registrations_are_strict_nullable_and_category_aware() {
    let valid = workspace_snapshot();
    assert_eq!(
        serde_json::to_value(serde_json::from_value::<ServerMessage>(valid.clone()).unwrap())
            .unwrap(),
        valid
    );
    for key in [
        "node_name",
        "alias",
        "previous_node_name",
        "previous_alias",
        "database",
    ] {
        let mut v = valid.clone();
        v["workspaces"][0]["agents"][0]
            .as_object_mut()
            .unwrap()
            .remove(key);
        assert!(serde_json::from_value::<ServerMessage>(v).is_err(), "{key}");
    }
    for patch in [
        json!({"category":"running"}),
        json!({"category":"temporary"}),
        json!({"node_name":null}),
        json!({"tool_arguments":[]}),
        json!({"tool_path":"driver:scope/name:dev"}),
        json!({"legacy":true}),
    ] {
        let mut v = valid.clone();
        v["workspaces"][0]["agents"][0]
            .as_object_mut()
            .unwrap()
            .extend(patch.as_object().unwrap().clone());
        assert!(
            serde_json::from_value::<ServerMessage>(v).is_err(),
            "{patch}"
        );
    }
    for category in ["temporary", "archived"] {
        let mut v = valid.clone();
        v["workspaces"][0]["agents"][0]["category"] = json!(category);
        v["workspaces"][0]["agents"][0]["node_name"] = Value::Null;
        assert!(serde_json::from_value::<ServerMessage>(v).is_ok());
    }
    let mut opaque = valid.clone();
    opaque["workspaces"][0]["agents"][0]["tool_arguments"] =
        json!({"custom":{"type":"assistant","replay":"preserved"}});
    assert!(serde_json::from_value::<ServerMessage>(opaque).is_ok());
    let mut duplicate = valid.clone();
    let row = duplicate["workspaces"][0]["agents"][0].clone();
    duplicate["workspaces"][0]["agents"]
        .as_array_mut()
        .unwrap()
        .push(row);
    assert!(serde_json::from_value::<ServerMessage>(duplicate).is_err());
}

#[test]
fn runtime_and_registration_states_cannot_be_confused() {
    let base = json!({"type":"agent.sync","agents":[{"address":"/demo/coder","workspace":"/demo","sync_payload":null,"creator":{"address":"/demo","task_id":"driver-task"},"status":"starting","tools":[],"wrappers":[],"wrapper":null,"model":null,"error":null}]});
    for state in ["starting", "running", "closing"] {
        let mut v = base.clone();
        v["agents"][0]["status"] = json!(state);
        assert!(serde_json::from_value::<ServerMessage>(v).is_ok());
    }
    for state in ["error", "stopping", "normal", "archived"] {
        let mut v = base.clone();
        v["agents"][0]["status"] = json!(state);
        assert!(serde_json::from_value::<ServerMessage>(v).is_err());
    }
}

#[test]
fn resource_filters_are_optional_exact_strings_and_never_null() {
    for filters in [
        json!({}),
        json!({"type":"driver"}),
        json!({"scope":"margatroid"}),
        json!({"name":"coder"}),
        json!({"type":"tool","scope":"margatroid","name":"bash"}),
    ] {
        let message = parse("resource.req", filters.clone()).unwrap();
        assert_eq!(serde_json::to_value(message).unwrap()["message"], filters);
    }
    for filters in [
        json!({"type":null}),
        json!({"scope":null}),
        json!({"name":null}),
        json!({"type":"Driver"}),
        json!({"type":"prompt"}),
        json!({"type":"sandbox"}),
        json!({"type":"agent"}),
        json!({"type":""}),
        json!({"scope":""}),
        json!({"name":""}),
        json!({"scope":".."}),
        json!({"name":"a/b"}),
        json!({"scope":"a:b"}),
        json!({"name":"a\\b"}),
        json!({"scope":"a\nb"}),
        json!({"scoope":"margatroid"}),
    ] {
        assert!(parse("resource.req", filters.clone()).is_err(), "{filters}");
    }
}
fn resource(kind: &str) -> Value {
    let entry = match kind {
        "driver" => "main.lua",
        "tool" => "main.lua",
        "message" => "message.toml",
        _ => WRAPPER_ENTRY,
    };
    let path = absolute(&format!("resources/{kind}/margatroid/sample/dev/{entry}"));
    json!({"address":format!("{kind}:margatroid/sample:dev"),"type":kind,"scope":"margatroid","name":"sample","tag":"dev","path":path,"tool_path":if kind=="tool"{Value::String(path)}else{Value::Null}})
}
#[test]
fn resource_response_roundtrip_enforces_entry_kind_and_nullable_presence() {
    for kind in ["driver", "tool", "message", "wrapper"] {
        let row = resource(kind);
        let value =
            json!({"type":"resource.res","id":"r","success":true,"resources":[row.clone()]});
        let parsed: ServerMessage = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(serde_json::to_value(&parsed).unwrap(), value);
        assert_eq!(parsed.id(), Some("r"));
        let mut missing = value.clone();
        missing["resources"][0]
            .as_object_mut()
            .unwrap()
            .remove("tool_path");
        assert!(serde_json::from_value::<ServerMessage>(missing).is_err());
        for (key, bad) in [
            ("scope", json!("..")),
            ("name", json!("a/b")),
            ("tag", json!("")),
            ("path", json!("relative/main.lua")),
            ("path", json!(absolute("resources/../main.lua"))),
            ("address", json!("tool:wrong/sample:dev")),
            ("tool_path", json!("relative/main.lua")),
        ] {
            let mut invalid = value.clone();
            invalid["resources"][0][key] = bad;
            assert!(
                serde_json::from_value::<ServerMessage>(invalid.clone()).is_err(),
                "{invalid}"
            );
        }
    }
    let mut driver = resource("driver");
    driver["tool_path"] = json!(absolute("resources/driver/margatroid/sample/dev/main.lua"));
    assert!(
        serde_json::from_value::<ServerMessage>(
            json!({"type":"resource.res","id":"r","success":true,"resources":[driver]})
        )
        .is_ok()
    );
    for bad in [
        json!({"type":"resource.res","id":"r","success":true}),
        json!({"type":"resource.res","id":"r","success":true,"resources":null}),
        json!({"type":"resource.res","id":"r","success":false,"resources":[],"error":error()}),
    ] {
        assert!(serde_json::from_value::<ServerMessage>(bad).is_err());
    }
    let failure = json!({"type":"resource.res","id":"r","success":false,"error":error()});
    let parsed: ServerMessage = serde_json::from_value(failure.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), failure);
}

#[test]
fn resources_use_tuple_order_and_allow_canonical_symlink_targets() {
    let mut first = resource("driver");
    first["name"] = json!("a");
    first["address"] = json!("driver:margatroid/a:dev");
    first["path"] = json!(absolute("resources/shared/actual.lua"));
    first["tool_path"] = json!(absolute("resources/entries/coder-manifest.toml"));
    let mut second = resource("driver");
    second["name"] = json!("a-");
    second["address"] = json!("driver:margatroid/a-:dev");
    let value = json!({"type":"resource.res","id":"r","success":true,"resources":[first,second]});
    assert!(serde_json::from_value::<ServerMessage>(value.clone()).is_ok());
    let mut reversed = value;
    reversed["resources"].as_array_mut().unwrap().reverse();
    assert!(serde_json::from_value::<ServerMessage>(reversed).is_err());
}

#[test]
fn connection_identity_uses_names_and_only_the_webui_tag() {
    for tag in ["cli", "driver", "diagnostic", "", "WEBUI"] {
        let value = json!({"type":"connection.register","id":"r","message":{"client_type":tag,"name":"window"}});
        assert!(parse_client_message(&value.to_string()).is_err(), "{value}");
    }
    let valid = json!({"type":"connection.register.result","id":"r","success":true,"client":{"name":"window","client_type":"webui"}});
    assert!(serde_json::from_value::<ServerMessage>(valid.clone()).is_ok());
    for client in [
        json!({"address":"/clients/webui/window/1","client_type":"webui"}),
        json!({"name":"window","address":"/clients/webui/window/1","client_type":"webui"}),
        json!({"name":"window","client_type":"cli"}),
        json!({"name":"","client_type":"webui"}),
        json!({"name":"/window","client_type":"webui"}),
    ] {
        let mut value = valid.clone();
        value["client"] = client;
        assert!(
            serde_json::from_value::<ServerMessage>(value.clone()).is_err(),
            "{value}"
        );
    }
}

#[test]
fn configuration_values_and_nested_message_tags_are_opaque() {
    let tag = json!({"type":"compact","data":[null,{"media_type":12}],"tag":"custom"});
    assert!(
        parse(
            "agent.config.set",
            json!({"address":"/demo/coder","path":"key","value":tag})
        )
        .is_ok()
    );
    assert!(parse("agent.message.send",json!({"address":"/demo/coder","messages":[{"type":"user","content":"answer","tag":tag}]})).is_ok());
    let raw = json!({"type":"agent.message.full.sync","tag":tag,"address":"/demo/coder","turn":null,"generation":"g","message":{"type":"assistant","content":"answer","tag":tag}});
    assert!(serde_json::from_value::<ServerMessage>(raw).is_ok());
}

#[test]
fn driver_values_are_opaque_and_notifications_are_not_replies() {
    assert!(parse("agent.block.snapshot", target()).is_ok());
    for value in [
        Value::Null,
        json!(1),
        json!([false]),
        json!({"type":"compact","images":42}),
    ] {
        let request = json!({"address":"/demo/coder","value":value});
        assert!(parse("agent.driver.send", request.clone()).is_ok());
        let mut frame = request;
        frame["type"] = json!("agent.driver.notify");
        let parsed: ServerMessage = serde_json::from_value(frame.clone()).unwrap();
        assert_eq!(json!(parsed), frame);
        frame["id"] = json!("r");
        assert!(serde_json::from_value::<ServerMessage>(frame).is_err());
    }
    for invalid in [
        json!({"type":"agent.driver.notify","address":"/demo/coder"}),
        json!({"type":"agent.block.sync","address":"/demo/coder","revision":-1}),
        json!({"type":"agent.wake.result","id":"r","success":true,"data":true}),
        json!({"type":"agent.history.res","id":"r","address":"/demo/coder","success":true,"records":[],"next_after_sequence":null,"next_before_sequence":null}),
    ] {
        assert!(serde_json::from_value::<ServerMessage>(invalid).is_err());
    }
}

#[test]
fn removed_audit_frames_are_not_accepted() {
    assert!(parse("agent.mcl.req", target()).is_err());
    for frame in [
        json!({"type":"agent.mcl.res","address":"/demo/coder","success":true,"id":"r","records":[],"next_before_sequence":null,"next_after_sequence":null}),
        json!({"type":"agent.mcl.sync","address":"/demo/coder","records":[{"sequence":1,"turn":null,"source":"/demo","content":"eval","created_at_ms":1,"payload":{}}]}),
    ] {
        assert!(serde_json::from_value::<ServerMessage>(frame).is_err());
    }
}

#[test]
fn user_media_accepts_inline_audio_video_and_pdf_with_matching_headers() {
    let send = |items: Value| {
        parse(
            "agent.message.send",
            json!({"address":"/demo/coder","messages":[{"type":"user","content":"inspect","data":items}]}),
        )
    };
    let wav = json!({"media_type":"audio/wav","data":"UklGRgQAAABXQVZF"});
    assert!(send(json!([wav,{"media_type":"video/mp4","data":"AAAAEGZ0eXBpc29t"},{"media_type":"application/pdf","data":"JVBERi0xLjcK"}])).is_ok());
    assert!(send(json!([{"media_type":"audio/wav","data":"JVBERi0xLjcK"}])).is_err());
    assert!(send(json!(vec![wav; 9])).is_err());
}
