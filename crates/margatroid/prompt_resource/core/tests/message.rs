use std::fs;

use prompt_resource_core::{
    read_message_resource, PromptReadLimits, PromptResourceErrorKind as Kind,
};
use serde_json::json;
use tempfile::tempdir;

#[test]
fn ordered_messages_resolve_text_and_binary_without_history() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("message.toml");
    fs::create_dir(dir.path().join("text")).unwrap();
    fs::write(dir.path().join("text/soul.md"), "灵\n").unwrap();
    fs::write(dir.path().join("media"), [255, 0]).unwrap();
    fs::write(
        &path,
        r#"
[[messages]]
type = "system"
content = {file = "text/soul.md"}
tag = {k = 1}
[[messages]]
type = "user"
content = "ask"
data = [{media_type = "image/png", file = "media"}]
[[messages]]
type = "assistant"
extension = {flag = true}
request_id = "r"
reasoning = "why"
tool_calls = [{id = "1", tool_name = "lookup", arguments = "{}"}]
usage = {input_tokens = 1, output_tokens = 2}
stop_reason = "tool_calls"
[[messages]]
type = "tool_call"
tool_call_id = "1"
tool_name = "lookup"
content = "done"
failed = false
data = [{media_type = "image/jpeg", file = "media"}]
"#,
    )
    .unwrap();
    let result = read_message_resource(&path, &PromptReadLimits::default()).unwrap();
    let values = serde_json::to_value(result).unwrap();
    assert_eq!(
        values[0],
        json!({"type":"system","tag":{"k":1},"content":"灵\n"})
    );
    assert_eq!(
        values[1]["data"][0],
        json!({"media_type":"image/png","data":"/wA="})
    );
    assert_eq!(values[2]["reasoning"], "why");
    assert_eq!(values[2]["tool_calls"][0]["id"], values[3]["tool_call_id"]);
    assert_eq!(values[3]["data"][0]["data"], "/wA=");
    assert!(values
        .as_array()
        .unwrap()
        .iter()
        .all(|m| m.get("sequence").is_none()));
}

#[test]
fn rereads_manifest_and_content_without_changing_previous_messages() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("message.toml");
    let body = dir.path().join("body.md");
    let read = || read_message_resource(&path, &PromptReadLimits::default());
    assert_eq!(read().unwrap_err().kind, Kind::FileMissing);
    fs::write(&body, "first").unwrap();
    let load = |kind: &str| {
        fs::write(
            &path,
            format!("[[messages]]\ntype='{kind}'\ncontent={{file='body.md'}}"),
        )
        .unwrap();
        read().unwrap()
    };
    let first = load("system");
    fs::write(&body, "second").unwrap();
    assert_eq!(
        serde_json::to_value(read().unwrap()).unwrap()[0]["content"],
        "second"
    );
    for kind in ["user", "assistant"] {
        assert_eq!(serde_json::to_value(load(kind)).unwrap()[0]["type"], kind);
    }
    fs::remove_file(body).unwrap();
    let error = read().unwrap_err();
    assert_eq!(error.kind, Kind::FileMissing);
    assert!(error.path.unwrap().ends_with("body.md"));
    assert_eq!(
        serde_json::to_value(first).unwrap(),
        json!([{"type":"system","content":"first"}])
    );
}

#[test]
fn rejects_invalid_manifest_encoding_and_does_not_echo_malformed_toml() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("message.toml");
    let error = || read_message_resource(&path, &PromptReadLimits::default()).unwrap_err();
    fs::write(&path, [0xff]).unwrap();
    assert_eq!(error().kind, Kind::InvalidUtf8);
    fs::write(&path, "[[messages]]\ntype='user'\ncontent='SECRET-CONTENT").unwrap();
    let error = error();
    assert_eq!(error.kind, Kind::InvalidDefinition);
    assert!(!error.to_string().contains("SECRET-CONTENT"));
}

#[test]
fn rejects_noncanonical_fields_and_variants() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("message.toml");
    for bad in [
        "",
        "role='system'",
        "[[messages]]\ntype='SYSTEM'\ncontent='x'",
        "[[messages]]\ntype=1",
        "messages=[]",
        "extra=1\n[[messages]]\ntype='assistant'",
        "[[messages]]\ntype='inject'",
        "[[messages]]\ntype='user'\ncontent='x'\nsequence=1",
        "[[messages]]\ntype='user'\ncontent='x'\nimages=[]",
        "[[messages]]\ntype='user'\ncontent='x'\ndata=[{media_type='a',data='AA=='}]",
        "[[messages]]\ntype='system'\ncontent={file='x',extra=1}",
        "[[messages]]\ntype='system'\ncontent='x'\nreasoning='y'",
        "[[messages]]\ntype='assistant'\nstop_reason='invalid'",
        "[[messages]]\ntype='assistant'\nusage={input_tokens=1,output_tokens=2,extra=0}",
        "[[messages]]\ntype='tool_call'\ntool_call_id='id'\ntool_name='f'\ncontent='x'",
    ] {
        fs::write(&path, bad).unwrap();
        let error = read_message_resource(&path, &PromptReadLimits::default()).unwrap_err();
        assert_eq!(error.kind, Kind::InvalidDefinition, "{bad}: {error}");
        assert!(error.to_string().contains("message.toml"));
    }
}

#[test]
fn exact_manifest_and_shared_payload_limits() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("message.toml");
    let text = "[[messages]]\ntype='system'\ncontent='灵'\n[[messages]]\ntype='user'\ncontent={file='f'}\ndata=[{media_type='x',file='f'}]";
    fs::write(&path, text).unwrap();
    fs::write(dir.path().join("f"), "ab").unwrap();
    let mut limits = PromptReadLimits {
        manifest_bytes: text.len(),
        content_bytes: 7,
    };
    read_message_resource(&path, &limits).unwrap();
    limits.manifest_bytes -= 1;
    assert_eq!(
        read_message_resource(&path, &limits).unwrap_err().kind,
        Kind::TooLarge
    );
    limits.manifest_bytes += 1;
    limits.content_bytes -= 1;
    assert_eq!(
        read_message_resource(&path, &limits).unwrap_err().kind,
        Kind::TooLarge
    );
    fs::write(dir.path().join("f"), [255]).unwrap();
    assert_eq!(
        read_message_resource(&path, &limits).unwrap_err().kind,
        Kind::InvalidUtf8
    );
}

#[test]
fn rejects_escape_and_special_files() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("root");
    fs::create_dir(&root).unwrap();
    let path = root.join("message.toml");
    let outside = dir.path().join("outside");
    fs::write(&outside, "secret").unwrap();
    let reject = |name: &str| {
        fs::write(
            &path,
            format!("[[messages]]\ntype='user'\ncontent={{file='{name}'}}"),
        )
        .unwrap();
        assert_eq!(
            read_message_resource(&path, &PromptReadLimits::default())
                .unwrap_err()
                .kind,
            Kind::InvalidPath
        );
    };
    reject("../outside");
    reject(outside.to_str().unwrap());
    fs::create_dir(root.join("folder")).unwrap();
    reject("folder");
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        symlink(&outside, root.join("link")).unwrap();
        symlink(dir.path(), root.join("up")).unwrap();
        reject("link");
        reject("up/outside");
        // rustix does not expose mkfifoat on Apple platforms.
        #[cfg(target_os = "macos")]
        assert!(std::process::Command::new("/usr/bin/mkfifo")
            .arg(root.join("pipe"))
            .status()
            .unwrap()
            .success());
        #[cfg(not(target_os = "macos"))]
        rustix::fs::mkfifoat(rustix::fs::CWD, root.join("pipe"), rustix::fs::Mode::RUSR).unwrap();
        reject("pipe");
    }
}
