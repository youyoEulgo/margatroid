# 构建 Windows 安装包

如果你只想安装或更新 Margatroid，请看[安装指南](../../doc/zh-CN/install.md)。

在 Windows x64 上准备好[源码构建工具](../../doc/zh-CN/install.md#从源码安装)。在 Git 仓库根目录运行：

```powershell
bun packaging/windows/build.ts
```

脚本只生成 Windows 开发快照：`target/dist/Margatroid-nightly-windows-x64-setup.exe` 和对应的 `.sha256` 校验文件。它不会创建版本标签或发布到 GitHub。

打包时，`wxc-exec.exe --probe` 检查的是构建机而非用户电脑。若构建机不支持 ProcessContainer，记录警告并继续打包，仍须通过 MXC 可执行文件、许可文件的 SHA-256 校验。源码安装 `install.cmd` 依然要求 `base-container`。打包成功不代表沙箱验证通过；发布前在支持的 Windows 上按 [MXC 验证步骤](../../crates/margatroid/wrapper_resource/README.md#windows-沙箱验证) 测试。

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
