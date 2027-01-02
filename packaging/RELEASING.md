# 发布约定

目前只提供 **Nightly** 开发快照。日常提交运行测试即可，有值得试用的改动时再手动打包。Nightly 可以只构建一个平台，不创建数字版本标签，不占用下一个版本号。分享快照时注明对应的 Git 提交和平台。

Cargo 和 Tauri 使用 `0.0.0-nightly` 作为内部占位值，Windows 安装器的数字字段使用 `0.0.0.0`。这些值不随构建递增。单平台打包脚本不能发布编号版本。

## 手动构建 Nightly

本地运行 `bun ci/main.ts doctor` 和 `bun ci/main.ts all`。GitHub Actions 的 **Desktop Nightly** 只接受手动调度，不响应 push、PR 或标签。本地构建不发布。手动调度默认分支的 `all` 时，全平台通过后自动发布滚动的 `nightly` 预发布，使用[固定说明](../ci/nightly.md)，不生成更新摘要。各平台准备步骤及验证范围见 [桌面 CI](../ci/README.md)。

## 什么时候可以发编号版本？

包括 Beta 和 RC 在内，所有带版本号的发布都需要满足以下条件：

1. 从同一份干净的 Git 提交构建 Windows、macOS 和 Linux 的发行包。
2. 在各平台验证安装、启动、工作区和工具调用。已有旧版本时，还要验证升级和用户数据保留。
3. 准备每个发行包的 SHA-256 校验文件和一份共同的发布说明，写明平台、架构、已知限制和升级注意事项。
4. 三个平台都通过后，再创建版本标签，并在同一个 Release 中发布全部文件。若缺少任何平台，继续使用 Nightly。

## 每次对外分发前（含公开 Nightly 和公开 CI 产物）

- 核对[许可材料](../licenses/README.md)和[插画说明](../licenses/ARTWORK.md)，发行页明确标注角色图标为 youyoEulgo 绘制的《东方 Project》非官方二创，原作 ZUN / 上海アリス幻樂団。官方指引对流通渠道有限制，不能将署名等同于 GitHub 软件分发授权。未确认适用范围时，请先取得许可或换成有明确分发权的素材（包括 favicon）。
- 检查依赖和 SDK 变更，核对许可证、版权信息、再分发条件及必要源码，尤其是静态链接的第三方组件。安装包应保留完整的 `licenses/` 目录；Linux 和 macOS 在包内直接提供 Landstrip 源码，无需用户另找下载地址。
- 构建后可执行 `bun packaging/licenses.ts --verify <资源根目录>`，例如 macOS 的 `Margatroid.app/Contents/Resources`。此检查不授予任何分发权。
