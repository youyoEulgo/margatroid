//! Bounded, in-process debugger connection. Only the runtime thread accesses the App.
use crate::{resource::RuntimeControl, RuntimeHandle};
use sekaio_core::{App, FrameInspection};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TryRecvError, TrySendError};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const HISTORY: usize = 600;
const DETAILS: usize = 120;
// All retained traces plus 600 metric records fit in one 8 MiB message.
const DETAIL_BYTES: usize = 56 * 1024;

#[derive(Clone, Debug)]
pub struct InspectorTick {
    pub elapsed: Duration,
    pub tick: sekaio_core::TickInspection,
}

#[derive(Default)]
struct History {
    paused: bool,
    idle: bool,
    budget: Option<Duration>,
    frames: VecDeque<InspectorTick>,
}

pub struct InspectorBatch {
    pub paused: bool,
    pub idle: bool,
    pub budget: Option<Duration>,
    pub frames: Vec<InspectorTick>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InspectorCommand {
    Pause,
    Resume,
    /// Perform one normal tick, even when idle, then remain paused.
    Step,
    Snapshot,
}

#[derive(Debug)]
pub struct InspectorReply {
    pub paused: bool,
    pub frame: FrameInspection,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InspectorError {
    RuntimeUnavailable,
    AlreadyAttached,
    QueueFull,
    Disconnected,
}

struct Request {
    command: InspectorCommand,
    reply: SyncSender<InspectorReply>,
}

pub struct InspectorHandle {
    history: Arc<Mutex<History>>,
    tx: Option<SyncSender<Request>>,
    wake: SyncSender<()>,
}

impl InspectorHandle {
    /// Read completed ticks without waking the driver or inspecting the live world.
    pub fn poll(&self, after: u64) -> InspectorBatch {
        let h = self.history.lock().unwrap();
        // A caught-up poll only needs the latest frame number and status.
        let frames = match h.frames.back() {
            Some(last) if last.tick.schedule.total_frames > after => {
                let start = h
                    .frames
                    .partition_point(|f| f.tick.schedule.total_frames <= after);
                h.frames.range(start..).cloned().collect()
            }
            _ => Vec::new(),
        };
        InspectorBatch {
            paused: h.paused,
            idle: h.idle,
            budget: h.budget,
            frames,
        }
    }

    /// Submit without waiting for a frame. Wait on the returned receiver from a
    /// different thread; responses require a running AppRunExt loop.
    pub fn request(
        &self,
        command: InspectorCommand,
    ) -> Result<Receiver<InspectorReply>, InspectorError> {
        let (reply, rx) = sync_channel(1);
        self.tx
            .as_ref()
            .unwrap()
            .try_send(Request { command, reply })
            .map_err(|e| match e {
                TrySendError::Full(_) => InspectorError::QueueFull,
                TrySendError::Disconnected(_) => InspectorError::Disconnected,
            })?;
        let _ = self.wake.try_send(());
        Ok(rx)
    }
}
impl Drop for InspectorHandle {
    fn drop(&mut self) {
        // Disconnect before waking so a paused runtime cannot immediately sleep again.
        self.tx.take();
        let _ = self.wake.try_send(());
    }
}

pub trait InspectorExt {
    /// Attach after installing Runtime and before entering the loop.
    fn attach_inspector(&mut self, paused: bool) -> Result<InspectorHandle, InspectorError>;
}
impl InspectorExt for App {
    fn attach_inspector(&mut self, paused: bool) -> Result<InspectorHandle, InspectorError> {
        let wake = self
            .world()
            .get_resource::<RuntimeHandle>()
            .ok_or(InspectorError::RuntimeUnavailable)?
            .wake_sender
            .clone();
        let runtime = self
            .world_mut()
            .get_resource_mut::<RuntimeControl>()
            .ok_or(InspectorError::RuntimeUnavailable)?;
        if runtime.inspector.is_some() {
            return Err(InspectorError::AlreadyAttached);
        }
        let (tx, rx) = sync_channel(16);
        let history = Arc::new(Mutex::new(History {
            paused,
            budget: runtime.frame_duration(),
            ..Default::default()
        }));
        runtime.inspector = Some(Port {
            history: history.clone(),
            rx: Mutex::new(rx),
            paused,
        });
        Ok(InspectorHandle {
            history,
            tx: Some(tx),
            wake,
        })
    }
}

pub(crate) struct Port {
    history: Arc<Mutex<History>>,
    rx: Mutex<Receiver<Request>>,
    paused: bool,
}

impl Port {
    pub(crate) fn tick(&self, app: &mut App) {
        let start = Instant::now();
        app.tick();
        let elapsed = start.elapsed();
        let tick = app.inspect_tick(DETAIL_BYTES);
        let mut h = self.history.lock().unwrap();
        h.paused = self.paused;
        if h.frames.len() == HISTORY {
            h.frames.pop_front();
        }
        if let Some(index) = h.frames.len().checked_sub(DETAILS) {
            h.frames[index].tick.trace = None;
        }
        h.frames.push_back(InspectorTick { elapsed, tick });
    }

    pub(crate) fn set_idle(&self, idle: bool) {
        self.history.lock().unwrap().idle = idle;
    }
}

pub(crate) enum Action {
    Run,
    Retry,
    Stepped,
}

impl RuntimeControl {
    pub(crate) fn boundary(&mut self, app: &mut App, wake: &Receiver<()>) -> Action {
        let Some(port) = self.inspector.as_mut() else {
            return Action::Run;
        };
        let request = match port.rx.get_mut().unwrap().try_recv() {
            Ok(req) => req,
            Err(TryRecvError::Disconnected) => {
                self.inspector = None;
                return Action::Run;
            }
            Err(TryRecvError::Empty) if !port.paused => return Action::Run,
            Err(TryRecvError::Empty) => {
                Self::wait(wake);
                return Action::Retry;
            }
        };
        let mut action = Action::Retry;
        match request.command {
            InspectorCommand::Pause => port.paused = true,
            InspectorCommand::Resume => port.paused = false,
            InspectorCommand::Snapshot => {}
            InspectorCommand::Step => {
                port.paused = true;
                port.tick(app);
                action = Action::Stepped;
            }
        }
        port.history.lock().unwrap().paused = port.paused;
        let _ = request.reply.try_send(InspectorReply {
            paused: port.paused,
            frame: app.inspect_frame(),
        });
        action
    }
}
