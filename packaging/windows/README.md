# 构建 Windows 安装包

如果你只想安装或更新 Margatroid，请看[安装指南](../../doc/zh-CN/install.md)。

在 Windows x64 上准备好[源码构建工具](../../doc/zh-CN/install.md#从源码安装)。在 Git 仓库根目录运行：

```powershell
bun packaging/windows/build.ts
```

脚本只生成 Windows 开发快照：`target/dist/Margatroid-nightly-windows-x64-setup.exe` 和对应的 `.sha256` 校验文件。它不会创建版本标签或发布到 GitHub。

打包时，`wxc-exec.exe --probe` 检查的是构建机而非用户电脑。若构建机不支持 ProcessContainer，记录警告并继续打包，仍须通过 MXC 可执行文件、许可文件的 SHA-256 校验。源码安装 `install.cmd` 依然要求 `base-container`。打包成功不代表沙箱验证通过；发布前在支持的 Windows 上按 [MXC 验证步骤](#windows-沙箱验证) 测试。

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

## Windows 沙箱验证

Windows x64 测试基线为 [Microsoft MXC 1.3.0](https://github.com/microsoft/mxc/releases/tag/v1.3.0)。使用[官方 SDK 包](https://registry.npmjs.org/@microsoft/mxc-sdk/-/mxc-sdk-1.3.0.tgz)时，核对归档 SHA-256 `870330d01db201fc87e3c131e40854238ad06eff2e39e7c0a5c4bba63ebc9402`，入口为 `package/bin/x64/wxc-exec.exe`，SHA-256 `99d697f3a29b16432ed6e53b339302acb554cf7750526a9815416e4311bc1bb5`。随附 `package/LICENSE.md` 保留 Microsoft 的 MIT 声明。发布时核对上游第三方组件声明和[必要诊断数据说明](https://github.com/microsoft/mxc/blob/v1.3.0/docs/telemetry.md)。

1. 在交互式 Windows 终端运行 `wxc-exec.exe --probe`，检查 `tier` 为 `base-container`，并核对目标系统的实际能力。SSH 非交互会话与桌面可能产生不同的 DLL 初始化结果。
2. 设置 `$env:MXC_EXE` 为待测程序的绝对路径，在项目根目录运行 `cargo test --locked -p margatroid --test bundled_drivers windows_mxc_wrapper_shell_smoke -- --ignored --nocapture`。该用例复制单个 CLI 到私有测试目录，验证 CMD、JSONL、PowerShell 嵌套 CMD 和实际读写边界。普通构建不依赖该二进制。
   测试对两种 Wrapper 分别报告工作目录外测试文件的存在性、内容读取，以及工作目录内读写和嵌套 CMD 的结果。`outside metadata hidden: FAIL` 表示能判断测试文件存在；`outside read denied: PASS` 表示未读到其内容。两项独立判定，任何一项不符合预期都使专项测试失败。
3. 在隔离应用目录的 `bin` 下放置已验证的 `wxc-exec.exe`，与两个 Wrapper 的 `main.cmd`、`policy.windows.json` 成套更新。用真实助手验证 `read_only`、`workspace_write`，再测试 `pwsh_exec`、`pwsh`、取消与进程清理。确认失败时保留隔离选择。

两种策略均指定 `processcontainer`，禁止主机回环和入站访问。`read_only` 关闭出站，`workspace_write` 允许出站且只给当前工作目录写入权限。只读路径列出 Worker、应用的 `bin` 和 `tools`、系统解释器以及常见开发工具位置。额外安装目录需要单独核对。工具版本查询成功只证明可启动，实际构建还需要工作目录内的缓存和相应工具链。MXC 的超时设为 0，任务超时和清理由宿主负责。
