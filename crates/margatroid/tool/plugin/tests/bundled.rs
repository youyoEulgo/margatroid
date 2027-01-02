#![cfg(any(target_os = "linux", target_os = "macos"))]
#[path = "../../../test_runtime.rs"]
mod test_runtime;
#[path = "support/tool_app.rs"]
mod tool_app;

#[path = "support/lifecycle.rs"]
mod test_support;

#[path = "support/storage.rs"]
mod storage_fixture;

#[path = "support/shell_client.rs"]
mod shell_client;

use address::WorldAddressExt;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use agent_core::AgentState;
use sekaio::Entity;
use serde_json::{json, Value};
use test_runtime::TestApp;
use tokio::sync::oneshot;
use tool_core::{
    ToolConfiguration, ToolError, ToolErrorKind as Kind, ToolExecuteRequest, ToolExecuteResponse,
    ToolExecutionLimits, ToolTasks,
};
use tool_plugin::ToolPlugin;
use tool_resource_core::{read_tool, ToolEntry, Tools};
use workspace_core::WorkspaceState;

fn imported_entry(path: &std::path::Path) -> ToolEntry {
    let tool = read_tool(path).unwrap();
    ToolEntry {
        owner_agent: None,
        script_path: tool.origin,
        description: tool.description,
        input_schema: tool.input_schema,
        owner_task_id: None,
        binding: None,
    }
}

struct Fixture {
    app: TestApp,
    agent: Entity,
    root: tempfile::TempDir,
    configuration: ToolConfiguration,
}

impl Fixture {
    fn new() -> Self {
        Self::with_limits(ToolExecutionLimits::default())
    }

    fn with_limits(limits: ToolExecutionLimits) -> Self {
        let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let runner = {
            use std::os::unix::fs::PermissionsExt;
            let home = root.path().join("application home");
            let bin = home.join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            if let Some(landstrip) = std::env::var_os("PATH").and_then(|paths| {
                std::env::split_paths(&paths)
                    .map(|path| path.join("landstrip"))
                    .find(|path| path.is_file())
            }) {
                std::os::unix::fs::symlink(landstrip, bin.join("landstrip")).unwrap();
            }
            let runner = root.path().join("runner-with-home.sh");
            let quote = |path: &std::path::Path| {
                format!("'{}'", path.to_str().unwrap().replace('\'', "'\\''"))
            };
            std::fs::write(
                &runner,
                format!(
                    "#!/bin/sh\nexport MARGATROID_HOME={}\nexport PATH=\"$MARGATROID_HOME/bin:/usr/bin:/bin\"\nexec {} \"$@\"\n",
                    quote(&home),
                    quote(std::path::Path::new(env!("CARGO_BIN_EXE_tool_runner")))
                ),
            )
            .unwrap();
            std::fs::set_permissions(&runner, std::fs::Permissions::from_mode(0o700)).unwrap();
            runner
        };
        let mut app = crate::tool_app::new(
            ToolPlugin::new()
                .with_runner_path(runner)
                .with_limits(limits),
        );
        let workspace = app.world_mut().spawn();
        let address = app
            .world_mut()
            .register_address(workspace, "/workspace-test-unit-dev")
            .unwrap();
        app.world_mut().insert_component(workspace, address);
        app.world_mut().insert_component(
            workspace,
            test_support::workspace(
                "test".into(),
                root.path().join("workspace.yaml"),
                root.path().to_owned(),
                WorkspaceState::Running,
            ),
        );
        let agent = app.world_mut().spawn();
        storage_fixture::mount(app.world_mut(), agent, root.path());
        storage_fixture::config_gateway(app.world_mut(), agent);
        app.world_mut().insert_component(
            agent,
            test_support::agent(
                "test".into(),
                workspace,
                AgentState::Running,
                Some("test-turn".into()),
                crate::test_agent_context(),
            ),
        );
        app.world_mut().insert_component(agent, ToolTasks::new());
        Self {
            app,
            agent,
            root,
            configuration: ToolConfiguration { timeout_ms: 30_000 },
        }
    }

    fn tool(&mut self, alias: &str, program: &str) {
        // Test programs declare their own lifetimes; bundled programs keep their
        // author-supplied configure function and are never overridden here.
        let program = if program.contains("function configure(") {
            program.to_owned()
        } else {
            format!(
                "function configure() return {{timeout_ms={}}} end\n{program}",
                self.configuration.timeout_ms,
            )
        };
        let directory = self.root.path().join(alias);
        std::fs::create_dir_all(&directory).unwrap();
        if alias == "bash" || alias == "bash-exec" || program.contains("/shell.lua") {
            shell_client::install_shell(&directory, &self.root.path().join("application home"));
        }
        std::fs::write(directory.join("description.md"), "test").unwrap();
        std::fs::write(directory.join("input.schema.json"), "{}").unwrap();
        std::fs::write(directory.join("main.lua"), program).unwrap();
        if !self.app.world().contains_component::<Tools>(self.agent) {
            self.app
                .world_mut()
                .insert_component(self.agent, Tools::new());
        }
        self.app
            .world_mut()
            .get_component_mut::<Tools>(self.agent)
            .unwrap()
            .insert(alias.into(), imported_entry(&directory.join("main.lua")))
            .unwrap();
    }

    fn execute(
        &mut self,
        id: &str,
        alias: &str,
        arguments: Value,
    ) -> oneshot::Receiver<Result<ToolExecuteResponse, ToolError>> {
        let (sender, receiver) = oneshot::channel();
        self.app.world().emit_event(ToolExecuteRequest::Registered {
            id: id.into(),
            agent: self.agent,
            turn: Some("test-turn".into()),
            alias: alias.into(),
            call_id: format!("call-{id}"),
            arguments,
            reply: Arc::new(Mutex::new(Some(sender))),
        });
        self.app.tick();
        receiver
    }

    fn response(
        &mut self,
        mut reply: oneshot::Receiver<Result<ToolExecuteResponse, ToolError>>,
    ) -> Result<ToolExecuteResponse, ToolError> {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            self.app.tick();
            match reply.try_recv() {
                Ok(response) => return response,
                Err(oneshot::error::TryRecvError::Empty) => {}
                Err(error) => panic!("tool reply closed: {error}"),
            }
            assert!(Instant::now() < deadline, "tool response timed out");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn tasks(&self) -> ToolTasks {
        self.app
            .world()
            .get_component::<ToolTasks>(self.agent)
            .unwrap()
            .clone()
    }

    fn removed(&mut self, id: &str) {
        let tasks = self.tasks();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            self.app.tick();
            match tasks.read(id) {
                Err(error) => {
                    assert_eq!(error.kind, Kind::TaskMissing, "{id}: {error:?}");
                    break;
                }
                Ok(result) => assert!(
                    Instant::now() < deadline,
                    "task {id} still retained: {:?}",
                    result.error
                ),
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(!tasks.list().iter().any(|(task_id, _)| task_id == id));
        assert_eq!(
            tasks.send(id, Value::Null).unwrap_err().kind,
            Kind::TaskMissing
        );
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        assert_eq!(
            runtime.block_on(tasks.finish(id)).unwrap_err().kind,
            Kind::TaskMissing
        );
    }

    fn bundle(&mut self, alias: &str) {
        if self
            .app
            .world()
            .get_component::<Tools>(self.agent)
            .is_some_and(|tools| tools.get(alias).is_some())
        {
            return;
        }
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../../resources/tools/margatroid")
            .join(alias)
            .join("dev/main.lua")
            .canonicalize()
            .unwrap();
        let directory = self.root.path().join("resources").join(alias);
        shell_client::copy_resource(
            path.parent().unwrap(),
            &directory,
            &self.root.path().join("application home"),
        );
        let path = directory.join("main.lua");
        if !self.app.world().contains_component::<Tools>(self.agent) {
            self.app
                .world_mut()
                .insert_component(self.agent, Tools::new());
        }
        self.app
            .world_mut()
            .get_component_mut::<Tools>(self.agent)
            .unwrap()
            .insert(alias.into(), imported_entry(&path))
            .unwrap();
    }

    fn call(&mut self, alias: &str, arguments: Value) -> ToolExecuteResponse {
        self.bundle(alias);
        let id = format!("{alias}-{}", self.tasks().list().len());
        let reply = self.execute(&id, alias, arguments);
        let result = self.response(reply).unwrap();
        self.removed(&id);

        result
    }

    fn fails(&mut self, alias: &str, arguments: Value) -> bool {
        self.bundle(alias);
        let id = format!("{alias}-failure-{}", self.tasks().list().len());
        let reply = self.execute(&id, alias, arguments);
        let result = self.response(reply);
        self.removed(&id);
        match result {
            Ok(response) => {
                assert_eq!(response.call_id, format!("call-{id}"));
                assert_eq!(response.alias, alias);
                assert!(response.data.is_empty());
                response.failed
            }
            Err(error) => {
                assert!(!error.message.contains("stack traceback"), "{error}");
                assert!(!error.message.contains("main.lua:"), "{error}");
                true
            }
        }
    }

    fn wrapper(&mut self, name: &str) {
        use wrapper_resource_core::Wrappers;
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../../resources/wrappers/margatroid")
            .join(name)
            .join("dev/main.sh")
            .canonicalize()
            .unwrap();
        let mut entries = Wrappers::new(crate::test_probe());
        entries.insert(name.into(), path);
        self.app.world_mut().insert_component(self.agent, entries);
        self.app.world_mut().insert_component(
            self.agent,
            wrapper_resource_core::SelectedWrapper::new(Some(name.into()), crate::test_probe()),
        );
    }
}

#[test]
fn file_tools_write_read_edit_and_report_failures_without_losing_data() {
    let mut f = Fixture::new();
    let arguments = json!({"path":"nested folder/notes.txt","content":"first\n你好 world\nlast\n","create_parent_directories":true});
    let result = f.call("write-file", arguments);
    assert!(!result.failed, "{}", result.content);
    let read = f.call(
        "read-file",
        json!({"path":"nested folder/notes.txt","offset":2,"limit":1}),
    );
    assert!(!read.failed, "{}", read.content);
    assert!(read.content.contains("你好 world"));
    assert!(!read.content.contains("first"));
    let changed = f.call(
        "edit",
        json!({"path":"nested folder/notes.txt","old_string":"world","new_string":"task"}),
    );
    assert!(!changed.failed, "{}", changed.content);
    let before = std::fs::read(f.root.path().join("nested folder/notes.txt")).unwrap();
    let missing = f.call(
        "edit",
        json!({"path":"nested folder/notes.txt","old_string":"absent","new_string":"x"}),
    );
    assert!(missing.failed);
    assert_eq!(
        std::fs::read(f.root.path().join("nested folder/notes.txt")).unwrap(),
        before
    );
    assert!(f.fails("read-file", json!({"path":"missing.txt"})));
}

#[test]
fn edits_require_unique_matches_and_replace_all_and_empty_files_work() {
    let mut f = Fixture::new();
    std::fs::write(f.root.path().join("repeat.txt"), "aa bb aa").unwrap();
    let ambiguous = f.call(
        "edit",
        json!({"path":"repeat.txt","old_string":"aa","new_string":"cc"}),
    );
    assert!(ambiguous.failed);
    assert_eq!(
        std::fs::read_to_string(f.root.path().join("repeat.txt")).unwrap(),
        "aa bb aa"
    );
    assert!(
        !f.call(
            "edit",
            json!({"path":"repeat.txt","old_string":"aa","new_string":"cc","replace_all":true})
        )
        .failed
    );
    assert_eq!(
        std::fs::read_to_string(f.root.path().join("repeat.txt")).unwrap(),
        "cc bb cc"
    );
    assert!(
        !f.call("write-file", json!({"path":"empty.txt","content":""}))
            .failed
    );
    let empty = f.call("read-file", json!({"path":"empty.txt"}));
    assert!(!empty.failed, "{}", empty.content);
    let json_text = "{\"ok\":false,\"content\":\"literal file text\"}";
    assert!(
        !f.call("write-file", json!({"path":"json.txt","content":json_text}))
            .failed
    );
    let read = f.call("read-file", json!({"path":"json.txt"}));
    assert!(!read.failed);
    assert!(read.content.contains(json_text));
}

#[test]
fn files_are_bounded_and_failed_writes_do_not_report_success() {
    let mut f = Fixture::new();
    let file = std::fs::File::create(f.root.path().join("large.txt")).unwrap();
    file.set_len(16 * 1024 * 1024 + 1).unwrap();
    assert!(f.fails("read-file", json!({"path":"large.txt"})));
    assert!(f.fails(
        "edit",
        json!({"path":"large.txt","old_string":"a","new_string":"b"})
    ));
    assert!(f.fails(
        "write-file",
        json!({"path":"absent/child.txt","content":"value"})
    ));
    assert!(!f.root.path().join("absent").exists());
    #[cfg(target_os = "linux")]
    {
        assert!(f.fails(
            "write-file",
            json!({"path":"/dev/full","content":"a failed buffered write"}),
        ));
    }
}

#[test]
fn search_and_directory_tools_handle_spaces_hidden_files_and_brace_globs() {
    let mut f = Fixture::new();
    std::fs::create_dir(f.root.path().join("src folder")).unwrap();
    std::fs::write(f.root.path().join("src folder/a.ts"), "needle α\n").unwrap();
    std::fs::write(f.root.path().join("src folder/b.tsx"), "needle β\n").unwrap();
    std::fs::write(f.root.path().join("src folder/c.rs"), "needle excluded\n").unwrap();
    std::fs::write(f.root.path().join(".hidden.ts"), "hidden\n").unwrap();
    let found = f.call("glob", json!({"pattern":"*.ts","path":"."}));
    assert!(!found.failed, "{}", found.content);
    assert!(found.content.contains(".hidden.ts"));
    assert!(found.content.contains("a.ts"));
    let found = f.call(
        "grep",
        json!({"pattern":"needle","path":"src folder","include":"*.{ts,tsx}"}),
    );
    assert!(!found.failed, "{}", found.content);
    assert!(found.content.contains("a.ts"));
    assert!(found.content.contains("b.tsx"));
    assert!(!found.content.contains("c.rs"));
    assert!(
        !f.call("grep", json!({"pattern":"not-present","path":"."}))
            .failed
    );
    assert!(
        !f.call("glob", json!({"pattern":"*.absent","path":"."}))
            .failed
    );
    assert!(f.fails("grep", json!({"pattern":"[","path":"."})));
    let listed = f.call("list-directory", json!({"path":"src folder"}));
    assert!(!listed.failed, "{}", listed.content);
    assert!(listed.content.contains("a.ts"));
    assert!(f.fails("list-directory", json!({"path":"absent"})));
    std::fs::create_dir(f.root.path().join("empty")).unwrap();
    assert_eq!(
        f.call("list-directory", json!({"path":"empty"})).content,
        "[]"
    );
}

fn real_image_bytes(format: image::ImageFormat) -> Vec<u8> {
    let source = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
        20,
        10,
        image::Rgb([30, 60, 90]),
    ));
    let mut bytes = std::io::Cursor::new(Vec::new());
    source.write_to(&mut bytes, format).unwrap();
    bytes.into_inner()
}

#[test]
fn all_supported_image_formats_return_previews_and_reject_bad_inputs() {
    let mut f = Fixture::new();
    for (name, format) in [
        ("tiny.png", image::ImageFormat::Png),
        ("tiny.jpg", image::ImageFormat::Jpeg),
        ("tiny.gif", image::ImageFormat::Gif),
        ("tiny.webp", image::ImageFormat::WebP),
    ] {
        let bytes = real_image_bytes(format);
        let path = f.root.path().join(name);
        std::fs::write(&path, &bytes).unwrap();
        let result = f.call("read-file", json!({"path":name}));
        assert!(!result.failed, "{}", result.content);
        assert_eq!(result.data.len(), 1);
        assert_eq!(result.data[0].media_type, "image/jpeg");
        use base64::Engine;
        let preview = base64::engine::general_purpose::STANDARD
            .decode(&result.data[0].data)
            .unwrap();
        assert_eq!(image::load_from_memory(&preview).unwrap().width(), 20);
        assert_eq!(image::load_from_memory(&preview).unwrap().height(), 10);
        assert_eq!(
            std::fs::read(path).unwrap(),
            bytes,
            "original file must remain unchanged"
        );
    }
    for (name, bytes) in [
        ("text.png", b"not an image".as_slice()),
        ("empty.png", b"".as_slice()),
        ("corrupt.png", b"\x89PNG\r\n\x1a\nfixture".as_slice()),
    ] {
        std::fs::write(f.root.path().join(name), bytes).unwrap();
        assert!(f.fails("read-file", json!({"path":name})));
    }
    let file = std::fs::File::create(f.root.path().join("huge.png")).unwrap();
    file.set_len(5 * 1024 * 1024 + 1).unwrap();
    assert!(f.fails("read-file", json!({"path":"huge.png"})));
}

#[test]
fn read_file_detects_image_signatures_and_can_skip_preview_generation() {
    use base64::Engine;
    let mut f = Fixture::new();
    for (format, mime) in [
        (image::ImageFormat::Png, "image/png"),
        (image::ImageFormat::Jpeg, "image/jpeg"),
        (image::ImageFormat::Gif, "image/gif"),
        (image::ImageFormat::WebP, "image/webp"),
    ] {
        let bytes = real_image_bytes(format);
        std::fs::write(f.root.path().join("picture.bin"), &bytes).unwrap();
        let raw = f.call(
            "read-file",
            json!({"path":"picture.bin", "compress":false, "target_bytes":1}),
        );
        assert!(!raw.failed, "{}", raw.content);
        assert_eq!(raw.data.len(), 1);
        assert_eq!(raw.data[0].media_type, mime);
        assert_eq!(
            raw.data[0].data,
            base64::engine::general_purpose::STANDARD.encode(bytes)
        );
    }
    let preview = f.call(
        "read-file",
        json!({"path":"picture.bin", "max_dimension":8}),
    );
    assert!(!preview.failed, "{}", preview.content);
    assert_eq!(preview.data[0].media_type, "image/jpeg");
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(&preview.data[0].data)
        .unwrap();
    assert_eq!(image::load_from_memory(&bytes).unwrap().width(), 8);
}

#[test]
fn read_file_attaches_other_media_unchanged_by_extension() {
    use base64::Engine;
    let mut f = Fixture::new();
    for (name, mime, bytes) in [
        ("sound.MP3", "audio/mpeg", b"ID3\x04\x00\xff".as_slice()),
        ("frame.mp3", "audio/mpeg", b"\xff\xe0"),
        ("sound.wav", "audio/wav", b"RIFF\x04\0\0\0WAVE"),
        ("sound.ogg", "audio/ogg", b"OggS\0"),
        ("sound.flac", "audio/flac", b"fLaC\0"),
        ("sound.m4a", "audio/mp4", b"\0\0\0\x10ftypM4A "),
        ("clip.mp4", "video/mp4", b"\0\0\0\x10ftypisom"),
        ("clip.webm", "video/webm", b"\x1a\x45\xdf\xa3"),
        ("clip.mov", "video/quicktime", b"\0\0\0\x10ftypqt  "),
        ("movie.mov", "video/quicktime", b"\0\0\0\x10moov"),
        ("data.mov", "video/quicktime", b"\0\0\0\x10mdat"),
        ("report.pdf", "application/pdf", b"%PDF-1.7\n"),
    ] {
        std::fs::write(f.root.path().join(name), bytes).unwrap();
        let result = f.call("read-file", json!({"path":name}));
        assert!(!result.failed, "{}", result.content);
        assert_eq!(result.data.len(), 1);
        assert_eq!(result.data[0].media_type, mime);
        assert_eq!(
            result.data[0].data,
            base64::engine::general_purpose::STANDARD.encode(bytes)
        );
    }
}

#[test]
fn read_file_returns_normal_tool_failures_for_bad_media_headers() {
    let mut f = Fixture::new();
    for (name, bytes) in [
        ("short.mp3", b"\xff".as_slice()),
        ("bad.mp3", b"\xff\xdf"),
        ("bad.wav", b"RIFF\0\0\0\0XXXX"),
        ("bad.ogg", b"Ogg"),
        ("bad.flac", b"FLAC"),
        ("bad.m4a", b"ftyp"),
        ("bad.mp4", b"\0\0\0\x10moov"),
        ("bad.mov", b"\0\0\0\x10xxxx"),
        ("bad.webm", b"\x1a\x45\xdf"),
        ("bad.pdf", b"%PDF"),
        ("bad.png", b"not an image"),
    ] {
        std::fs::write(f.root.path().join(name), bytes).unwrap();
        let result = f.call("read-file", json!({"path":name, "compress":false}));
        assert!(result.failed, "{name}");
        assert!(result.data.is_empty());
        assert!(result.content.contains("MIME type"), "{}", result.content);
    }
}

#[test]
fn read_file_accepts_exactly_ten_mib_of_base64() {
    let mut f = Fixture::new();
    let mut bytes = vec![0; 10 * 1024 * 1024 / 4 * 3];
    bytes[..5].copy_from_slice(b"%PDF-");
    std::fs::write(f.root.path().join("exact.pdf"), bytes).unwrap();
    let result = f.call("read-file", json!({"path":"exact.pdf"}));
    assert!(!result.failed, "{}", result.content);
    assert_eq!(result.data[0].data.len(), 10 * 1024 * 1024);
}

#[test]
fn read_file_rejects_raw_media_one_byte_over_base64_budget() {
    let mut f = Fixture::new();
    for (name, compress) in [("clip.mp4", true), ("picture.jpeg", false)] {
        let file = std::fs::File::create(f.root.path().join(name)).unwrap();
        file.set_len(10 * 1024 * 1024 / 4 * 3 + 1).unwrap();
        let result = f.call("read-file", json!({"path":name, "compress":compress}));
        assert!(result.failed);
        assert!(result.data.is_empty());
        assert!(
            result.content.contains("10 MiB Base64"),
            "{}",
            result.content
        );
        assert!(result.content.contains("ffmpeg"));
    }
}

#[test]
fn image_source_above_raw_attachment_budget_is_compressed_before_delivery() {
    use base64::Engine;
    let mut f = Fixture::new();
    let mut state = 0x12345678u32;
    let image = image::RgbImage::from_fn(2100, 1400, |_, _| {
        let mut values = [0; 3];
        for value in &mut values {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            *value = state as u8;
        }
        image::Rgb(values)
    });
    let mut cursor = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(image)
        .write_to(&mut cursor, image::ImageFormat::Png)
        .unwrap();
    let original = cursor.into_inner();
    assert!(original.len() > 10 * 1024 * 1024 / 4 * 3);
    let path = f.root.path().join("large-source.png");
    std::fs::write(&path, &original).unwrap();
    let result = f.call("read-file", json!({"path":"large-source.png"}));
    assert!(!result.failed, "{}", result.content);
    assert_eq!(result.data.len(), 1);
    let preview = base64::engine::general_purpose::STANDARD
        .decode(&result.data[0].data)
        .unwrap();
    assert!(preview.len() <= 300 * 1024);
    let decoded = image::load_from_memory(&preview).unwrap();
    assert!(decoded.width() <= 1280 && decoded.height() <= 1280);
    assert!((decoded.width() as f64 / decoded.height() as f64 - 1.5).abs() < 0.01);
    assert_eq!(std::fs::read(path).unwrap(), original);
}

#[test]
fn standard_guidance_skills_and_actual_resource_schemas_are_available() {
    let mut f = Fixture::new();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../../resources");
    for name in ["margatroid-guide", "project-context"] {
        let content =
            std::fs::read_to_string(root.join("skills/margatroid").join(name).join("SKILL.md"))
                .unwrap();
        assert!(content.starts_with("---\n"));
        assert!(content.contains(&format!("name: {name}\n")));
        assert!(content.contains("description:"));
        assert!(!root.join("tools/margatroid").join(name).exists());
    }
    for alias in [
        "read-file",
        "read-image",
        "edit",
        "write-file",
        "task-read",
        "task-send",
        "task-finish",
    ] {
        f.bundle(alias);
        let id = format!("invalid-{alias}");
        let reply = f.execute(&id, alias, json!({}));
        assert_eq!(f.response(reply).unwrap_err().kind, Kind::InvalidArguments);
        f.removed(&id);
    }
}

#[test]
fn task_control_tools_pass_structured_messages_null_and_shared_cache_cursors() {
    let mut f = Fixture::new();
    f.tool(
        "worker",
        r#"function execute(arguments)
        margatroid.task:return_result(margatroid.context.task_id)
        while true do
            local value = margatroid.task:receive()
            if type(value) == 'table' and value.finish then break end
            if type(value) == 'table' and value.replace then margatroid.task:replace_output(value.value)
            else margatroid.task:append_output(value) end
        end
        margatroid.task:finish(margatroid.task.self)
    end"#,
    );
    let reply = f.execute("worker", "worker", json!({}));
    f.response(reply).unwrap();
    assert!(
        !f.call(
            "task-send",
            json!({"task_id":"worker","value":{"answer":42}})
        )
        .failed
    );
    assert!(
        !f.call("task-send", json!({"task_id":"worker","value":null}))
            .failed
    );
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut received = Vec::new();
    while received.len() < 2 {
        let response = f.call("task-read", json!({"task_id":"worker"}));
        let value: Value = serde_json::from_str(&response.content).unwrap();
        assert!(value.get("completed").is_none());
        received.extend(value["output"].as_array().unwrap().clone());
        assert!(Instant::now() < deadline);
    }
    assert_eq!(received, vec![json!({"answer":42}), Value::Null]);
    let response = f.call("task-read", json!({"task_id":"worker"}));
    assert_eq!(
        serde_json::from_str::<Value>(&response.content).unwrap()["output"],
        json!([])
    );
    f.call(
        "task-send",
        json!({"task_id":"worker","value":{"replace":true,"value":"new screen"}}),
    );
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let result = f.call("task-read", json!({"task_id":"worker"}));
        let result: Value = serde_json::from_str(&result.content).unwrap();
        if result["replaced"] == true {
            assert_eq!(result["output"], json!(["new screen"]));
            break;
        }
        assert!(Instant::now() < deadline);
    }
    assert!(!f.call("task-finish", json!({"task_id":"worker"})).failed);
    f.removed("worker");
    for (index, (alias, arguments)) in [
        ("task-read", json!({"task_id":"worker"})),
        ("task-finish", json!({"task_id":"worker"})),
        ("task-send", json!({"task_id":"worker","value":"late"})),
        ("task-read", json!({"task_id":"unknown"})),
    ]
    .into_iter()
    .enumerate()
    {
        f.bundle(alias);
        let id = format!("missing-{index}");
        let reply = f.execute(&id, alias, arguments);
        let failure = f.response(reply).unwrap_err();
        assert_eq!(failure.kind, tool_core::ToolErrorKind::TaskMissing);
        assert!(failure.is_missing_target());
        assert_eq!(failure.to_string(), "TaskMissing: tool task not found");
        assert!(!failure.message.contains("stack traceback"));
        f.removed(&id);
    }
}

#[test]
fn actual_bash_resource_interacts_through_actual_task_control_tools() {
    let mut f = Fixture::new();
    f.bundle("bash");
    let reply = f.execute("bash-live", "bash", json!({}));
    let reply = f.response(reply).unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&reply.content).unwrap()["task_id"],
        "bash-live"
    );
    assert!(!f.call("task-send",json!({"task_id":"bash-live","value":{"text":"export BUNDLED_TEST=kept; mkdir -p 'folder with spaces'; cd 'folder with spaces'","enter":true}})).failed);
    assert!(!f.call("task-send",json!({"task_id":"bash-live","value":{"text":"printf '\\nRESULT=%s CWD=%s\\n' \"$BUNDLED_TEST\" \"${PWD##*/}\"","enter":true}})).failed);
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut output = String::new();
    while !output.contains("RESULT=kept CWD=folder with spaces") {
        let response = f.call("task-read", json!({"task_id":"bash-live"}));
        let response: Value = serde_json::from_str(&response.content).unwrap();
        if response["replaced"] == true {
            output.clear();
        }
        for value in response["output"].as_array().unwrap() {
            if let Some(text) = value.as_str() {
                output.push_str(text);
            }
        }
        assert!(Instant::now() < deadline, "{output}");
    }
    assert!(!f.call("task-finish", json!({"task_id":"bash-live"})).failed);
    f.removed("bash-live");
}

#[test]
fn real_workspace_write_and_read_only_sandboxes_enforce_file_access() {
    let mut f = Fixture::new();
    std::fs::write(f.root.path().join("original.txt"), "original").unwrap();
    f.wrapper("workspace-write");
    assert!(
        !f.call(
            "write-file",
            json!({"path":"allowed.txt","content":"sandbox write"})
        )
        .failed
    );
    assert_eq!(
        std::fs::read_to_string(f.root.path().join("allowed.txt")).unwrap(),
        "sandbox write"
    );
    assert!(!f.call("read-file", json!({"path":"original.txt"})).failed);
    // workspace-write explicitly permits /tmp, including other tempdir() roots.
    let outside = tempfile::tempdir_in(std::env::current_exe().unwrap().parent().unwrap()).unwrap();
    let outside_file = outside.path().join("outside.txt");
    std::fs::write(&outside_file, "untouched").unwrap();
    assert!(f.fails(
        "write-file",
        json!({"path": outside_file, "content":"forbidden"})
    ));
    assert_eq!(std::fs::read_to_string(&outside_file).unwrap(), "untouched");
    f.wrapper("read-only");
    assert!(!f.call("read-file", json!({"path":"original.txt"})).failed);
    assert!(f.fails(
        "write-file",
        json!({"path":"original.txt","content":"forbidden"})
    ));
    assert_eq!(
        std::fs::read_to_string(f.root.path().join("original.txt")).unwrap(),
        "original"
    );
}

#[test]
fn text_boundaries_and_literal_replacements_preserve_bytes_on_failure() {
    let mut f = Fixture::new();
    std::fs::write(f.root.path().join("crlf.txt"), "first\r\n第二行\r\n").unwrap();
    let result = f.call("read-file", json!({"path":"crlf.txt","offset":2,"limit":1}));
    assert!(!result.failed);
    assert!(!result.content.contains('\r'));
    assert!(result.content.contains("第二行"));
    assert!(f
        .call("read-file", json!({"path":"crlf.txt","offset":99}))
        .content
        .contains("(end of file)"));
    std::fs::write(f.root.path().join("bad.txt"), b"\xff\xfe").unwrap();
    assert!(f.fails("read-file", json!({"path":"bad.txt"})));
    assert!(f.fails(
        "edit",
        json!({"path":"bad.txt","old_string":"a","new_string":"b"})
    ));
    std::fs::write(f.root.path().join("long.txt"), "x".repeat(256 * 1024 + 1)).unwrap();
    assert!(f.fails("read-file", json!({"path":"long.txt"})));
    std::fs::write(f.root.path().join("literal.txt"), "a.b a.b").unwrap();
    assert!(!f.call("edit",json!({"path":"literal.txt","old_string":"a.b","new_string":"%1 literal","replace_all":true})).failed);
    assert_eq!(
        std::fs::read_to_string(f.root.path().join("literal.txt")).unwrap(),
        "%1 literal %1 literal"
    );
    let before = std::fs::read(f.root.path().join("literal.txt")).unwrap();
    f.bundle("edit");
    let reply = f.execute(
        "empty-needle",
        "edit",
        json!({"path":"literal.txt","old_string":"","new_string":"bad"}),
    );
    assert_eq!(f.response(reply).unwrap_err().kind, Kind::InvalidArguments);
    f.removed("empty-needle");
    assert_eq!(
        std::fs::read(f.root.path().join("literal.txt")).unwrap(),
        before
    );
    let large = std::fs::File::create(f.root.path().join("expansion.txt")).unwrap();
    large.set_len(16 * 1024 * 1024).unwrap();
    let result=f.call("edit",json!({"path":"expansion.txt","old_string":"\u{0000}","new_string":"ab","replace_all":true}));
    assert!(result.failed, "{}", result.content);
    assert_eq!(
        std::fs::metadata(f.root.path().join("expansion.txt"))
            .unwrap()
            .len(),
        16 * 1024 * 1024
    );
}

#[test]
fn directory_and_search_boundaries_handle_unusual_names_and_limit_results() {
    let mut f = Fixture::new();
    let unusual = "a 'quote\tand\nnewline.ts";
    std::fs::write(f.root.path().join(unusual), "needle\n").unwrap();
    let list = f.call("list-directory", json!({"path":"."}));
    let entries: Value = serde_json::from_str(&list.content).unwrap();
    assert!(entries
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["name"] == unusual));
    let found = f.call("glob", json!({"pattern":"*.ts"}));
    assert!(!found.failed, "{}", found.content);
    assert!(found.content.contains("newline.ts"));
    assert!(found.content.contains("\\n"));
    std::fs::write(f.root.path().join("many.txt"), "match 中文\n".repeat(251)).unwrap();
    let found = f.call("grep", json!({"pattern":"match","path":"many.txt"}));
    assert!(!found.failed, "{}", found.content);
    assert!(found.content.contains("additional") || found.content.contains("omitted"));
    assert_eq!(
        found
            .content
            .lines()
            .filter(|line| line.contains("many.txt:"))
            .count(),
        250
    );
    std::fs::write(
        f.root.path().join("utf8.txt"),
        format!("needle{}", "中".repeat(1000)),
    )
    .unwrap();
    let found = f.call("grep", json!({"pattern":"needle","path":"utf8.txt"}));
    assert!(!found.failed, "{}", found.content);
    assert!(found.content.contains("truncated"));
    let many = f.root.path().join("many");
    std::fs::create_dir(&many).unwrap();
    for index in 0..101 {
        std::fs::write(many.join(format!("{index:03}.txt")), "value").unwrap();
    }
    let found = f.call("glob", json!({"pattern":"*.txt","path":"many"}));
    assert!(!found.failed, "{}", found.content);
    assert_eq!(
        found
            .content
            .lines()
            .filter(|line| line.ends_with(".txt"))
            .count(),
        100
    );
    assert!(found.content.contains("additional") || found.content.contains("omitted"));
}

#[test]
fn a_real_png_is_prepared_without_depending_on_extension() {
    use base64::Engine;
    let mut f = Fixture::new();
    let bytes = real_image_bytes(image::ImageFormat::Png);
    std::fs::write(f.root.path().join("image.data"), &bytes).unwrap();
    let result = f.call("read-image", json!({"path":"image.data"}));
    assert!(!result.failed, "{}", result.content);
    assert_eq!(result.data[0].media_type, "image/jpeg");
    let preview = base64::engine::general_purpose::STANDARD
        .decode(&result.data[0].data)
        .unwrap();
    assert_eq!(image::load_from_memory(&preview).unwrap().width(), 20);
    assert_eq!(
        std::fs::read(f.root.path().join("image.data")).unwrap(),
        bytes
    );
}

#[test]
fn workspace_sandbox_bash_handles_input_errors_and_tui_updates_then_closes() {
    let mut f = Fixture::new();
    f.wrapper("workspace-write");
    f.bundle("bash");
    let reply = f.execute("sandbox-bash", "bash", json!({}));
    f.response(reply).unwrap();
    assert!(
        !f.call(
            "task-send",
            json!({"task_id":"sandbox-bash","value":{"text":"echo should-not-run","enter":"yes"}})
        )
        .failed
    );
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let response = f.call("task-read", json!({"task_id":"sandbox-bash"}));
        let value: Value = serde_json::from_str(&response.content).unwrap();
        if value["output"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v.get("error").is_some())
        {
            break;
        }
        assert!(Instant::now() < deadline);
    }
    f.call("task-send",json!({"task_id":"sandbox-bash","value":{"text":"printf '\\033[?1049h\\033[2J\\033[HREAL_TUI_SCREEN'; sleep 0.1","enter":true}}));
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let response = f.call("task-read", json!({"task_id":"sandbox-bash"}));
        let value: Value = serde_json::from_str(&response.content).unwrap();
        let screen = value["output"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect::<String>();
        assert!(!screen.contains('\u{1b}'));
        if value["replaced"] == true && screen.contains("REAL_TUI_SCREEN") {
            break;
        }
        assert!(Instant::now() < deadline, "{value}");
    }
    assert!(
        !f.call("task-finish", json!({"task_id":"sandbox-bash"}))
            .failed
    );
    f.removed("sandbox-bash");
}

#[test]
fn one_shot_bash_supports_bash_syntax_stderr_failures_and_does_not_persist_state() {
    let mut f = Fixture::new();
    f.wrapper("workspace-write");
    let result = f.call(
        "bash-exec",
        json!({"cmd":"values=(one two); printf '%s' \"${values[1]}\"; printf 'diagnostic' >&2"}),
    );
    assert!(!result.failed, "{}", result.content);
    assert!(result.content.contains("two"));
    assert!(result.content.contains("[stderr]\ndiagnostic"));
    assert!(result.content.contains("[exit code: 0]"));
    let result = f.call(
        "bash-exec",
        json!({"cmd":"printf 'failed detail' >&2; exit 7"}),
    );
    assert!(result.failed);
    assert!(result.content.contains("failed detail"));
    assert!(result.content.contains("[exit code: 7]"));
    assert!(
        !f.call(
            "bash-exec",
            json!({"cmd":"export ONESHOT_TEST=gone; mkdir -p once; cd once"})
        )
        .failed
    );
    let result = f.call(
        "bash-exec",
        json!({"cmd":"printf 'VALUE=%s DIR=%s' \"${ONESHOT_TEST-unset}\" \"$PWD\""}),
    );
    assert!(result.content.contains("VALUE=unset"));
    assert!(result
        .content
        .contains(&format!("DIR={}", f.root.path().display())));
    let result = f.call("bash-exec", json!({"cmd":"true"}));
    assert!(result.content.contains("command completed with no output"));
    assert!(f.tasks().list().is_empty());
}

#[test]
fn one_shot_graphics_output_is_bounded_without_exceeding_result_encoding_budget() {
    let mut f = Fixture::new();
    let result = f.call("bash-exec", json!({"cmd":"python3 -c \"import sys;sys.stdout.write('\\x1b' * 200000);sys.stderr.write('\\x00' * 200000)\""}));
    assert!(!result.failed);
    assert!(result
        .content
        .contains("[output truncated at the size limit]"));
    assert!(result.content.contains("[exit code: 0]"));
    assert!(result.content.len() < 140000);
}

#[test]
fn explicit_tool_content_is_preserved_and_unexpected_lua_errors_are_brief() {
    let mut f = Fixture::new();
    let text = "TaskMissing: example\nstack traceback:\n\t[C]: in function 'task_read'";
    for (alias, ok) in [("reported-failure", false), ("reported-success", true)] {
        let literal = serde_json::to_string(text).unwrap();
        f.tool(alias, &format!("function execute() margatroid.task:return_result({{ok={ok},content={literal}}}); margatroid.task:finish(margatroid.task.self) end"));
        let reply = f.execute(alias, alias, json!({}));
        let response = f.response(reply).unwrap();
        assert_eq!(response.call_id, format!("call-{alias}"));
        assert_eq!(response.alias, alias);
        assert_eq!(response.failed, !ok);
        assert_eq!(response.content, text);
        f.removed(alias);
    }
    f.tool(
        "lua-error",
        "function execute() error('operator failure') end",
    );
    let reply = f.execute("lua-error", "lua-error", json!({}));
    let failure = f.response(reply).unwrap_err();
    assert_eq!(failure.kind, tool_core::ToolErrorKind::ExecutionFailed);
    assert!(failure.message.contains("operator failure"));
    assert!(!failure.message.contains("stack traceback:"));
    f.removed("lua-error");
}

#[test]
fn bundled_file_tools_execute_without_shell_helpers_or_packaged_binaries() {
    let mut f = Fixture::new();
    for alias in [
        "read-file",
        "write-file",
        "edit",
        "read-image",
        "list-directory",
        "glob",
        "grep",
    ] {
        f.bundle(alias);
        let resource = f.root.path().join("resources").join(alias);
        assert!(
            !resource.join("shell.lua").exists(),
            "{alias} retains a shell helper"
        );
        assert!(
            !resource.join("bin").exists(),
            "{alias} fixture installed a binary"
        );
        // Remove an obsolete installation before invoking the actual bundled script.
        let bin = resource.join("bin");
        std::fs::create_dir(&bin).unwrap();
        std::fs::write(bin.join("obsolete"), "unused").unwrap();
        assert_eq!(bin.parent(), Some(resource.as_path()));
        std::fs::remove_dir_all(&bin).unwrap();
    }
    assert!(
        !f.call(
            "write-file",
            json!({"path":"plain.txt","content":"needle α\n"})
        )
        .failed
    );
    assert!(!f.call("read-file", json!({"path":"plain.txt"})).failed);
    assert!(
        !f.call(
            "edit",
            json!({"path":"plain.txt","old_string":"α","new_string":"β"})
        )
        .failed
    );
    assert!(!f.call("list-directory", json!({"path":"."})).failed);
    assert!(f
        .call("glob", json!({"pattern":"*.txt"}))
        .content
        .contains("plain.txt"));
    assert!(f
        .call("grep", json!({"pattern":"needle β","path":"plain.txt"}))
        .content
        .contains("plain.txt:1:needle β"));
    std::fs::write(
        f.root.path().join("tiny.png"),
        real_image_bytes(image::ImageFormat::Png),
    )
    .unwrap();
    assert_eq!(
        f.call("read-image", json!({"path":"tiny.png"})).data.len(),
        1
    );
}

#[test]
fn bundled_grep_preserves_nested_ignore_negations_binary_lines_unicode_and_include() {
    let mut f = Fixture::new();
    std::fs::create_dir_all(f.root.path().join("nested/deeper")).unwrap();
    std::fs::write(
        f.root.path().join(".ignore"),
        "*.skip\n*.log\n/root-only.txt\n",
    )
    .unwrap();
    std::fs::write(
        f.root.path().join("nested/.ignore"),
        "!keep.log\nprivate.txt\n",
    )
    .unwrap();
    for (path, text) in [
        ("ignored.skip", "needle ignored"),
        ("nested/discard.log", "needle ignored"),
        ("nested/keep.log", "needle 保留"),
        ("nested/private.txt", "needle ignored"),
        ("nested/deeper/keep.log", "needle inherited negation"),
        ("visible.rs", "header\r\nneedle α needle β\r\n尾行\n"),
        ("other.txt", "needle other"),
        ("root-only.txt", "needle root ignored"),
        ("nested/root-only.txt", "needle nested included"),
        (".hidden.txt", "needle hidden"),
    ] {
        std::fs::write(f.root.path().join(path), text).unwrap();
    }
    std::fs::write(f.root.path().join("binary.txt"), b"\0needle binary\n").unwrap();
    std::fs::write(f.root.path().join("nonutf8.txt"), b"needle \xff\n").unwrap();
    let found = f.call("grep", json!({"pattern":"needle","path":"."}));
    assert!(!found.failed, "{}", found.content);
    assert!(
        found.content.contains("nested/keep.log:1:needle 保留"),
        "{}",
        found.content
    );
    assert!(
        found
            .content
            .contains("nested/deeper/keep.log:1:needle inherited negation"),
        "{}",
        found.content
    );
    assert!(
        found.content.contains("visible.rs:2:needle α needle β"),
        "{}",
        found.content
    );
    assert!(
        found.content.contains("nested/root-only.txt:1:"),
        "{}",
        found.content
    );
    assert!(
        !found
            .content
            .lines()
            .any(|line| line.starts_with("root-only.txt:") || line.starts_with("./root-only.txt:")),
        "{}",
        found.content
    );
    assert_eq!(
        found
            .content
            .lines()
            .filter(|line| line.contains("visible.rs:"))
            .count(),
        1
    );
    // rg --json emits matching binary lines; non-UTF-8 previews retain base64 bytes.
    assert!(
        found.content.contains("binary.txt:1:\0needle binary"),
        "{}",
        found.content
    );
    assert!(
        found
            .content
            .contains("nonutf8.txt:1:[base64 bytes: bmVlZGxlIP8K]"),
        "{}",
        found.content
    );
    for excluded in ["ignored.skip", "discard.log", "private.txt", ".hidden.txt"] {
        assert!(
            !found.content.contains(excluded),
            "{excluded}: {}",
            found.content
        );
    }
    let included = f.call(
        "grep",
        json!({"pattern":"(?i)NEEDLE\\s[αβ]","include":"*.{rs,ts}"}),
    );
    assert!(!included.failed, "{}", included.content);
    assert!(
        included.content.contains("visible.rs:2:"),
        "{}",
        included.content
    );
    assert!(!included.content.contains("other.txt"));
    assert!(f.fails("grep", json!({"pattern":"needle","include":"!*.rs"})));
}

#[test]
fn bundled_glob_includes_ignored_files_excludes_vcs_directories_and_sorts_nanoseconds() {
    let mut f = Fixture::new();
    std::fs::create_dir_all(f.root.path().join("nested/.git")).unwrap();
    std::fs::create_dir_all(f.root.path().join("nested/sub")).unwrap();
    std::fs::write(f.root.path().join(".ignore"), "*.txt\n").unwrap();
    for name in [
        "z-new.txt",
        "a-old.txt",
        "nested/.hidden.txt",
        "nested/.git/internal.txt",
    ] {
        std::fs::write(f.root.path().join(name), "file").unwrap();
    }
    // Both mtimes have the same second and differ below floating-point precision.
    let second = std::time::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    for (name, nanos) in [("z-new.txt", 200), ("a-old.txt", 100)] {
        std::fs::File::open(f.root.path().join(name))
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(second + Duration::from_nanos(nanos)))
            .unwrap();
    }
    let found = f.call("glob", json!({"pattern":"*.txt"}));
    assert!(!found.failed, "{}", found.content);
    assert!(
        found.content.contains("nested/.hidden.txt"),
        "{}",
        found.content
    );
    assert!(!found.content.contains("internal.txt"));
    let paths: Vec<_> = found.content.lines().collect();
    let new = paths
        .iter()
        .position(|path| path.ends_with("z-new.txt"))
        .unwrap();
    let old = paths
        .iter()
        .position(|path| path.ends_with("a-old.txt"))
        .unwrap();
    assert!(new < old, "{}", found.content);
    let anchored = f.call("glob", json!({"pattern":"nested/*.txt"}));
    assert!(anchored.content.contains("nested/.hidden.txt"));
    assert!(!anchored.content.contains("z-new.txt"));
    assert!(f.fails("glob", json!({"pattern":"["})));
}

#[test]
fn explicit_file_roots_override_grep_include_and_glob_patterns() {
    let mut f = Fixture::new();
    std::fs::write(f.root.path().join(".ignore"), "note.md\n").unwrap();
    std::fs::write(f.root.path().join("note.md"), "needle explicit\n").unwrap();
    let direct = f.call(
        "grep",
        json!({"pattern":"needle","path":"note.md","include":"*.txt"}),
    );
    assert!(!direct.failed, "{}", direct.content);
    assert!(
        direct.content.contains("note.md:1:needle explicit"),
        "{}",
        direct.content
    );
    let directory = f.call(
        "grep",
        json!({"pattern":"needle","path":".","include":"*.txt"}),
    );
    assert!(!directory.failed, "{}", directory.content);
    assert_eq!(directory.content, "No matches found.");
    let direct = f.call("glob", json!({"pattern":"*.txt","path":"note.md"}));
    assert!(!direct.failed, "{}", direct.content);
    assert!(direct.content.contains("note.md"), "{}", direct.content);
    let directory = f.call("glob", json!({"pattern":"*.txt","path":"."}));
    assert!(!directory.failed, "{}", directory.content);
    assert_eq!(directory.content, "No files found.");
}

#[test]
fn bundled_search_host_failures_keep_tracebacks_in_storage_and_brief_call_errors() {
    for (alias, arguments) in [
        ("grep", json!({"pattern":"[","path":"."})),
        (
            "grep",
            json!({"pattern":"needle","path":"missing-search-root"}),
        ),
        ("glob", json!({"pattern":"[","path":"."})),
    ] {
        let mut f = Fixture::new();
        f.bundle(alias);
        let reply = f.execute("search-failure", alias, arguments);
        let error = f.response(reply).unwrap_err();
        f.removed("search-failure");
        assert!(!error.message.contains("stack traceback"), "{error}");
        assert!(!error.message.contains("main.lua:"), "{error}");
        assert!(!error.message.contains("[string"), "{error}");
        let storage = f
            .app
            .world()
            .get_component::<storage_core::AgentStorage>(f.agent)
            .unwrap();
        let logs = storage_core::read_agent_logs(storage, None, 100).unwrap();
        assert_eq!(logs.len(), 1, "{logs:?}");
        let record = &logs[0].record;
        assert_eq!(record.source, storage_core::AgentLogSource::Tool);
        assert_eq!(record.stage, "execute");
        assert!(record.origin.as_deref().unwrap().ends_with("main.lua"));
        assert!(
            record
                .raw_error
                .as_deref()
                .unwrap()
                .contains("stack traceback:"),
            "{record:?}"
        );
        assert!(
            record
                .traceback
                .as_deref()
                .unwrap()
                .contains("stack traceback:"),
            "{record:?}"
        );
        let context = record.context_json.as_ref().unwrap();
        assert_eq!(context["task_id"], "search-failure");
        assert_eq!(context["call_id"], "call-search-failure");
        assert_eq!(context["alias"], alias);
    }
}

fn test_agent_context() -> agent_core::AgentUpdateContext {
    agent_core::AgentUpdateContext::new(|_, _, _| Vec::new(), |_, _| {})
}

fn test_probe<T>() -> std::sync::Arc<dyn Fn(T) + Send + Sync> {
    std::sync::Arc::new(|_| {})
}

#[test]
fn task_list_resource_lists_only_returned_tasks_without_consuming_output() {
    let mut f = Fixture::new();
    f.tool("background", "function configure() return {timeout_ms=0} end function execute() margatroid.task:return_result('ready'); margatroid.task:receive() end");
    f.tool("pending", "function configure() return {timeout_ms=0} end function execute() margatroid.task:receive() end");
    let started = f.execute("returned-service", "background", json!({}));
    assert!(!f.response(started).unwrap().failed);
    let mut pending = f.execute("pending-service", "pending", json!({}));
    let tasks = f.tasks();
    let service = tasks.get("returned-service").unwrap();
    service.replace(json!("retained screen")).unwrap();
    service.set_error(ToolError::new(Kind::ExecutionFailed, "service diagnostic"));

    let foreign_tasks = ToolTasks::new();
    let (reply, _receiver) = oneshot::channel();
    let (foreign, _input) = tool_core::ToolTaskHandle::new(
        &ToolExecutionLimits::default(),
        "foreign-call".into(),
        "foreign-tool".into(),
        reply,
        foreign_tasks.update_context(),
        None,
        test_support::finish(),
    )
    .unwrap();
    foreign_tasks
        .register("foreign-service".into(), foreign.clone())
        .unwrap();
    foreign
        .return_result(Ok(ToolExecuteResponse {
            call_id: "foreign-call".into(),
            alias: "foreign-tool".into(),
            content: "ready".into(),
            data: vec![],
            failed: false,
        }))
        .unwrap();
    let foreign_agent = f.app.world_mut().spawn();
    f.app
        .world_mut()
        .insert_component(foreign_agent, foreign_tasks.clone());

    let response = f.call("task-list", json!({}));
    assert!(!response.failed, "{}", response.content);
    let listed: Value = serde_json::from_str(&response.content).unwrap();
    let entries = listed["tasks"]
        .as_array()
        .expect("task-list must preserve array identity");
    assert_eq!(
        entries.len(),
        1,
        "pending, foreign and the listing invocation must be absent"
    );
    assert_eq!(entries[0]["task_id"], "returned-service");
    assert_eq!(entries[0]["tool_name"], "background");
    assert_eq!(entries[0]["has_unread_output"], true);
    assert_eq!(entries[0]["error"]["message"], "service diagnostic");
    assert_eq!(
        entries[0].as_object().unwrap().len(),
        4,
        "listing must not include cached output or invocation parameters"
    );
    assert!(
        pending.try_recv().is_err(),
        "listing cannot return a pending call"
    );
    let output = tasks.read("returned-service").unwrap();
    assert!(
        output.replaced,
        "listing cannot consume the replacement marker"
    );
    assert_eq!(output.output, vec![json!("retained screen")]);

    let response = f.call("task-list", json!({}));
    let listed: Value = serde_json::from_str(&response.content).unwrap();
    assert_eq!(listed["tasks"][0]["has_unread_output"], false);
    assert_eq!(listed["tasks"][0]["error"]["message"], "service diagnostic");
    assert!(tasks.read("returned-service").unwrap().output.is_empty());

    tasks.cancel("returned-service").unwrap();
    tasks.cancel("pending-service").unwrap();
    f.removed("returned-service");
    f.removed("pending-service");
    let response = f.call("task-list", json!({}));
    let listed: Value = serde_json::from_str(&response.content).unwrap();
    assert_eq!(listed, json!({"tasks":[]}));
    assert!(foreign_tasks.get("foreign-service").is_ok());
    assert!(foreign_tasks.complete_cleanup("foreign-service", &foreign, None));
}
