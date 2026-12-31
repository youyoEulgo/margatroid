# ui_plugin

`ui_plugin` 通过 Axum 提供工作台静态资源。编译插件前，在 [ui/margatroid](../../../ui/margatroid/) 执行 `bun install --frozen-lockfile && bun run build`。`rust-embed` 在 release 构建时将 `dist/` 嵌入主程序。

## 接入静态页面

应用完成 `AxumPlugin` 装配后，在首次 tick 前调用 `UiPlugin::new().install(&mut app)`。插件将页面 Router 合并到 HTTP 服务。服务装配顺序见 [axum_plugin 接入示例](../axum_plugin/README.md)。

自行管理原生 Axum Router 时，调用 `merge` 合并页面路由：

```rust
use axum::Router;
use ui_plugin::UiPlugin;

fn main() {
    let router: Router = Router::new().merge(UiPlugin::router());
    let _application_routes = router;
}
```

## 路由

`GET /` 返回 `index.html`，其余静态请求按 URL 路径查找资源。`/ws` 由 [DTO 插件](../dto/README.md) 注册。

[路由与 MIME 映射](src/lib.rs) · [设计](DESIGN.md)
