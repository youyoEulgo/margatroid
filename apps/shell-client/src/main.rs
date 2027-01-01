//! Handle shell requests from the host. Command output and terminal events travel back as frames.

use serde::Deserialize;
use serde_json::{json, Value};
use std::io;
use std::process::{ExitStatus, Stdio};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::mpsc;

#[cfg(any(target_os = "linux", target_os = "macos", windows, test))]
mod output;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod pty;
#[cfg(windows)]
mod windows;

type Input = BufReader<tokio::io::Stdin>;
type Frames = mpsc::Sender<Value>;

#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
enum Request {
    Exec {
        command: String,
        max_output_bytes: usize,
        #[serde(default)]
        pty: bool,
    },
    Terminal {
        max_output_bytes: usize,
    },
    Write {
        text: String,
    },
    Close,
}

fn failure(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.into())
}

async fn request(input: &mut Input) -> io::Result<Option<Request>> {
    let mut line = String::new();
    if input.read_line(&mut line).await? == 0 {
        return Ok(None);
    }
    serde_json::from_str(&line)
        .map(Some)
        .map_err(|e| failure(e.to_string()))
}

async fn frame(tx: &Frames, value: Value) -> io::Result<()> {
    tx.send(value)
        .await
        .map_err(|_| failure("protocol output closed"))
}

async fn cancelled(input: &mut Input) -> io::Result<()> {
    match request(input).await? {
        None | Some(Request::Close) => Ok(()),
        _ => Err(failure("exec accepts only close after its initial request")),
    }
}

#[cfg(unix)]
async fn shutdown() -> io::Result<()> {
    use tokio::signal::unix::{signal, SignalKind};
    let mut term = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut hangup = signal(SignalKind::hangup())?;
    tokio::select! { _ = term.recv() => {}, _ = interrupt.recv() => {}, _ = hangup.recv() => {} }
    Ok(())
}
#[cfg(not(unix))]
async fn shutdown() -> io::Result<()> {
    std::future::pending().await
}

#[cfg(unix)]
fn group(command: &mut Command) {
    unsafe {
        command.pre_exec(|| {
            if nix::libc::setsid() == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

async fn cleanup(child: &mut Child, pid: u32) -> io::Result<()> {
    #[cfg(unix)]
    {
        // The group remains addressable after the direct child has exited.
        let _ = nix::sys::signal::kill(
            nix::unistd::Pid::from_raw(-(pid as i32)),
            nix::sys::signal::Signal::SIGKILL,
        );
    }
    #[cfg(not(unix))]
    let _ = pid;
    let _ = child.start_kill();
    child.wait().await?;
    Ok(())
}

async fn capture<R: AsyncRead + Unpin>(mut pipe: R, maximum: usize) -> io::Result<(String, bool)> {
    let mut bytes = Vec::new();
    let mut truncated = false;
    let mut chunk = [0u8; 8192];
    loop {
        let count = pipe.read(&mut chunk).await?;
        if count == 0 {
            break;
        }
        let retained = maximum.saturating_sub(bytes.len()).min(count);
        bytes.extend_from_slice(&chunk[..retained]);
        truncated |= retained < count;
    }
    Ok((String::from_utf8_lossy(&bytes).into_owned(), truncated))
}

fn result(
    status: ExitStatus,
    stdout: String,
    stderr: String,
    truncated: bool,
    terminal: bool,
) -> Value {
    #[cfg(unix)]
    let signal = {
        use std::os::unix::process::ExitStatusExt;
        status.signal()
    };
    #[cfg(not(unix))]
    let signal: Option<i32> = None;
    json!({"type":"result", "stdout":stdout, "stderr":stderr,
        "code":status.code().unwrap_or(-1), "exit_code":status.code().unwrap_or(-1),
        "signal":signal, "truncated":truncated, "terminal":terminal})
}

#[cfg(windows)]
fn powershell() -> io::Result<std::path::PathBuf> {
    let executable = select_powershell(std::env::var_os, |path| path.is_file());
    executable.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "no PowerShell executable available",
        )
    })
}

#[cfg(windows)]
fn select_powershell(
    get: impl Fn(&'static str) -> Option<std::ffi::OsString>,
    available: impl Fn(&std::path::Path) -> bool,
) -> Option<std::path::PathBuf> {
    use std::{env, path::PathBuf};
    let mut candidates = Vec::new();
    if let Some(programs) = get("ProgramFiles") {
        candidates.push(PathBuf::from(programs).join(r"PowerShell\7\pwsh.exe"));
    }
    if let Some(paths) = get("PATH") {
        candidates.extend(
            env::split_paths(&paths)
                .filter(|p| p.is_absolute())
                .map(|p| p.join("pwsh.exe")),
        );
    }
    if let Some(root) = get("SystemRoot") {
        candidates
            .push(PathBuf::from(root).join(r"System32\WindowsPowerShell\v1.0\powershell.exe"));
    }
    candidates
        .into_iter()
        .find(|path| path.is_absolute() && available(path))
}

#[cfg(all(windows, test))]
#[test]
fn powershell_selection_uses_only_absolute_candidates_in_priority_order() {
    let env = |key| {
        Some(std::ffi::OsString::from(match key {
            "ProgramFiles" => r"C:\Program Files",
            "PATH" => r#".;relative;;"D:\My PowerShell""#,
            "SystemRoot" => r"C:\Windows",
            _ => return None,
        }))
    };
    let expected = [
        r"C:\Program Files\PowerShell\7\pwsh.exe",
        r"D:\My PowerShell\pwsh.exe",
        r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe",
    ]
    .map(std::path::PathBuf::from);
    for i in 0..=expected.len() {
        let found = select_powershell(env, |path| !expected[..i].iter().any(|p| p == path));
        assert_eq!(found.as_ref(), expected.get(i));
    }
}

#[cfg(windows)]
fn powershell_args(script: &str) -> Vec<String> {
    // PowerShell 5.1 defaults to an OEM code page for redirected output.
    // Capture $? immediately. A native failure should retain its actual code.
    let command = format!(
        r#"$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Console]::OutputEncoding = $OutputEncoding = [Text.UTF8Encoding]::new($false)
$global:LASTEXITCODE = 0
{script}
if (-not $?) {{ if ($LASTEXITCODE) {{ exit $LASTEXITCODE }}; exit 1 }}
"#
    );
    let mut args = ["-NoLogo", "-NoProfile", "-NonInteractive", "-Command"]
        .map(String::from)
        .to_vec();
    args.push(command);
    args
}

async fn exec(
    input: &mut Input,
    tx: &Frames,
    script: String,
    maximum: usize,
    terminal: bool,
) -> io::Result<()> {
    if script.trim().is_empty() {
        return Err(failure("shell command is empty"));
    }
    #[cfg(windows)]
    if terminal {
        return windows::exec(input, tx, script, maximum).await;
    }
    #[cfg(windows)]
    let mut command = {
        let mut cmd = Command::new(powershell()?);
        cmd.args(powershell_args(&script));
        cmd
    };
    #[cfg(unix)]
    let mut command = {
        let mut cmd = Command::new("bash");
        cmd.args(["--noprofile", "--norc", "-c"]).arg(script);
        cmd
    };
    #[cfg(not(any(unix, windows)))]
    return Err(failure("unsupported shell platform"));
    #[cfg(any(unix, windows))]
    {
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        let master = if terminal {
            Some(pty::configure(&mut command)?)
        } else {
            group(&mut command);
            None
        };
        #[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
        if terminal {
            return Err(failure("PTY requires Linux or macOS"));
        } else {
            group(&mut command);
        }
        let mut child = command.spawn()?;
        drop(command);
        let pid = child.id().expect("spawned child id");
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let work = async {
            let output = async {
                #[cfg(any(target_os = "linux", target_os = "macos"))]
                if let Some(master) = master {
                    let (text, truncated) = pty::drain(master, maximum).await?;
                    return Ok::<_, io::Error>((text, String::new(), truncated));
                }
                let ((out, a), (err, b)) = tokio::try_join!(
                    capture(stdout.expect("stdout piped"), maximum),
                    capture(stderr.expect("stderr piped"), maximum)
                )?;
                Ok((out, err, a || b))
            };
            let (status, (out, err, truncated)) = tokio::try_join!(child.wait(), output)?;
            Ok::<_, io::Error>(result(status, out, err, truncated, terminal))
        };
        let outcome = tokio::select! {
            value = work => value.map(Some),
            cancel = cancelled(input) => cancel.map(|_| None),
            signal = shutdown() => signal.map(|_| None),
            _ = tx.closed() => Err(failure("protocol output closed")),
        };
        match outcome {
            Ok(Some(value)) => frame(tx, value).await,
            other => {
                cleanup(&mut child, pid).await?;
                other.map(|_| ())
            }
        }
    }
}

async fn run(input: &mut Input, tx: &Frames) -> io::Result<()> {
    match request(input).await? {
        Some(Request::Exec {
            command,
            max_output_bytes,
            pty,
        }) => exec(input, tx, command, max_output_bytes, pty).await,
        Some(Request::Terminal { max_output_bytes }) => {
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            {
                pty::terminal(input, tx, max_output_bytes).await
            }
            #[cfg(windows)]
            {
                windows::terminal(input, tx, max_output_bytes).await
            }
            #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
            {
                let _ = max_output_bytes;
                Err(failure("PTY requires Linux or macOS"))
            }
        }
        Some(Request::Write { text }) => {
            drop(text);
            Err(failure("first request must be exec or terminal"))
        }
        _ => Err(failure("first request must be exec or terminal")),
    }
}

#[tokio::main]
async fn main() {
    let (tx, mut rx) = mpsc::channel::<Value>(16);
    // This task is the only owner of stdout; backpressure never holds a child lock.
    let writer = tokio::spawn(async move {
        let mut stdout = tokio::io::stdout();
        while let Some(value) = rx.recv().await {
            let mut bytes = serde_json::to_vec(&value).map_err(io::Error::other)?;
            bytes.push(b'\n');
            stdout.write_all(&bytes).await?;
            stdout.flush().await?;
        }
        Ok::<_, io::Error>(())
    });
    let mut input = BufReader::new(tokio::io::stdin());
    let outcome = run(&mut input, &tx).await;
    if let Err(error) = &outcome {
        eprintln!("shell-client: {error}");
        let _ = frame(&tx, json!({"type":"error", "message":error.to_string()})).await;
    }
    drop(tx);
    let written = writer.await;
    let code = if outcome.is_err() || !matches!(written, Ok(Ok(()))) {
        1
    } else {
        0
    };
    // Tokio stdin may retain a blocking read after its future is cancelled.
    // All owned children and the protocol writer have already been awaited.
    std::process::exit(code);
}
