//! One IPC owner per session; controls and polls use the same ordered stream.
use super::*;
use sekaio_debug_protocol::{Batch, Client, Endpoint};
use std::{
    io,
    process::Child,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, RecvTimeoutError},
    },
    time::Duration,
};

pub(super) enum Update {
    Waiting(String),
    Data(Batch, Option<Box<Frame>>),
    Failed(String),
    Stopped,
}

#[derive(Default)]
struct Process {
    cancel: AtomicBool,
    child: Mutex<Option<Child>>,
}
impl Process {
    fn stop(&self) {
        self.cancel.store(true, Ordering::Release);
        if let Some(mut child) = self.child.lock().unwrap().take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Acquire)
    }
    fn exited(&self) -> bool {
        self.child
            .lock()
            .unwrap()
            .as_mut()
            .is_some_and(|child| matches!(child.try_wait(), Ok(Some(_))))
    }
}

pub(super) struct Session {
    process: Arc<Process>,
    commands: mpsc::SyncSender<Command>,
    pub owned: bool,
}
impl Drop for Session {
    fn drop(&mut self) {
        self.process.stop();
    }
}
impl Session {
    pub fn send(&self, command: Command) -> bool {
        self.commands.try_send(command).is_ok()
    }
    pub fn start(
        target: Option<(Arc<Workspace>, usize, usize)>,
        manifest: &std::path::Path,
    ) -> io::Result<(Self, async_channel::Receiver<Update>)> {
        let bridge = (std::env::var_os("WARUDOO_CLI").as_deref()
            == Some(std::ffi::OsStr::new("1")))
        .then(|| crate::bridge::Bridge::reserve(manifest))
        .transpose()?;
        let owned = target.is_some();
        let process = Arc::new(Process::default());
        let guard = process.clone();
        let (commands, rx) = mpsc::sync_channel(1);
        let (tx, updates) = async_channel::bounded(2);
        std::thread::Builder::new()
            .name("warudoo-inspection".into())
            .spawn(move || {
                let result = connect(target, &guard, &rx, &tx, bridge);
                let report = !guard.cancelled();
                guard.stop();
                if report && let Err(err) = result {
                    let _ = tx.send_blocking(Update::Failed(err.to_string()));
                }
            })?;
        Ok((
            Self {
                process,
                commands,
                owned,
            },
            updates,
        ))
    }
}

fn connect(
    target: Option<(Arc<Workspace>, usize, usize)>,
    guard: &Process,
    rx: &mpsc::Receiver<Command>,
    tx: &async_channel::Sender<Update>,
    bridge: Option<crate::bridge::Reservation>,
) -> io::Result<()> {
    let launch = target
        .map(|(w, i, t)| crate::launch::build(&w, i, t, &guard.cancel).map_err(io::Error::other))
        .transpose()?;
    if guard.cancelled() {
        return Ok(());
    }
    let endpoint = Endpoint::bind()?;
    let message = if let Some(launch) = launch {
        let mut slot = guard.child.lock().unwrap();
        if guard.cancelled() {
            return Ok(());
        }
        *slot = Some(launch.start(endpoint.path()).map_err(io::Error::other)?);
        String::new()
    } else {
        endpoint.path().display().to_string()
    };
    if tx.send_blocking(Update::Waiting(message)).is_err() {
        return Ok(());
    }
    let client = endpoint.accept_until(Duration::from_secs(60), || {
        guard.cancelled() || guard.exited()
    });
    let client = client.map_err(|e| {
        if guard.exited() {
            io::Error::other("Application exited before connecting. Check debug-ipc support and SEKAIO_DEBUG_SOCKET.")
        } else { e }
    })?;
    drive(client, rx, tx, bridge.map(|r| r.listen()).transpose()?)
}

fn drive(
    mut client: Client,
    rx: &mpsc::Receiver<Command>,
    tx: &async_channel::Sender<Update>,
    bridge: Option<crate::bridge::Bridge>,
) -> io::Result<()> {
    let mut after = 0;
    let mut status = None;
    let mut interval = Duration::ZERO;
    loop {
        let command = match rx.recv_timeout(interval) {
            Ok(c) => Some(c),
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
            Err(RecvTimeoutError::Timeout) => None,
        };
        if let Some(bridge) = &bridge
            && !crate::bridge::serve(bridge, &mut client)?
        {
            let _ = tx.send_blocking(Update::Stopped);
            return Ok(());
        }
        // No automatic retry, especially if a step was applied but its reply was lost.
        let mut snapshot = command
            .or_else(|| status.is_none().then_some(Command::Snapshot))
            .map(|c| client.request(c).map(Box::new))
            .transpose()?;
        let batch = client.poll(after)?;
        let state = (batch.paused, batch.idle, batch.budget_ns);
        // A CLI pause or step went through this same connection, outside the GUI queue.
        if bridge.is_some()
            && snapshot.is_none()
            && batch.paused
            && (status != Some(state) || !batch.frames.is_empty())
        {
            snapshot = Some(Box::new(client.request(Command::Snapshot)?));
        }
        interval = Duration::from_millis(if batch.paused || batch.idle { 120 } else { 33 });
        if batch.frames.is_empty() && snapshot.is_none() && status == Some(state) {
            continue;
        }
        for sample in &batch.frames {
            if sample.frame <= after {
                return Err(io::Error::other("Out-of-order tick history"));
            }
            after = sample.frame;
        }
        status = Some(state);
        if tx.send_blocking(Update::Data(batch, snapshot)).is_err() {
            return Ok(());
        }
    }
}
