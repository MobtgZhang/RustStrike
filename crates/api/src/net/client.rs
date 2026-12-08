use std::net::{SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use ruststrike_core::PlayerInput;

use super::wire::{
    BATCH_LIMIT, CLIENT_FRAME_LIMIT, ClientMessage, EVENT_LIMIT, POLL_INTERVAL, SERVER_FRAME_LIMIT,
    ServerMessage, Transport,
};
use super::{
    Capabilities, NetError, PROTOCOL_VERSION, PlayerToken, RejoinToken, SessionInfo, Snapshot,
};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const INPUT_QUEUE_LIMIT: usize = 16;

/// Queries the version, map fingerprint, and connection limits without joining.
pub fn discover(addr: SocketAddr) -> Result<Capabilities, NetError> {
    match exchange(addr, ClientMessage::Discover)?.1 {
        ServerMessage::Capabilities(capabilities) => Ok(capabilities),
        _ => Err(NetError::Protocol("expected server capabilities".into())),
    }
}

/// Owns a player connection. The handshake has a deadline, then a background
/// worker handles socket I/O and keepalives. Input and snapshot polling are
/// bounded and suitable for a frame loop.
pub struct OnlineClient {
    session: SessionInfo,
    next_sequence: u64,
    input: SyncSender<ClientMessage>,
    shared: Arc<Shared>,
    worker: Option<JoinHandle<()>>,
}

impl OnlineClient {
    pub fn connect(addr: SocketAddr, map_fingerprint: impl Into<String>) -> Result<Self, NetError> {
        Self::join(addr, map_fingerprint.into(), None, None)
    }

    /// Joins a private match with its shared player credential.
    pub fn connect_private(
        addr: SocketAddr,
        map_fingerprint: impl Into<String>,
        player_token: &PlayerToken,
    ) -> Result<Self, NetError> {
        Self::join(
            addr,
            map_fingerprint.into(),
            None,
            Some(player_token.clone()),
        )
    }

    /// Resumes the same player while its detached session is still reserved.
    /// The server preserves the acknowledged sequence and discards any inputs
    /// it had yet to apply when the old connection closed.
    pub fn rejoin(
        addr: SocketAddr,
        map_fingerprint: impl Into<String>,
        token: RejoinToken,
    ) -> Result<Self, NetError> {
        Self::join(addr, map_fingerprint.into(), Some(token), None)
    }

    /// Resumes a private session using both the rejoin token and the shared player credential.
    pub fn rejoin_private(
        addr: SocketAddr,
        map_fingerprint: impl Into<String>,
        rejoin_token: RejoinToken,
        player_token: &PlayerToken,
    ) -> Result<Self, NetError> {
        Self::join(
            addr,
            map_fingerprint.into(),
            Some(rejoin_token),
            Some(player_token.clone()),
        )
    }

    fn join(
        addr: SocketAddr,
        map_fingerprint: String,
        rejoin_token: Option<RejoinToken>,
        player_token: Option<PlayerToken>,
    ) -> Result<Self, NetError> {
        let (transport, response) = exchange(
            addr,
            ClientMessage::Hello {
                role: "player".into(),
                map_fingerprint,
                rejoin_token,
                player_token,
            },
        )?;
        let ServerMessage::Welcome(session) = response else {
            return Err(NetError::Protocol("expected a player session".into()));
        };
        let next_sequence = session.ack_sequence;
        let timeout = Duration::from_millis(session.capabilities.idle_timeout_ms.clamp(1, 60_000));
        let (input, receiver) = mpsc::sync_channel(INPUT_QUEUE_LIMIT);
        let shared = Arc::new(Shared::default());
        let worker_shared = Arc::clone(&shared);
        let worker = thread::Builder::new()
            .name("ruststrike-client".into())
            .spawn(move || {
                if let Err(error) = drive(transport, &receiver, &worker_shared, timeout) {
                    worker_shared.inbox().error = Some(error.to_string());
                }
            })?;
        Ok(Self {
            session,
            next_sequence,
            input,
            shared,
            worker: Some(worker),
        })
    }

    pub fn session(&self) -> &SessionInfo {
        &self.session
    }

    pub fn rejoin_token(&self) -> RejoinToken {
        self.session.rejoin_token.clone()
    }

    /// Enqueues an input and returns its sequence for comparison with snapshot
    /// acknowledgments. Inputs older than the most recent input received in a
    /// simulation tick can be superseded.
    pub fn send_input(&mut self, input: PlayerInput) -> Result<u64, NetError> {
        let input = input.validated().ok_or(NetError::InvalidInput)?;
        let sequence = self
            .next_sequence
            .checked_add(1)
            .ok_or(NetError::SequenceExhausted)?;
        match self
            .input
            .try_send(ClientMessage::Input { sequence, input })
        {
            Ok(()) => {
                self.next_sequence = sequence;
                if let Some(worker) = &self.worker {
                    worker.thread().unpark();
                }
                Ok(sequence)
            }
            Err(TrySendError::Full(_)) => Err(NetError::InputQueueFull),
            Err(TrySendError::Disconnected(_)) => Err(NetError::Disconnected(
                self.shared
                    .inbox()
                    .error
                    .clone()
                    .unwrap_or_else(|| "client worker stopped".into()),
            )),
        }
    }

    /// Returns the latest available observation and its pending events. Poll
    /// regularly to drain events. After the final snapshot, a lost connection
    /// is reported as an error.
    pub fn poll(&self) -> Result<Option<Snapshot>, NetError> {
        let mut inbox = self.shared.inbox();
        if let Some(snapshot) = inbox.snapshot.take() {
            return Ok(Some(snapshot));
        }
        match &inbox.error {
            Some(error) => Err(NetError::Disconnected(error.clone())),
            None => Ok(None),
        }
    }
}

impl Drop for OnlineClient {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take() {
            worker.thread().unpark();
            let _ = worker.join();
        }
    }
}

#[derive(Default)]
struct Inbox {
    snapshot: Option<Snapshot>,
    error: Option<String>,
}

#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    inbox: Mutex<Inbox>,
}

impl Shared {
    fn inbox(&self) -> MutexGuard<'_, Inbox> {
        self.inbox
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn publish(&self, mut snapshot: Snapshot) -> Result<(), NetError> {
        let mut inbox = self.inbox();
        let pending = inbox
            .snapshot
            .as_ref()
            .map_or(0, |previous| previous.events.len());
        if pending + snapshot.events.len() > EVENT_LIMIT {
            return Err(NetError::Protocol(
                "snapshot events exceeded the client backlog".into(),
            ));
        }
        if let Some(mut previous) = inbox.snapshot.take() {
            previous.events.append(&mut snapshot.events);
            snapshot.events = previous.events;
        }
        inbox.snapshot = Some(snapshot);
        Ok(())
    }
}

fn exchange(
    addr: SocketAddr,
    message: ClientMessage,
) -> Result<(Transport, ServerMessage), NetError> {
    let socket = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT)?;
    let mut transport = Transport::new(socket, SERVER_FRAME_LIMIT, CLIENT_FRAME_LIMIT)?;
    let start = Instant::now();
    transport.queue(message, start)?;

    while start.elapsed() < CONNECT_TIMEOUT {
        transport.flush()?;
        if let Some(envelope) = transport.receive::<ServerMessage>()? {
            if let ServerMessage::Rejected { reason } = envelope.message {
                return Err(NetError::Rejected(reason));
            }
            if envelope.version != PROTOCOL_VERSION {
                return Err(NetError::Protocol(
                    "incompatible server protocol version".into(),
                ));
            }
            return Ok((transport, envelope.message));
        }
        thread::sleep(POLL_INTERVAL);
    }
    Err(NetError::Io(std::io::Error::new(
        std::io::ErrorKind::TimedOut,
        "server handshake timed out",
    )))
}

fn drive(
    mut transport: Transport,
    inputs: &Receiver<ClientMessage>,
    shared: &Shared,
    timeout: Duration,
) -> Result<(), NetError> {
    let mut last_receive = Instant::now();
    let mut last_send = last_receive;
    let heartbeat = timeout / 3;

    while !shared.stop.load(Ordering::Relaxed) {
        let now = Instant::now();
        if now.duration_since(last_receive) >= timeout {
            return Err(NetError::Disconnected("server timed out".into()));
        }
        if transport
            .output_started
            .is_some_and(|start| now.duration_since(start) >= timeout)
        {
            return Err(NetError::Disconnected("outgoing socket timed out".into()));
        }
        for _ in 0..BATCH_LIMIT {
            let Some(envelope) = transport.receive::<ServerMessage>()? else {
                break;
            };
            if envelope.version != PROTOCOL_VERSION {
                return Err(NetError::Protocol("server protocol version changed".into()));
            }
            let ServerMessage::Snapshot(snapshot) = envelope.message else {
                return Err(NetError::Protocol("expected a snapshot".into()));
            };
            shared.publish(snapshot)?;
            last_receive = now;
        }

        for _ in 0..BATCH_LIMIT {
            if transport.output_started.is_none() {
                if let Ok(input) = inputs.try_recv() {
                    transport.queue(input, now)?;
                } else if now.duration_since(last_send) >= heartbeat {
                    transport.queue(ClientMessage::Keepalive, now)?;
                } else {
                    break;
                }
            }
            transport.flush()?;
            if transport.output_started.is_some() {
                break;
            }
            last_send = now;
        }
        thread::park_timeout(POLL_INTERVAL);
    }
    Ok(())
}
