#![forbid(unsafe_code)]

use std::{collections::BTreeMap, mem};

pub use ruststrike_core as model;
use ruststrike_core::{
    GameError, GameEvent, Observation, PlayerId, PlayerInput, PlayerState, Tick,
};
use ruststrike_gameplay::{Arena, Game};
use serde::{Deserialize, Serialize};

pub mod net;
mod replay;
pub mod testing;
pub use replay::{Replay, ReplayRecorder};

pub const API_VERSION: u16 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AccessMode {
    PublicMatch,
    PrivateServer,
    Offline,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capabilities {
    pub version: u16,
    pub mode: AccessMode,
    pub input: bool,
    pub events: bool,
    pub full_state: bool,
    pub snapshots: bool,
    pub step: bool,
}

pub trait GameInterface {
    fn version(&self) -> u16 {
        API_VERSION
    }
    fn capabilities(&self) -> Capabilities;
    fn observe(&self, player: PlayerId) -> Result<Observation, GameError>;
    fn submit_input(&mut self, player: PlayerId, input: PlayerInput) -> Result<(), GameError>;
    fn poll_events(&mut self) -> Vec<GameEvent>;
}

pub trait SimulationInterface {
    fn reset(&mut self, arena: Arena);
    fn step(&mut self, ticks: u32) -> Result<(), GameError>;
    fn snapshot(&self) -> WorldSnapshot;
    fn restore(&mut self, snapshot: &WorldSnapshot) -> Result<(), GameError>;
}

#[derive(Clone)]
pub struct WorldSnapshot {
    game: Game,
    queued: BTreeMap<PlayerId, PlayerInput>,
    events: Vec<GameEvent>,
}

impl WorldSnapshot {
    pub fn tick(&self) -> Tick {
        self.game.current_tick()
    }
    pub fn players(&self) -> impl Iterator<Item = PlayerState> + '_ {
        self.game.players()
    }
}

pub struct OfflineSession {
    game: Game,
    queued: BTreeMap<PlayerId, PlayerInput>,
    events: Vec<GameEvent>,
}

impl OfflineSession {
    pub fn new(arena: Arena) -> Self {
        Self::from_game(Game::new(arena))
    }

    fn from_game(game: Game) -> Self {
        Self {
            game,
            queued: BTreeMap::new(),
            events: Vec::new(),
        }
    }

    pub fn join(&mut self) -> Result<PlayerId, GameError> {
        self.game.join().ok_or(GameError::ArenaFull)
    }
    pub fn add_target(&mut self) -> Result<PlayerId, GameError> {
        self.game.join_target().ok_or(GameError::ArenaFull)
    }

    pub fn leave(&mut self, player: PlayerId) {
        self.game.leave(player);
        self.queued.remove(&player);
    }
}

impl GameInterface for OfflineSession {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            version: API_VERSION,
            mode: AccessMode::Offline,
            input: true,
            events: true,
            full_state: true,
            snapshots: true,
            step: true,
        }
    }

    fn observe(&self, player: PlayerId) -> Result<Observation, GameError> {
        self.game
            .observe(player)
            .ok_or(GameError::UnknownPlayer(player))
    }

    fn submit_input(&mut self, player: PlayerId, input: PlayerInput) -> Result<(), GameError> {
        if !self
            .game
            .players()
            .any(|state| state.id == player && !state.target)
        {
            return Err(GameError::UnknownPlayer(player));
        }
        self.queued
            .insert(player, input.validated().ok_or(GameError::InvalidInput)?);
        Ok(())
    }

    fn poll_events(&mut self) -> Vec<GameEvent> {
        mem::take(&mut self.events)
    }
}

impl SimulationInterface for OfflineSession {
    fn reset(&mut self, arena: Arena) {
        *self = Self::new(arena);
    }

    fn step(&mut self, ticks: u32) -> Result<(), GameError> {
        if ticks > 600 {
            return Err(GameError::StepLimit);
        }
        let keep_from = self.game.current_tick().saturating_sub(600);
        self.events.retain(|event| event.tick >= keep_from);
        for _ in 0..ticks {
            self.events.extend(self.game.tick(&self.queued));
        }
        Ok(())
    }

    fn snapshot(&self) -> WorldSnapshot {
        WorldSnapshot {
            game: self.game.clone(),
            queued: self.queued.clone(),
            events: self.events.clone(),
        }
    }

    fn restore(&mut self, snapshot: &WorldSnapshot) -> Result<(), GameError> {
        if self.game.arena().fingerprint() != snapshot.game.arena().fingerprint() {
            return Err(GameError::SnapshotMismatch);
        }
        self.game = snapshot.game.clone();
        self.queued.clone_from(&snapshot.queued);
        self.events.clone_from(&snapshot.events);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_snapshot_restores_inputs_events_and_future_state() {
        let mut session = OfflineSession::new(Arena::bundled());
        let player = session.join().unwrap();
        session.add_target().unwrap();
        session
            .submit_input(
                player,
                PlayerInput {
                    forward: 1.0,
                    ..PlayerInput::default()
                },
            )
            .unwrap();
        session.step(122).unwrap();
        let snapshot = session.snapshot();
        session.step(30).unwrap();
        let after = session.observe(player).unwrap();
        let events = session.poll_events();
        session.restore(&snapshot).unwrap();
        session.step(30).unwrap();
        assert_eq!(session.observe(player).unwrap(), after);
        assert_eq!(session.poll_events(), events);
    }
}
