# Install Margatroid

[简体中文](zh-CN/install.md)

## Windows installer

If you already have `Margatroid-<version>-windows-x64-setup.exe`, run the installer and choose an installation directory. Once installation finishes, open **Margatroid** from the Start menu. The desktop app starts the local server and opens the workbench.

The installer is for Windows x64 and requires the [Microsoft Edge WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/). Before using the built-in sandbox, review the [Windows sandbox requirements](../crates/margatroid/wrapper_resource/README.md#windows-沙箱验证).

Don't have the installer? Follow the instructions below to install from source.

## Linux packages

The DEB, RPM, and Arch `.pkg.tar.zst` packages all include the desktop app, server, tools, resources, and Landstrip. After installation, start the desktop app from the applications menu or run `margatroid-desktop`. To run just the server, use `/usr/bin/margatroid`, which directly executes `/opt/margatroid/bin/margatroid-server`. The desktop app can reuse a running server. If it needs to start one, it uses the bundled server rather than searching PATH.

## Install from source

First install [Git](https://git-scm.com/downloads), [Rust](https://rustup.rs/), and [Bun](https://bun.sh/), then download the source in a terminal:

```sh
git clone https://github.com/youyoEulgo/margatroid.git
cd margatroid
```

### Windows x64

Use the MSVC Rust toolchain. When installing Visual Studio Build Tools, select **Desktop development with C++** and make sure the Windows SDK is included.

To use the desktop app, run these commands in PowerShell:

```powershell
.\install.cmd --desktop
& "$env:USERPROFILE\.margatroid\bin\margatroid-desktop.exe"
```

If you only want to use Margatroid in a browser, run these two commands instead:

```powershell
.\install.cmd
& "$env:USERPROFILE\.margatroid\bin\margatroid.exe"
```

### Linux and macOS

Using Bash 3 or later, run the following from the repository root:

```bash
./install.sh
~/.margatroid/bin/margatroid
```

By default, the script installs only to `~/.margatroid/` and leaves PATH unchanged. To run the source build by name, add this line to your shell configuration:

```bash
export PATH="${MARGATROID_HOME:-$HOME/.margatroid}/bin:$PATH"
```

Use `type -a margatroid` to check which command takes precedence. The installer doesn't automatically remove or update an older `~/.local/bin/margatroid`. If you also have a system package installed, use absolute paths to choose which version to run.

## Open the workbench

If you're using a browser, keep the server terminal open and visit the address printed after `Webui`. The default is [http://127.0.0.1:3939](http://127.0.0.1:3939). The desktop app opens the workbench directly.

When you see **Connected** in the upper left, you're connected to the server. Next, [add a model and start a conversation](01-first-assistant.md#4-add-a-model).

## Update Margatroid

**Windows installer**: Quit Margatroid from the system tray, then run the new installer and keep the original installation directory. The upgrade replaces built-in resources with matching names but doesn't delete workspaces or model settings.

**Installation from source**: Pull the latest code, rerun the installation script from the repository root, and restart the server. By default, the script updates the program and both assistant pages while preserving your changes to resources with matching names. To also update the built-in tools, assistants, and sandbox settings, use the appropriate command:

- Windows desktop app: `.\install.cmd --desktop --update-resources`
- Windows server: `.\install.cmd --update-resources`
- Linux and macOS: `./install.sh --update-resources`

**`--update-resources` overwrites local changes to resources with matching names.** For other options, see `.\install.cmd --help` or `./install.sh --help`.

## Where are settings and conversations stored?

On first startup, Margatroid creates `config.toml`, `models.toml`, and `workspaces/` in the data directory. They store server settings, model settings, and each workspace's assistant data, respectively. Your project files stay in their original directories.

| Installation method | Default data directory | Default resource directory |
| --- | --- | --- |
| Windows installer | `%APPDATA%\Margatroid` | The directory you chose during installation |
| Linux package | `$XDG_DATA_HOME/margatroid` (defaults to `~/.local/share/margatroid`) | `/opt/margatroid` |
| From source | `~/.margatroid` | `~/.margatroid` |

To customize the paths, set `MARGATROID_DATA` to the data directory and `MARGATROID_HOME` to the resource directory before startup. Both must be absolute paths. For installations from source, if you set only `MARGATROID_HOME`, Margatroid also writes data to that directory.

Packaged installations don't automatically migrate data from a source build. If you run both servers at once, use separate data directories and different [listening ports](03-server.md#2-change-the-port).
