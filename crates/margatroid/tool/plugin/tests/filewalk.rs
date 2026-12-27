use lua_runtime_core::host::{data, HostDefinition, HostKind, Margatroid};
use mlua::Lua;
use std::fs;

#[tokio::test]
async fn bundled_walkers_respect_nested_ignores_and_portable_paths() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    fs::create_dir(root.join(".git")).unwrap();
    fs::create_dir_all(root.join("子 目录/sub")).unwrap();
    fs::write(root.join(".gitignore"), "子 目录/sub/ignored.txt\n").unwrap();
    for name in ["ignored.txt", "visible.txt"] {
        fs::write(root.join("子 目录/sub").join(name), "needle").unwrap();
    }
    let lua = Lua::new();
    let object = Margatroid::install(
        &lua,
        HostDefinition {
            kind: HostKind::Tool,
            context: serde_json::json!({"project_root":root}),
        },
    )
    .unwrap();
    let callbacks = lua.create_table().unwrap();
    data::install(&lua, &callbacks, root).unwrap();
    Margatroid::enable(&object, callbacks).unwrap();
    for (name, ignore) in [("grep", true), ("glob", false)] {
        let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../../resources/tools/margatroid")
            .join(name)
            .join("dev/filewalk.lua");
        let helper: mlua::Table = lua.load(fs::read(file).unwrap()).eval().unwrap();
        lua.globals().set("helper", helper).unwrap();
        lua.globals().set("ignore", ignore).unwrap();
        lua.load(
            r#"
            local seen = {}
            local dir = '子 目录' .. package.config:sub(1,1) .. 'sub'
            helper.walk(dir, {ignore=ignore}, function(info, path)
                assert(margatroid.files:read(info.path) == 'needle')
                seen[path] = true
            end)
            assert(seen['子 目录/sub/visible.txt'])
            assert(not seen['子 目录/sub/ignored.txt'] == ignore)
        "#,
        )
        .exec_async()
        .await
        .unwrap();
    }
}
