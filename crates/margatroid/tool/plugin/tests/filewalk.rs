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
    let lua = walker_lua(&root);
    for (name, ignore) in [("grep", true), ("glob", false)] {
        load_walker(&lua, name);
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

fn walker_lua(root: &std::path::Path) -> Lua {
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
    data::install(&lua, &callbacks, root.to_owned()).unwrap();
    Margatroid::enable(&object, callbacks).unwrap();
    // Keep global excludes deterministic, independent of the developer's Git config.
    lua.load("env = {}; os.getenv = function(key) return env[key] end")
        .exec()
        .unwrap();
    lua
}

fn load_walker(lua: &Lua, name: &str) {
    let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../../resources/tools/margatroid")
        .join(name)
        .join("dev/filewalk.lua");
    let helper: mlua::Table = lua.load(fs::read(file).unwrap()).eval().unwrap();
    lua.globals().set("helper", helper).unwrap();
}

#[cfg(windows)]
#[tokio::test]
async fn windows_global_git_ignore_uses_profile_unless_overridden() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let profile = root.join("用户 profile");
    let home = root.join("home");
    let project = root.join("project");
    fs::create_dir_all(project.join(".git")).unwrap();
    fs::create_dir_all(profile.join(".config/git")).unwrap();
    fs::create_dir_all(home.join(".config/git")).unwrap();
    fs::write(profile.join(".config/git/ignore"), "profile.txt\n").unwrap();
    fs::write(home.join(".config/git/ignore"), "home.txt\n").unwrap();
    fs::write(profile.join("global"), "[core]\nexcludesFile = ~/custom\n").unwrap();
    fs::write(home.join("custom"), "explicit.txt\n").unwrap();
    for name in ["profile.txt", "home.txt", "explicit.txt"] {
        fs::write(project.join(name), "fixture").unwrap();
    }
    let lua = walker_lua(&project);
    load_walker(&lua, "grep");
    lua.globals()
        .set("profile", profile.to_str().unwrap())
        .unwrap();
    lua.globals().set("home", home.to_str().unwrap()).unwrap();
    lua.load(
        r#"
        local function check(missing)
            local seen = {}
            helper.walk('.', {ignore=true}, function(_, path) seen[path] = true end)
            for _, key in ipairs({'home', 'profile', 'explicit'}) do
                assert((not seen['./' .. key .. '.txt']) == (key == missing), key)
            end
        end
        env.USERPROFILE = profile
        check('profile')
        env.HOME = ''
        check('profile')
        env.HOME = home
        check('home')
        env.XDG_CONFIG_HOME = profile .. '/.config'
        check('profile')
        env.GIT_CONFIG_GLOBAL = profile .. '/global'
        check('explicit')
    "#,
    )
    .exec_async()
    .await
    .unwrap();
}
