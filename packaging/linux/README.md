# Linux x86_64 桌面 Nightly

这是本机试用的 `tar.zst` 解压包，不是 AppImage。它依赖宿主机的 glibc、GTK 3、WebKitGTK 4.1 和 AppIndicator，不保证在旧发行版上运行。单实例控制使用会话 D-Bus，文件选择器使用 XDG Desktop Portal。

## 构建和检查

在仓库根目录运行。需要 Rust、Bun、Git、pkg-config、GTK 和 WebKitGTK 开发文件、GNU tar、zstd 和 curl。脚本默认从 `~/.margatroid/bin/landstrip` 复制本机可信的 Landstrip 0.22.5，也可以用 `LANDSTRIP_BIN` 指定路径。此包仅用于本机测试，对外分发前还需核对第三方许可和来源。

```bash
packaging/linux/build.sh
packaging/linux/smoke.sh
```

产物和 SHA-256 校验文件位于 `target/dist/`。测试在临时路径解压，使用独立的数据目录和系统分配的端口，检查服务启动、工作台 HTTP 响应和退出，不会打开桌面窗口。

## 试用

在空目录中解压，保留目录结构及两个程序的文件名：

```bash
tar --zstd -xf Margatroid-nightly-linux-x64.tar.zst
./Margatroid/Margatroid
```

- 启动器 `Margatroid` 与 `bin/margatroid-server` 以解压目录为资源根目录。数据默认放在 `$XDG_DATA_HOME/margatroid`，未设置或为相对路径时使用 `~/.local/share/margatroid`。可用绝对路径 `MARGATROID_HOME` 和 `MARGATROID_DATA` 分别覆盖。
- 源码安装仍默认使用 `~/.margatroid`。默认端口 `3939` 上已有服务时，桌面端会复用它。要隔离试用，可在新数据目录的 `config.toml` 中设置 `[server]` 下的 `bind = "127.0.0.1:0"`，再启动桌面端。
- 关闭窗口会隐藏到托盘。不支持托盘的桌面环境可以再次运行启动器恢复窗口，或运行 `./Margatroid/Margatroid --quit` 退出。退出后可替换整个解压目录，用户数据单独保留。

### Wayland 输入法

如果在 Niri 下使用 Fcitx5 时，候选框没有主题或出现在窗口左上角，完全退出后试用 GTK 的原生 Wayland 输入模块：

```bash
GTK_IM_MODULE=wayland ./Margatroid/Margatroid
```

仅在这个模式下，Linux 桌面端会为文本框补报光标的窗口坐标，包含内嵌 Driver 的偏移。需要桌面环境支持 `text-input-v3`，无需修改全局输入法设置。

## 全包含安装包

DEB、RPM 和 Arch 包都将 Desktop、Server、Landstrip 和资源安装到 `/opt/margatroid/`。只用服务时执行 `/usr/bin/margatroid`，它直接启动 `/opt/margatroid/bin/margatroid-server`，不需要安装源码版。`~/.local/share/margatroid` 只用作用户数据目录。桌面端优先复用已监听的服务，否则托管包内 Server。

### Arch Linux

需要 `base-devel` 和 `desktop-file-utils`。在仓库根目录以普通用户运行 `bun ci/main.ts arch`（自动准备 Landstrip），或用本机依赖运行 `packaging/linux/arch/build.sh`。已有当前 Linux 解压包时可加 `--repack`，跳过重新编译。`0.nightly-1` 仅是 pacman 的本地包版本字段，不是项目发行号。

先从托盘退出之前的桌面端，不必停止单独启动的 Server。在 `target/dist` 下运行：

```bash
sha256sum -c margatroid-nightly-0.nightly-1-x86_64.pkg.tar.zst.sha256
sudo pacman -U ./margatroid-nightly-0.nightly-1-x86_64.pkg.tar.zst
```

安装后在 DMS 启动器搜索 `Margatroid`，或运行 `margatroid-desktop`。Niri 下的启动脚本会为未设置输入模块或使用 Fcitx 的 Wayland 会话选择 GTK Wayland 输入模块。可执行文件和资源位于 `/opt/margatroid`；菜单入口 `Margatroid.desktop`、图标名和 Wayland app_id 的大小写保持一致。安装版与解压版共享单实例标识和数据目录。卸载用 `sudo pacman -R margatroid-nightly`，不会删除个人数据。
