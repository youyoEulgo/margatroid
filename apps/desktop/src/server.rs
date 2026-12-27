use crate::layout::Layout;
use serde_json::{json, Value};
use std::{
    fs,
    io::{self, BufRead, BufReader},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream},
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use tungstenite::{Message, WebSocket};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

fn endpoint(root: &Path) -> Result<SocketAddr> {
    let config = match fs::read_to_string(root.join("config.toml")) {
        Ok(config) => config,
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

pub struct Server {
    pub addr: SocketAddr,
    child: Option<Child>,
}

impl Server {
    pub fn owned(&self) -> bool {
        self.child.is_some()
    }

    pub fn start(roots: &Layout, executable: &Path) -> Result<Self> {
        let addr = endpoint(&roots.data)?;
        if addr.port() != 0 {
            match connect(addr) {
                Ok(stream) => {
                    let mut ws =
                        register(addr, stream).map_err(|e| format!("Cannot reuse {addr}: {e}"))?;
                    let _ = ws.close(None);
                    return Ok(Self { addr, child: None });
                }
                Err(e) if e.kind() == io::ErrorKind::ConnectionRefused => (),
                Err(e) => return Err(e.into()),
            }
        }
        let mut command = Command::new(executable);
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
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|e| format!("Cannot start {}: {e}", executable.display()))?;
        let output = child.stdout.take().unwrap();
        let mut server = Self {
            addr,
            child: Some(child),
        };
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
        let ready: SocketAddr = rx.recv_timeout(Duration::from_secs(30))
            .map_err(|_| "Server failed to start. Check config.toml and run the matching margatroid binary for details.")?.parse()?;
        if ready.ip() != addr.ip() || (addr.port() != 0 && addr.port() != ready.port()) {
            return Err("Unexpected server address".into());
        }
        let mut ws = register(ready, connect(ready)?)?;
        let _ = ws.close(None);
        server.addr = ready;
        Ok(server)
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
    use std::{env, net::TcpListener, path::PathBuf};

    fn configure(root: &Path, bind: &str) {
        fs::write(
            root.join("config.toml"),
            format!("[server]\nbind='{bind}'\n"),
        )
        .unwrap();
    }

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
        assert!(err.to_string().contains("Cannot reuse"));
        peer.join().unwrap();
    }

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
