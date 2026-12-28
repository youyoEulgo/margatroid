# Connect to the correct server

Identify the serving machine, intended clients and any proxy. Use known values first. For a port change, preserve bind IP and allow rules. For remote access, confirm the trusted clients and a local recovery path before expanding access. Admitted clients can read model configuration and operate Agents.

## Make the smallest change

Use the startup log's `data directory` to find `config.toml`; default `~/.margatroid` for source installs or `%APPDATA%\Margatroid` for packaged Windows, overridden by absolute `MARGATROID_DATA`. Request only the redacted `[server]` section. Preserve unrelated settings. Confirm authorization for edits and the interruption before restarting.

Local default:

```toml
[server]
bind = "127.0.0.1:3939"
allow = "localhost"
```

Example for a trusted LAN: server `192.168.1.10`, phone `192.168.1.23`. Substitute actual addresses.

```toml
[server]
bind = "0.0.0.0:4949"
allow = ["127.0.0.1", "192.168.1.23"]
```

`bind` selects local interfaces. `0.0.0.0` listens on all IPv4 interfaces; `[::1]:3939` selects IPv6 loopback. Port `0` asks the OS for a port. `allow` checks the TCP peer for `/ws` and workspace files. Use an array for specific IPs or CIDRs, including loopback explicitly. The default is loopback. Scalar `"all"` and `"0.0.0.0"` admit every source. Array entries `/0`, `0.0.0.0` and `::` cause configuration errors.

## Verify in order

1. Stop with Ctrl+C, wait for process exit, launch using the original environment and command (typically `~/.margatroid/bin/margatroid`). Check the actual listening port.
2. Open `http://127.0.0.1:4949` locally and `http://192.168.1.10:4949` on the phone. Confirm **Connected** and the workspace list on each.
3. Timeout: check IP, port, firewall scope, Wi-Fi isolation and routing. Page loads but Offline: check **Connection settings → Connection**; use `ws://host:port/ws` or `wss://host:port/ws` for HTTPS.
4. HTTP 403: compare the peer IP with `allow`. For browser requests with Origin, match scheme, hostname and effective port to the public endpoint and Host. A proxy becomes the TCP peer; enforce client access there and forward Host and the WebSocket upgrade.
