use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use tokio::sync::{mpsc, oneshot, Notify};
use tonic::Status;
use uuid::Uuid;

use brevity_core::error::BrevityError;
use brevity_proto::machine::{
    server_frame, unary_request, ActorMeta, Revoked, RpcError, ServerFrame, StreamClose,
    StreamData, StreamExit, StreamOpen, StreamOpened, UnaryRequest, UnaryResponse,
};

#[derive(Debug)]
pub enum MachineStreamEvent {
    Opened(StreamOpened),
    Data(StreamData),
    Exit(StreamExit),
    Closed(StreamClose),
}

pub struct LiveMachineSession {
    pub session_id: Uuid,
    pub machine_id: Uuid,
    pub tx: mpsc::Sender<Result<ServerFrame, Status>>,
    pending_unary: Mutex<HashMap<u64, oneshot::Sender<UnaryResponse>>>,
    active_streams: Mutex<HashMap<u64, mpsc::Sender<MachineStreamEvent>>>,
    closed: AtomicBool,
}

impl LiveMachineSession {
    pub fn new(machine_id: Uuid, tx: mpsc::Sender<Result<ServerFrame, Status>>) -> Self {
        Self {
            session_id: Uuid::new_v4(),
            machine_id,
            tx,
            pending_unary: Mutex::new(HashMap::new()),
            active_streams: Mutex::new(HashMap::new()),
            closed: AtomicBool::new(false),
        }
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire) || self.tx.is_closed()
    }

    pub async fn send_frame(&self, frame: ServerFrame) -> Result<(), BrevityError> {
        self.tx
            .send(Ok(frame))
            .await
            .map_err(|_| BrevityError::ServiceUnavailable("machine stream closed".to_owned()))
    }

    pub fn complete_unary(&self, resp: UnaryResponse) {
        let waiter = {
            let mut guard = self.pending_unary.lock().unwrap();
            guard.remove(&resp.stream_id)
        };
        if let Some(tx) = waiter {
            let _ = tx.send(resp);
        }
    }

    pub async fn deliver_stream(&self, stream_id: u64, event: MachineStreamEvent) {
        let is_terminal = matches!(event, MachineStreamEvent::Closed(_));
        let sender = {
            let mut guard = self.active_streams.lock().unwrap();
            if is_terminal {
                guard.remove(&stream_id)
            } else {
                guard.get(&stream_id).cloned()
            }
        };
        if let Some(tx) = sender {
            let _ = tx.send(event).await;
        }
    }

    pub fn close_all(&self, reason: &str) {
        self.closed.store(true, Ordering::Release);
        {
            let mut guard = self.pending_unary.lock().unwrap();
            guard.clear();
        }
        let streams: Vec<(u64, mpsc::Sender<MachineStreamEvent>)> = {
            let mut guard = self.active_streams.lock().unwrap();
            guard.drain().collect()
        };
        for (stream_id, tx) in streams {
            let _ = tx.try_send(MachineStreamEvent::Closed(StreamClose {
                stream_id,
                error: Some(RpcError {
                    status_code: 503,
                    code: "machine_offline".to_owned(),
                    errno: 0,
                    message: reason.to_owned(),
                }),
            }));
        }
    }
}

#[derive(Clone, Default)]
pub struct MachineRegistry {
    sessions: Arc<RwLock<HashMap<Uuid, Arc<LiveMachineSession>>>>,
    waiters: Arc<RwLock<HashMap<Uuid, Arc<Notify>>>>,
    next_stream_id: Arc<AtomicU64>,
}

impl MachineRegistry {
    pub fn new() -> Self {
        Self {
            sessions: Arc::new(RwLock::new(HashMap::new())),
            waiters: Arc::new(RwLock::new(HashMap::new())),
            next_stream_id: Arc::new(AtomicU64::new(1)),
        }
    }

    pub fn next_stream_id(&self) -> u64 {
        self.next_stream_id.fetch_add(1, Ordering::Relaxed).max(1)
    }

    pub fn register(
        &self,
        machine_id: Uuid,
        tx: mpsc::Sender<Result<ServerFrame, Status>>,
    ) -> Arc<LiveMachineSession> {
        let session = Arc::new(LiveMachineSession::new(machine_id, tx));
        let replaced = {
            let mut guard = self.sessions.write().unwrap();
            guard.insert(machine_id, session.clone())
        };
        if let Some(old) = replaced {
            let _ = old
                .tx
                .try_send(Err(Status::aborted("replaced by reconnect")));
            old.close_all("replaced by new machine connection");
        }
        let notify = {
            let guard = self.waiters.read().unwrap();
            guard.get(&machine_id).cloned()
        };
        if let Some(n) = notify {
            n.notify_waiters();
        }
        session
    }

    pub fn unregister_if_current(&self, machine_id: Uuid, session_id: Uuid) -> bool {
        let mut guard = self.sessions.write().unwrap();
        if let Some(current) = guard.get(&machine_id) {
            if current.session_id == session_id {
                guard.remove(&machine_id);
                return true;
            }
        }
        false
    }

    pub fn disconnect(&self, machine_id: Uuid, reason: &str) {
        let removed = {
            let mut guard = self.sessions.write().unwrap();
            guard.remove(&machine_id)
        };
        if let Some(session) = removed {
            let _ = session.tx.try_send(Ok(ServerFrame {
                body: Some(server_frame::Body::Revoked(Revoked {
                    reason: reason.to_owned(),
                })),
            }));
            session.close_all(reason);
        }
    }

    pub fn get(&self, machine_id: Uuid) -> Option<Arc<LiveMachineSession>> {
        let guard = self.sessions.read().unwrap();
        guard.get(&machine_id).filter(|s| !s.is_closed()).cloned()
    }

    pub async fn wait_online(
        &self,
        machine_id: Uuid,
        wait_secs: u64,
    ) -> Option<Arc<LiveMachineSession>> {
        if let Some(sess) = self.get(machine_id) {
            return Some(sess);
        }
        if wait_secs == 0 {
            return None;
        }
        let notify = {
            let mut guard = self.waiters.write().unwrap();
            guard
                .entry(machine_id)
                .or_insert_with(|| Arc::new(Notify::new()))
                .clone()
        };
        let deadline = tokio::time::Instant::now() + Duration::from_secs(wait_secs.min(30));
        loop {
            let notified = notify.notified();
            if let Some(sess) = self.get(machine_id) {
                return Some(sess);
            }
            if tokio::time::timeout_at(deadline, notified).await.is_err() {
                return self.get(machine_id);
            }
        }
    }

    pub async fn call_unary(
        &self,
        session: &LiveMachineSession,
        actor: ActorMeta,
        payload: unary_request::Payload,
        timeout: Duration,
    ) -> Result<UnaryResponse, BrevityError> {
        let stream_id = self.next_stream_id();
        let (tx, rx) = oneshot::channel();
        {
            let mut guard = session.pending_unary.lock().unwrap();
            guard.insert(stream_id, tx);
        }
        let frame = ServerFrame {
            body: Some(server_frame::Body::UnaryRequest(UnaryRequest {
                stream_id,
                actor: Some(actor),
                payload: Some(payload),
            })),
        };
        if let Err(err) = session.send_frame(frame).await {
            let mut guard = session.pending_unary.lock().unwrap();
            guard.remove(&stream_id);
            return Err(err);
        }
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(resp)) => Ok(resp),
            Ok(Err(_)) => Err(BrevityError::ServiceUnavailable(
                "machine disconnected before replying".to_owned(),
            )),
            Err(_) => {
                {
                    let mut guard = session.pending_unary.lock().unwrap();
                    guard.remove(&stream_id);
                }
                let _ = session.tx.try_send(Ok(ServerFrame {
                    body: Some(server_frame::Body::StreamClose(StreamClose {
                        stream_id,
                        error: Some(RpcError {
                            status_code: 504,
                            code: "machine_timeout".to_owned(),
                            errno: 0,
                            message: "request timed out".to_owned(),
                        }),
                    })),
                }));
                Err(BrevityError::GatewayTimeout(
                    "machine request timed out".to_owned(),
                ))
            }
        }
    }

    pub async fn open_stream(
        &self,
        session: &LiveMachineSession,
        open: StreamOpen,
    ) -> Result<(u64, mpsc::Receiver<MachineStreamEvent>), BrevityError> {
        let stream_id = open.stream_id;
        let (tx, rx) = mpsc::channel(32);
        {
            let mut guard = session.active_streams.lock().unwrap();
            guard.insert(stream_id, tx);
        }
        let frame = ServerFrame {
            body: Some(server_frame::Body::StreamOpen(open)),
        };
        if let Err(err) = session.send_frame(frame).await {
            let mut guard = session.active_streams.lock().unwrap();
            guard.remove(&stream_id);
            return Err(err);
        }
        Ok((stream_id, rx))
    }

    pub fn close_stream(&self, session: &LiveMachineSession, stream_id: u64, reason: Option<&str>) {
        {
            let mut guard = session.active_streams.lock().unwrap();
            guard.remove(&stream_id);
        }
        let error = reason.map(|msg| RpcError {
            status_code: 0,
            code: "closed".to_owned(),
            errno: 0,
            message: msg.to_owned(),
        });
        let _ = session.tx.try_send(Ok(ServerFrame {
            body: Some(server_frame::Body::StreamClose(StreamClose {
                stream_id,
                error,
            })),
        }));
    }
}
