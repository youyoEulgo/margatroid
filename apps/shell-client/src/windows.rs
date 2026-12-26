use crate::{failure, frame, output::TerminalOutput, Frames, Input, Request};
use serde_json::json;
use std::fs::File;
use std::io::{self, Read, Write};
use std::mem::size_of;
use std::os::windows::{
    ffi::OsStrExt,
    io::{AsRawHandle, FromRawHandle, OwnedHandle},
    process::ExitStatusExt,
};
use std::process::ExitStatus;
use std::ptr::{null, null_mut};
use tokio::sync::{mpsc, oneshot};
use tokio::task::spawn_blocking;
use windows_sys::Win32::{
    Foundation::{HANDLE, WAIT_OBJECT_0},
    System::{Console::*, JobObjects::*, Pipes::CreatePipe, Threading::*},
};

const SIZE: COORD = COORD { X: 80, Y: 24 };

fn check(ok: i32) -> io::Result<()> {
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn pipe() -> io::Result<(File, File)> {
    let (mut read, mut write) = (null_mut(), null_mut());
    unsafe {
        check(CreatePipe(&mut read, &mut write, null(), 0))?;
        Ok((File::from_raw_handle(read), File::from_raw_handle(write)))
    }
}

struct Console(HPCON);

impl Drop for Console {
    fn drop(&mut self) {
        unsafe { ClosePseudoConsole(self.0) };
    }
}

fn job() -> io::Result<OwnedHandle> {
    unsafe {
        let raw = CreateJobObjectW(null(), null());
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        let job = OwnedHandle::from_raw_handle(raw);
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        check(SetInformationJobObject(
            raw,
            JobObjectExtendedLimitInformation,
            (&raw const info).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        ))?;
        Ok(job)
    }
}

struct Attributes(Vec<usize>);

impl Drop for Attributes {
    fn drop(&mut self) {
        unsafe { DeleteProcThreadAttributeList(self.0.as_mut_ptr().cast()) };
    }
}

// Quote each argument using the Windows backslash-before-quote rules.
fn command_line(exe: &[u16], args: &[String]) -> io::Result<Vec<u16>> {
    let mut line = vec![34];
    line.extend_from_slice(exe);
    line.push(34);
    for arg in args {
        line.extend([32, 34]);
        let mut slashes = 0;
        for ch in arg.encode_utf16() {
            if ch == 92 {
                slashes += 1;
                continue;
            }
            if ch == 34 {
                slashes = slashes * 2 + 1;
            }
            line.extend(std::iter::repeat_n(92, slashes));
            slashes = 0;
            line.push(ch);
        }
        line.extend(std::iter::repeat_n(92, slashes * 2));
        line.push(34);
    }
    if line.contains(&0) {
        return Err(failure("NUL in PowerShell command line"));
    }
    line.push(0);
    Ok(line)
}

fn launch(console: &Console, job: &OwnedHandle, args: &[String]) -> io::Result<OwnedHandle> {
    let mut exe: Vec<_> = crate::powershell()?.as_os_str().encode_wide().collect();
    let mut line = command_line(&exe, args)?;
    exe.push(0);
    let raw_job = job.as_raw_handle();
    unsafe {
        let mut bytes = 0;
        InitializeProcThreadAttributeList(null_mut(), 2, 0, &mut bytes);
        if bytes == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut storage = vec![0usize; bytes.div_ceil(size_of::<usize>())];
        let list = storage.as_mut_ptr().cast();
        check(InitializeProcThreadAttributeList(list, 2, 0, &mut bytes))?;
        let _attributes = Attributes(storage);
        // HPCON is passed by value, whereas JOB_LIST points to an array.
        // Assign at creation so even the first descendant belongs to our job.
        check(UpdateProcThreadAttribute(
            list,
            0,
            PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
            console.0 as *const _,
            size_of::<HPCON>(),
            null_mut(),
            null(),
        ))?;
        check(UpdateProcThreadAttribute(
            list,
            0,
            PROC_THREAD_ATTRIBUTE_JOB_LIST as usize,
            (&raw const raw_job).cast(),
            size_of::<HANDLE>(),
            null_mut(),
            null(),
        ))?;
        let mut startup = STARTUPINFOEXW::default();
        startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        // Let ConPTY supply all three streams. The parent's stdio carries JSONL.
        startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        startup.lpAttributeList = list;
        let mut process = PROCESS_INFORMATION::default();
        check(CreateProcessW(
            exe.as_ptr(),
            line.as_mut_ptr(),
            null(),
            null(),
            0,
            EXTENDED_STARTUPINFO_PRESENT,
            null(),
            null(),
            &startup.StartupInfo,
            &mut process,
        ))?;
        drop(OwnedHandle::from_raw_handle(process.hThread));
        Ok(OwnedHandle::from_raw_handle(process.hProcess))
    }
}

fn wait(process: OwnedHandle) -> io::Result<ExitStatus> {
    unsafe {
        let handle = process.as_raw_handle();
        if WaitForSingleObject(handle, INFINITE) != WAIT_OBJECT_0 {
            return Err(io::Error::last_os_error());
        }
        let mut code = 0;
        check(GetExitCodeProcess(handle, &mut code))?;
        Ok(ExitStatus::from_raw(code))
    }
}

// ClosePseudoConsole can block until the final VT bytes have been consumed.
// Keep reading even when the protocol consumer cancels under backpressure.
fn pump(mut output: File, tx: mpsc::Sender<Vec<u8>>) -> io::Result<()> {
    let mut buf = [0; 8192];
    loop {
        match output.read(&mut buf) {
            Ok(0) => return Ok(()),
            Ok(n) => {
                if !tx.is_closed() {
                    let _ = tx.blocking_send(buf[..n].to_vec());
                }
            }
            Err(e) if e.kind() == io::ErrorKind::BrokenPipe => return Ok(()),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
}

async fn controls(input: &mut Input, mut pipe: File, interactive: bool) -> io::Result<()> {
    if !interactive {
        return crate::cancelled(input).await;
    }
    loop {
        match crate::request(input).await? {
            None | Some(Request::Close) => return Ok(()),
            Some(Request::Write { text }) => {
                pipe = spawn_blocking(move || {
                    // ConPTY represents the Enter key as CR.
                    let text = text.replace("\r\n", "\r").replace('\n', "\r");
                    pipe.write_all(text.as_bytes())?;
                    Ok::<_, io::Error>(pipe)
                })
                .await??;
            }
            _ => return Err(failure("terminal accepts only write or close")),
        }
    }
}

async fn run(
    input: &mut Input,
    tx: &Frames,
    args: Vec<String>,
    maximum: usize,
    interactive: bool,
) -> io::Result<()> {
    let job = job()?;
    let (stdin, writer) = pipe()?;
    let (reader, stdout) = pipe()?;
    let mut handle = 0;
    let hr = unsafe {
        CreatePseudoConsole(
            SIZE,
            stdin.as_raw_handle(),
            stdout.as_raw_handle(),
            0,
            &mut handle,
        )
    };
    if hr < 0 {
        return Err(io::Error::other(format!(
            "CreatePseudoConsole failed: {hr:#010x}"
        )));
    }
    let console = Console(handle);
    drop((stdin, stdout));
    let (chunks, mut rx) = mpsc::channel(16);
    let pump = spawn_blocking(move || pump(reader, chunks));
    let process = launch(&console, &job, &args)?;
    let (stop, cancel) = oneshot::channel::<()>();
    // Independent of the frame queue: on root exit kill remaining descendants
    // before closing ConPTY. Dropping the caller also signals cancellation.
    let completion = tokio::spawn(async move {
        let mut waiter = spawn_blocking(move || wait(process));
        let status = tokio::select! {
            result = &mut waiter => { drop(job); result }
            _ = cancel => { drop(job); waiter.await }
        };
        spawn_blocking(move || drop(console)).await?;
        pump.await??;
        status?
    });

    let mut bytes = Vec::new();
    let mut truncated = false;
    let outcome = async {
        let mut terminal = if interactive {
            frame(tx, json!({"type":"ready"})).await?;
            Some(TerminalOutput::new(maximum, SIZE.Y as u16, SIZE.X as u16))
        } else {
            None
        };
        let drain = async {
            while let Some(chunk) = rx.recv().await {
                if let Some(output) = &mut terminal {
                    let (text, replace) = output.process(&chunk)?;
                    frame(tx, json!({"type":"output", "text":text, "replace":replace})).await?;
                } else {
                    let n = maximum.saturating_sub(bytes.len()).min(chunk.len());
                    bytes.extend_from_slice(&chunk[..n]);
                    truncated |= n < chunk.len();
                }
            }
            Ok::<_, io::Error>(true)
        };
        tokio::select! {
            result = drain => result,
            result = controls(input, writer, interactive) => result.map(|_| false),
            result = crate::shutdown() => result.map(|_| false),
            _ = tx.closed() => Err(failure("protocol output closed")),
        }
    }
    .await;
    drop(rx);
    drop(stop);
    let status = completion.await??;
    let finished = outcome?;
    if interactive {
        frame(
            tx,
            json!({"type":"exit", "eof":true, "exit_code":status.code()}),
        )
        .await?;
    } else if finished {
        let text = String::from_utf8_lossy(&bytes).into_owned();
        frame(
            tx,
            crate::result(status, text, String::new(), truncated, true),
        )
        .await?;
    }
    Ok(())
}

pub(crate) async fn terminal(input: &mut Input, tx: &Frames, maximum: usize) -> io::Result<()> {
    let args = ["-NoLogo", "-NoProfile", "-NoExit"].map(String::from);
    run(input, tx, args.into(), maximum, true).await
}

pub(crate) async fn exec(
    input: &mut Input,
    tx: &Frames,
    script: String,
    maximum: usize,
) -> io::Result<()> {
    run(input, tx, crate::powershell_args(&script), maximum, false).await
}
