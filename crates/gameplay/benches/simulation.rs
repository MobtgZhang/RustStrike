use std::{collections::BTreeMap, hint::black_box, time::Instant};

use ruststrike_gameplay::{Arena, Game, PlayerInput};

fn main() {
    let load = Instant::now();
    let arena = Arena::bundled();
    let load_us = load.elapsed().as_micros();
    let mut game = Game::new(arena);
    let inputs: BTreeMap<_, _> = (0..8)
        .filter_map(|index| {
            game.join().map(|id| {
                (
                    id,
                    PlayerInput {
                        forward: 1.0,
                        yaw: index as f32 * 0.7,
                        fire: true,
                        ..PlayerInput::default()
                    },
                )
            })
        })
        .collect();
    let mut ticks = Vec::with_capacity(10_000);
    let mut observe = Vec::with_capacity(10_000);
    let mut snapshot_bytes = 0;
    for _ in 0..10_000 {
        let start = Instant::now();
        black_box(game.tick(&inputs));
        ticks.push(start.elapsed().as_nanos());
        let start = Instant::now();
        for player in inputs.keys() {
            let snapshot = black_box(game.observe(*player));
            snapshot_bytes = snapshot_bytes.max(
                serde_json::to_vec(&snapshot)
                    .expect("serialize observation")
                    .len(),
            );
        }
        observe.push(start.elapsed().as_nanos());
    }
    ticks.sort_unstable();
    observe.sort_unstable();
    println!("sample,unit,p50,p95,p99");
    println!(
        "simulation_tick,ns,{},{},{}",
        ticks[5000], ticks[9500], ticks[9900]
    );
    println!(
        "observe_and_encode_8,ns,{},{},{}",
        observe[5000], observe[9500], observe[9900]
    );
    println!("arena_load_us,{load_us}");
    println!("max_observation_bytes,{snapshot_bytes}");
}
