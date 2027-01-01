use crate::layout::Layout;
use serde_json::{json, Value};
use std::{
    fs,
    io::{self, BufRead, BufReader},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream},
    path::Path,
    process::{Child, Command, Stdio},
    sync::{mpsc, Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
use tungstenite::{Message, WebSocket};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

fn endpoint(root: &Path) -> Result<SocketAddr> {
    let config = match fs::read_to_string(root.join("config.toml")) {
        Ok(config) => config,
        #[cfg(not(feature = "warudoo"))]
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Ok((Ipv4Addr::LOCALHOST, 3939).into())
        }
        Err(e) => return Err(e.into()),
    };
    let doc = config
        .parse::<toml::Table>()
        .map_err(|_| "Invalid config.toml")?;
    let mut addr: SocketAddr = doc
        .get("server")
        .and_then(|v| v.get("bind"))
        .and_then(|v| v.as_str())
        .ok_or("Missing server.bind in config.toml")?
        .parse()?;
    // Validate the raw bind before normalizing wildcard addresses for production.
    if cfg!(feature = "warudoo") && addr != SocketAddr::from((Ipv4Addr::LOCALHOST, 0)) {
        return Err("Warudoo requires server.bind = '127.0.0.1:0'".into());
    }
    if addr.ip().is_unspecified() {
        addr.set_ip(if addr.is_ipv4() {
            IpAddr::V4(Ipv4Addr::LOCALHOST)
        } else {
            IpAddr::V6(Ipv6Addr::LOCALHOST)
        });
    }
    if !addr.ip().is_loopback() {
        return Err("Desktop requires server.bind to include localhost".into());
    }
    Ok(addr)
}

fn request(ws: &mut WebSocket<TcpStream>, kind: &str, body: Value) -> Result<Value> {
    let id = format!("desktop-{kind}");
    ws.send(Message::Text(
        json!({"type":kind,"id":id,"message":body})
            .to_string()
            .into(),
    ))?;
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if let Message::Text(text) = ws.read()? {
            let reply: Value = serde_json::from_str(&text)?;
            if reply["id"] != id {
                continue;
            }
            if reply["success"] != true {
                return Err(reply["error"]["message"]
                    .as_str()
                    .unwrap_or("Request rejected")
                    .to_owned()
                    .into());
            }
            if reply["type"] != format!("{kind}.result") {
                return Err("Unexpected server response".into());
            }
            return Ok(reply);
        }
    }
    Err("Timed out waiting for Margatroid".into())
}

fn register(addr: SocketAddr, stream: TcpStream) -> Result<WebSocket<TcpStream>> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    let (mut ws, _) = tungstenite::client(format!("ws://{addr}/ws"), stream)?;
    let reply = request(
        &mut ws,
        "connection.register",
        json!({"client_type":"webui"}),
    )?;
    if reply["client"]["client_type"] != "webui" {
        return Err("Not a Margatroid server".into());
    }
    Ok(ws)
}

fn connect(addr: SocketAddr) -> io::Result<TcpStream> {
    // Windows can take just over two seconds to report a refused loopback port.
    TcpStream::connect_timeout(&addr, Duration::from_secs(5))
}

pub fn create_workspace(addr: SocketAddr, folder: &Path) -> Result<()> {
    let name = folder
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or("Choose a named directory")?;
    let mut ws = register(addr, connect(addr)?)?;
    request(
        &mut ws,
        "workspace.create",
        json!({"address":format!("/{name}"),"alias":name,
        "project_root":folder.to_str().ok_or("Invalid directory path")?}),
    )?;
    let _ = ws.close(None);
    Ok(())
}

#[derive(Clone, Default)]
pub struct RecentLog(Arc<Mutex<std::collections::VecDeque<String>>>);

impl RecentLog {
    fn push(&self, line: &str) {
        let mut entries = self.0.lock().unwrap();
        if entries.len() == 12 {
            entries.pop_front();
        }
        entries.push_back(line.chars().filter(|c| !c.is_control()).take(250).collect());
    }

    pub fn text(&self) -> String {
        let entries = self.0.lock().unwrap();
        if entries.is_empty() {
            return "暂无服务日志。".into();
        }
        entries.iter().cloned().collect::<Vec<_>>().join("\n")
    }
}

pub fn online(addr: SocketAddr) -> bool {
    connect(addr)
        .ok()
        .and_then(|stream| register(addr, stream).ok())
        .is_some_and(|mut ws| {
            let _ = ws.close(None);
            true
        })
}

pub struct Server {
    pub logs: RecentLog,
    pub addr: SocketAddr,
    child: Option<Child>,
}

impl Server {
    pub fn owned(&self) -> bool {
        self.child.is_some()
    }

    pub fn start(
        roots: &Layout,
        executable: &Path,
        #[cfg(feature = "warudoo")] socket: std::ffi::OsString,
    ) -> Result<Self> {
        let config = roots.data.join("config.toml");
        let addr = endpoint(&roots.data).map_err(|e| {
            format!(
                "无法读取服务地址，请检查 {} 中的 [server] bind。\n{e}",
                config.display()
            )
        })?;
        #[cfg(not(feature = "warudoo"))]
        if addr.port() != 0 {
            match connect(addr) {
                Ok(stream) => {
                    let mut ws =
                        register(addr, stream).map_err(|e| format!("端口 {addr} 已被占用，未能连接 Margatroid。请关闭占用程序，或修改 {} 中的 bind。\n{e}",config.display()))?;
                    let _ = ws.close(None);
                    return Ok(Self {
                        addr,
                        child: None,
                        logs: RecentLog::default(),
                    });
                }
                Err(e) if e.kind() == io::ErrorKind::ConnectionRefused => (),
                Err(e) => return Err(e.into()),
            }
        }
        let mut command = Command::new(executable);
        #[cfg(feature = "warudoo")]
        command.env(crate::warudoo::SOCKET, socket);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000); // CREATE_NO_WINDOW
        }
        let mut child = command
            .arg("--desktop-parent")
            .env("MARGATROID_HOME", &roots.resources)
            .env("MARGATROID_DATA", &roots.data)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .env("NO_COLOR", "1")
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| {
                format!(
                    "无法启动 {}。请检查服务端是否已安装。\n{e}",
                    executable.display()
                )
            })?;
        let output = child.stdout.take().unwrap();
        let diagnostics = child.stderr.take().unwrap();
        let mut server = Self {
            addr,
            child: Some(child),
            logs: RecentLog::default(),
        };
        let log = server.logs.clone();
        let (done, drained) = mpsc::channel();
        thread::Builder::new()
            .name("daemon-diagnostics".into())
            .spawn(move || {
                for line in BufReader::new(diagnostics)
                    .lines()
                    .map_while(std::result::Result::ok)
                {
                    log.push(&line);
                }
                let _ = done.send(());
            })?;
        let (tx, rx) = mpsc::sync_channel(1);
        // Keep draining stdout after readiness; the server can log throughout its lifetime.
        thread::Builder::new()
            .name("daemon-output".into())
            .spawn(move || {
                for line in BufReader::new(output)
                    .lines()
                    .map_while(std::result::Result::ok)
                {
                    if let Some(ready) = line.strip_prefix("MARGATROID_READY ") {
                        let _ = tx.try_send(ready.to_owned());
                    }
                }
            })?;
        let ready: SocketAddr = wait_ready(rx)
            .map_err(|error| {
                let reason = match error {
                    mpsc::RecvTimeoutError::Timeout => "等待本地服务启动超时（30 秒）",
                    mpsc::RecvTimeoutError::Disconnected => "本地服务在启动时退出",
                };
                let _ = drained.recv_timeout(Duration::from_millis(200));
                format!(
                    "{reason}。\n配置文件：{}\n\n{}",
                    config.display(),
                    server.logs.text()
                )
            })?
            .parse()?;
        if ready.ip() != addr.ip() || (addr.port() != 0 && addr.port() != ready.port()) {
            return Err("Unexpected server address".into());
        }
        // A debugger may pause immediately after READY. Do not block the Tauri
        // event loop on a synchronous WebSocket round trip in that case.
        #[cfg(not(feature = "warudoo"))]
        {
            let mut ws = register(ready, connect(ready)?)?;
            let _ = ws.close(None);
        }
        #[cfg(feature = "warudoo")]
        if ready.port() == 0 {
            return Err("Expected an assigned Warudoo server port".into());
        }
        server.addr = ready;
        Ok(server)
    }
}

fn wait_ready(rx: mpsc::Receiver<String>) -> std::result::Result<String, mpsc::RecvTimeoutError> {
    #[cfg(not(feature = "warudoo"))]
    return rx.recv_timeout(Duration::from_secs(30));

    // Tauri cannot process the queued exit event until setup returns. Unwind
    // setup on Stop so Server::drop closes the private pipe even before READY.
    #[cfg(feature = "warudoo")]
    {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let result = rx.recv_timeout(Duration::from_millis(50));
            if crate::warudoo::stopping() {
                return Err(mpsc::RecvTimeoutError::Disconnected);
            }
            if !matches!(result, Err(mpsc::RecvTimeoutError::Timeout)) || Instant::now() >= deadline
            {
                return result;
            }
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            // Only our private pipe requests shutdown. Never signal a reused server.
            drop(child.stdin.take());
            let deadline = Instant::now() + Duration::from_secs(15);
            while matches!(child.try_wait(), Ok(None)) && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(50));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(not(feature = "warudoo"))]
    use std::{env, net::TcpListener, path::PathBuf};

    fn configure(root: &Path, bind: &str) {
        fs::write(
            root.join("config.toml"),
            format!("[server]\nbind='{bind}'\n"),
        )
        .unwrap();
    }

    #[test]
    fn diagnostics_are_bounded() {
        let log = RecentLog::default();
        for n in 0..15 {
            log.push(&format!("{n}:{}", "中".repeat(300)));
        }
        let text = log.text();
        assert_eq!(text.lines().count(), 12);
        assert!(text.starts_with("3:"));
        assert!(text.lines().all(|line| line.chars().count() == 250));
    }

    #[cfg(feature = "warudoo")]
    #[test]
    fn requires_prepared_ephemeral_loopback_bind() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        assert!(endpoint(root).is_err());
        for bind in [
            "0.0.0.0:0",
            "[::1]:0",
            "127.0.0.1:3939",
            "127.0.0.2:0",
            "bad",
        ] {
            configure(root, bind);
            assert!(endpoint(root).is_err(), "{bind}");
        }
        configure(root, "127.0.0.1:0");
        assert_eq!(endpoint(root).unwrap().to_string(), "127.0.0.1:0");
    }

    #[cfg(not(feature = "warudoo"))]
    #[test]
    fn addresses_are_local_and_preserve_the_configured_port() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        assert_eq!(endpoint(root).unwrap().to_string(), "127.0.0.1:3939");
        configure(root, "0.0.0.0:4188");
        assert_eq!(endpoint(root).unwrap().to_string(), "127.0.0.1:4188");
        configure(root, "[::]:4190");
        assert_eq!(endpoint(root).unwrap().to_string(), "[::1]:4190");
        for bad in ["192.0.2.1:4040", "bad"] {
            configure(root, bad);
            assert!(endpoint(root).is_err());
        }
    }

    #[cfg(not(feature = "warudoo"))]
    #[test]
    fn reject_an_unrelated_listener_instead_of_starting_a_second_server() {
        let temp = tempfile::tempdir().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        configure(temp.path(), &listener.local_addr().unwrap().to_string());
        let peer = thread::spawn(move || drop(listener.accept().unwrap()));
        let err = Server::start(
            &Layout {
                resources: temp.path().into(),
                data: temp.path().into(),
            },
            Path::new("missing"),
        )
        .err()
        .unwrap();
        assert!(err.to_string().contains("已被占用"));
        peer.join().unwrap();
    }

    #[cfg(not(feature = "warudoo"))]
    #[test]
    #[ignore = "requires a matching MARGATROID_TEST_RUNNER server binary"]
    fn child_ready_workspace_reuse_and_exit() {
        let bin = PathBuf::from(env::var_os("MARGATROID_TEST_RUNNER").unwrap());
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("临时 home & !");
        fs::create_dir(&root).unwrap();
        let free = TcpListener::bind("127.0.0.1:0").unwrap();
        configure(&root, &free.local_addr().unwrap().to_string());
        drop(free);
        let roots = Layout {
            resources: temp.path().join("install"),
            data: root.clone(),
        };
        fs::create_dir(&roots.resources).unwrap();
        let owned = Server::start(&roots, &bin).unwrap();
        assert!(owned.owned());
        let addr = owned.addr;
        assert!(online(addr));
        configure(&root, &addr.to_string());
        let reused = Server::start(&roots, Path::new("missing")).unwrap();
        assert!(!reused.owned());
        drop(reused);
        let project = temp.path().join("项目");
        fs::create_dir(&project).unwrap();
        create_workspace(addr, &project).unwrap();
        assert!(root.join("workspaces/项目/workspace.sqlite").is_file());
        assert!(!roots.resources.join("workspaces").exists());
        assert!(!root.join("tools").exists());
        drop(owned);
        assert!(connect(addr).is_err());
    }
}
