mod audio;
mod avatar;
mod content;
mod interface_font;
mod menu;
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
use clap::{Parser, ValueEnum};
use glam::{Mat4, Vec3};
use ruststrike_api::net::{DEFAULT_LISTEN, PlayerToken};
use ruststrike_core::{
    EventKind, Motion, PlayerInput, RELAY_OBJECTIVE_VERSION, RoundPhase, TICK_HZ, Team, Weapon,
    look,
};
use ruststrike_gameplay::{Arena, Difficulty, OperationStatus};
use serde::{Deserialize, Serialize};
use winit::{
    application::ApplicationHandler,
    dpi::{LogicalSize, PhysicalPosition, PhysicalSize},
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
    /// Load a version 1 visual content catalog.
    #[arg(long)]
    content: Option<PathBuf>,
    /// Open an arena's authored cameras or an overview and team starts.
    #[arg(long, conflicts_with_all = ["connect", "replay", "training", "skirmish", "bots", "seed"])]
    preview: bool,
    /// Validate a map, operation navigation and landmarks without opening a window.
    #[arg(long, requires = "map", conflicts_with_all = ["connect", "replay", "training", "preview", "skirmish", "smoke_frames"])]
    check_content: bool,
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
    /// Draw the damage volumes of visible actors for calibration.
    #[arg(long)]
    hitboxes: bool,
    #[arg(long, requires = "smoke_frames")]
    smoke_resize: bool,
    /// Simulate one Vulkan draw failure and verify that presentation resumes.
    #[arg(long, requires = "smoke_frames")]
    smoke_recover: Option<SmokeLoss>,
}

#[derive(Clone, Copy, ValueEnum)]
enum SmokeLoss {
    Device,
    Surface,
}

impl SmokeLoss {
    fn error(self) -> ash::vk::Result {
        match self {
            Self::Device => ash::vk::Result::ERROR_DEVICE_LOST,
            Self::Surface => ash::vk::Result::ERROR_SURFACE_LOST_KHR,
        }
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
struct Config {
    sensitivity: f32,
    fov: f32,
    aim_zoom: u8,
    width: u32,
    height: u32,
    volume: f32,
    effects_volume: f32,
    interface_volume: f32,
    ambience_volume: f32,
    audio_device: Option<String>,
    interface_scale: f32,
    high_contrast: bool,
    detailed_materials: bool,
    bindings: Bindings,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            sensitivity: 0.0019,
            fov: 73.0,
            aim_zoom: 2,
            width: 1280,
            height: 800,
            volume: 0.45,
            effects_volume: 1.0,
            interface_volume: 0.75,
            ambience_volume: 0.25,
            audio_device: None,
            interface_scale: 1.0,
            high_contrast: false,
            detailed_materials: true,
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
        config.validate()?;
        Ok(config)
    }

    fn validate(&self) -> Result<()> {
        ensure!(
            (0.0001..=0.025).contains(&self.sensitivity)
                && (50.0..=110.0).contains(&self.fov)
                && matches!(self.aim_zoom, 2 | 4)
                && (640..=3840).contains(&self.width)
                && (400..=2160).contains(&self.height)
                && (0.0..=1.0).contains(&self.volume)
                && [
                    self.effects_volume,
                    self.interface_volume,
                    self.ambience_volume
                ]
                .into_iter()
                .all(|volume| (0.0..=1.0).contains(&volume))
                && self
                    .audio_device
                    .as_ref()
                    .is_none_or(|device| !device.is_empty() && device.len() <= 512)
                && (0.75..=1.25).contains(&self.interface_scale),
            "settings outside the supported range"
        );
        Input::new(&self.bindings)?;
        Ok(())
    }
}

#[derive(Clone, Deserialize, Serialize)]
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
    fire: String,
    aim: String,
    cycle_zoom: Option<String>,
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
            fire: "MouseLeft".into(),
            aim: "MouseRight".into(),
            cycle_zoom: None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Binding {
    Key(KeyCode),
    Mouse(MouseButton),
}

impl Binding {
    fn parse(name: &str) -> Option<Self> {
        Some(Self::Mouse(match name {
            "MouseLeft" => MouseButton::Left,
            "MouseRight" => MouseButton::Right,
            "MouseMiddle" => MouseButton::Middle,
            "MouseBack" => MouseButton::Back,
            "MouseForward" => MouseButton::Forward,
            _ => return key_code(name).map(Self::Key),
        }))
    }

    fn name(self) -> Option<String> {
        match self {
            Self::Key(key) => {
                let name = format!("{key:?}");
                key_code(&name).map(|_| name)
            }
            Self::Mouse(button) => Some(
                match button {
                    MouseButton::Left => "MouseLeft",
                    MouseButton::Right => "MouseRight",
                    MouseButton::Middle => "MouseMiddle",
                    MouseButton::Back => "MouseBack",
                    MouseButton::Forward => "MouseForward",
                    MouseButton::Other(_) => return None,
                }
                .into(),
            ),
        }
    }

    fn label(self) -> String {
        match self.name().as_deref().unwrap_or_default() {
            "ControlLeft" => "Left Ctrl".into(),
            "ControlRight" => "Right Ctrl".into(),
            "ShiftLeft" => "Left Shift".into(),
            "ShiftRight" => "Right Shift".into(),
            "AltLeft" => "Left Alt".into(),
            "AltRight" => "Right Alt".into(),
            "MouseLeft" => "Left Mouse".into(),
            "MouseRight" => "Right Mouse".into(),
            "MouseMiddle" => "Middle Mouse".into(),
            "MouseBack" => "Mouse Back".into(),
            "MouseForward" => "Mouse Forward".into(),
            name => name
                .trim_start_matches("Key")
                .trim_start_matches("Digit")
                .into(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Control {
    Forward,
    Back,
    Left,
    Right,
    Jump,
    Crouch,
    Walk,
    Reload,
    Pulse,
    Arc,
    Interact,
    Fire,
    Aim,
    CycleZoom,
}

impl Control {
    const ALL: [Self; 14] = [
        Self::Forward,
        Self::Back,
        Self::Left,
        Self::Right,
        Self::Jump,
        Self::Crouch,
        Self::Walk,
        Self::Reload,
        Self::Pulse,
        Self::Arc,
        Self::Interact,
        Self::Fire,
        Self::Aim,
        Self::CycleZoom,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Forward => "Move forward",
            Self::Back => "Move backward",
            Self::Left => "Strafe left",
            Self::Right => "Strafe right",
            Self::Jump => "Jump",
            Self::Crouch => "Crouch",
            Self::Walk => "Walk",
            Self::Reload => "Reload",
            Self::Pulse => "Pulse / Barrier kit",
            Self::Arc => "Arc / Arc kit",
            Self::Interact => "Interact",
            Self::Fire => "Fire",
            Self::Aim => "Hold to aim",
            Self::CycleZoom => "Switch zoom level",
        }
    }
}

impl Bindings {
    fn configured(&self, control: Control) -> Option<&str> {
        Some(match control {
            Control::Forward => &self.forward,
            Control::Back => &self.back,
            Control::Left => &self.left,
            Control::Right => &self.right,
            Control::Jump => &self.jump,
            Control::Crouch => &self.crouch,
            Control::Walk => &self.walk,
            Control::Reload => &self.reload,
            Control::Pulse => &self.pulse,
            Control::Arc => &self.arc,
            Control::Interact => self.interact.as_deref()?,
            Control::Fire => &self.fire,
            Control::Aim => &self.aim,
            Control::CycleZoom => self.cycle_zoom.as_deref()?,
        })
    }

    fn assign(&mut self, control: Control, name: String) {
        match control {
            Control::Forward => self.forward = name,
            Control::Back => self.back = name,
            Control::Left => self.left = name,
            Control::Right => self.right = name,
            Control::Jump => self.jump = name,
            Control::Crouch => self.crouch = name,
            Control::Walk => self.walk = name,
            Control::Reload => self.reload = name,
            Control::Pulse => self.pulse = name,
            Control::Arc => self.arc = name,
            Control::Interact => self.interact = Some(name),
            Control::Fire => self.fire = name,
            Control::Aim => self.aim = name,
            Control::CycleZoom => self.cycle_zoom = Some(name),
        }
    }

    fn resolve(&self) -> Result<[Binding; Control::ALL.len()]> {
        let mut keys = [None; Control::ALL.len()];
        for control in Control::ALL {
            if let Some(name) = self.configured(control) {
                let binding = Binding::parse(name)
                    .with_context(|| format!("Unsupported binding {name:?}"))?;
                ensure!(
                    !keys.contains(&Some(binding)),
                    "{} is already assigned",
                    binding.label()
                );
                keys[control as usize] = Some(binding);
            }
        }
        for (control, first) in [
            (Control::Interact, KeyCode::KeyE),
            (Control::CycleZoom, KeyCode::KeyV),
        ] {
            if keys[control as usize].is_none() {
                keys[control as usize] = [
                    first,
                    KeyCode::KeyF,
                    KeyCode::KeyG,
                    KeyCode::KeyT,
                    KeyCode::KeyU,
                    KeyCode::KeyV,
                    KeyCode::KeyB,
                    KeyCode::KeyH,
                    KeyCode::KeyJ,
                    KeyCode::KeyK,
                    KeyCode::KeyL,
                    KeyCode::KeyM,
                    KeyCode::KeyN,
                    KeyCode::KeyO,
                    KeyCode::KeyP,
                ]
                .into_iter()
                .map(Binding::Key)
                .find(|binding| !keys.contains(&Some(*binding)));
            }
        }
        Ok(keys.map(|slot| slot.expect("every control has a free binding")))
    }
}

struct Input {
    down: HashSet<Binding>,
    yaw: f32,
    pitch: f32,
    fire_pressed: Option<Instant>,
    jump: bool,
    reload: bool,
    select: Option<Weapon>,
    bindings: [Binding; Control::ALL.len()],
    labels: [String; Control::ALL.len()],
    alternate_zoom: bool,
}

impl Input {
    fn new(bindings: &Bindings) -> Result<Self> {
        let bindings = bindings.resolve()?;
        Ok(Self {
            down: HashSet::new(),
            yaw: 0.0,
            pitch: 0.0,
            fire_pressed: None,
            jump: false,
            reload: false,
            select: None,
            bindings,
            labels: bindings.map(Binding::label),
            alternate_zoom: false,
        })
    }

    fn sync_aim(&mut self, motion: Motion) {
        self.yaw = motion.yaw;
        self.pitch = motion.pitch;
    }

    fn clear(&mut self) {
        self.down.clear();
        self.fire_pressed = None;
        self.jump = false;
        self.reload = false;
        self.select = None;
    }

    fn sample(&mut self) -> PlayerInput {
        let jump = std::mem::take(&mut self.jump);
        PlayerInput {
            forward: f32::from(self.held(Control::Forward)) - f32::from(self.held(Control::Back)),
            strafe: f32::from(self.held(Control::Right)) - f32::from(self.held(Control::Left)),
            yaw: self.yaw,
            pitch: self.pitch,
            jump: jump || self.held(Control::Jump),
            crouch: self.held(Control::Crouch),
            walk: self.held(Control::Walk),
            fire: self.fire_pressed.take().is_some() || self.held(Control::Fire),
            view_tick: None,
            reload: std::mem::take(&mut self.reload),
            select: self.select.take(),
            interact: self.interacting(),
        }
    }

    fn interacting(&self) -> bool {
        self.held(Control::Interact)
    }

    fn held(&self, control: Control) -> bool {
        self.down.contains(&self.bindings[control as usize])
    }

    fn label(&self, control: Control) -> &str {
        &self.labels[control as usize]
    }

    fn zoom_level(&self, default: u8) -> u8 {
        if self.alternate_zoom {
            6 - default
        } else {
            default
        }
    }

    fn press(&mut self, binding: Binding) {
        if !self.down.insert(binding) {
            return;
        }
        match Control::ALL
            .into_iter()
            .find(|action| self.bindings[*action as usize] == binding)
        {
            Some(Control::Fire) => self.fire_pressed = Some(Instant::now()),
            Some(Control::Jump) => self.jump = true,
            Some(Control::Reload) => self.reload = true,
            Some(Control::Pulse) => self.select = Some(Weapon::Pulse),
            Some(Control::Arc) => self.select = Some(Weapon::Arc),
            Some(Control::CycleZoom) => self.alternate_zoom = !self.alternate_zoom,
            _ => (),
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
            "Enter" => Some(Enter),
            "NumpadEnter" => Some(NumpadEnter),
            "Backspace" => Some(Backspace),
            "Delete" => Some(Delete),
            "Tab" => Some(Tab),
            "AltLeft" => Some(AltLeft),
            "AltRight" => Some(AltRight),
            "Backquote" => Some(Backquote),
            "Backslash" => Some(Backslash),
            "BracketLeft" => Some(BracketLeft),
            "BracketRight" => Some(BracketRight),
            "CapsLock" => Some(CapsLock),
            "Comma" => Some(Comma),
            "ControlLeft" => Some(ControlLeft),
            "ControlRight" => Some(ControlRight),
            "ShiftLeft" => Some(ShiftLeft),
            "ShiftRight" => Some(ShiftRight),
            "ArrowUp" => Some(ArrowUp),
            "ArrowDown" => Some(ArrowDown),
            "ArrowLeft" => Some(ArrowLeft),
            "ArrowRight" => Some(ArrowRight),
            "Equal" => Some(Equal),
            "Minus" => Some(Minus),
            "Period" => Some(Period),
            "Quote" => Some(Quote),
            "Semicolon" => Some(Semicolon),
            "Slash" => Some(Slash),
            "F1" => Some(F1),
            "F2" => Some(F2),
            "F4" => Some(F4),
            "F6" => Some(F6),
            "F7" => Some(F7),
            "F8" => Some(F8),
            "F9" => Some(F9),
            "F10" => Some(F10),
            "F12" => Some(F12),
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
    hitboxes: bool,
    next_tick: Instant,
    last_present: Option<Instant>,
    duration_ms: f32,
    frames: u32,
    smoke_frames: Option<u32>,
    smoke_resize: bool,
    smoke_recover: Option<SmokeLoss>,
    metrics: Option<BufWriter<File>>,
    failure: Option<anyhow::Error>,
    menu: Option<menu::Menu>,
    kind: SessionKind,
    operators_path: Option<PathBuf>,
    settings_path: PathBuf,
    muted: bool,
    smoke_operation: bool,
    catalog: content::Catalog,
    landmarks: Vec<content::Placement>,
    preview_cameras: Vec<PreviewCamera>,
    preview: Option<usize>,
    animation_start: Instant,
    result_shown: bool,
    renderer_recovered: bool,
    occluded: bool,
    cursor: Option<PhysicalPosition<f64>>,
}

fn aimed_fov(base_fov: f32, zoom: u8) -> f32 {
    2.0 * ((base_fov.to_radians() * 0.5).tan() / f32::from(zoom)).atan()
}

struct PreviewCamera {
    label: String,
    eye: Vec3,
    direction: Vec3,
}

fn preview_cameras(arena: &Arena, landmarks: &[content::Placement]) -> Vec<PreviewCamera> {
    if landmarks.is_empty() {
        let overview = scene::overview(arena);
        let mut cameras = vec![PreviewCamera {
            label: arena.name().into(),
            eye: overview.eye(),
            direction: look(overview.yaw, overview.pitch),
        }];
        for team in Team::ALL {
            if let Some(spawn) = arena.team_spawns(team).next() {
                cameras.push(PreviewCamera {
                    label: format!("{team:?} start"),
                    eye: Motion {
                        position: spawn.position,
                        ..overview
                    }
                    .eye(),
                    direction: look(spawn.yaw, 0.0),
                });
            }
        }
        return cameras;
    }
    landmarks
        .iter()
        .map(|landmark| PreviewCamera {
            label: landmark.label.clone(),
            eye: landmark.position + landmark.view_offset,
            direction: -landmark.view_offset.normalize(),
        })
        .collect()
}

impl App {
    fn open_menu(&mut self) {
        self.set_capture(false);
        self.menu = Some(menu::Menu::pause());
    }

    fn replace_session(&mut self, arena: Arena, kind: SessionKind) -> Result<()> {
        let operators = avatar::Operators::load(self.operators_path.as_deref())?;
        let landmarks = self.catalog.placements(&arena)?.to_vec();
        let scene = Scene::new(
            &arena,
            operators,
            &self.catalog,
            &landmarks,
            self.config.detailed_materials,
        );
        let session = Session::new(&arena, kind.clone())?;
        let mut input = Input::new(&self.config.bindings)?;
        if let Some(motion) = session.motion() {
            input.sync_aim(motion);
        }
        self.set_capture(false);
        self.scene = scene;
        self.landmarks = landmarks;
        self.arena = arena;
        self.kind = kind;
        self.session = session;
        self.input = input;
        self.viewmodel = viewmodel::Viewmodel::default();
        self.hud = Hud::default();
        self.next_tick = Instant::now() + STEP;
        self.menu = None;
        self.result_shown = false;
        Ok(())
    }

    fn menu_input(
        &mut self,
        el: &ActiveEventLoop,
        handle: impl FnOnce(&mut menu::Menu, &mut Config) -> menu::Action,
    ) {
        let Some(mut menu) = self.menu.take() else {
            return;
        };
        self.audio.play(audio::Cue::Menu);
        let action = handle(&mut menu, &mut self.config);
        let result = match action {
            menu::Action::Stay => Ok(()),
            menu::Action::Resume => {
                self.next_tick = Instant::now() + STEP;
                return;
            }
            menu::Action::Quit => {
                el.exit();
                return;
            }
            menu::Action::Title => {
                self.session =
                    Session::new(&self.arena, SessionKind::Idle).expect("idle session cannot fail");
                self.kind = SessionKind::Idle;
                self.menu = Some(menu::Menu::title(String::new()));
                return;
            }
            menu::Action::Discover => menu.discover(),
            menu::Action::Restart => {
                self.session
                    .request_reconnect(&self.arena)
                    .and_then(|started| {
                        if started {
                            Ok(())
                        } else {
                            self.replace_session(self.arena.clone(), self.kind.clone())
                        }
                    })
            }
            menu::Action::Launch => menu
                .selection(&self.arena)
                .and_then(|(arena, kind)| self.replace_session(arena, kind)),
            menu::Action::Save => (|| -> Result<()> {
                self.config.validate()?;
                let operators = avatar::Operators::load(self.operators_path.as_deref())?;
                menu::save_settings(&self.settings_path, &self.config)?;
                let motion = self.session.motion();
                self.input = Input::new(&self.config.bindings)?;
                if let Some(motion) = motion {
                    self.input.sync_aim(motion);
                }
                self.audio = Audio::new(&self.config, self.muted);
                self.scene = Scene::new(
                    &self.arena,
                    operators,
                    &self.catalog,
                    &self.landmarks,
                    self.config.detailed_materials,
                );
                menu.settings_saved(&self.config);
                Ok(())
            })(),
        };
        match result {
            Ok(()) if matches!(action, menu::Action::Launch | menu::Action::Restart) => (),
            Ok(()) => self.menu = Some(menu),
            Err(error) => {
                menu.message = error.to_string();
                self.menu = Some(menu);
            }
        }
    }

    fn set_capture(&mut self, capture: bool) {
        if !capture {
            self.input.clear();
        }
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
            false
        };
        window.set_cursor_visible(!self.locked);
    }

    fn scope(&self) -> Option<u8> {
        (self.locked
            && self.menu.is_none()
            && self.preview.is_none()
            && !self.session.is_replay()
            && self.input.held(Control::Aim)
            && self
                .session
                .observation()
                .is_some_and(|state| state.local.alive()))
        .then(|| self.input.zoom_level(self.config.aim_zoom))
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
        if (self.menu.is_some() && self.session.network_info().is_none()
            || self.session.is_skirmish() && !self.locked)
            && self.smoke_frames.is_none()
        {
            self.next_tick = now + STEP;
        }
        let mut feedback_started = None;
        let mut steps = 0;
        while now >= self.next_tick && steps < 5 {
            let pressed = self.input.fire_pressed;
            let mut input = self.input.sample();
            if !self.locked {
                input = PlayerInput {
                    yaw: input.yaw,
                    pitch: input.pitch,
                    ..PlayerInput::default()
                };
            }
            if input.fire
                && let Some(view) = self.session.observation()
            {
                log::debug!(
                    "trigger view={} age_ms={:?} positions={:?}",
                    view.tick,
                    pressed.map(|at| at.elapsed().as_secs_f64() * 1000.),
                    view.visible
                        .iter()
                        .map(|p| (p.id, p.position))
                        .collect::<Vec<_>>()
                );
            }
            let interact = self.locked && self.input.interacting();
            let update = self.session.tick(&self.arena, input, interact, now)?;
            if let Some(motion) = update.reset_aim {
                self.input.clear();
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
                    EventKind::Shot {
                        player,
                        impact,
                        surface,
                        origin,
                        aim,
                        direction,
                        sample_tick,
                    } if player == local => {
                        log::debug!(
                            "shot tick={} view={} aim={:?} ray={direction:?} origin={origin:?} contact={surface:?} impact={impact:?}",
                            event.tick,
                            sample_tick,
                            aim
                        );
                        if self.session.network_info().is_none()
                            && !self.session.is_replay()
                            && pressed.is_some()
                        {
                            feedback_started = pressed;
                        }
                        self.scene.impact(now, impact, surface);
                        self.hud.shot(now, surface);
                        self.audio.play(audio::Cue::Fire);
                        self.viewmodel.fire(now);
                    }
                    EventKind::Gunshot {
                        sector,
                        volume,
                        elevation,
                    } => {
                        let angle = sector as f32 * std::f32::consts::PI / 8. - self.input.yaw;
                        self.audio.play_panned(
                            audio::Cue::Fire,
                            angle.sin() * 0.86,
                            volume as f32 * 0.01,
                        );
                        self.hud.sound(now, sector, elevation);
                    }
                    EventKind::Damage {
                        attacker, critical, ..
                    } if attacker == local => {
                        self.audio.play(audio::Cue::Hit);
                        self.hud.hit(now, critical);
                    }
                    EventKind::Damage {
                        victim, bearing, ..
                    } if victim == local => {
                        self.audio.play(audio::Cue::Hurt);
                        self.hud.hurt(now, bearing);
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
        if let Some(menu) = &mut self.menu {
            menu.poll_discovery();
        }
        if self.menu.is_none()
            && let Some(error) = self.session.connection_error()
        {
            let mut menu = menu::Menu::pause();
            menu.message = error.to_owned();
            self.menu = Some(menu);
            self.set_capture(false);
        }
        let result = if self.session.is_replay() {
            None
        } else if let Some(operation) = self.session.operation() {
            match operation.status {
                OperationStatus::Active => None,
                OperationStatus::Extracted => Some("EXTRACTION COMPLETE"),
                OperationStatus::TimedOut => Some("OPERATION FAILED - TIME EXPIRED"),
            }
        } else {
            self.session
                .observation()
                .filter(|state| state.round.phase == RoundPhase::Finished)
                .map(|state| scene::round_result(state, true))
        };
        if let Some(title) = result {
            if !self.result_shown
                && self.smoke_frames.is_none()
                && let Some(observation) = self.session.observation().cloned()
            {
                let menu = self.menu.get_or_insert_with(menu::Menu::pause);
                menu.result = Some((observation, title));
                self.set_capture(false);
                self.result_shown = true;
            }
        } else {
            self.result_shown = false;
        }
        let scope = self.scope();
        let Some(display) = &mut self.display else {
            return Ok(());
        };
        let size = display.window.inner_size();
        if self.occluded || size.width == 0 || size.height == 0 {
            return Ok(());
        }
        let observation = self.session.observation();
        let motion = self
            .session
            .motion()
            .unwrap_or_else(|| scene::overview(&self.arena));
        let (yaw, pitch) = if self.session.is_replay() || self.session.motion().is_none() {
            (motion.yaw, motion.pitch)
        } else {
            (self.input.yaw, self.input.pitch)
        };
        let (eye, direction) = self.preview.map_or_else(
            || (motion.eye(), look(yaw, pitch)),
            |index| {
                let camera = &self.preview_cameras[index];
                (camera.eye, camera.direction)
            },
        );
        let view = Mat4::look_to_rh(eye, direction, Vec3::Y);
        let projection = Mat4::perspective_rh(
            aimed_fov(self.config.fov, scope.unwrap_or(1)),
            size.width as f32 / size.height as f32,
            0.055,
            160.0,
        );
        let operation = self.session.operation();
        self.scene.update(
            &self.arena,
            self.session.visible(),
            self.hitboxes,
            now,
            eye,
            operation,
        );
        self.scene.animate(
            &self.catalog,
            &self.landmarks,
            now.duration_since(self.animation_start).as_secs_f32(),
        );
        if let Some((relay, briefing)) = observation
            .and_then(|state| state.relay)
            .filter(|relay| relay.version == RELAY_OBJECTIVE_VERSION)
            .zip(self.arena.operation())
        {
            self.scene.relay_markers(relay, briefing);
        }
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
            briefing: self.arena.operation(),
            interact_key: self.input.label(Control::Interact),
            kit_keys: [
                self.input.label(Control::Pulse),
                self.input.label(Control::Arc),
            ],
            scope_keys: [
                self.input.label(Control::Aim),
                self.input.label(Control::CycleZoom),
            ],
            scope,
            fov: aimed_fov(self.config.fov, scope.unwrap_or(1)),
            pitch,
            yaw,
            replay: self.session.replay_info(),
            diagnostics: self.diagnostics,
            frame_ms: self.duration_ms,
            online: self.session.network_info(),
            now,
            interface_scale: self.config.interface_scale,
            high_contrast: self.config.high_contrast,
        });
        if self.smoke_operation {
            ensure!(
                self.hud.has_operation_panel(),
                "operation HUD panel was not rendered"
            );
        }
        if let Some(menu) = &self.menu {
            self.hud.menu(
                size,
                menu,
                &self.config,
                self.session.status(),
                self.arena.name(),
                observation,
            );
        }
        if let Some(index) = self.preview {
            self.hud.preview(
                size,
                &self.preview_cameras[index].label,
                index,
                self.preview_cameras.len(),
            );
        }
        let cpu_before_draw_ms = now.elapsed().as_secs_f64() * 1000.0;
        let draw_at = Instant::now();
        let simulated_loss = (self.frames == 2)
            .then(|| self.smoke_recover.take())
            .flatten();
        let presented = if let Some(loss) = simulated_loss {
            Err(loss.error().into())
        } else {
            display.renderer.draw(
                &display.window,
                self.scene.vertices(),
                if scope.is_some() {
                    &[]
                } else {
                    self.viewmodel.vertices()
                },
                self.hud.vertices(),
                projection * view,
                Mat4::perspective_rh(
                    64.0_f32.to_radians(),
                    size.width as f32 / size.height as f32,
                    0.035,
                    3.0,
                ),
            )
        };
        let presented = match presented {
            Err(error)
                if !self.renderer_recovered
                    && matches!(
                        error.downcast_ref::<ash::vk::Result>(),
                        Some(
                            &ash::vk::Result::ERROR_DEVICE_LOST
                                | &ash::vk::Result::ERROR_SURFACE_LOST_KHR
                        )
                    ) =>
            {
                self.renderer_recovered = true;
                log::warn!("recreating Vulkan renderer after {error:#}");
                let Display { renderer, window } = self.display.take().expect("display exists");
                drop(renderer);
                let renderer = Renderer::new(&window, self.validation, self.metrics.is_some())
                    .context("recover Vulkan display")?;
                self.display = Some(Display { renderer, window });
                return Ok(());
            }
            result => result?,
        };
        if presented {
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
                let draw_ms = draw_at.elapsed().as_secs_f64() * 1000.0;
                let upload = display.renderer.upload_profile();
                let click_ms = feedback_started.map_or_else(String::new, |at| {
                    format!("{:.3}", at.elapsed().as_secs_f64() * 1000.)
                });
                let gpu_ms = upload
                    .gpu_ms_previous
                    .map_or_else(String::new, |ms| format!("{ms:.3}"));
                writeln!(
                    metrics,
                    "{},{interval_ms:.3},{},{},{tick},{visible},{health},{:.3},{:.3},{:.3},{ack_ms:.3},{cpu_before_draw_ms:.3},{draw_ms:.3},{},{:.3},{},{gpu_ms},{click_ms}",
                    self.frames,
                    size.width,
                    size.height,
                    motion.position.x,
                    motion.position.y,
                    motion.position.z,
                    upload.bytes,
                    upload.ms,
                    u8::from(upload.vertex_buffer_allocated),
                )?;
            }
            self.session.mark_presented();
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
            let renderer = Renderer::new(&window, self.validation, self.metrics.is_some())?;
            Ok(Display { renderer, window })
        })();
        match result {
            Ok(display) => {
                self.display = Some(display);
                self.occluded = false;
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
            WindowEvent::Focused(false) => {
                self.set_capture(false);
                self.cursor = None;
                if let Some(menu) = &mut self.menu {
                    menu.cancel_binding();
                }
            }
            WindowEvent::CursorMoved { position, .. } => self.cursor = Some(position),
            WindowEvent::CursorLeft { .. } => self.cursor = None,
            WindowEvent::Occluded(occluded) => {
                self.occluded = occluded;
                if occluded {
                    self.set_capture(false);
                }
            }
            WindowEvent::RedrawRequested => {
                if let Err(error) = self.frame(el) {
                    self.failure = Some(error);
                    el.exit();
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let binding = Binding::Mouse(button);
                if state == ElementState::Released {
                    self.input.down.remove(&binding);
                } else if let Some(menu) = &self.menu {
                    if menu.capturing() {
                        self.menu_input(el, |menu, config| menu.capture(binding, config));
                    } else if button == MouseButton::Left
                        && let Some(display) = &self.display
                        && let Some(cursor) = self.cursor
                        && let Some((row, direction)) = scene::MenuLayout::new(
                            display.window.inner_size(),
                            menu.row_count(),
                            menu.control_columns(),
                            self.config.interface_scale,
                        )
                        .pick(cursor, menu)
                    {
                        self.menu_input(el, |menu, config| menu.click(row, direction, config));
                    }
                } else if self.locked {
                    self.input.press(binding);
                } else if button == MouseButton::Left
                    && !self.session.is_replay()
                    && self.preview.is_none()
                {
                    self.set_capture(true);
                }
            }
            WindowEvent::KeyboardInput {
                event,
                is_synthetic,
                ..
            } => {
                let PhysicalKey::Code(key) = event.physical_key else {
                    return;
                };
                if event.state == ElementState::Released {
                    self.input.down.remove(&Binding::Key(key));
                    return;
                }
                if event.repeat || is_synthetic {
                    return;
                }
                if let Some(index) = &mut self.preview {
                    let count = self.preview_cameras.len();
                    match key {
                        KeyCode::Escape => el.exit(),
                        KeyCode::ArrowRight => *index = (*index + 1) % count,
                        KeyCode::ArrowLeft => *index = (*index + count - 1) % count,
                        _ => (),
                    }
                    return;
                }
                if self.menu.is_some() {
                    self.menu_input(el, |menu, config| menu.handle(&event, config));
                    return;
                }
                match key {
                    KeyCode::Escape => self.open_menu(),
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
                    _ if self.locked => self.input.press(Binding::Key(key)),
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
            let sensitivity = self.config.sensitivity / f32::from(self.scope().unwrap_or(1));
            self.input.yaw = (self.input.yaw + delta.0 as f32 * sensitivity + std::f32::consts::PI)
                .rem_euclid(std::f32::consts::TAU)
                - std::f32::consts::PI;
            self.input.pitch = (self.input.pitch - delta.1 as f32 * sensitivity)
                .clamp(-PlayerInput::MAX_PITCH, PlayerInput::MAX_PITCH);
        }
    }
}

fn main() -> Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let args = Args::parse();
    ensure!(
        args.smoke_recover.is_none() || args.smoke_frames.is_some_and(|frames| frames >= 3),
        "renderer recovery requires at least three smoke frames"
    );
    let interactive = args.connect.is_none()
        && args.replay.is_none()
        && !args.training
        && !args.skirmish
        && args.map.is_none()
        && args.bots.is_none()
        && args.seed.is_none()
        && !args.preview
        && args.smoke_frames.is_none();
    let settings_path = menu::settings_path();
    let mut startup_message = String::new();
    let config = if args.config.is_some() {
        Config::load(args.config.as_deref())?
    } else if settings_path.is_file() {
        match Config::load(Some(&settings_path)) {
            Ok(config) => config,
            Err(error) => {
                startup_message = format!("Settings defaulted: {error}");
                Config::default()
            }
        }
    } else {
        Config::default()
    };
    let arena = match args.map {
        Some(path) => Arena::load(&path)?,
        None if !args.training && args.connect.is_none() && args.replay.is_none() => {
            Arena::breakwater_terminal()
        }
        None => Arena::bundled(),
    };
    if args.check_content {
        let catalog = content::Catalog::load(args.content.as_deref())?;
        let landmarks = catalog.placements(&arena)?;
        let bots = arena.team_spawns(Team::Amber).count();
        if arena.operation().is_some() {
            ruststrike_gameplay::Skirmish::with_operation(arena.clone(), bots, 0)?;
        } else {
            ruststrike_gameplay::Skirmish::new(arena.clone(), bots, 0)?;
        }
        println!(
            "{} / {} / {} landmark cameras",
            arena.name(),
            arena.fingerprint(),
            landmarks.len()
        );
        return Ok(());
    }
    let kind = if interactive || args.preview {
        SessionKind::Idle
    } else if let Some(path) = args.replay {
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
        let seed = args.seed.unwrap_or_else(random_seed);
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
            difficulty: Difficulty::default(),
        }
    };
    let smoke_operation = args.smoke_frames.is_some()
        && matches!(
            &kind,
            SessionKind::Skirmish {
                operation: true,
                ..
            }
        );
    let session = Session::new(&arena, kind.clone())?;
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
                "frame,interval_ms,width,height,server_tick,visible_players,health,x,y,z,ack_ms,cpu_before_draw_ms,draw_ms,uploaded_bytes,upload_ms,vertex_buffer_allocated,gpu_ms_previous,local_press_to_present_ms"
            )?;
            Ok(writer)
        })
        .transpose()?;
    let catalog = content::Catalog::load(args.content.as_deref())?;
    let landmarks = catalog.placements(&arena)?.to_vec();
    let preview_cameras = if args.preview {
        preview_cameras(&arena, &landmarks)
    } else {
        Vec::new()
    };
    let scene = Scene::new(
        &arena,
        avatar::Operators::load(args.operators.as_deref())?,
        &catalog,
        &landmarks,
        config.detailed_materials,
    );
    let mut app = App {
        display: None,
        scene,
        hud: Hud::default(),
        viewmodel: viewmodel::Viewmodel::default(),
        arena,
        session,
        audio: Audio::new(&config, args.mute),
        input,
        config,
        locked: false,
        validation: args.validation,
        diagnostics: false,
        hitboxes: args.hitboxes,
        next_tick: Instant::now(),
        last_present: None,
        duration_ms: 16.67,
        frames: 0,
        smoke_frames: args.smoke_frames,
        smoke_resize: args.smoke_resize,
        smoke_recover: args.smoke_recover,
        metrics,
        failure: None,
        menu: interactive.then(|| menu::Menu::title(startup_message)),
        kind,
        operators_path: args.operators,
        settings_path,
        muted: args.mute,
        smoke_operation,
        catalog,
        landmarks,
        preview_cameras,
        preview: args.preview.then_some(0),
        animation_start: Instant::now(),
        result_shown: false,
        renderer_recovered: false,
        occluded: false,
        cursor: None,
    };
    EventLoop::new()?.run_app(&mut app)?;
    app.session.log_bot_stats();
    if let Some(metrics) = &mut app.metrics {
        metrics.flush()?;
    }
    if let Some(error) = app.failure {
        return Err(error);
    }
    Ok(())
}

fn random_seed() -> u64 {
    RandomState::new().build_hasher().finish()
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn short_click_is_sampled_once() {
        let mut input = Input::new(&Bindings::default()).unwrap();
        let left = Binding::Mouse(MouseButton::Left);
        input.press(left);
        input.down.remove(&left);
        assert!(input.sample().fire);
        for _ in 0..4 {
            assert!(!input.sample().fire);
        }
        input.press(left);
        for _ in 0..5 {
            assert!(input.sample().fire);
        }
        input.down.remove(&left);
        assert!(!input.sample().fire);
        input.press(left);
        input.clear();
        assert!(!input.sample().fire);
    }

    #[test]
    fn aim_multiplies_screen_projection_and_preserves_base_fov() {
        for base in [50.0_f32, 73.0, 110.0] {
            let tangent = (base.to_radians() * 0.5).tan();
            for zoom in [1, 2, 4] {
                let magnification = tangent / (aimed_fov(base, zoom) * 0.5).tan();
                assert!((magnification - f32::from(zoom)).abs() < 0.00001);
            }
        }
    }

    #[test]
    fn remapped_mouse_and_legacy_keyboard_bindings_feed_gameplay() -> Result<()> {
        let config: Config = toml::from_str("[bindings]\nreload = 'KeyV'\nfire = 'MouseMiddle'")?;
        let mut input = Input::new(&config.bindings)?;
        assert_eq!(input.label(Control::Reload), "V");
        assert_ne!(input.label(Control::CycleZoom), "V");
        input.press(Binding::Mouse(MouseButton::Left));
        assert!(!input.sample().fire);
        input.press(Binding::Mouse(MouseButton::Middle));
        input.press(Binding::Key(KeyCode::KeyV));
        assert!(input.sample().reload);
        assert!(input.sample().fire);
        let cycle = input.bindings[Control::CycleZoom as usize];
        input.press(cycle);
        input.press(cycle);
        assert_eq!(input.zoom_level(config.aim_zoom), 4);
        input.press(Binding::Mouse(MouseButton::Right));
        assert!(input.held(Control::Aim));
        input.clear();
        assert!(!input.held(Control::Aim));
        assert!(!input.sample().fire);
        Ok(())
    }
}
