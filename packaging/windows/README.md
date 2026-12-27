# 构建 Windows 安装包

如果你只想安装或更新 Margatroid，请看[安装指南](../../doc/install.md)。

在 Windows x64 上准备好[源码构建工具](../../doc/install.md#从源码安装)，确认系统能运行 [MXC](../../crates/margatroid/wrapper_resource/README.md#windows-沙箱验证)。在 Git 仓库根目录运行：

```powershell
bun packaging/windows/build.ts
```

构建完成后，`target/dist/` 中会有安装程序 `Margatroid-<版本>-windows-x64-setup.exe` 和对应的 `.sha256` 校验文件。版本号取自 [桌面端 Cargo.toml](../../apps/desktop/Cargo.toml)。

## 构建选项

- `--skip-build`：直接打包已有的 release 程序和前端页面。只有在确认它们与当前源码一致时才使用。
- `--mxc-archive <文件>`：指定本地的 `mxc-sdk-1.3.0.tgz`。默认优先复用已安装且校验通过的 MXC，找不到匹配版本时再下载。

首次构建会下载 [NSIS 3.13](https://github.com/tauri-apps/binary-releases/releases/tag/nsis-3.13) 并校验 SHA-256，无需全局安装 NSIS。打包脚本只收集 Git 跟踪的资源文件，但读取的是工作目录中的内容。发布前请检查 `git status`，避免把本地改动打进安装包。

## 验证安装和卸载

已有最新构建产物时，运行：

```powershell
$env:MARGATROID_PACKAGE_TEST = '1'
try {
    bun packaging/windows/build.ts --skip-build
} finally {
    Remove-Item Env:MARGATROID_PACKAGE_TEST
}
```

脚本先在临时目录安装测试版，启动服务并请求工作台，再覆盖安装、卸载，检查工作区和用户添加的文件是否保留。测试通过后才生成正式安装包。

测试版不申请管理员权限，也不写系统注册表或快捷方式。发布前还需在干净的 Windows 环境中验证提权安装、开始菜单、桌面快捷方式和系统卸载入口，并检查第三方许可和代码签名。
