//! One debugger per launched application. The launcher owns the socket path.
use super::{Batch, Command, Frame, MAX_BYTES, VERSION};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{
    fs::Permissions,
    io::{self, Read, Write},
    net::Shutdown,
    os::unix::{
        fs::PermissionsExt,
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const CHECK_INTERVAL: Duration = Duration::from_millis(5);
const TIMEOUT: Duration = Duration::from_secs(10);
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Hello {
    version: u32,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    id: u64,
    command: Operation,
}
#[derive(Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Operation {
    Control(Command),
    Poll { after: u64 },
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PollResponse {
    id: u64,
    batch: Batch,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Response {
    id: u64,
    frame: Frame,
}

fn invalid(reason: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

// Limit encoded bytes while serializing, before writing any part of a message.
#[derive(Default)]
struct Buffer(Vec<u8>);
impl Write for Buffer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > MAX_BYTES - self.0.len() {
            return Err(invalid("debug message too large"));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
fn send(stream: &mut impl Write, message: &impl Serialize) -> io::Result<()> {
    let mut buf = Buffer::default();
    serde_json::to_writer(&mut buf, message)?;
    stream.write_all(&(buf.0.len() as u32).to_be_bytes())?;
    stream.write_all(&buf.0)
}
fn decode<T: DeserializeOwned>(stream: &mut impl Read, header: [u8; 4]) -> io::Result<T> {
    decode_with(header, |data| stream.read_exact(data))
}
fn decode_with<T: DeserializeOwned>(
    header: [u8; 4],
    read_exact: impl FnOnce(&mut [u8]) -> io::Result<()>,
) -> io::Result<T> {
    let n = u32::from_be_bytes(header) as usize;
    if !(1..=MAX_BYTES).contains(&n) {
        return Err(invalid("invalid debug message length"));
    }
    let mut data = vec![0; n];
    read_exact(&mut data)?;
    serde_json::from_slice(&data).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}
fn receive<T: DeserializeOwned>(stream: &mut UnixStream) -> io::Result<T> {
    let mut header = [0; 4];
    stream.read_exact(&mut header)?;
    decode(stream, header)
}
fn handshake(stream: &mut UnixStream) -> io::Result<()> {
    handshake_until(stream, TIMEOUT, || false)
}
fn handshake_until(
    stream: &mut UnixStream,
    timeout: Duration,
    cancelled: impl Fn() -> bool,
) -> io::Result<()> {
    let start = Instant::now();
    stream.set_write_timeout(Some(TIMEOUT))?;
    stream.set_read_timeout(Some(CHECK_INTERVAL))?;
    send(stream, &Hello { version: VERSION })?;
    // Preserve partial header/body reads across cancellation checks. Retrying
    // receive() after a timeout would interpret the next bytes as a new packet.
    let mut read_exact = |mut buf: &mut [u8]| -> io::Result<()> {
        while !buf.is_empty() {
            if cancelled() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            if start.elapsed() >= timeout {
                return Err(io::ErrorKind::TimedOut.into());
            }
            match stream.read(buf) {
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(n) => buf = &mut buf[n..],
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::TimedOut
                            | io::ErrorKind::WouldBlock
                            | io::ErrorKind::Interrupted
                    ) =>
                {
                    continue
                }
                Err(e) => return Err(e),
            }
        }
        Ok(())
    };
    let mut header = [0; 4];
    read_exact(&mut header)?;
    let hello: Hello = decode_with(header, read_exact)?;
    stream.set_read_timeout(Some(TIMEOUT))?;
    if cancelled() {
        return Err(io::ErrorKind::Interrupted.into());
    }
    if hello.version != VERSION {
        return Err(invalid("incompatible Sekaio debug protocol version"));
    }
    Ok(())
}

/// Single-use rendezvous. Pass `path()` only to the child being debugged.
pub struct Endpoint {
    listener: UnixListener,
    path: PathBuf,
    _dir: tempfile::TempDir,
}
impl Endpoint {
    pub fn bind() -> io::Result<Self> {
        let dir = tempfile::Builder::new()
            .prefix("sk-")
            .permissions(Permissions::from_mode(0o700))
            .tempdir()?;
        let path = dir.path().join("ipc");
        let listener = UnixListener::bind(&path)?;
        Ok(Self {
            listener,
            path,
            _dir: dir,
        })
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
    /// Wait for the application, then remove the socket path after the handshake.
    pub fn accept(self, timeout: Duration) -> io::Result<Client> {
        self.accept_until(timeout, || false)
    }
    /// Cancel during the rendezvous or hello exchange with `ErrorKind::Interrupted`.
    pub fn accept_until(
        self,
        timeout: Duration,
        cancelled: impl Fn() -> bool,
    ) -> io::Result<Client> {
        self.listener.set_nonblocking(true)?;
        let start = Instant::now();
        loop {
            if cancelled() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            match self.listener.accept() {
                Ok((mut stream, _)) => {
                    stream.set_nonblocking(false)?;
                    let left = timeout.saturating_sub(start.elapsed());
                    handshake_until(&mut stream, left.min(TIMEOUT), &cancelled)?;
                    return Ok(Client { stream, id: 0 });
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    let left = timeout.saturating_sub(start.elapsed());
                    if left.is_zero() {
                        return Err(io::ErrorKind::TimedOut.into());
                    }
                    std::thread::sleep(left.min(CHECK_INTERVAL));
                }
                Err(e) => return Err(e),
            }
        }
    }
}

pub struct Client {
    stream: UnixStream,
    id: u64,
}
impl Client {
    /// One outstanding request. Never retry a failed step automatically.
    pub fn request(&mut self, command: Command) -> io::Result<Frame> {
        self.exchange(Operation::Control(command), |stream| {
            let reply: Response = receive(stream)?;
            Ok((reply.id, reply.frame))
        })
    }

    /// Read retained ticks newer than `after`, oldest first. Gaps indicate eviction.
    /// Before tick one, use `request(Command::Snapshot)` for startup predictions.
    pub fn poll(&mut self, after: u64) -> io::Result<Batch> {
        self.exchange(Operation::Poll { after }, |stream| {
            let reply: PollResponse = receive(stream)?;
            Ok((reply.id, reply.batch))
        })
    }

    fn exchange<T>(
        &mut self,
        command: Operation,
        read: impl FnOnce(&mut UnixStream) -> io::Result<(u64, T)>,
    ) -> io::Result<T> {
        let result = (|| {
            self.id = self
                .id
                .checked_add(1)
                .ok_or_else(|| invalid("request sequence exhausted"))?;
            send(
                &mut self.stream,
                &Request {
                    id: self.id,
                    command,
                },
            )?;
            let (id, value) = read(&mut self.stream)?;
            if id != self.id {
                return Err(invalid("unexpected debug reply id"));
            }
            Ok(value)
        })();
        if result.is_err() {
            let _ = self.stream.shutdown(Shutdown::Both);
        }
        result
    }
}

/// Application side. Connect before entering the runtime, then serve on a worker.
pub struct Server(UnixStream);
impl Server {
    pub fn connect(path: &Path) -> io::Result<Self> {
        let mut stream = UnixStream::connect(path)?;
        handshake(&mut stream)?;
        Ok(Self(stream))
    }
    pub fn shutdown_handle(&self) -> io::Result<impl FnOnce() + Send + 'static> {
        let stream = self.0.try_clone()?;
        Ok(move || {
            let _ = stream.shutdown(Shutdown::Both);
        })
    }
    pub fn serve(self, dispatch: impl FnMut(Command) -> io::Result<Frame>) -> io::Result<()> {
        self.serve_with_poll(dispatch, |_| Err(invalid("poll not supported")))
    }
    pub fn serve_with_poll(
        mut self,
        mut dispatch: impl FnMut(Command) -> io::Result<Frame>,
        mut poll: impl FnMut(u64) -> io::Result<Batch>,
    ) -> io::Result<()> {
        let mut last = 0u64;
        loop {
            // A paused debugger may remain idle indefinitely. Time out partial messages only.
            self.0.set_read_timeout(None)?;
            let mut header = [0; 4];
            if self.0.read(&mut header[..1])? == 0 {
                return Ok(());
            }
            self.0.set_read_timeout(Some(TIMEOUT))?;
            self.0.read_exact(&mut header[1..])?;
            let req: Request = decode(&mut self.0, header)?;
            if last.checked_add(1) != Some(req.id) {
                return Err(invalid("out-of-order debug request"));
            }
            last = req.id;
            match req.command {
                Operation::Control(command) => {
                    let frame = dispatch(command)?;
                    send(&mut self.0, &Response { id: last, frame })?;
                }
                Operation::Poll { after } => {
                    let batch = poll(after)?;
                    send(&mut self.0, &PollResponse { id: last, batch })?;
                }
            }
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        // Also invalidate the duplicate descriptor held by the shutdown handle.
        let _ = self.0.shutdown(Shutdown::Both);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_bad_lengths_and_truncated_or_malformed_messages() {
        for n in [0, MAX_BYTES as u32 + 1] {
            assert_eq!(
                decode::<Request>(&mut &b""[..], n.to_be_bytes())
                    .err()
                    .unwrap()
                    .kind(),
                io::ErrorKind::InvalidData
            );
        }
        assert_eq!(
            decode::<Request>(&mut &b"{"[..], 2u32.to_be_bytes())
                .err()
                .unwrap()
                .kind(),
            io::ErrorKind::UnexpectedEof
        );
        for bytes in [
            "{",
            r#"{"id":1,"command":"other"}"#,
            r#"{"id":1,"command":"step","count":2}"#,
        ] {
            assert!(
                decode::<Request>(&mut bytes.as_bytes(), (bytes.len() as u32).to_be_bytes())
                    .is_err()
            );
        }
    }

    #[test]
    fn version_mismatch_fails_before_dispatch() {
        let (mut app, mut launcher) = UnixStream::pair().unwrap();
        send(
            &mut launcher,
            &Hello {
                version: VERSION + 1,
            },
        )
        .unwrap();
        assert_eq!(
            handshake(&mut app).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[test]
    fn invalid_sequence_does_not_step_and_closes_all_descriptors() {
        let (app, mut launcher) = UnixStream::pair().unwrap();
        let server = Server(app);
        let _shutdown = server.shutdown_handle().unwrap();
        send(
            &mut launcher,
            &Request {
                id: 2,
                command: Operation::Control(Command::Step),
            },
        )
        .unwrap();
        assert!(server.serve(|_| panic!("unexpected command")).is_err());
        launcher
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        assert_eq!(launcher.read(&mut [0]).unwrap(), 0);
    }

    #[test]
    fn poll_round_trip_uses_the_command_sequence() {
        use std::{
            os::fd::{AsFd, OwnedFd},
            process,
        };
        // Pass the connected socket as stdin so this also runs without filesystem sockets.
        const CHILD: &str = "SEKAIO_PROTOCOL_PAIR_CHILD";
        if std::env::var_os(CHILD).is_some() {
            let mut app = UnixStream::from(io::stdin().as_fd().try_clone_to_owned().unwrap());
            handshake(&mut app).unwrap();
            Server(app)
                .serve_with_poll(
                    |command| {
                        assert_eq!(command, Command::Pause);
                        Ok(Frame {
                            paused: true,
                            total_frames: 3,
                            registered_systems: 0,
                            active_systems: 0,
                            entities: vec![],
                            resources: vec![],
                            peak_event_count: 0,
                            total_enqueued: 0,
                            total_delivered: 0,
                            delivered: vec![],
                            pending: vec![],
                            executed: vec![],
                            next_tick: vec![],
                        })
                    },
                    |after| {
                        Ok(Batch {
                            idle: true,
                            frames: (1..=3)
                                .filter(|&frame| frame > after)
                                .map(|frame| crate::Sample {
                                    frame,
                                    ..Default::default()
                                })
                                .collect(),
                            ..Default::default()
                        })
                    },
                )
                .unwrap();
            return;
        }
        let (app, mut stream) = UnixStream::pair().unwrap();
        let mut child = process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "local::tests::poll_round_trip_uses_the_command_sequence",
            ])
            .stdin(OwnedFd::from(app))
            .env(CHILD, "1")
            .spawn()
            .unwrap();
        handshake(&mut stream).unwrap();
        let mut client = Client { stream, id: 0 };
        let batch = client.poll(1).unwrap();
        assert!(batch.idle);
        assert_eq!(batch.frames.len(), 2);
        assert_eq!(batch.frames[0].frame, 2);
        assert!(client.request(Command::Pause).unwrap().paused);
        assert!(client.poll(u64::MAX).unwrap().frames.is_empty());
        drop(client);
        assert!(child.wait().unwrap().success());
    }

    #[test]
    fn cancellation_interrupts_a_stalled_partial_hello() {
        let (mut app, mut stream) = UnixStream::pair().unwrap();
        app.write_all(&[0, 0]).unwrap();
        let start = Instant::now();
        let err = handshake_until(&mut stream, TIMEOUT, || start.elapsed() >= CHECK_INTERVAL)
            .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::Interrupted);
        assert!(start.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn endpoint_cancellation_removes_the_socket() {
        let endpoint = Endpoint::bind().unwrap();
        let path = endpoint.path().to_owned();
        let err = endpoint.accept_until(TIMEOUT, || true).err().unwrap();
        assert_eq!(err.kind(), io::ErrorKind::Interrupted);
        assert!(!path.exists());
    }

    #[test]
    fn endpoint_is_private_and_cleaned_on_timeout() {
        let endpoint = Endpoint::bind().unwrap();
        let dir = endpoint.path().parent().unwrap().to_owned();
        assert_eq!(dir.metadata().unwrap().permissions().mode() & 0o077, 0);
        assert_eq!(
            endpoint.accept(Duration::ZERO).err().unwrap().kind(),
            io::ErrorKind::TimedOut
        );
        assert!(!dir.exists());
    }
}
