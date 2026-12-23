use std::{
    collections::BTreeMap,
    fs::{File, OpenOptions},
    io::{BufRead, BufReader, BufWriter, Read, Write},
    path::Path,
    sync::mpsc::{self, SyncSender, TrySendError},
    thread::{self, JoinHandle},
};

use anyhow::{Context, Result, bail, ensure};
use ruststrike_core::{
    GameEvent, Observation, PlayerId, PlayerInput, PlayerState, RULES_VERSION, TICK_HZ, Tick,
};
use ruststrike_gameplay::{Arena, DEFAULT_SEED, Game, MatchRules};
use serde::{Deserialize, Serialize};

use crate::OfflineSession;

const FORMAT_VERSION: u16 = 1;
const RELAY_FORMAT_VERSION: u16 = 2;
const REQUISITION_FORMAT_VERSION: u16 = 3;
const COOPERATIVE_FORMAT_VERSION: u16 = 4;

fn format_for(rules: MatchRules) -> u16 {
    if rules.cooperative {
        COOPERATIVE_FORMAT_VERSION
    } else if rules.requisition {
        REQUISITION_FORMAT_VERSION
    } else if rules.relay_control {
        RELAY_FORMAT_VERSION
    } else {
        FORMAT_VERSION
    }
}
const CHECKPOINT_INTERVAL: Tick = 600;
const MAX_LINE_BYTES: u64 = 128 * 1024;
const MAX_REPLAY_BYTES: u64 = 64 * 1024 * 1024;
const MAX_RECORDS: usize = 216_000;

#[derive(Serialize, Deserialize)]
#[serde(tag = "record", rename_all = "snake_case", deny_unknown_fields)]
enum Record {
    Header {
        format: u16,
        rules_version: u16,
        tick_hz: u32,
        map: String,
        rules: MatchRules,
        seed: u64,
    },
    Join {
        player: PlayerId,
        #[serde(default)]
        target: bool,
    },
    Leave {
        player: PlayerId,
    },
    RelayPresence {
        player: PlayerId,
        present: bool,
    },
    Tick {
        tick: Tick,
        inputs: Vec<(PlayerId, PlayerInput)>,
        events: Vec<GameEvent>,
        checkpoint: Option<String>,
    },
    End {
        tick: Tick,
    },
}

pub struct ReplayRecorder {
    writer: SyncSender<Record>,
    worker: JoinHandle<Result<()>>,
    last_tick: Tick,
    wait_for_writer: bool,
}

impl ReplayRecorder {
    pub fn create(path: &Path, arena: &Arena) -> Result<Self> {
        Self::create_with_rules(path, arena, MatchRules::default(), DEFAULT_SEED)
    }

    pub fn create_with_rules(
        path: &Path,
        arena: &Arena,
        rules: MatchRules,
        seed: u64,
    ) -> Result<Self> {
        Self::open_writer(path, arena, rules, seed, false)
    }

    /// Creates an offline recorder that waits for the writer when its queue fills.
    pub fn create_offline(
        path: &Path,
        arena: &Arena,
        rules: MatchRules,
        seed: u64,
    ) -> Result<Self> {
        Self::open_writer(path, arena, rules, seed, true)
    }

    fn open_writer(
        path: &Path,
        arena: &Arena,
        rules: MatchRules,
        seed: u64,
        wait_for_writer: bool,
    ) -> Result<Self> {
        ensure!(rules.is_valid(), "invalid replay match rules");
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options
            .open(path)
            .with_context(|| format!("create replay {}", path.display()))?;
        let (writer, reader) = mpsc::sync_channel(256);
        let worker = thread::Builder::new()
            .name("replay-writer".into())
            .spawn(move || {
                let mut file = BufWriter::new(file);
                let mut bytes = 0_u64;
                for (index, record) in reader.into_iter().enumerate() {
                    let line = serde_json::to_vec(&record)?;
                    bytes += line.len() as u64 + 1;
                    ensure!(
                        index < MAX_RECORDS
                            && bytes <= MAX_REPLAY_BYTES
                            && (line.len() as u64) < MAX_LINE_BYTES,
                        "replay exceeds format limits"
                    );
                    file.write_all(&line)?;
                    file.write_all(b"\n")?;
                }
                file.flush()?;
                file.get_ref().sync_data()?;
                Ok(())
            })?;
        let recorder = Self {
            writer,
            worker,
            last_tick: 0,
            wait_for_writer,
        };
        recorder.enqueue(Record::Header {
            format: format_for(rules),
            rules_version: RULES_VERSION,
            tick_hz: TICK_HZ,
            map: arena.fingerprint(),
            rules,
            seed,
        })?;
        Ok(recorder)
    }

    pub fn record_join(&self, player: PlayerId) -> Result<()> {
        self.enqueue(Record::Join {
            player,
            target: false,
        })
    }
    pub fn record_target(&self, player: PlayerId) -> Result<()> {
        self.enqueue(Record::Join {
            player,
            target: true,
        })
    }
    pub fn record_leave(&self, player: PlayerId) -> Result<()> {
        self.enqueue(Record::Leave { player })
    }

    pub(crate) fn record_relay_presence(&self, player: PlayerId, present: bool) -> Result<()> {
        self.enqueue(Record::RelayPresence { player, present })
    }

    pub fn record_tick(
        &mut self,
        inputs: &BTreeMap<PlayerId, PlayerInput>,
        events: &[GameEvent],
        game: &Game,
    ) -> Result<()> {
        let tick = game.current_tick();
        ensure!(
            tick == self.last_tick + 1,
            "nonconsecutive replay tick {tick}"
        );
        let checkpoint = if tick % CHECKPOINT_INTERVAL == 0 {
            Some(String::from_utf8(game.checkpoint()?)?)
        } else {
            None
        };
        self.enqueue(Record::Tick {
            tick,
            inputs: inputs
                .iter()
                .map(|(player, input)| (*player, *input))
                .collect(),
            events: events.to_vec(),
            checkpoint,
        })?;
        self.last_tick = tick;
        Ok(())
    }

    pub fn finish(self) -> Result<()> {
        let sent = self.writer.send(Record::End {
            tick: self.last_tick,
        });
        drop(self.writer);
        self.worker
            .join()
            .map_err(|_| anyhow::anyhow!("replay writer panicked"))??;
        sent.context("replay writer closed before finalization")?;
        Ok(())
    }

    fn enqueue(&self, record: Record) -> Result<()> {
        if self.wait_for_writer {
            return self.writer.send(record).context("replay writer stopped");
        }
        match self.writer.try_send(record) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => bail!("replay writer cannot keep up"),
            Err(TrySendError::Disconnected(_)) => bail!("replay writer stopped"),
        }
    }
}

struct Checkpoint {
    record_index: usize,
    game: Game,
}

pub struct Replay {
    game: Game,
    records: Vec<Record>,
    checkpoints: Vec<Checkpoint>,
    cursor: usize,
    end: Tick,
}

impl Replay {
    pub fn open(path: &Path, arena: Arena) -> Result<Self> {
        let file = File::open(path).with_context(|| format!("open replay {}", path.display()))?;
        ensure!(
            file.metadata()?.len() <= MAX_REPLAY_BYTES,
            "replay file too large"
        );
        let mut reader = BufReader::new(file.take(MAX_REPLAY_BYTES + 1));
        let mut line = Vec::new();
        let header = read_record(&mut reader, &mut line)?.context("empty replay")?;
        let Record::Header {
            format,
            rules_version,
            tick_hz,
            map,
            rules,
            seed,
        } = header
        else {
            bail!("missing replay header")
        };
        ensure!(
            format == format_for(rules) && rules_version == RULES_VERSION && tick_hz == TICK_HZ,
            "unsupported replay version"
        );
        ensure!(
            map == arena.fingerprint(),
            "replay requires arena fingerprint {map}"
        );
        let initial = Game::with_rules(arena, rules, seed)?;
        let mut game = initial.clone();
        let mut records = Vec::new();
        let mut checkpoints = vec![Checkpoint {
            record_index: 0,
            game: initial.clone(),
        }];
        let end = loop {
            let record = read_record(&mut reader, &mut line)?
                .context("incomplete replay, missing end record")?;
            ensure!(records.len() + 2 <= MAX_RECORDS, "too many replay records");
            if let Record::End { tick } = record {
                ensure!(
                    game.current_tick() == tick && read_record(&mut reader, &mut line)?.is_none(),
                    "invalid replay end"
                );
                break tick;
            }
            apply(&mut game, &record, true)
                .with_context(|| format!("replay record {}", records.len() + 2))?;
            let checkpoint = matches!(
                &record,
                Record::Tick {
                    checkpoint: Some(_),
                    ..
                }
            );
            records.push(record);
            if checkpoint {
                checkpoints.push(Checkpoint {
                    record_index: records.len(),
                    game: game.clone(),
                });
            }
        };
        Ok(Self {
            game: initial,
            records,
            checkpoints,
            cursor: 0,
            end,
        })
    }

    pub fn tick(&self) -> Tick {
        self.game.current_tick()
    }
    pub fn end(&self) -> Tick {
        self.end
    }
    pub fn players(&self) -> impl Iterator<Item = PlayerState> + '_ {
        self.game.players()
    }
    pub fn observe(&self, player: PlayerId) -> Option<Observation> {
        self.game.observe(player)
    }

    pub fn event_for(&self, id: PlayerId, event: &GameEvent) -> Option<GameEvent> {
        self.game.event_for(id, event)
    }
    /// Starts an independent offline branch at the current playback position.
    /// Recorded inputs and events are not carried into the branch.
    #[must_use]
    pub fn fork(&self) -> OfflineSession {
        OfflineSession::from_game(self.game.clone())
    }

    pub fn step(&mut self) -> Result<Vec<GameEvent>> {
        while let Some(record) = self.records.get(self.cursor) {
            self.cursor += 1;
            let events = apply(&mut self.game, record, false)?;
            if matches!(record, Record::Tick { .. }) {
                return Ok(events);
            }
        }
        Ok(Vec::new())
    }

    pub fn seek(&mut self, tick: Tick) -> Result<()> {
        ensure!(tick <= self.end, "seek past end of replay");
        let index = self
            .checkpoints
            .partition_point(|checkpoint| checkpoint.game.current_tick() <= tick);
        let checkpoint = &self.checkpoints[index - 1];
        self.game = checkpoint.game.clone();
        self.cursor = checkpoint.record_index;
        while self.tick() < tick {
            self.step()?;
        }
        Ok(())
    }
}

fn read_record(reader: &mut impl BufRead, line: &mut Vec<u8>) -> Result<Option<Record>> {
    line.clear();
    if reader.take(MAX_LINE_BYTES + 1).read_until(b'\n', line)? == 0 {
        return Ok(None);
    }
    ensure!(
        line.len() as u64 <= MAX_LINE_BYTES && line.ends_with(b"\n"),
        "invalid replay line length"
    );
    Ok(Some(serde_json::from_slice(line)?))
}

fn apply(game: &mut Game, record: &Record, verify: bool) -> Result<Vec<GameEvent>> {
    match record {
        Record::RelayPresence { player, present } => {
            ensure!(
                game.set_relay_presence(*player, *present),
                "invalid replay presence for {player}"
            );
        }
        Record::Join { player, target } => {
            let joined = if *target {
                game.join_target()
            } else {
                game.join()
            };
            ensure!(joined == Some(*player), "invalid replay join {player}");
        }
        Record::Leave { player } => {
            ensure!(
                game.players().any(|state| state.id == *player),
                "invalid replay leave {player}"
            );
            game.leave(*player);
        }
        Record::Tick {
            tick,
            inputs,
            events,
            checkpoint,
        } => {
            ensure!(
                game.current_tick() + 1 == *tick && inputs.len() <= 16 && events.len() <= 64,
                "invalid replay tick {tick}"
            );
            let ordered = inputs.iter().copied().collect::<BTreeMap<_, _>>();
            ensure!(
                ordered.len() == inputs.len()
                    && inputs.iter().all(|(_, input)| input.validated().is_some()),
                "invalid replay inputs at {tick}"
            );
            let actual = game.tick(&ordered);
            if verify {
                ensure!(actual == *events, "replay event mismatch at {tick}");
                ensure!(
                    checkpoint.is_some() == (*tick % CHECKPOINT_INTERVAL == 0),
                    "missing or misplaced replay checkpoint at {tick}"
                );
                if let Some(expected) = checkpoint {
                    ensure!(
                        game.checkpoint()? == expected.as_bytes(),
                        "replay checkpoint mismatch at {tick}"
                    );
                }
            }
            return Ok(actual);
        }
        _ => bail!("unexpected replay record"),
    }
    Ok(Vec::new())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{GameInterface, SimulationInterface};

    #[test]
    fn round_trip_and_seek_through_checkpoint() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("round.jsonl");
        let arena = Arena::bundled();
        let mut game = Game::new(arena.clone());
        let mut recorder =
            ReplayRecorder::create_offline(&path, &arena, MatchRules::default(), DEFAULT_SEED)?;
        let player = game.join().unwrap();
        recorder.record_join(player)?;
        recorder.record_target(game.join_target().unwrap())?;
        for tick in 1..=610 {
            let inputs = BTreeMap::from([(
                player,
                PlayerInput {
                    fire: tick > 125 && tick < 180,
                    ..PlayerInput::default()
                },
            )]);
            let events = game.tick(&inputs);
            recorder.record_tick(&inputs, &events, &game)?;
        }
        recorder.finish()?;
        let mut replay = Replay::open(&path, arena.clone())?;
        replay.seek(607)?;
        assert_eq!(replay.tick(), 607);
        let mut branch = replay.fork();
        assert_eq!(Some(branch.observe(player)?), replay.observe(player));
        assert!(branch.poll_events().is_empty());
        let checkpoint = branch.snapshot();
        branch.submit_input(
            player,
            PlayerInput {
                forward: 1.0,
                ..PlayerInput::default()
            },
        )?;
        branch.step(3)?;
        assert_eq!(replay.tick(), 607);
        replay.seek(610)?;
        assert_eq!(replay.observe(player), game.observe(player));
        assert_ne!(Some(branch.observe(player)?), replay.observe(player));
        branch.restore(&checkpoint)?;
        branch.step(3)?;
        assert_eq!(Some(branch.observe(player)?), replay.observe(player));
        let mut file = std::fs::OpenOptions::new().append(true).open(&path)?;
        writeln!(file, "{{}}")?;
        assert!(Replay::open(&path, arena).is_err());
        Ok(())
    }
}
