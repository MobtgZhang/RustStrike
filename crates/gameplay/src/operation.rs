use anyhow::{Result, ensure};
use glam::Vec3;
use serde::Deserialize;

use crate::{Arena, PlayerState, TICK_HZ, Tick, movement::support};

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Operation {
    #[serde(default)]
    pub mode: OperationMode,
    pub time_limit_seconds: u16,
    pub relays: [ObjectiveSite; 2],
    pub extraction: ObjectiveSite,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperationMode {
    #[default]
    Relays,
    Retrieval,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObjectiveSite {
    pub label: String,
    pub position: Vec3,
    pub radius: f32,
    pub hold_seconds: u16,
}

impl Operation {
    pub fn sites(&self) -> impl Iterator<Item = &ObjectiveSite> + Clone {
        self.relays.iter().chain(std::iter::once(&self.extraction))
    }

    pub fn extraction_open(&self, completed: [bool; 2]) -> bool {
        match self.mode {
            OperationMode::Relays => completed == [true; 2],
            OperationMode::Retrieval => completed.contains(&true),
        }
    }

    pub fn site_available(&self, index: usize, completed: [bool; 2]) -> bool {
        let open = self.extraction_open(completed);
        match completed.get(index) {
            Some(done) => !open && !done,
            None => open,
        }
    }

    pub(crate) fn validate(&self, arena: &Arena) -> Result<()> {
        ensure!(
            (30..=1800).contains(&self.time_limit_seconds),
            "invalid operation time limit"
        );
        for (index, site) in self.sites().enumerate() {
            ensure!(
                (1..=16).contains(&site.label.len())
                    && !site.label.trim().is_empty()
                    && site.label.bytes().all(|byte| byte.is_ascii_uppercase()
                        || byte.is_ascii_digit()
                        || b" -".contains(&byte))
                    && (1.0..=4.0).contains(&site.radius)
                    && (1..=15).contains(&site.hold_seconds)
                    && arena.standing_clear(site.position)
                    && (support(arena, site.position, site.position.y + 0.001) - site.position.y)
                        .abs()
                        < 0.001,
                "invalid operation site {index}"
            );
            let bounds = arena.bounds();
            let footprint = Vec3::new(site.radius, 0.0, site.radius);
            ensure!(
                (site.position - footprint).cmpge(bounds.min).all()
                    && (site.position + footprint).cmple(bounds.max).all(),
                "operation site {index} crosses the arena bounds"
            );
            for other in self.sites().take(index) {
                let offset = site.position - other.position;
                ensure!(
                    offset.y.abs() >= 1.0
                        || offset.with_y(0.0).length() > site.radius + other.radius,
                    "operation site {index} overlaps another site"
                );
            }
        }
        ensure!(
            self.sites().map(|site| site.hold_seconds).sum::<u16>() < self.time_limit_seconds,
            "operation time limit must exceed the combined hold times"
        );
        Ok(())
    }
}

impl ObjectiveSite {
    pub(crate) fn contains(&self, arena: &Arena, player: PlayerState) -> bool {
        let feet = player.motion.position;
        let offset = self.position - feet;
        if !player.alive()
            || !player.motion.grounded
            || offset.y.abs() >= 0.5
            || offset.with_y(0.0).length_squared() > self.radius.powi(2)
        {
            return false;
        }
        let distance = offset.length();
        distance <= 0.001
            || arena.cast(feet + Vec3::Y * 0.55, offset / distance, distance) >= distance
    }

    pub fn hold_ticks(&self) -> Tick {
        Tick::from(self.hold_seconds) * Tick::from(TICK_HZ)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OperationStatus {
    #[default]
    Active,
    Extracted,
    TimedOut,
}

#[derive(Debug, Clone, Copy)]
pub struct OperationView<'map> {
    pub briefing: &'map Operation,
    pub status: OperationStatus,
    pub active_relays: [bool; 2],
    pub ticks_left: Tick,
    pub nearby_site: Option<usize>,
    pub progress: f32,
    pub contested: bool,
}

#[derive(Default)]
pub(crate) struct OperationState {
    pub(crate) status: OperationStatus,
    active_relays: [bool; 2],
    nearby_site: Option<usize>,
    held_ticks: Tick,
    contested: bool,
}

impl OperationState {
    fn ticks_left(briefing: &Operation, tick: Tick) -> Tick {
        (Tick::from(briefing.time_limit_seconds) * Tick::from(TICK_HZ)).saturating_sub(tick)
    }

    pub(crate) fn view<'map>(&self, briefing: &'map Operation, tick: Tick) -> OperationView<'map> {
        let progress = self.nearby_site.map_or(0.0, |index| {
            self.held_ticks as f32
                / briefing
                    .sites()
                    .nth(index)
                    .expect("valid site")
                    .hold_ticks() as f32
        });
        OperationView {
            briefing,
            status: self.status,
            active_relays: self.active_relays,
            ticks_left: Self::ticks_left(briefing, tick),
            nearby_site: self.nearby_site,
            progress,
            contested: self.contested,
        }
    }

    pub(crate) fn advance(
        &mut self,
        arena: &Arena,
        tick: Tick,
        player: PlayerState,
        interact: bool,
        hurt: bool,
        opponents: impl Iterator<Item = PlayerState>,
    ) {
        let briefing = arena.operation().expect("operation enabled");
        if briefing.mode == OperationMode::Retrieval && !player.alive() {
            self.active_relays = [false; 2];
        }
        let nearby = briefing.sites().enumerate().find(|&(index, site)| {
            briefing.site_available(index, self.active_relays) && site.contains(arena, player)
        });
        self.contested = nearby.is_some_and(|(_, site)| {
            opponents
                .filter(|other| other.team != player.team)
                .any(|other| site.contains(arena, other))
        });
        let site_index = nearby.map(|(index, _)| index);
        if site_index != self.nearby_site || hurt || !interact || self.contested {
            self.held_ticks = 0;
        }
        self.nearby_site = site_index;
        if let Some((index, site)) = nearby
            && interact
            && !hurt
            && !self.contested
        {
            self.held_ticks += 1;
            if self.held_ticks == site.hold_ticks() {
                if let Some(relay) = self.active_relays.get_mut(index) {
                    *relay = true;
                } else {
                    self.status = OperationStatus::Extracted;
                }
                self.held_ticks = 0;
                self.nearby_site = None;
            }
        }
        if self.status == OperationStatus::Active && Self::ticks_left(briefing, tick) == 0 {
            self.status = OperationStatus::TimedOut;
            self.held_ticks = 0;
            self.nearby_site = None;
        }
    }
}
