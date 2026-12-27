# Windows 桌面端

桌面端用 Tauri 和 WebView2 打开 Margatroid 工作台。它和浏览器连接的是同一个服务，工作区和对话也保存在服务端。

## 打开和退出

使用安装包时，从开始菜单打开 **Margatroid**。从源码安装时，运行 `~\.margatroid\bin\margatroid-desktop.exe`。两种安装方式的默认数据目录不同，详见[安装指南](../../doc/install.md)。

点击窗口的关闭按钮会把工作台收起到系统托盘，正在运行的任务会继续。左键点击托盘图标可以恢复窗口，右键选择 **退出 Margatroid** 才会退出桌面端。再次启动程序也会恢复已有窗口，不会打开第二个实例。

## 选择项目目录

右键点击托盘图标，选择 **新建本地工作区**。选好文件夹后，确认对话框里的目录和服务地址。工作区默认以文件夹命名。

托盘里的目录选择器始终使用本机服务。如果你在工作台中连接了远程服务，请点击 **Workspaces** 旁的 **+**，填写远程电脑上的目录。

## 桌面端如何连接服务？

桌面端按照 `config.toml` 中的 `server.bind` 连接本机，默认地址为 `127.0.0.1:3939`。

- 已有 Margatroid 服务监听这个端口时，桌面端直接连接。退出桌面端不会停止这个服务。
- 端口空闲时，桌面端启动配套服务，退出时通知它关闭。如果端口设为 `0`，服务会向系统申请空闲端口。
- 如果端口被其他程序占用，桌面端会报错。可以[更换端口](../../doc/03-server.md#2-换一个端口)后再启动。

如果打开后看到了另一套工作区，请检查是否有其他 Margatroid 服务在使用同一端口。桌面端验证连接协议，不核对对方的数据目录。

## 开发

桌面端有独立的 Cargo 工作区。只运行服务端时，不需要编译 Tauri。首次开发可按[源码安装指南](../../doc/install.md#windows-x64)构建工作台和服务端。

从仓库根目录运行桌面端测试：

```powershell
cargo build --locked --release -p margatroid
$env:MARGATROID_TEST_RUNNER = (Resolve-Path target/release/margatroid.exe).Path
cargo test --locked --manifest-path apps/desktop/Cargo.toml -- --include-ignored
```

[构建 Windows 安装包](../../packaging/windows/README.md)
