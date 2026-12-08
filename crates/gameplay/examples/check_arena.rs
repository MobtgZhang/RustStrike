use std::path::Path;

use anyhow::{Context, Result};
use ruststrike_gameplay::{Arena, Skirmish, Team};

fn main() -> Result<()> {
    let paths: Vec<_> = std::env::args_os().skip(1).collect();
    anyhow::ensure!(!paths.is_empty(), "usage: check_arena PATH [PATH ...]");
    for path in paths {
        let path = Path::new(&path);
        let arena = Arena::load(path).with_context(|| format!("validate {}", path.display()))?;
        let aqua = arena.team_spawns(Team::Aqua).count();
        let amber = arena.team_spawns(Team::Amber).count();
        println!(
            "{}\t{}\t{}\t{aqua}+{amber} spawn slots",
            path.display(),
            arena.name(),
            arena.fingerprint(),
        );
        if arena.operation().is_some() {
            Skirmish::with_operation(arena, amber, 0)
                .with_context(|| format!("validate operation navigation in {}", path.display()))?;
            println!("  operation sites, patrols, and Amber starts are reachable");
        }
    }
    Ok(())
}
