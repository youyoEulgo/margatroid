//! One IPC owner per session; controls and polls use the same ordered stream.
use super::*;
use sekaio_debug_protocol::{Batch, Client, Endpoint};
use std::{
    io,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, RecvTimeoutError},
    },
    time::{Duration, Instant},
};

pub(super) enum Update {
    Waiting(String),
    Data(Batch, Option<Box<Frame>>, bool),
    Failed(String),
    Stopped,
}

pub(super) struct Session {
    cancel: Arc<AtomicBool>,
    commands: mpsc::SyncSender<Command>,
    pub owned: bool,
}
impl Drop for Session {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}
impl Session {
    pub fn send(&self, command: Command) -> bool {
        self.commands.try_send(command).is_ok()
    }
    pub fn start(
        target: Option<(Arc<Workspace>, PlayTarget)>,
        manifest: &std::path::Path,
    ) -> io::Result<(Self, async_channel::Receiver<Update>)> {
        let bridge = (std::env::var_os("WARUDOO_CLI").as_deref()
            == Some(std::ffi::OsStr::new("1")))
        .then(|| crate::bridge::Bridge::reserve(manifest))
        .transpose()?;
        let owned = target.is_some();
        let cancel = Arc::new(AtomicBool::new(false));
        let guard = cancel.clone();
        let (commands, rx) = mpsc::sync_channel(1);
        let (tx, updates) = async_channel::bounded(2);
        std::thread::Builder::new()
            .name("warudoo-inspection".into())
            .spawn(move || {
                let result = connect(target, &guard, &rx, &tx, bridge);
                if !guard.load(Ordering::Acquire)
                    && let Err(err) = result
                {
                    let _ = tx.send_blocking(Update::Failed(err.to_string()));
                }
            })?;
        Ok((
            Self {
                cancel,
                commands,
                owned,
            },
            updates,
        ))
    }
}

fn connect(
    target: Option<(Arc<Workspace>, PlayTarget)>,
    cancel: &AtomicBool,
    rx: &mpsc::Receiver<Command>,
    tx: &async_channel::Sender<Update>,
    bridge: Option<crate::bridge::Reservation>,
) -> io::Result<()> {
    let launch = target
        .map(|(w, target)| match target {
            PlayTarget::Entry(i, t) => crate::launch::build(&w, i, t, cancel),
            PlayTarget::Profile(n) => crate::launch::build_profile(&w, &w.profiles[n], cancel),
        })
        .transpose()
        .map_err(io::Error::other)?;
    if cancel.load(Ordering::Acquire) {
        return Ok(());
    }
    let endpoint = Endpoint::bind()?;
    // Keep Running on this thread so drive drops the IPC client before process cleanup.
    let mut running = None;
    let message = if let Some(launch) = launch {
        if cancel.load(Ordering::Acquire) {
            return Ok(());
        }
        running = Some(launch.start(endpoint.path()).map_err(io::Error::other)?);
        String::new()
    } else {
        endpoint.path().display().to_string()
    };
    if tx.send_blocking(Update::Waiting(message)).is_err() {
        return Ok(());
    }
    // accept_until takes an Fn callback, but try_wait needs mutable access.
    let running = std::cell::RefCell::new(running);
    let exited = || {
        running
            .borrow_mut()
            .as_mut()
            .is_some_and(|child| matches!(child.try_wait(), Ok(Some(_))))
    };
    let client = endpoint.accept_until(Duration::from_secs(60), || {
        cancel.load(Ordering::Acquire) || exited()
    });
    let client = client.map_err(|e| {
        if exited() {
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
    let mut refresh = Refresh::default();
    let mut had_tasks = false;
    let mut flow_version = None;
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
        interval = Duration::from_millis(if batch.paused || batch.idle { 120 } else { 33 });
        for sample in &batch.frames {
            if sample.frame <= after {
                return Err(io::Error::other("Out-of-order tick history"));
            }
            after = sample.frame;
        }
        // Coalesce fast ticks, but still capture the final change after the World
        // goes idle. A bridge pause/step needs a precise boundary immediately.
        if snapshot.is_none()
            && refresh.due(after, batch.paused, status != Some(state), Instant::now())
        {
            snapshot = Some(Box::new(client.request(Command::Snapshot)?));
        }
        if let Some(frame) = snapshot.as_deref() {
            refresh.record(frame.total_frames, Instant::now());
        }
        // Task lifetimes advance independently of ticks, even during Pause.
        let tasks = batch.tasks.is_some();
        let version = batch
            .flow
            .as_ref()
            .map(|f| (f.dropped, f.edges.iter().map(|e| e.last).max()));
        if version == flow_version
            && !tasks
            && !had_tasks
            && batch.frames.is_empty()
            && snapshot.is_none()
            && status == Some(state)
        {
            continue;
        }
        had_tasks = tasks;
        flow_version = version;
        status = Some(state);
        if tx
            .send_blocking(Update::Data(batch, snapshot, command.is_some()))
            .is_err()
        {
            return Ok(());
        }
    }
}

#[derive(Default)]
struct Refresh {
    captured: u64,
    next: Option<Instant>,
}
impl Refresh {
    fn record(&mut self, frame: u64, now: Instant) {
        self.captured = frame;
        self.next = Some(now + Duration::from_millis(150));
    }
    fn due(&self, latest: u64, paused: bool, changed: bool, now: Instant) -> bool {
        if paused {
            changed || latest > self.captured
        } else {
            latest > self.captured && self.next.is_none_or(|next| now >= next)
        }
    }
}

#[cfg(test)]
#[test]
fn coalesce_snapshots_without_losing_the_last_tick() {
    let mut refresh = Refresh::default();
    let start = Instant::now();
    refresh.record(1, start);
    assert!(!refresh.due(12, false, false, start));
    assert!(refresh.due(12, true, true, start));
    let later = start + Duration::from_secs(1);
    assert!(refresh.due(12, false, false, later));
    refresh.record(13, later);
    assert!(!refresh.due(13, false, false, later + Duration::from_secs(3)));
    assert!(refresh.due(14, true, false, later));
}

// Exercise the real worker outside GPUI's single-threaded test scheduler.
#[cfg(test)]
#[test]
fn confirmed_profile_runs_prepare_on_worker() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let manifest = root.join("Cargo.toml");
    std::fs::write(&manifest, "[workspace]\nmembers=[]\nresolver='3'\n").unwrap();
    std::fs::write(
        root.join("Warudoo.toml"),
        "[launch.demo]\nprepare=['sh','-c','echo preparation-failed >&2; exit 1']\nentry='app'\n",
    )
    .unwrap();
    let w = Arc::new(Workspace::load(root).unwrap());
    let (_session, updates) = Session::start(Some((w, PlayTarget::Profile(0))), &manifest).unwrap();
    assert!(
        matches!(updates.recv_blocking(), Ok(Update::Failed(message)) if message.contains("preparation-failed"))
    );
}
