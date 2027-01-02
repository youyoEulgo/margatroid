use mlua::{Lua, LuaSerdeExt, Table, Value};
use serde_json::Value as Json;

fn fixture() -> (Lua, Table) {
    let lua = Lua::new();
    lua.globals()
        .set(
            "encode",
            lua.create_function(|lua, value: Value| {
                let value: Json = lua.from_value(value)?;
                Ok(value.to_string())
            })
            .unwrap(),
        )
        .unwrap();
    lua.globals()
        .set(
            "decode",
            lua.create_function(|lua, text: String| {
                let value: Json = serde_json::from_str(&text).map_err(mlua::Error::external)?;
                lua.to_value(&value)
            })
            .unwrap(),
        )
        .unwrap();
    lua.load(r#"
        writes=0; closed={}; fail_save=false
        margatroid={data={null=decode('null')},config={},files={},task={}}
        function margatroid.data:encode(format,value) assert(format=='json');return encode(value) end
        function margatroid.data:decode(format,value) assert(format=='json');return decode(value) end
        function margatroid.files:read(path) assert(path==ctx.resource_dir..ctx.platform.separator..'input.schema.json');return '{"type":"object"}' end
        config_json='{"initialization":{"custom":[]}}'
        function margatroid:current_agent() return self end
        function margatroid:run(command) return command() end
        margatroid.execution={config={}}
        function margatroid.execution.config:get(...) return function() return margatroid.config:get() end end
        function margatroid.config:get() return decode(config_json) end
        function margatroid.execution.config:set(path,value)
            return function() return margatroid.config:set(path,value) end
        end
        function margatroid.config:set(path,value)
            assert(path=='initialization.custom')
            if fail_save then error('save failed',0) end
            writes=writes+1; config_json=encode({initialization={custom=value}});return true
        end
        function margatroid.task:finish(target)
            assert(target.agent=='/agent' and target.task_id=='old')
            closed[#closed+1]=target.task_id
        end
        ctx={agent_info={address='/agent'},task_address='/agent',alias='mcp_register',task_id='new',resource_dir='/resource',platform={family='unix',separator='/'}}
        old_args={server={transport='stdio',command='old-command'},alias_prefix='old_'}
        new_args={server={transport='stdio',command='new-command'},alias_prefix='new_'}
    "#).exec().unwrap();
    let source = include_str!("../../../resources/tools/margatroid/mcp-register/dev/main.lua");
    let prefix = source
        .split("local function register_server(")
        .next()
        .unwrap();
    let methods: Table = lua.load(format!("{prefix}\nreturn {{prepare=prepare_registration,persist=persist_registration,replay=make_replay,locate=locate_replay}}" )).eval().unwrap();
    lua.globals().set("methods", methods.clone()).unwrap();
    (lua, methods)
}

#[test]
fn update_replaces_only_exact_original_entry_and_keeps_plain_registration_entry() {
    let (lua, _) = fixture();
    lua.load(r#"
        local old=methods.replay('mcp_register',old_args)
        local other={tool='skill_register',arguments='{"path":"keep"}'}
        config_json=encode({initialization={custom={other,old,other}}})
        binding={kind='mcp_update',agent='/agent',task_id='old',register_alias='mcp_register',replay=old}
        local state={};methods.prepare(new_args,ctx,state,binding)
        assert(#closed==1 and writes==0)
        methods.persist(state.replay,state.replacing)
        local custom=decode(config_json).initialization.custom
        assert(#custom==3 and encode(custom[1])==encode(other) and encode(custom[3])==encode(other))
        local call=custom[2]
        assert(call.tool=='mcp_register' and type(call.arguments)=='string')
        local args=decode(call.arguments)
        assert(args.server.command=='new-command' and args.alias_prefix=='new_')
        assert(not call.arguments:find('task_id',1,true))
    "#).exec().unwrap();
}

#[test]
fn missing_ambiguous_or_wrong_agent_update_never_closes_old_task() {
    for mode in ["missing", "duplicate", "wrong-agent"] {
        let (lua, _) = fixture();
        lua.globals().set("mode", mode).unwrap();
        lua.load(r#"
            local old=methods.replay('mcp_register',old_args)
            binding={kind='mcp_update',agent='/agent',task_id='old',register_alias='mcp_register',replay=old}
            if mode=='duplicate' then config_json=encode({initialization={custom={old,old}}}) end
            if mode=='wrong-agent' then binding.agent='/other' end
            local ok=pcall(methods.prepare,new_args,ctx,{},binding)
            assert(not ok and #closed==0 and writes==0)
        "#).exec().unwrap();
    }
}

#[test]
fn save_failure_preserves_old_configuration_and_next_update_can_locate_it() {
    let (lua, _) = fixture();
    lua.load(r#"
        local old=methods.replay('mcp_register',old_args)
        config_json=encode({initialization={custom={old}}});local before=config_json
        binding={kind='mcp_update',agent='/agent',task_id='old',register_alias='mcp_register',replay=old}
        local state={};methods.prepare(new_args,ctx,state,binding)
        fail_save=true
        local saved,err=pcall(methods.persist,state.replay,state.replacing)
        assert(not saved and err=='save failed')
        assert(config_json==before and writes==0)
        local binding={kind='mcp_update',replay=state.replay,previous_replay=state.replacing.replay}
        assert(methods.locate(decode(config_json).initialization.custom,binding)==1)
    "#).exec().unwrap();
}

#[test]
fn discovered_tools_and_updater_use_the_explicit_resource_script() {
    check_resource_paths("unix", "/", "/resource", "/resource/bin/mcp-client");
    check_resource_paths(
        "windows",
        r"\",
        r"\\?\C:\中文 目录\资源",
        r"\\?\C:\中文 目录\资源\bin\mcp-client.exe",
    );
}

fn check_resource_paths(family: &str, separator: &str, root: &str, client: &str) {
    let (lua, _) = fixture();
    let source = include_str!("../../../resources/tools/margatroid/mcp-register/dev/main.lua");
    let prefix = source.split("\nfunction execute(").next().unwrap();
    let ctx: Table = lua.globals().get("ctx").unwrap();
    let platform: Table = ctx.get("platform").unwrap();
    platform.set("family", family).unwrap();
    platform.set("separator", separator).unwrap();
    ctx.set("resource_dir", root).unwrap();
    lua.globals().set("expected_client", client).unwrap();
    let register: mlua::Function = lua
        .load(format!("{prefix}\nreturn register_server"))
        .eval()
        .unwrap();
    lua.globals()
        .set("register_server_for_test", register)
        .unwrap();
    lua.load(r#"
        margatroid.process={};margatroid.tools={}
        local process={}
        function margatroid.process:start(path,args)
            assert(path==expected_client)
            return process
        end
        function process:write(frame) assert(decode(frame).operation=='register') end
        function process:read()
            return {data=encode({id='new',result={tools={{name='remote.tool',description='remote description',inputSchema={type='object'}}}}})..'\n',eof=false}
        end
        local step=0
        function margatroid:wait_any(operations)
            step=step+1
            if step==1 then operations.write();return 'write' end
            if step==2 then return 'stdout',operations.stdout() end
            error('test registration completed')
        end
        local registered
        function margatroid.tools:register(request)
            registered=request.tools
            assert(#registered==2)
            for _,tool in ipairs(registered) do
                assert(tool.script_path==ctx.resource_dir..ctx.platform.separator..'main.lua')
                assert(type(tool.description)=='string' and type(tool.input_schema)=='table')
                assert(tool.description_path==nil and tool.schema_path==nil)
                assert(tool.lifetime.agent=='/agent' and tool.lifetime.task_id=='new')
            end
            assert(registered[1].alias=='new_remote_tool')
            assert(registered[1].description=='remote description')
            assert(registered[1].binding.kind=='mcp_tool')
            assert(registered[2].alias=='new_update' and registered[2].binding.kind=='mcp_update')
        end
        local returned
        function margatroid.task:return_result(value) returned=decode(value) end
        local state={pending={}}
        methods.prepare(new_args,ctx,state,binding)
        local ok,err=pcall(register_server_for_test,new_args,ctx,state)
        assert(not ok and tostring(err):find('test registration completed',1,true))
        assert(registered and returned.task_id=='new' and writes==1)
    "#).exec().unwrap();
}

#[test]
fn first_registration_deduplicates_replay_and_only_remote_calls_have_short_deadline() {
    let (lua, _) = fixture();
    lua.load(
        r#"
        assert(configure({},binding).timeout_ms==0)
        local replay=methods.replay('mcp_register',old_args)
        methods.persist(replay,nil);assert(writes==1)
        methods.persist(replay,nil);assert(writes==1)
        local saved=decode(config_json).initialization.custom[1]
        saved.arguments=' {"server":{"transport":"stdio","command":"old-command"},"alias_prefix":"old_"}'
        config_json=encode({initialization={custom={saved}}})
        local restarted={}
        methods.prepare(decode(saved.arguments),ctx,restarted)
        methods.persist(restarted.replay,nil);assert(writes==1)
        assert(methods.locate(decode(config_json).initialization.custom,restarted)==1)
        binding={kind='mcp_tool'};assert(configure({},binding).timeout_ms==30000)
        binding={kind='mcp_update'};assert(configure({},binding).timeout_ms==0)
    "#,
    )
    .exec()
    .unwrap();
}

#[test]
fn builtin_replay_does_not_save_and_explicit_update_targets_only_builtin() {
    let (lua, _) = fixture();
    lua.load(r#"
        ctx.call_id='initialize-builtin-1'
        old_args.alias_prefix=nil
        local state={}
        methods.prepare(old_args,ctx,state)
        assert(state.builtin)
        methods.persist(state.replay,nil,state.builtin)
        assert(writes==0)
        local other={tool='agent_introduce',arguments='{}'}
        config_json=encode({initialization={builtin={methods.replay('mcp_register',old_args),other},custom={other}}})
        function margatroid.config:set(path,value)
            assert(path=='initialization.builtin' and #value==2)
            assert(decode(value[1].arguments).server.command=='new-command')
            assert(encode(value[2])==encode(other))
            writes=writes+1
        end
        ctx.call_id='ordinary-call'
        local update={}
        methods.prepare(new_args,ctx,update,{kind='mcp_update',agent='/agent',task_id='old',
            register_alias='mcp_register',replay=state.replay,builtin=state.builtin})
        methods.persist(update.replay,update.replacing,update.builtin)
        assert(writes==1 and #closed==1)
    "#).exec().unwrap();
}
