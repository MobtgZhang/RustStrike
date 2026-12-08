use std::fs;
use std::net::SocketAddr;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use ruststrike_api::model::PlayerInput;
use ruststrike_api::net::{
    DEFAULT_LISTEN, OnlineClient, PlayerToken, ServerConfig, ServerMode, discover,
};
use ruststrike_api::testing::TestServer;
use ruststrike_gameplay::Arena;

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let address = args.next();
    let arena = match args.next() {
        Some(path) => Arena::load(Path::new(&path))?,
        None => Arena::bundled(),
    };
    ensure!(
        args.next().is_none(),
        "usage: online_peer [ADDRESS | --local] [MAP_PATH]"
    );
    if address.as_deref().is_some_and(|arg| arg == "--local") {
        let server = TestServer::start(arena.clone(), ServerConfig::default())?;
        exercise_peer(server.local_addr(), &arena)?;
        server.finish()?;
        return Ok(());
    }
    let addr = match address {
        Some(arg) => arg
            .to_str()
            .context("listen address must be UTF-8")?
            .parse()?,
        None => DEFAULT_LISTEN,
    };
    exercise_peer(addr, &arena)
}

fn exercise_peer(addr: SocketAddr, arena: &Arena) -> Result<()> {
    let capabilities = discover(addr)?;
    let fingerprint = arena.fingerprint();
    let mut client = match capabilities.mode {
        ServerMode::Public => OnlineClient::connect(addr, fingerprint)?,
        ServerMode::Private => {
            let path = std::env::var_os("RUSTSTRIKE_PLAYER_TOKEN_FILE")
                .context("set RUSTSTRIKE_PLAYER_TOKEN_FILE to the local player token file")?;
            let token = fs::read_to_string(path).context("read player token file")?;
            let token = PlayerToken::new(token.trim_end_matches(['\r', '\n']))?;
            OnlineClient::connect_private(addr, fingerprint, &token)?
        }
    };
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut sent = None;
    while Instant::now() < deadline {
        if let Some(snapshot) = client.poll()? {
            match sent {
                None => {
                    let aim = snapshot.observation.local.motion;
                    sent = Some(client.send_input(PlayerInput {
                        yaw: aim.yaw,
                        pitch: aim.pitch,
                        ..PlayerInput::default()
                    })?);
                }
                Some(sequence) if snapshot.ack_sequence >= sequence => {
                    println!(
                        "Player {} acknowledged input {} at tick {} on a {} Hz server ({} visible players)",
                        snapshot.observation.local.id,
                        snapshot.ack_sequence,
                        snapshot.observation.tick,
                        capabilities.tick_hz,
                        snapshot.observation.visible.len(),
                    );
                    return Ok(());
                }
                Some(_) => {}
            }
        }
        thread::sleep(Duration::from_millis(2));
    }
    bail!("server did not acknowledge input before the deadline")
}
