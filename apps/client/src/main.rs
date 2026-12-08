mod audio;
mod avatar;
mod scene;
mod session;
mod viewmodel;
mod vulkan;

use std::{
    collections::{HashSet, hash_map::RandomState},
    fs::File,
    hash::{BuildHasher, Hasher},
    io::{BufWriter, Read, Write},
    net::SocketAddr,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use clap::Parser;
use glam::{Mat4, Vec3};
use ruststrike_api::net::{DEFAULT_LISTEN, PlayerToken};
use ruststrike_core::{EventKind, Motion, PlayerInput, RoundPhase, TICK_HZ, Team, Weapon, look};
use ruststrike_gameplay::Arena;
use serde::Deserialize;
use winit::{
    application::ApplicationHandler,
    dpi::{LogicalSize, PhysicalSize},
    event::{DeviceEvent, DeviceId, ElementState, MouseButton, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    keyboard::{KeyCode, PhysicalKey},
    window::{CursorGrabMode, Window, WindowId},
};

use audio::Audio;
use scene::{Hud, Scene};
use session::{Session, SessionKind};
use vulkan::Renderer;

const STEP: Duration = Duration::from_nanos(1_000_000_000 / TICK_HZ as u64);

#[derive(Parser)]
#[command(version, about = "RustStrike Vulkan client")]
struct Args {
    #[arg(long, conflicts_with = "replay")]
    connect: Option<SocketAddr>,
    #[arg(long, conflicts_with = "connect")]
    replay: Option<PathBuf>,
    #[arg(long, requires = "connect")]
    token_file: Option<PathBuf>,
    #[arg(long)]
    map: Option<PathBuf>,
    /// Override the bundled visual-only operator variants with a TOML resource.
    #[arg(long)]
    operators: Option<PathBuf>,
    /// Start stationary target practice.
    #[arg(long, conflicts_with_all = ["connect", "replay", "bots", "seed"])]
    training: bool,
    /// Play offline frags on a map with an operation.
    #[arg(long, conflicts_with_all = ["training", "connect", "replay"])]
    skirmish: bool,
    /// Number of offline opponents.
    #[arg(long, value_parser = clap::value_parser!(u8).range(1..=8), conflicts_with_all = ["connect", "replay"])]
    bots: Option<u8>,
    /// Seed for offline spawn selection and opponent behavior.
    #[arg(long, conflicts_with_all = ["connect", "replay"])]
    seed: Option<u64>,
    #[arg(long)]
    config: Option<PathBuf>,
    #[arg(long)]
    mute: bool,
    #[arg(long)]
    validation: bool,
    #[arg(long, value_parser = clap::value_parser!(u32).range(1..))]
    smoke_frames: Option<u32>,
    #[arg(long)]
    metrics: Option<PathBuf>,
    #[arg(long, requires = "smoke_frames")]
    smoke_resize: bool,
}

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Config {
    sensitivity: f32,
    fov: f32,
    width: u32,
    height: u32,
    volume: f32,
    bindings: Bindings,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            sensitivity: 0.0019,
            fov: 73.0,
            width: 1280,
            height: 800,
            volume: 0.45,
            bindings: Bindings::default(),
        }
    }
}

impl Config {
    fn load(path: Option<&Path>) -> Result<Self> {
        let config: Self = match path {
            Some(path) => toml::from_str(
                &std::fs::read_to_string(path)
                    .with_context(|| format!("read {}", path.display()))?,
            )
            .with_context(|| format!("parse {}", path.display()))?,
            None => Self::default(),
        };
        ensure!(
            (0.0001..=0.025).contains(&config.sensitivity)
                && (50.0..=110.0).contains(&config.fov)
                && (640..=3840).contains(&config.width)
                && (400..=2160).contains(&config.height)
                && (0.0..=1.0).contains(&config.volume),
            "settings outside the supported range"
        );
        Ok(config)
    }
}

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Bindings {
    forward: String,
    back: String,
    left: String,
    right: String,
    jump: String,
    crouch: String,
    walk: String,
    reload: String,
    pulse: String,
    arc: String,
    interact: Option<String>,
}

impl Default for Bindings {
    fn default() -> Self {
        Self {
            forward: "KeyW".into(),
            back: "KeyS".into(),
            left: "KeyA".into(),
            right: "KeyD".into(),
            jump: "Space".into(),
            crouch: "ControlLeft".into(),
            walk: "ShiftLeft".into(),
            reload: "KeyR".into(),
            pulse: "Digit1".into(),
            arc: "Digit2".into(),
            interact: None,
        }
    }
}

struct Input {
    down: HashSet<KeyCode>,
    fire: bool,
    yaw: f32,
    pitch: f32,
    jump: bool,
    reload: bool,
    select: Option<Weapon>,
    bindings: [KeyCode; 10],
    interact: KeyCode,
    interact_label: String,
}

impl Input {
    fn new(bindings: &Bindings) -> Result<Self> {
        let names = [
            &bindings.forward,
            &bindings.back,
            &bindings.left,
            &bindings.right,
            &bindings.jump,
            &bindings.crouch,
            &bindings.walk,
            &bindings.reload,
            &bindings.pulse,
            &bindings.arc,
        ];
        let mut keys = [KeyCode::Space; 10];
        for (name, slot) in names.into_iter().zip(&mut keys) {
            *slot = key_code(name).with_context(|| format!("unsupported binding {name:?}"))?;
        }
        ensure!(
            keys.iter().collect::<HashSet<_>>().len() == keys.len(),
            "duplicate bindings"
        );
        let interact_name = bindings.interact.as_deref().unwrap_or_else(|| {
            [
                "KeyE", "KeyF", "KeyG", "KeyT", "KeyU", "KeyV", "KeyB", "KeyH", "KeyJ", "KeyK",
                "KeyL",
            ]
            .into_iter()
            .find(|name| names.iter().all(|bound| bound.as_str() != *name))
            .expect("one of eleven keys is free")
        });
        let interact = key_code(interact_name)
            .with_context(|| format!("unsupported binding {interact_name:?}"))?;
        ensure!(!keys.contains(&interact), "duplicate bindings");
        let interact_label = match interact_name {
            "ControlLeft" => "LEFT CTRL",
            "ControlRight" => "RIGHT CTRL",
            "ShiftLeft" => "LEFT SHIFT",
            "ShiftRight" => "RIGHT SHIFT",
            name => name.trim_start_matches("Key").trim_start_matches("Digit"),
        }
        .to_ascii_uppercase();
        Ok(Self {
            down: HashSet::new(),
            fire: false,
            yaw: 0.0,
            pitch: 0.0,
            jump: false,
            reload: false,
            select: None,
            bindings: keys,
            interact,
            interact_label,
        })
    }

    fn sync_aim(&mut self, motion: Motion) {
        self.yaw = motion.yaw;
        self.pitch = motion.pitch;
    }

    fn clear(&mut self) {
        self.down.clear();
        self.fire = false;
        self.jump = false;
        self.reload = false;
        self.select = None;
    }

    fn sample(&mut self) -> PlayerInput {
        let down = |index: usize| self.down.contains(&self.bindings[index]);
        PlayerInput {
            forward: f32::from(down(0)) - f32::from(down(1)),
            strafe: f32::from(down(3)) - f32::from(down(2)),
            yaw: self.yaw,
            pitch: self.pitch,
            jump: std::mem::take(&mut self.jump) || down(4),
            crouch: down(5),
            walk: down(6),
            fire: self.fire,
            reload: std::mem::take(&mut self.reload),
            select: self.select.take(),
        }
    }

    fn interacting(&self) -> bool {
        self.down.contains(&self.interact)
    }

    fn press(&mut self, key: KeyCode) {
        self.down.insert(key);
        if key == self.bindings[4] {
            self.jump = true;
        }
        if key == self.bindings[7] {
            self.reload = true;
        }
        if key == self.bindings[8] {
            self.select = Some(Weapon::Pulse);
        }
        if key == self.bindings[9] {
            self.select = Some(Weapon::Arc);
        }
    }
}

fn key_code(name: &str) -> Option<KeyCode> {
    use KeyCode::*;
    let letters = [
        KeyA, KeyB, KeyC, KeyD, KeyE, KeyF, KeyG, KeyH, KeyI, KeyJ, KeyK, KeyL, KeyM, KeyN, KeyO,
        KeyP, KeyQ, KeyR, KeyS, KeyT, KeyU, KeyV, KeyW, KeyX, KeyY, KeyZ,
    ];
    let digits = [
        Digit0, Digit1, Digit2, Digit3, Digit4, Digit5, Digit6, Digit7, Digit8, Digit9,
    ];
    match name.as_bytes() {
        [b'K', b'e', b'y', letter @ b'A'..=b'Z'] => Some(letters[(letter - b'A') as usize]),
        [b'D', b'i', b'g', b'i', b't', digit @ b'0'..=b'9'] => {
            Some(digits[(digit - b'0') as usize])
        }
        _ => match name {
            "Space" => Some(Space),
            "ControlLeft" => Some(ControlLeft),
            "ControlRight" => Some(ControlRight),
            "ShiftLeft" => Some(ShiftLeft),
            "ShiftRight" => Some(ShiftRight),
            "ArrowUp" => Some(ArrowUp),
            "ArrowDown" => Some(ArrowDown),
            "ArrowLeft" => Some(ArrowLeft),
            "ArrowRight" => Some(ArrowRight),
            _ => None,
        },
    }
}

struct Display {
    renderer: Renderer,
    window: Window,
}

struct App {
    display: Option<Display>,
    arena: Arena,
    scene: Scene,
    hud: Hud,
    viewmodel: viewmodel::Viewmodel,
    session: Session,
    audio: Audio,
    input: Input,
    config: Config,
    locked: bool,
    validation: bool,
    diagnostics: bool,
    next_tick: Instant,
    last_present: Option<Instant>,
    duration_ms: f32,
    frames: u32,
    smoke_frames: Option<u32>,
    smoke_resize: bool,
    metrics: Option<BufWriter<File>>,
    failure: Option<anyhow::Error>,
}

impl App {
    fn set_capture(&mut self, capture: bool) {
        let Some(display) = &self.display else { return };
        let window = &display.window;
        self.locked = if capture {
            match window
                .set_cursor_grab(CursorGrabMode::Locked)
                .or_else(|_| window.set_cursor_grab(CursorGrabMode::Confined))
            {
                Ok(()) => true,
                Err(error) => {
                    log::warn!("cursor capture unavailable: {error}");
                    false
                }
            }
        } else {
            if let Err(error) = window.set_cursor_grab(CursorGrabMode::None) {
                log::debug!("release cursor: {error}");
            }
            self.input.clear();
            false
        };
        window.set_cursor_visible(!self.locked);
    }

    fn frame(&mut self, el: &ActiveEventLoop) -> Result<()> {
        let now = Instant::now();
        let interval_ms = self
            .last_present
            .map(|previous| now.duration_since(previous).as_secs_f32() * 1000.0)
            .unwrap_or(0.0);
        if let Some(previous) = self.last_present {
            self.duration_ms =
                self.duration_ms * 0.9 + now.duration_since(previous).as_secs_f32() * 100.0;
        }
        if self.session.is_skirmish() && !self.locked && self.smoke_frames.is_none() {
            self.next_tick = now + STEP;
        }
        let mut steps = 0;
        while now >= self.next_tick && steps < 5 {
            let mut input = self.input.sample();
            if !self.locked {
                input = PlayerInput {
                    yaw: input.yaw,
                    pitch: input.pitch,
                    ..PlayerInput::default()
                };
            }
            let interact = self.locked && self.input.interacting();
            let update = self.session.tick(&self.arena, input, interact, now)?;
            if let Some(motion) = update.reset_aim {
                self.input.sync_aim(motion);
            }
            for event in update.events {
                let Some(local) = self
                    .session
                    .observation()
                    .map(|observation| observation.local.id)
                else {
                    continue;
                };
                match event.kind {
                    EventKind::Shot { player, .. } if player == local => {
                        self.audio.play(audio::Cue::Fire);
                        self.viewmodel.fire(now);
                    }
                    EventKind::Damage { attacker, .. } if attacker == local => {
                        self.audio.play(audio::Cue::Hit);
                        self.hud.hit();
                    }
                    EventKind::Damage { victim, .. } if victim == local => {
                        self.audio.play(audio::Cue::Hurt);
                        self.hud.hurt();
                    }
                    EventKind::Reload { player } if player == local => {
                        self.audio.play(audio::Cue::Reload)
                    }
                    EventKind::RoundChanged(round) if round.phase == RoundPhase::Live => {
                        self.audio.play(audio::Cue::Round)
                    }
                    _ => {}
                }
            }
            self.next_tick += STEP;
            steps += 1;
        }
        if steps == 5 && now >= self.next_tick {
            self.next_tick = now + STEP;
        }
        let Some(display) = &mut self.display else {
            return Ok(());
        };
        let size = display.window.inner_size();
        if size.width == 0 || size.height == 0 {
            return Ok(());
        }
        let observation = self.session.observation();
        let motion = self
            .session
            .motion()
            .unwrap_or_else(|| scene::overview(&self.arena));
        let (yaw, pitch) = if self.session.is_replay() {
            (motion.yaw, motion.pitch)
        } else {
            (self.input.yaw, self.input.pitch)
        };
        let view = Mat4::look_to_rh(motion.eye(), look(yaw, pitch), Vec3::Y);
        let projection = Mat4::perspective_rh(
            self.config.fov.to_radians(),
            size.width as f32 / size.height as f32,
            0.055,
            160.0,
        );
        let operation = self.session.operation();
        self.scene
            .update(&self.session.visible(now), motion.eye(), operation);
        self.viewmodel
            .update(observation.filter(|_| !self.session.is_replay()), now);
        self.hud.update(scene::HudFrame {
            size,
            arena: self.arena.name(),
            observation,
            locked: self.locked,
            status: self.session.status(),
            spawn_protection: self.session.spawn_protection(),
            operation,
            interact_key: &self.input.interact_label,
            replay: self.session.replay_info(),
            diagnostics: self.diagnostics,
            frame_ms: self.duration_ms,
            online: self.session.network_info(),
            now,
        });
        if display.renderer.draw(
            size,
            self.scene.vertices(),
            self.viewmodel.vertices(),
            self.hud.vertices(),
            projection * view,
            Mat4::perspective_rh(
                64.0_f32.to_radians(),
                size.width as f32 / size.height as f32,
                0.035,
                3.0,
            ),
        )? {
            self.last_present = Some(now);
            self.frames += 1;
            if let Some(metrics) = &mut self.metrics {
                let (tick, visible, health) = observation.map_or((0, 0, 0), |state| {
                    (state.tick, state.visible.len(), state.local.health)
                });
                let ack_ms = self
                    .session
                    .network_info()
                    .map_or(0.0, |(latency, _)| latency);
                writeln!(
                    metrics,
                    "{},{interval_ms:.3},{},{},{tick},{visible},{health},{:.3},{:.3},{:.3},{ack_ms:.3}",
                    self.frames,
                    size.width,
                    size.height,
                    motion.position.x,
                    motion.position.y,
                    motion.position.z
                )?;
            }
            if self.smoke_resize
                && self
                    .smoke_frames
                    .is_some_and(|limit| limit / 2 == self.frames)
            {
                let _ = display
                    .window
                    .request_inner_size(PhysicalSize::new(960, 600));
            }
            if self.smoke_frames.is_some_and(|limit| self.frames >= limit) {
                println!(
                    "Vulkan smoke test presented {} frames at {}x{}",
                    self.frames, size.width, size.height
                );
                el.exit();
            }
        }
        Ok(())
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.display.is_some() {
            return;
        }
        let result = (|| -> Result<Display> {
            let window = el.create_window(
                Window::default_attributes()
                    .with_title("RustStrike · Relay Division")
                    .with_inner_size(LogicalSize::new(self.config.width, self.config.height))
                    .with_min_inner_size(LogicalSize::new(480, 320)),
            )?;
            let renderer = Renderer::new(&window, self.validation)?;
            Ok(Display { renderer, window })
        })();
        match result {
            Ok(display) => {
                self.display = Some(display);
                self.next_tick = Instant::now();
            }
            Err(error) => {
                self.failure = Some(error);
                el.exit();
            }
        }
    }

    fn suspended(&mut self, _el: &ActiveEventLoop) {
        self.set_capture(false);
        self.display = None;
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        if let Some(display) = &self.display {
            display.window.request_redraw();
        }
        el.set_control_flow(ControlFlow::WaitUntil(
            Instant::now() + Duration::from_millis(8),
        ));
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => el.exit(),
            WindowEvent::Focused(false) => self.set_capture(false),
            WindowEvent::RedrawRequested => {
                if let Err(error) = self.frame(el) {
                    self.failure = Some(error);
                    el.exit();
                }
            }
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Left,
                ..
            } if !self.session.is_replay() => {
                if self.locked {
                    self.input.fire = state == ElementState::Pressed;
                } else if state == ElementState::Pressed {
                    self.set_capture(true);
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                let PhysicalKey::Code(key) = event.physical_key else {
                    return;
                };
                if event.state == ElementState::Released {
                    self.input.down.remove(&key);
                    return;
                }
                if event.repeat {
                    return;
                }
                match key {
                    KeyCode::Escape if self.locked => self.set_capture(false),
                    KeyCode::Escape => el.exit(),
                    KeyCode::F3 => self.diagnostics = !self.diagnostics,
                    KeyCode::F5 => {
                        let now = Instant::now();
                        match self.session.restart_operation(now) {
                            Ok(Some(motion)) => {
                                self.input.clear();
                                self.input.sync_aim(motion);
                                self.next_tick = now + STEP;
                                self.hud = Hud::default();
                            }
                            Ok(None) => {}
                            Err(error) => {
                                self.failure = Some(error);
                                el.exit();
                            }
                        }
                    }
                    KeyCode::F11 => {
                        if let Some(display) = &self.display {
                            let fullscreen = display
                                .window
                                .fullscreen()
                                .is_none()
                                .then_some(winit::window::Fullscreen::Borderless(None));
                            display.window.set_fullscreen(fullscreen);
                        }
                    }
                    KeyCode::Space if self.session.is_replay() => self.session.pause_replay(),
                    KeyCode::ArrowLeft | KeyCode::ArrowRight if self.session.is_replay() => {
                        if let Err(error) = self.session.seek_replay(if key == KeyCode::ArrowLeft {
                            -300
                        } else {
                            300
                        }) {
                            self.failure = Some(error);
                            el.exit();
                        }
                    }
                    KeyCode::Enter if !self.locked && !self.session.is_replay() => {
                        self.set_capture(true)
                    }
                    _ if self.locked => self.input.press(key),
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn device_event(&mut self, _el: &ActiveEventLoop, _id: DeviceId, event: DeviceEvent) {
        if !self.locked {
            return;
        }
        if let DeviceEvent::MouseMotion { delta } = event {
            self.input.yaw =
                (self.input.yaw + delta.0 as f32 * self.config.sensitivity + std::f32::consts::PI)
                    .rem_euclid(std::f32::consts::TAU)
                    - std::f32::consts::PI;
            self.input.pitch = (self.input.pitch - delta.1 as f32 * self.config.sensitivity)
                .clamp(-PlayerInput::MAX_PITCH, PlayerInput::MAX_PITCH);
        }
    }
}

fn main() -> Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let args = Args::parse();
    let config = Config::load(args.config.as_deref())?;
    let arena = match args.map {
        Some(path) => Arena::load(&path)?,
        None if !args.training && args.connect.is_none() && args.replay.is_none() => {
            Arena::breakwater_terminal()
        }
        None => Arena::bundled(),
    };
    let kind = if let Some(path) = args.replay {
        SessionKind::Replay(path)
    } else if let Some(addr) = args.connect {
        let token = args.token_file.as_deref().map(read_token).transpose()?;
        SessionKind::Online(addr, token)
    } else if args.training {
        SessionKind::Training
    } else {
        let count = args.bots.map_or_else(
            || arena.team_spawns(Team::Amber).count().min(4),
            usize::from,
        );
        let seed = args
            .seed
            .unwrap_or_else(|| RandomState::new().build_hasher().finish());
        let operation = !args.skirmish && arena.operation().is_some();
        let mode = if operation { "operation" } else { "skirmish" };
        log::info!(
            "{mode} on {} with {count} bots (seed {seed}), use --connect {DEFAULT_LISTEN} to join a server",
            arena.name()
        );
        SessionKind::Skirmish {
            count,
            seed,
            operation,
        }
    };
    let session = Session::new(&arena, kind)?;
    let mut input = Input::new(&config.bindings)?;
    if let Some(motion) = session.motion() {
        input.sync_aim(motion);
    }
    let metrics = args
        .metrics
        .map(|path| -> Result<_> {
            let mut writer = BufWriter::new(
                File::create_new(&path)
                    .with_context(|| format!("create metrics {}", path.display()))?,
            );
            writeln!(
                writer,
                "frame,interval_ms,width,height,server_tick,visible_players,health,x,y,z,ack_ms"
            )?;
            Ok(writer)
        })
        .transpose()?;
    let mut app = App {
        display: None,
        scene: Scene::new(&arena, avatar::Operators::load(args.operators.as_deref())?),
        hud: Hud::default(),
        viewmodel: viewmodel::Viewmodel::default(),
        arena,
        session,
        audio: Audio::new(if args.mute { 0.0 } else { config.volume }),
        input,
        config,
        locked: false,
        validation: args.validation,
        diagnostics: false,
        next_tick: Instant::now(),
        last_present: None,
        duration_ms: 16.67,
        frames: 0,
        smoke_frames: args.smoke_frames,
        smoke_resize: args.smoke_resize,
        metrics,
        failure: None,
    };
    EventLoop::new()?.run_app(&mut app)?;
    if let Some(metrics) = &mut app.metrics {
        metrics.flush()?;
    }
    if let Some(error) = app.failure {
        return Err(error);
    }
    Ok(())
}

fn read_token(path: &Path) -> Result<PlayerToken> {
    let mut content = String::new();
    File::open(path)
        .with_context(|| format!("open token file {}", path.display()))?
        .take(259)
        .read_to_string(&mut content)?;
    ensure!(content.len() <= 258, "token file exceeds 258 bytes");
    let line = content.trim_end_matches(['\r', '\n']);
    ensure!(!line.contains(['\r', '\n']), "token file needs one line");
    Ok(PlayerToken::new(line)?)
}
