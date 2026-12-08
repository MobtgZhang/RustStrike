//! RustStrike's online player SDK and authoritative dedicated server.
//!
//! Each TCP frame starts with a four-byte big-endian JSON byte count. Clients
//! send a versioned discovery request or a player hello with the map fingerprint.
//! The default bind address is loopback. The plaintext player service is intended
//! for loopback or trusted LANs. Discovery is open in both modes. Public matches
//! accept any compatible player, and private matches require a shared player
//! token for join and rejoin. Anyone able to observe the traffic can read and
//! reuse player and rejoin tokens. The protocol has no remote administration interface.

mod client;
mod server;
mod wire;

pub use client::{OnlineClient, discover};
pub use server::{DedicatedServer, PlayerTraffic, ServerConfig, ServerMetrics};

use std::fmt;
use std::io;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};

use ruststrike_core::{GameEvent, Observation, PlayerId};
use ruststrike_gameplay::MatchRules;
use serde::{Deserialize, Serialize};
use subtle::ConstantTimeEq;
use uuid::Uuid;

pub const PROTOCOL_VERSION: u16 = 1;
pub const DEFAULT_LISTEN: SocketAddr = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 4000));

#[derive(Debug, Default, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServerMode {
    #[default]
    Public,
    Private,
}

/// Pre-shared player credential for private matches. Supply a high-entropy value
/// and distribute it out of band. The connection transmits it in plaintext.
#[derive(Clone, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct PlayerToken(String);

impl PlayerToken {
    pub fn new(token: impl Into<String>) -> Result<Self, InvalidPlayerToken> {
        Self::try_from(token.into())
    }

    pub(super) fn matches(&self, other: &Self) -> bool {
        bool::from(self.0.as_bytes().ct_eq(other.0.as_bytes()))
    }
}

impl TryFrom<String> for PlayerToken {
    type Error = InvalidPlayerToken;

    fn try_from(token: String) -> Result<Self, Self::Error> {
        if token.trim().is_empty() || token.len() > 256 {
            return Err(InvalidPlayerToken);
        }
        Ok(Self(token))
    }
}

impl fmt::Debug for PlayerToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("PlayerToken([redacted])")
    }
}

#[derive(Debug)]
pub struct InvalidPlayerToken;

impl fmt::Display for InvalidPlayerToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("player token must be nonblank and at most 256 bytes")
    }
}

impl std::error::Error for InvalidPlayerToken {}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Capabilities {
    pub protocol_version: u16,
    pub map_fingerprint: String,
    pub tick_hz: u32,
    #[serde(default)]
    pub mode: ServerMode,
    #[serde(default)]
    pub rules: MatchRules,
    pub supported_roles: Vec<String>,
    /// Spawn slots, including any reserved for detached sessions.
    pub max_players: usize,
    /// Includes handshakes and discovery sockets in addition to active players.
    pub max_connections: usize,
    pub max_client_frame_bytes: usize,
    pub max_server_frame_bytes: usize,
    pub idle_timeout_ms: u64,
    pub rejoin_window_ms: u64,
}

/// Bearer token for resuming a detached player on the same server.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RejoinToken(String);

impl RejoinToken {
    fn generate() -> Self {
        Self(Uuid::new_v4().to_string())
    }

    pub(super) fn matches(&self, other: &Self) -> bool {
        bool::from(self.0.as_bytes().ct_eq(other.0.as_bytes()))
    }
}

impl fmt::Debug for RejoinToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("RejoinToken([redacted])")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionInfo {
    pub player_id: PlayerId,
    pub rejoin_token: RejoinToken,
    pub capabilities: Capabilities,
    /// Acknowledged sequence when this connection was established.
    pub ack_sequence: u64,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Snapshot {
    pub observation: Observation,
    /// Highest input sequence incorporated by the simulation. Zero means none.
    pub ack_sequence: u64,
    /// Visible events since the previous delivery on this connection.
    pub events: Vec<GameEvent>,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RejectReason {
    UnsupportedVersion,
    MapMismatch,
    UnauthorizedRole,
    InvalidPlayerToken,
    InvalidRejoinToken,
    SessionActive,
    ServerFull,
    ExpectedHandshake,
}

impl fmt::Display for RejectReason {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::UnsupportedVersion => "unsupported protocol version",
            Self::MapMismatch => "map fingerprint mismatch",
            Self::UnauthorizedRole => "unauthorized connection role",
            Self::InvalidPlayerToken => "missing or incorrect player token",
            Self::InvalidRejoinToken => "unknown or expired rejoin token",
            Self::SessionActive => "player session already connected",
            Self::ServerFull => "server is full",
            Self::ExpectedHandshake => "expected a handshake",
        })
    }
}

#[derive(Debug)]
pub enum NetError {
    Io(io::Error),
    Rejected(RejectReason),
    Protocol(String),
    Disconnected(String),
    InvalidInput,
    InputQueueFull,
    SequenceExhausted,
}

impl fmt::Display for NetError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "network I/O failed: {error}"),
            Self::Rejected(reason) => write!(formatter, "server rejected connection: {reason}"),
            Self::Protocol(reason) => write!(formatter, "protocol error: {reason}"),
            Self::Disconnected(reason) => write!(formatter, "disconnected: {reason}"),
            Self::InvalidInput => formatter.write_str("invalid player input"),
            Self::InputQueueFull => formatter.write_str("outgoing input queue is full"),
            Self::SequenceExhausted => formatter.write_str("input sequence exhausted"),
        }
    }
}

impl std::error::Error for NetError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for NetError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}
