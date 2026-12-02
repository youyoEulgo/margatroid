use mcl_core::*;
use serde_json::json;
fn parse(text: &str, arguments: Vec<serde_json::Value>) -> Result<MclOperation, MclError> {
    parse_instruction(&MclInstruction {
        text: text.into(),
        arguments,
    })
}
#[test]
fn config_has_its_own_namespace_and_scalar_parameters() {
    assert_eq!(
        parse("CONFIG GET", vec![]).unwrap(),
        MclOperation::Config(ConfigOperation::Get)
    );
    let MclOperation::Config(ConfigOperation::Set { path, value }) = parse(
        "CONFIG SET ? ?",
        vec![json!("compaction.threshold"), json!(0.8)],
    )
    .unwrap() else {
        panic!()
    };
    assert_eq!(path, "compaction.threshold");
    assert_eq!(value, toml::Value::Float(0.8));
    assert!(parse("CONFIG SET ? ?", vec![json!("x"), json!(null)]).is_err());
    assert!(parse("GET CONFIG", vec![]).is_ok());
    assert!(parse("CONFIG DELETE ?", vec![json!("a..b")]).is_err());
}
#[test]
fn message_only_fields_and_effect_arity_are_explicit() {
    assert!(matches!(
        parse(
            "CREATE TEMP BLOCK msg (instructions, compact_context)",
            vec![]
        )
        .unwrap(),
        MclOperation::Create {
            temporary: true,
            ..
        }
    ));
    assert!(parse("CREATE BLOCK b (messages MESSAGE)", vec![]).is_err());
    assert!(parse("CREATE BLOCK b (a, a)", vec![]).is_err());
    assert!(parse("EMIT EFFECT ready", vec![]).is_err());
    assert!(parse("EFFECT ready", vec![]).is_ok());
    for effect in ["inference", "tool_call"] {
        assert!(parse(
            &format!("EFFECT {effect} (msg.instructions, session.conversation)"),
            vec![]
        )
        .is_ok());
        assert!(parse(&format!("EFFECT {effect} ?"), vec![json!([])]).is_ok());
        assert!(parse(
            &format!("EFFECT {effect} ? ?"),
            vec![json!([]), json!(["bash"])]
        )
        .is_err());
        assert!(parse(&format!("EFFECT {effect}"), vec![]).is_err());
        assert!(parse(&format!("EFFECT {effect} ?"), vec![]).is_err());
    }
}
#[test]
fn selectors_keep_range_commas_and_reject_mixed_sign() {
    let MclOperation::Get(value) =
        parse("GET soul, b.messages[0,2], b.messages[-1]", vec![]).unwrap()
    else {
        panic!()
    };
    assert_eq!(value.sources.len(), 3);
    assert_eq!(
        parse_selector("b.messages[-3,-1]").unwrap().range,
        Selection::Range(-3, -1)
    );
    assert!(parse_selector("b.messages[-1,2]").is_err());
    assert!(parse("INJECT [] TO b.messages[0,1]", vec![]).is_ok());
    assert!(parse("INJECT ? TO b.messages", vec![]).is_err());
}
#[test]
fn values_preserve_driver_result_shape() {
    assert_eq!(
        serde_json::to_value(MclValue::Array(MessageArray::Message(vec![]))).unwrap(),
        json!({"Array":{"Message":[]}})
    );
    let message = json!({"type":"error","message":"ParseFailed: invalid instruction","request_id":"request-1"});
    let value = MclValue::Error(message.clone());
    assert_eq!(
        serde_json::to_value(&value).unwrap(),
        json!({"Error": message})
    );
    assert_eq!(
        serde_json::from_value::<MclValue>(json!({"Error": message})).unwrap(),
        value
    );
}

#[test]
fn snapshot_effects_use_scalar_markers_and_exact_arity() {
    for effect in ["block_snapshot", "block_snapshots"] {
        assert!(parse(&format!("EFFECT {effect} ?"), vec![json!("session")]).is_ok());
        assert!(parse(&format!("EFFECT {effect}"), vec![]).is_err());
        assert!(parse(&format!("EFFECT {effect} (session.messages)"), vec![]).is_err());
        assert!(parse(
            &format!("EFFECT {effect} ? ?"),
            vec![json!("session"), json!(1)]
        )
        .is_err());
    }
    assert!(parse("EFFECT block_restore ? ?", vec![json!("session"), json!(1)]).is_ok());
    assert!(parse("EFFECT block_restore ?", vec![json!("session")]).is_err());
    assert!(parse("EFFECT block_restore (session.messages) ?", vec![json!(1)]).is_err());
    let value = MclValue::BlockSnapshots(json!({"timeline":{},"snapshots":[]}));
    let encoded = serde_json::to_value(&value).unwrap();
    assert_eq!(
        encoded,
        json!({"BlockSnapshots":{"timeline":{},"snapshots":[]}})
    );
    assert_eq!(serde_json::from_value::<MclValue>(encoded).unwrap(), value);
}

#[test]
fn inference_and_tools_accept_only_explicit_nonempty_optional_turns() {
    for effect in ["inference", "tool_call"] {
        assert!(parse(&format!("EFFECT {effect} ?"), vec![json!([])]).is_ok());
        assert!(parse(
            &format!("EFFECT {effect} ? ?"),
            vec![json!([]), json!("turn:one")]
        )
        .is_ok());
        for invalid in [
            json!(null),
            json!(""),
            json!("  "),
            json!(12),
            json!([]),
            json!({}),
            json!("line\nturn"),
        ] {
            assert!(parse(&format!("EFFECT {effect} ? ?"), vec![json!([]), invalid]).is_err());
        }
        assert!(parse(
            &format!("EFFECT {effect} ? (session.messages)"),
            vec![json!([])]
        )
        .is_err());
        assert_eq!(
            parse(
                &format!("EFFECT {effect} ? ? ?"),
                vec![json!([]), json!("one"), json!({"token":"two"})]
            )
            .is_ok(),
            effect == "inference"
        );
    }
    assert!(parse(
        "EFFECT inference (session.messages) ?",
        vec![json!("turn:one")]
    )
    .is_ok());
    assert!(parse(
        "EFFECT tool_call (session.messages[-1].tool_calls) ?",
        vec![json!("turn:one")]
    )
    .is_ok());
}

#[test]
fn inference_tag_is_explicit_and_null_turn_is_only_available_in_tagged_form() {
    for turn in [json!(null), json!("turn:one")] {
        for tag in [
            json!(null),
            json!({}),
            json!({"token":"compact:one","compact":{}}),
        ] {
            assert!(parse(
                "EFFECT inference (session.messages) ? ?",
                vec![turn.clone(), tag]
            )
            .is_ok());
        }
    }
    for tag in [
        json!("compact"),
        json!(""),
        json!("  "),
        json!(12),
        json!([]),
        json!("line\ntag"),
        json!("x".repeat(513)),
    ] {
        assert!(parse("EFFECT inference ? ? ?", vec![json!([]), json!(null), tag]).is_err());
    }
    assert!(parse(
        "EFFECT inference ? ? (session.messages)",
        vec![json!([]), json!(null)]
    )
    .is_err());
    assert!(parse(
        "EFFECT inference ? (session.messages) ?",
        vec![json!([]), json!("compact")]
    )
    .is_err());
    assert!(parse("EFFECT inference ? ?", vec![json!([]), json!(null)]).is_err());
    assert!(parse(
        "EFFECT tool_call ? ? ?",
        vec![json!([]), json!(null), json!("compact")]
    )
    .is_err());
}
