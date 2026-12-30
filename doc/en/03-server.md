# Chapter 3: Server Configuration and Access Control

[简体中文](../03-server.md)

If you only use Margatroid on this computer, the defaults are fine. To change the port or open your computer's workbench from your phone, follow the examples below.

## 1. Find the configuration file

If you used the Windows installer, enter `%APPDATA%\Margatroid` in the File Explorer address bar, press Enter, and open `config.toml` in a text editor.

For installations from source, the default file is `~/.margatroid/config.toml`. If you changed the data directory, look for `data directory` in the startup log and open `config.toml` in that directory.

After the first startup, the file contains this section:

```toml
[server]
bind = "127.0.0.1:3939"
```

`bind` sets the address and port Margatroid listens on. `127.0.0.1` refers to the local computer, and `3939` is the port number.

`allow` specifies which source IP addresses can connect to the server. The default, `"localhost"`, allows local loopback connections.

## 2. Change the port

To change the port from `3939` to `4949`, for example, edit the `[server]` section as follows:

```toml
[server]
bind = "127.0.0.1:4949"
```

Save the file and restart the server:

- If the desktop app started the server, right-click Margatroid in the system tray, choose **退出 Margatroid** (Quit Margatroid), then reopen the app. Closing the window alone won't restart the server.
- If you started the server in a terminal, press `Ctrl+C`, wait for it to exit, then run the same startup command again.

Open [http://127.0.0.1:4949](http://127.0.0.1:4949) in your browser. You should see **Connected** in the upper left and your existing workspaces on the left.

![Connected in the upper left of the workbench and project listed on the left](../images/03/connected.png)

Click the settings button in the upper right and open **Connection**. The workbench fills in **WebSocket endpoint** based on the browser address. The screenshot shows the new port, `4949`, here too.

**WebSocket endpoint**: The address the browser uses to maintain a two-way connection with Margatroid. Here it's `ws://127.0.0.1:4949/ws`.

![The computer's connection address is ws://127.0.0.1:4949/ws](../images/03/connection.png)

## 3. Open your computer's workbench from your phone

Connect your phone and computer to the same trusted local network. Devices allowed to connect can view model settings, control Agents, and call tools. This example allows only the computer itself and one phone.

First, note these two IPv4 addresses:

| Device | Where to look | Example |
| --- | --- | --- |
| Computer running Margatroid | System network settings → connection details for the current network | `192.168.1.10` |
| Phone | Wi-Fi settings → details for the connected network | `192.168.1.23` |

On the computer, change the `[server]` section of `config.toml` as shown below. Replace `192.168.1.23` with your phone's actual IP address.

```toml
[server]
bind = "0.0.0.0:4949"
allow = ["127.0.0.1", "192.168.1.23"]
```

`0.0.0.0` makes the server listen on all IPv4 network interfaces on the computer. In `allow`, `127.0.0.1` is for the computer itself and the second address is for the phone.

Save and restart the server as in section 2. Keep using `http://127.0.0.1:4949` on the computer. In your phone's browser, enter **the computer's local network address** and port, for example:

**http://192.168.1.10:4949**

Tap the sidebar button in the upper left. Once you see the `project` and `assistant` you created on the computer, select the assistant to continue chatting.

<img src="../images/03/sidebar.png" width="390" alt="project and assistant in the phone's sidebar">

## 4. Troubleshoot your phone connection

**The browser reports a connection timeout**: Check the computer's current local IP address and port. In the computer's firewall settings, allow this phone to access the corresponding TCP port. If you're using guest Wi-Fi, check the router's device isolation settings.

**The page opens but workspaces keep failing to load**: Open **Settings → Connection**. Check that the host and port match the browser's address bar and that the endpoint ends in `/ws`. After making changes, tap **Connect**.

<img src="../images/03/mobile-settings.png" width="362" alt="The phone's connection address is ws://192.168.1.10:4949/ws">

The page and workspace data load separately. The server checks the phone's source IP when establishing the WebSocket connection. Your router may assign the phone a new IP when it reconnects to Wi-Fi. Update `allow` with the new address, save, and restart the server.

To return to local-only access, restore the `[server]` section from section 2 and restart the server.

---

[Previous: Get to Know Margatroid](02-overview.md) · [Contents](../README.md) · [Next: Manage Workspaces and Agents](04-workspace.md)
