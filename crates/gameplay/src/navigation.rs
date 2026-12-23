use std::cmp::Ordering;
use std::collections::{BinaryHeap, VecDeque};

use anyhow::{Context, Result};
use glam::Vec3;
use ruststrike_core::PLAYER_RADIUS;

use crate::{
    Arena,
    movement::{STEP, support},
};

struct Node {
    point: Vec3,
    edges: Vec<usize>,
}

struct Frontier {
    index: usize,
    estimate: f32,
}

impl PartialEq for Frontier {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Frontier {}

impl PartialOrd for Frontier {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Frontier {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .estimate
            .total_cmp(&self.estimate)
            .then_with(|| other.index.cmp(&self.index))
    }
}

pub(super) struct Navigation {
    step: f32,
    nodes: Vec<Node>,
    pub(super) reachable: Vec<usize>,
}

impl Navigation {
    pub(super) fn new(arena: &Arena, home: Vec3) -> Result<Self> {
        let bounds = arena.bounds();
        let span = bounds.max - bounds.min;
        let step = (span.x.max(span.z) / 64.0).max(0.9);
        let cols = (span.x / step).floor().max(1.0) as usize;
        let rows = (span.z / step).floor().max(1.0) as usize;
        let mut nav = Self {
            step,
            nodes: Vec::new(),
            reachable: Vec::new(),
        };
        let mut columns = Vec::with_capacity(rows * cols);
        for row in 0..rows {
            for col in 0..cols {
                let point = bounds.min
                    + Vec3::new(
                        (col as f32 + 0.5) * span.x / cols as f32,
                        0.0,
                        (row as f32 + 0.5) * span.z / rows as f32,
                    );
                let mut surfaces: Vec<_> = arena.surfaces(point).map(|(_, top)| top).collect();
                surfaces.push(0.0);
                surfaces.sort_unstable_by(f32::total_cmp);
                surfaces.dedup_by(|left, right| (*left - *right).abs() < 0.01);
                let start = nav.nodes.len();
                nav.nodes.extend(surfaces.into_iter().filter_map(|height| {
                    let point = point.with_y(height);
                    arena.standing_clear(point).then_some(Node {
                        point,
                        edges: Vec::new(),
                    })
                }));
                columns.push(start..nav.nodes.len());
            }
        }
        for row in 0..rows {
            for col in 0..cols {
                let index = row * cols + col;
                for neighbor in [
                    (col + 1 < cols).then_some(index + 1),
                    (row + 1 < rows).then_some(index + cols),
                ]
                .into_iter()
                .flatten()
                {
                    for from in columns[index].clone() {
                        for to in columns[neighbor].clone() {
                            let start = nav.nodes[from].point;
                            let end = nav.nodes[to].point;
                            if (end.y - start.y).abs() <= start.distance(end.with_y(start.y)) + STEP
                                && Self::clear(arena, start, end)
                                && Self::clear(arena, end, start)
                            {
                                nav.nodes[from].edges.push(to);
                                nav.nodes[to].edges.push(from);
                            }
                        }
                    }
                }
            }
        }
        let start = nav
            .closest(arena, home, 0..nav.nodes.len())
            .context("no bot navigation near the Aqua spawn")?;
        nav.reachable = nav
            .connected(start)
            .into_iter()
            .enumerate()
            .filter_map(|(index, reached)| reached.then_some(index))
            .collect();
        Ok(nav)
    }

    pub(super) fn point(&self, index: usize) -> Vec3 {
        self.nodes[index].point
    }

    pub(super) fn positions(&self) -> impl Iterator<Item = Vec3> + '_ {
        self.reachable.iter().map(|&index| self.point(index))
    }

    fn walk(arena: &Arena, start: Vec3, destination: Vec3) -> Option<Vec3> {
        let delta = (destination - start).with_y(0.0);
        let samples = (delta.length() / (PLAYER_RADIUS * 0.45)).ceil().max(1.0) as u32;
        let mut point = start;
        for index in 1..=samples {
            let next = start + delta * (index as f32 / samples as f32);
            let height = support(arena, next, point.y + STEP);
            if height < point.y - STEP || !arena.standing_clear(next.with_y(height)) {
                return None;
            }
            point = next.with_y(height);
        }
        Some(point)
    }

    pub(super) fn clear(arena: &Arena, start: Vec3, end: Vec3) -> bool {
        Self::walk(arena, start, end).is_some_and(|point| (point.y - end.y).abs() < 0.03)
    }

    pub(super) fn can_strafe(arena: &Arena, start: Vec3, direction: Vec3) -> bool {
        Self::walk(arena, start, start + direction).is_some()
    }

    fn closest(
        &self,
        arena: &Arena,
        position: Vec3,
        indices: impl Iterator<Item = usize>,
    ) -> Option<usize> {
        let mut best = (self.step * 2.25).powi(2);
        let mut closest = None;
        for index in indices {
            let point = self.point(index);
            let distance = point.distance_squared(position);
            if distance < best && Self::clear(arena, position, point) {
                best = distance;
                closest = Some(index);
            }
        }
        closest
    }

    pub(super) fn nearest(&self, arena: &Arena, position: Vec3) -> Option<usize> {
        self.closest(arena, position, self.reachable.iter().copied())
    }

    fn connected(&self, start: usize) -> Vec<bool> {
        let mut reached = vec![false; self.nodes.len()];
        reached[start] = true;
        let mut queue = VecDeque::from([start]);
        while let Some(index) = queue.pop_front() {
            for &next in &self.nodes[index].edges {
                if !reached[next] {
                    reached[next] = true;
                    queue.push_back(next);
                }
            }
        }
        reached
    }

    #[cfg(test)]
    pub(super) fn path(&self, arena: &Arena, position: Vec3, destination: usize) -> VecDeque<Vec3> {
        self.path_around(arena, position, destination, None)
    }
    pub(super) fn path_around(
        &self,
        arena: &Arena,
        position: Vec3,
        destination: usize,
        avoid: Option<Vec3>,
    ) -> VecDeque<Vec3> {
        let Some(start) = self.nearest(arena, position) else {
            return VecDeque::new();
        };
        let goal = self.point(destination);
        let mut costs = vec![f32::INFINITY; self.nodes.len()];
        let mut parents = vec![None; self.nodes.len()];
        costs[start] = 0.0;
        parents[start] = Some(start);
        let mut frontier = BinaryHeap::from([Frontier {
            index: start,
            estimate: self.point(start).distance(goal),
        }]);
        while let Some(Frontier { index, estimate }) = frontier.pop() {
            if index == destination {
                break;
            }
            let point = self.point(index);
            if estimate > costs[index] + point.distance(goal) {
                continue;
            }
            for &next in &self.nodes[index].edges {
                let next_point = self.point(next);
                let penalty = avoid.map_or(0., |blocked| {
                    (self.step * 1.35 - blocked.distance(next_point)).max(0.) * 6.
                });
                let cost = costs[index] + point.distance(next_point) + penalty;
                if cost < costs[next] {
                    costs[next] = cost;
                    parents[next] = Some(index);
                    frontier.push(Frontier {
                        index: next,
                        estimate: cost + next_point.distance(goal),
                    });
                }
            }
        }
        let mut route = VecDeque::new();
        let mut index = destination;
        while let Some(parent) = parents[index] {
            route.push_front(self.point(index));
            if index == start {
                break;
            }
            index = parent;
        }
        route
    }
}
