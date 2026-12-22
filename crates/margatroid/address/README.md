# address

`address` 把对外地址转换为 ECS 实体或资源文件路径。开发者在接收用户输入、查找运行节点、导入文件资源和列举资源时使用这个 crate。

## 两种地址

| 对象 | 示例 | Rust 类型 |
| --- | --- | --- |
| 运行节点 | `/demo`、`/demo/assistant` | `Address` |
| 文件资源 | `tool:margatroid/task-list:dev` | `ParsedAddress` |

`Address` 是挂载到实体上的组件。`ParsedAddress` 保存资源的类型、作用域、名称和标签。两类地址分别进入实体查找和文件解析流程。

## 查找实体

只检查路径时，`Address::validate` 返回原字符串切片，不占用地址。要绑定实体，调用 `WorldAddressExt::register_address`，把返回的组件挂到注册时指定的实体：

```rust
use address::{Address, WorldAddressExt};
use core_plugin::World;

fn main() -> Result<(), address::AddressError> {
    let mut world = World::new();
    let entity = world.spawn();
    let path = Address::validate("/demo/assistant")?;
    let index = world.address_index();
    let address = world.register_address(entity, path)?;
    assert_eq!(index.resolve(path)?, entity);
    assert!(world.insert_component(address.entity(), address));

    assert!(world.address_exists("/demo/assistant")?);
    assert_eq!(world.entity_by_address("/demo/assistant")?, entity);
    assert!(world.despawn(entity));
    assert!(!world.address_exists(path)?);
    Ok(())
}
```

每个 World 首次注册或获取索引时安装一个私有 `AddressRegistry`。注册要求实体存活，成功后立即占用路径和完整的 `Entity`（含代际），即使尚未挂载也能查到。任一方重复注册都返回 `DuplicateAddress`，原绑定不变。路径非法返回 `InvalidNodePath`，实体已失效或查询未命中返回 `EntityMissing`。没有注册表时按空表查询，`address_exists` 对合法但未注册的路径返回 `false`。

`Address` 没有公开构造函数，也不能克隆。注册后放弃挂载时，丢弃组件即可回滚。销毁实体会丢弃已挂载的组件；`remove_component` 则移交所有权，取出的组件直到被丢弃才释放绑定。改名需要先释放旧绑定。

`address_index` 返回同一索引的 `Arc<AddressIndex>`，可传给其他线程调用 `resolve`。查询只反映当时的注册关系，不保证组件已挂载或实体仍然存活。后续操作应在原 World 使用完整的 `Entity`，不要只用槽位编号。

## 解析文件资源

`ParsedAddress::parse` 解析完整的 `type:scope/name:tag`。`resolve_file` 接收对应类型的根目录和资源地址，返回规范化后的入口文件路径。

| 类型 | `ResourceRoots` 下的目录 | 入口文件 |
| --- | --- | --- |
| `driver` | `agent-drivers` | `main.lua` |
| `tool` | `tools` | `main.lua` |
| `prompt` | `prompts` | `prompt.toml` |
| `message` | `messages` | `message.toml`（表达式直接寻址，不参与当前网络资源枚举） |
| `sandbox` | `sandboxes` | `main.sh` |

例如，工具地址 `tool:margatroid/task-list:dev` 对应工具根目录下的 `margatroid/task-list/dev/main.lua`。文件解析逐层检查真实路径与资源根的包含关系。

`query_resources` 接收 `ResourceRoots` 和 `ResourceQuery`，完成一次资源枚举。筛选项为类型、作用域和名称，结果包含全部匹配标签，并按地址各段排序。每条 `ResourceFile` 包含资源地址、入口路径及可选的工具脚本路径。异步调用方通过 blocking worker 执行这类文件系统操作。

## 接口与示例

- [公开导出与World扩展](src/lib.rs)
- [节点地址组件](src/components.rs)
- [资源地址、根目录和查询类型](src/types.rs)
- [文件解析与枚举](src/handler.rs)
- [节点注册与查找](tests/entities.rs)、[地址校验](tests/parsing.rs)、[文件解析示例](tests/files.rs)、[资源查询示例](tests/resources.rs)
- [实现设计](DESIGN.md)
