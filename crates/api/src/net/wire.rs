use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

use ruststrike_core::PlayerInput;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::{
    Capabilities, NetError, PROTOCOL_VERSION, PlayerToken, RejectReason, RejoinToken, SessionInfo,
    Snapshot,
};

pub(super) const CLIENT_FRAME_LIMIT: usize = 4 * 1024;
pub(super) const SERVER_FRAME_LIMIT: usize = 256 * 1024;
pub(super) const EVENT_LIMIT: usize = 256;
pub(super) const BATCH_LIMIT: usize = 8;
pub(super) const POLL_INTERVAL: Duration = Duration::from_millis(2);

#[derive(Serialize, Deserialize)]
pub(super) struct Envelope<Message> {
    pub version: u16,
    #[serde(flatten)]
    pub message: Message,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum ClientMessage {
    Discover,
    Hello {
        role: String,
        map_fingerprint: String,
        rejoin_token: Option<RejoinToken>,
        #[serde(skip_serializing_if = "Option::is_none")]
        player_token: Option<PlayerToken>,
    },
    Input {
        sequence: u64,
        input: PlayerInput,
    },
    Keepalive,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum ServerMessage {
    Capabilities(Capabilities),
    Welcome(SessionInfo),
    Rejected { reason: RejectReason },
    Snapshot(Snapshot),
}

#[derive(Default)]
pub(super) struct Traffic {
    pub bytes_read: u64,
    pub bytes_written: u64,
    pub frames_read: u64,
    pub frames_written: u64,
    pub max_snapshot_bytes: usize,
}

pub(super) struct Transport {
    stream: TcpStream,
    header: [u8; 4],
    header_read: usize,
    payload: Vec<u8>,
    payload_read: usize,
    read_limit: usize,
    write_limit: usize,
    output: Vec<u8>,
    output_written: usize,
    pub output_started: Option<Instant>,
    pub traffic: Traffic,
}

impl Transport {
    pub fn new(stream: TcpStream, read_limit: usize, write_limit: usize) -> io::Result<Self> {
        stream.set_nonblocking(true)?;
        stream.set_nodelay(true)?;
        Ok(Self {
            stream,
            header: [0; 4],
            header_read: 0,
            payload: Vec::new(),
            payload_read: 0,
            read_limit,
            write_limit,
            output: Vec::new(),
            output_written: 0,
            output_started: None,
            traffic: Traffic::default(),
        })
    }

    pub fn receive<Message: DeserializeOwned>(
        &mut self,
    ) -> Result<Option<Envelope<Message>>, NetError> {
        if self.header_read < self.header.len() {
            let count = read_some(&mut self.stream, &mut self.header[self.header_read..])?;
            self.header_read += count;
            self.traffic.bytes_read += count as u64;
            if self.header_read < self.header.len() {
                return Ok(None);
            }

            let length = u32::from_be_bytes(self.header) as usize;
            if length == 0 || length > self.read_limit {
                return Err(NetError::Protocol("invalid frame length".into()));
            }
            self.payload.resize(length, 0);
        }

        let count = read_some(&mut self.stream, &mut self.payload[self.payload_read..])?;
        self.payload_read += count;
        self.traffic.bytes_read += count as u64;
        if self.payload_read < self.payload.len() {
            return Ok(None);
        }

        self.header_read = 0;
        self.payload_read = 0;
        self.traffic.frames_read += 1;
        let message = serde_json::from_slice(&self.payload)
            .map_err(|_| NetError::Protocol("invalid JSON message".into()))?;
        Ok(Some(message))
    }

    pub fn queue<Message: Serialize>(
        &mut self,
        message: Message,
        now: Instant,
    ) -> Result<(), NetError> {
        debug_assert!(self.output_started.is_none());
        self.output.clear();
        self.output.extend_from_slice(&[0; 4]);
        let writer = LimitedWriter {
            bytes: &mut self.output,
            remaining: self.write_limit,
        };
        serde_json::to_writer(
            writer,
            &Envelope {
                version: PROTOCOL_VERSION,
                message,
            },
        )
        .map_err(|error| NetError::Protocol(format!("could not encode frame: {error}")))?;
        let length = (self.output.len() - 4) as u32;
        self.output[..4].copy_from_slice(&length.to_be_bytes());
        self.output_started = Some(now);
        self.output_written = 0;
        Ok(())
    }

    pub fn flush(&mut self) -> Result<(), NetError> {
        if self.output_started.is_none() {
            return Ok(());
        }

        match self.stream.write(&self.output[self.output_written..]) {
            Ok(0) => Err(NetError::Disconnected("socket closed while writing".into())),
            Ok(count) => {
                self.output_written += count;
                self.traffic.bytes_written += count as u64;
                if self.output_written == self.output.len() {
                    self.output_started = None;
                    self.traffic.frames_written += 1;
                }
                Ok(())
            }
            Err(error) if retryable(&error) => Ok(()),
            Err(error) => Err(error.into()),
        }
    }

    pub fn queued_payload_bytes(&self) -> usize {
        self.output.len() - self.header.len()
    }
}

fn read_some(stream: &mut TcpStream, output: &mut [u8]) -> Result<usize, NetError> {
    match stream.read(output) {
        Ok(0) => Err(NetError::Disconnected("peer closed the connection".into())),
        Ok(count) => Ok(count),
        Err(error) if retryable(&error) => Ok(0),
        Err(error) => Err(error.into()),
    }
}

fn retryable(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
    )
}

struct LimitedWriter<'buffer> {
    bytes: &'buffer mut Vec<u8>,
    remaining: usize,
}

impl Write for LimitedWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.remaining {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "frame exceeds size limit",
            ));
        }
        self.bytes.extend_from_slice(bytes);
        self.remaining -= bytes.len();
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
