use crate::{AgentError, AgentErrorKind};
use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OperationMode {
    Serial,
    Concurrent,
}

type Wake = Box<dyn FnOnce() + Send + Sync>;

#[derive(Default)]
struct State {
    closed: bool,
    serial: bool,
    pending: VecDeque<String>,
    entries: BTreeMap<String, Entry>,
    failure: Option<AgentError>,
}
struct Entry {
    identity: std::sync::Weak<dyn std::any::Any + Send + Sync>,
    mode: Option<OperationMode>,
    wake: Option<Wake>,
}
#[derive(Default)]
struct Inner {
    state: Mutex<State>,
    cancel: CancellationToken,
    changed: Notify,
}
#[derive(Default, Clone)]
pub struct AgentQueue(Arc<Inner>);

#[must_use]
pub struct OperationPermit {
    queue: AgentQueue,
    id: String,
    settled: bool,
}

impl AgentQueue {
    pub fn admit<T: Send + Sync + 'static>(
        &self,
        id: &str,
        identity: &Arc<T>,
    ) -> Result<OperationPermit, AgentError> {
        let mut state = self.0.state.lock().unwrap();
        if state.closed {
            return Err(AgentError::new(
                AgentErrorKind::StateRejected,
                "Agent queue is closed",
            ));
        }
        if id.trim().is_empty() || state.entries.contains_key(id) {
            return Err(AgentError::new(
                AgentErrorKind::InvalidRequest,
                "empty or duplicate operation id",
            ));
        }
        let identity = Arc::downgrade(identity);
        state.pending.push_back(id.to_owned());
        state.entries.insert(
            id.to_owned(),
            Entry {
                identity,
                mode: None,
                wake: None,
            },
        );
        Ok(OperationPermit {
            queue: self.clone(),
            id: id.to_owned(),
            settled: false,
        })
    }
    pub fn owns<T: Send + Sync + 'static>(&self, id: &str, identity: &Arc<T>) -> bool {
        let state = self.0.state.lock().unwrap();
        !state.closed
            && state.entries.get(id).is_some_and(|e| {
                e.mode.is_some() && std::ptr::addr_eq(e.identity.as_ptr(), Arc::as_ptr(identity))
            })
    }
    pub fn close(&self) {
        self.0.state.lock().unwrap().closed = true;
        self.0.cancel.cancel();
    }
    pub fn pending(&self) -> usize {
        self.0.state.lock().unwrap().pending.len()
    }
    pub fn active(&self) -> usize {
        let state = self.0.state.lock().unwrap();
        state.entries.len() - state.pending.len()
    }
    pub fn is_serial(&self) -> bool {
        self.0.state.lock().unwrap().serial
    }
    pub async fn drain(&self) -> Result<(), AgentError> {
        loop {
            let changed = self.0.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            {
                let state = self.0.state.lock().unwrap();
                if state.entries.is_empty() {
                    return state.failure.clone().map_or(Ok(()), Err);
                }
            }
            changed.await;
        }
    }
}

impl State {
    fn next_wake(&mut self) -> Option<Wake> {
        if self.serial {
            return None;
        }
        self.entries.get_mut(self.pending.front()?)?.wake.take()
    }
}

impl OperationPermit {
    pub fn cancel_token(&self) -> CancellationToken {
        self.queue.0.cancel.child_token()
    }
    /// Test and register the wakeup under one lock. A concurrent operation
    /// releases the next ticket immediately, but still participates in drain.
    pub fn try_start(
        &mut self,
        mode: OperationMode,
        wake: impl FnOnce() + Send + Sync + 'static,
    ) -> bool {
        let mut state = self.queue.0.state.lock().unwrap();
        if state.entries[&self.id].mode.is_some() {
            return false;
        }
        if state.serial || state.pending.front() != Some(&self.id) {
            let old = state
                .entries
                .get_mut(&self.id)
                .unwrap()
                .wake
                .replace(Box::new(wake));
            drop(state);
            drop(old);
            return false;
        }
        state.pending.pop_front();
        state.serial = mode == OperationMode::Serial;
        state.entries.get_mut(&self.id).unwrap().mode = Some(mode);
        let next = state.next_wake();
        drop(state);
        if let Some(wake) = next {
            wake();
        }
        true
    }
    /// Preparation has fixed all mutable inputs. Keep this operation active for
    /// cancellation and drain, but let the next ticket enter the serial lane.
    pub fn allow_concurrent(&mut self) {
        let mut state = self.queue.0.state.lock().unwrap();
        let entry = state.entries.get_mut(&self.id).expect("live permit");
        assert_eq!(entry.mode, Some(OperationMode::Serial));
        entry.mode = Some(OperationMode::Concurrent);
        state.serial = false;
        let next = state.next_wake();
        drop(state);
        if let Some(wake) = next {
            wake();
        }
    }
    pub fn finish(mut self, failure: Option<AgentError>) {
        self.release(failure);
    }
    fn release(&mut self, failure: Option<AgentError>) {
        self.settled = true;
        let mut state = self.queue.0.state.lock().unwrap();
        let entry = state.entries.remove(&self.id).unwrap();
        match entry.mode {
            Some(OperationMode::Serial) => state.serial = false,
            Some(OperationMode::Concurrent) => (),
            None => state.pending.retain(|id| id != &self.id),
        }
        if state.failure.is_none() {
            state.failure = failure;
        }
        let next = state.next_wake();
        let idle = state.entries.is_empty();
        drop(state);
        if idle {
            self.queue.0.changed.notify_waiters();
        }
        if let Some(wake) = next {
            wake();
        }
    }
}
impl Drop for OperationPermit {
    fn drop(&mut self) {
        if !self.settled {
            self.release(Some(AgentError::new(
                AgentErrorKind::CleanupFailed,
                "operation dropped without completion",
            )));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test]
    async fn mixed_fifo_and_close_keep_active_operations_accounted_for() {
        let queue = AgentQueue::default();
        let identity = Arc::new(());
        let mut first = queue.admit("first", &identity).unwrap();
        let mut second = queue.admit("second", &identity).unwrap();
        let mut third = queue.admit("third", &identity).unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let wake = || {
            let calls = calls.clone();
            move || {
                calls.fetch_add(1, Ordering::SeqCst);
            }
        };
        assert!(!third.try_start(OperationMode::Serial, wake()));
        assert!(first.try_start(OperationMode::Serial, wake()));
        assert!(!second.try_start(OperationMode::Concurrent, wake()));
        assert!(queue.owns("first", &identity));
        assert!(!queue.owns("first", &Arc::new(())));
        assert!(queue.admit("second", &identity).is_err());
        first.finish(None);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(second.try_start(OperationMode::Concurrent, wake()));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert!(third.try_start(OperationMode::Serial, wake()));
        assert_eq!(queue.active(), 2);
        let token = second.cancel_token();
        queue.close();
        assert!(token.is_cancelled());
        assert!(!queue.owns("second", &identity));
        assert!(queue.admit("new", &identity).is_err());
        third.finish(None);
        assert_eq!(queue.active(), 1);
        second.finish(None);
        queue.drain().await.unwrap();
    }

    #[tokio::test]
    async fn abandoned_permit_records_failure_and_releases_serial_lane() {
        let queue = AgentQueue::default();
        let mut first = queue.admit("a", &Arc::new(())).unwrap();
        assert!(first.try_start(OperationMode::Serial, || {}));
        let mut second = queue.admit("b", &Arc::new(())).unwrap();
        drop(first);
        assert!(second.try_start(OperationMode::Serial, || {}));
        second.finish(None);
        assert_eq!(
            queue.drain().await.unwrap_err().kind,
            AgentErrorKind::CleanupFailed
        );
    }
}
