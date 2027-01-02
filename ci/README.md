# 桌面 Nightly CI

在 Git 仓库根目录运行。需要 Git、稳定版 Rust、Bun、curl 和 tar。脚本使用工作区当前内容，允许未提交修改，但只收集 Git 跟踪的资源。先检查工具，再构建本机平台：

```sh
bun ci/main.ts doctor
bun ci/main.ts all
```

`all` 在本地只构建当前平台，不启动虚拟机。也可用 `exe`、`deb`、`rpm`、`arch` 或 `dmg` 指定本机支持的格式。生成的安装包及同名 `.sha256` 在 `target/dist/`。检查命令退出状态，不要把上轮留下的包当作本次成功的结果。默认运行桌面端测试（含托管服务集成测试），不是全仓回归。不会安装到宿主系统、推送、创建标签或发布 Release。

- **Windows x64**：需要 MSVC、Windows SDK 和 WebView2。[Windows 脚本](../packaging/windows/README.md) 负责 NSIS、MXC 校验和隔离安装、升级、卸载测试。打包机的 MXC 运行能力仅作诊断。MXC 文件或许可摘要不匹配、WebView2 检查失败仍会中止任务。请在支持 MXC 的 Windows 上另验沙箱。
- **Linux x64**：需要 GTK 3、WebKitGTK 4.1 开发文件、AppIndicator、pkg-config、binutils、zstd、bsdtar 和 desktop-file-utils。先测试解压包，再使用 nFPM 生成 DEB/RPM，逐个解包、检查可执行权限、资源和桌面入口。以构建机的二进制为准推导最低 glibc，建议在 Ubuntu 24.04 构建，不要用 Arch 编译的包推断其他发行版的兼容性。可在 Docker 环境运行 `bash ci/linux-install.sh` 检查已有包的安装、动态链接和卸载。Arch 主机上的 `all` 还会调用 `makepkg` 构建全包含 `.pkg.tar.zst`；仅构建 Arch 时使用 `bun ci/main.ts arch`（普通用户，需 base-devel）。三种包均内置 Server 和 Landstrip。
- **macOS 原生 arm64 或 x64**：需要 Xcode Command Line Tools 和系统打包工具。用 `bun ci/main.ts dmg` 构建本机架构。脚本组装 `.app`、做 ad-hoc 签名、生成 DMG，校验并只读挂载，复制到临时目录，卸载镜像后检查签名、启动服务、请求 WebUI 并验证退出。使用临时 HOME 和随机端口。不是 Developer ID 签名或 Apple 公证，不保证下载后的 Gatekeeper 验收。

首次 Unix 构建从上游获取固定版本的 Landstrip，Linux 另取 nFPM，按 SHA-256 校验并缓存压缩包到 `target/ci-cache/`。没有本机 `~/.margatroid` 也可运行。

## 在 Mac 上手动验收

1. `bun ci/main.ts doctor`，然后 `bun ci/main.ts dmg`。确认输出 `Verified`。
2. 用 Finder 打开 `target/dist/Margatroid-nightly-macos-<架构>.dmg`，将 Margatroid 拖到 Applications，弹出镜像，再从 Applications 启动。若已有同名程序，先确认是否替换。
3. 检查窗口、菜单栏、Driver UI、中文输入、目录选择器、创建工作区和工具调用。确认退出后重启可恢复。本机打包版数据默认在 `~/Library/Application Support/Margatroid`；若 3939 已有独立服务，可能复用其数据。另行测试独立服务复用及退出不关闭外部服务。

## GitHub

工作流合入默认分支后，打开 Actions → Desktop Nightly → Run workflow，选分支和 `target`。唯一触发事件是 `workflow_dispatch`；GitHub 也允许有权限的人通过 CLI/API 手动调度同一事件。没有 push、PR、标签或定时触发。`all` 在远端并行运行 Windows、Linux、macOS；单个平台失败不会取消其他平台。DEB/RPM 在 Ubuntu 24.04 编译，Arch 在独立 Arch 容器内编译。分别在 Ubuntu 24.04、Fedora 43 和 Arch 容器内验证安装、动态链接和卸载。构建任务只有仓库读取权限，安装包和摘要在 Actions Artifacts 保留 14 天。

**发布 Nightly**：在默认分支选择 `all`。所有平台通过后，独立的发布任务会校验五个安装包，生成 `SHA256SUMS`，更新 `nightly` 标签和同名预发布。若分支已有新提交，旧构建不会发布。其他分支或单平台只生成 Artifacts。[编号发行](../packaging/RELEASING.md) 不走此流程。
