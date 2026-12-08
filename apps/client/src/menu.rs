use std::{
    ffi::OsString,
    fs::{self, OpenOptions},
    io::Write,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::mpsc,
};

use anyhow::{Context, Result, ensure};
use ruststrike_api::net::{Capabilities, DEFAULT_LISTEN, NetError, discover};
use ruststrike_core::{Observation, Team};
use ruststrike_gameplay::{Arena, Difficulty};
use winit::{
    event::KeyEvent,
    keyboard::{KeyCode, PhysicalKey},
};

use crate::{Binding, Bindings, Config, Control, session::SessionKind};

const MAPS: [&str; 4] = [
    "Breakwater Terminal",
    "Relay 9",
    "Furnace Quay",
    "Switchyard",
];
const SESSION_MAP: usize = MAPS.len();
const MODES: [&str; 3] = ["Operation", "Skirmish", "Practice"];
const SETTINGS_CONTROLS: usize = 10;
const CONTROL_COUNT: usize = Control::ALL.len();
const DEFAULT_ZOOM: usize = CONTROL_COUNT;
const RESET_CONTROLS: usize = CONTROL_COUNT + 1;
const CONTROLS_BACK: usize = CONTROL_COUNT + 2;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Title,
    Pause,
    Offline,
    Direct,
    Replay,
    Settings,
    Controls,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Stay,
    Resume,
    Launch,
    Restart,
    Title,
    Save,
    Discover,
    Quit,
}

pub struct Menu {
    page: Page,
    parent: Page,
    pub selected: usize,
    pub message: String,
    map: usize,
    mode: usize,
    difficulty: usize,
    endpoint: String,
    path: String,
    map_path: String,
    token_file: String,
    discovery: Option<mpsc::Receiver<Result<Capabilities, NetError>>>,
    pub result: Option<(Observation, &'static str)>,
    settings_before: Option<Config>,
    audio_devices: Vec<String>,
    binding_target: Option<Control>,
}

impl Menu {
    pub fn title(message: String) -> Self {
        Self {
            page: Page::Title,
            parent: Page::Title,
            selected: 0,
            message,
            map: 0,
            mode: 0,
            difficulty: 1,
            endpoint: DEFAULT_LISTEN.to_string(),
            path: String::new(),
            map_path: String::new(),
            token_file: String::new(),
            discovery: None,
            result: None,
            settings_before: None,
            audio_devices: Vec::new(),
            binding_target: None,
        }
    }

    pub fn pause() -> Self {
        Self {
            page: Page::Pause,
            ..Self::title(String::new())
        }
    }

    pub fn heading(&self) -> &'static str {
        match self.page {
            Page::Title => "RustStrike",
            Page::Pause if self.result.is_some() => "Match results",
            Page::Pause => "Session menu",
            Page::Offline => "Offline play",
            Page::Direct => "Join server",
            Page::Replay => "Open replay",
            Page::Settings => "Settings",
            Page::Controls => "Controls",
        }
    }

    pub fn row_count(&self) -> usize {
        match self.page {
            Page::Title | Page::Pause | Page::Replay => 5,
            Page::Offline => 6,
            Page::Direct => 7,
            Page::Settings => 14,
            Page::Controls => CONTROLS_BACK + 1,
        }
    }

    pub fn control_columns(&self) -> usize {
        if self.page == Page::Controls {
            CONTROL_COUNT / 2
        } else {
            0
        }
    }

    pub fn footer(&self) -> &'static str {
        match self.page {
            _ if self.capturing() => "Esc cancels binding",
            Page::Controls => "Enter to edit   /   Arrows to adjust   /   Esc back",
            Page::Settings => "Arrows to adjust   /   Enter to confirm   /   Esc back",
            Page::Offline | Page::Replay | Page::Direct => {
                "Arrows to adjust   /   Del clears text   /   Esc back"
            }
            _ => "Up / Down to select   /   Enter to confirm",
        }
    }

    pub fn shows_session(&self) -> bool {
        self.page == Page::Pause
    }

    pub fn rows(&self, config: &Config) -> Vec<String> {
        let map = MAPS.get(self.map).copied().unwrap_or("Current session");
        match self.page {
            Page::Title => [
                "Play Offline",
                "Join Server",
                "Open Replay",
                "Settings",
                "Quit",
            ]
            .map(str::to_owned)
            .into(),
            Page::Pause => [
                "Resume",
                "Restart or Reconnect",
                "Main Menu",
                "Open Replay",
                "Settings",
            ]
            .map(str::to_owned)
            .into(),
            Page::Offline => vec![
                format!("Mode  < {} >", MODES[self.mode]),
                format!("Arena  < {map} >"),
                format!("Custom map  {}", file_label(&self.path, "Optional")),
                format!("Bots  < {} >", Difficulty::ALL[self.difficulty].label()),
                "Start".into(),
                "Back".into(),
            ],
            Page::Direct => vec![
                format!("Address  {}", self.endpoint),
                format!("Arena  < {map} >"),
                format!("Token file  {}", file_label(&self.token_file, "Optional")),
                format!("Custom map  {}", file_label(&self.map_path, "Optional")),
                "Connect".into(),
                "Check server".into(),
                "Back".into(),
            ],
            Page::Replay => vec![
                format!("Replay file  {}", file_label(&self.path, "Required")),
                format!("Arena  < {map} >"),
                format!("Custom map  {}", file_label(&self.map_path, "Optional")),
                "Play".into(),
                "Back".into(),
            ],
            Page::Settings => vec![
                format!("Sensitivity  < {:.4} >", config.sensitivity),
                format!("Field of view  < {:.0} >", config.fov),
                format!("Volume  < {:.0}% >", config.volume * 100.0),
                format!(
                    "Interface scale  < {:.0}% >",
                    config.interface_scale * 100.0
                ),
                format!(
                    "High contrast  < {} >",
                    if config.high_contrast { "On" } else { "Off" }
                ),
                format!(
                    "Materials and light  < {} >",
                    if config.detailed_materials {
                        "Detailed"
                    } else {
                        "Low"
                    }
                ),
                format!("Effects  < {:.0}% >", config.effects_volume * 100.0),
                format!(
                    "Interface cues  < {:.0}% >",
                    config.interface_volume * 100.0
                ),
                format!("Ambience  < {:.0}% >", config.ambience_volume * 100.0),
                format!(
                    "Audio output  < {} >",
                    file_label(
                        config.audio_device.as_deref().unwrap_or_default(),
                        "System default"
                    )
                ),
                "Controls...".into(),
                "Save settings".into(),
                "Restore defaults".into(),
                "Back".into(),
            ],
            Page::Controls => {
                let resolved = config.bindings.resolve().ok();
                let mut rows: Vec<_> = Control::ALL
                    .into_iter()
                    .map(|control| {
                        let value = if self.binding_target == Some(control) {
                            "Waiting...".into()
                        } else {
                            resolved.map_or_else(
                                || "Invalid".into(),
                                |keys| keys[control as usize].label(),
                            )
                        };
                        format!("{}\t{value}", control.label())
                    })
                    .collect();
                rows.push(format!("Default magnification  < {}× >", config.aim_zoom));
                rows.push("Reset controls".into());
                rows.push("Back to settings".into());
                rows
            }
        }
    }

    fn open(&mut self, page: Page) {
        self.parent = self.page;
        self.page = page;
        self.selected = 0;
        self.message.clear();
        self.path.clear();
        self.map_path.clear();
        self.map = match page {
            Page::Replay if self.parent == Page::Pause => SESSION_MAP,
            Page::Direct | Page::Replay => 1,
            _ => 0,
        };
    }

    fn back(&mut self) {
        self.page = self.parent;
        self.selected = 0;
        self.message.clear();
        self.discovery = None;
    }

    pub fn discover(&mut self) -> Result<()> {
        if self.discovery.is_some() {
            return Ok(());
        }
        let address = self.address()?;
        let (sender, receiver) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("ruststrike-discover".into())
            .spawn(move || {
                let _ = sender.send(discover(address));
            })?;
        self.discovery = Some(receiver);
        self.message = "Checking the specified server...".into();
        Ok(())
    }

    pub fn poll_discovery(&mut self) {
        let Some(receiver) = &self.discovery else {
            return;
        };
        let result = match receiver.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.discovery = None;
                self.message = "Discovery worker stopped.".into();
                return;
            }
        };
        self.discovery = None;
        self.message = match result {
            Err(error) => error.to_string(),
            Ok(info) => {
                let bundled = (0..MAPS.len()).find(|&index| {
                    bundled_arena(index)
                        .is_ok_and(|arena| arena.fingerprint() == info.map_fingerprint)
                });
                if let Some(index) = bundled {
                    self.map = index;
                    self.map_path.clear();
                }
                let mode = if info.rules.cooperative {
                    "Cooperative calibration"
                } else if info.rules.relay_control {
                    "Relay control"
                } else {
                    "Elimination"
                };
                format!(
                    "{} / {mode} / {:?} / {} slots",
                    bundled.map_or("Custom map required", |index| MAPS[index]),
                    info.mode,
                    info.max_players
                )
            }
        };
    }

    fn address(&self) -> Result<SocketAddr> {
        self.endpoint
            .trim()
            .parse()
            .context("Enter an IP address and port")
    }

    pub fn settings_saved(&mut self, settings: &Config) {
        self.settings_before = Some(settings.clone());
        self.message = "Settings saved".into();
    }

    fn back_with_settings(&mut self, config: &mut Config) {
        if let Some(before) = self.settings_before.take() {
            *config = before;
        }
        self.back();
    }

    pub fn handle(&mut self, event: &KeyEvent, config: &mut Config) -> Action {
        let PhysicalKey::Code(key) = event.physical_key else {
            return Action::Stay;
        };
        self.press(key, event.text.as_deref(), config)
    }

    pub fn capturing(&self) -> bool {
        self.binding_target.is_some()
    }

    pub fn cancel_binding(&mut self) {
        if self.binding_target.take().is_some() {
            self.message = "Binding canceled".into();
        }
    }

    pub fn capture(&mut self, binding: Binding, config: &mut Config) -> Action {
        let Some(target) = self.binding_target else {
            return Action::Stay;
        };
        let Some(name) = binding.name() else {
            self.message = "Reserved or unsupported input. Try another.".into();
            return Action::Stay;
        };
        match config.bindings.resolve() {
            Ok(keys) => {
                if let Some(other) = Control::ALL
                    .into_iter()
                    .find(|other| *other != target && keys[*other as usize] == binding)
                {
                    self.message = format!("{} is assigned to {}", binding.label(), other.label());
                } else {
                    config.bindings.assign(target, name);
                    self.binding_target = None;
                    self.message = "Binding updated. Save from Settings to apply.".into();
                }
            }
            Err(error) => self.message = error.to_string(),
        }
        Action::Stay
    }

    pub fn click(&mut self, row: usize, direction: i32, config: &mut Config) -> Action {
        self.selected = row;
        if direction != 0 {
            self.adjust(direction, config);
            Action::Stay
        } else {
            self.press(KeyCode::Enter, None, config)
        }
    }

    pub fn adjustable(&self, row: usize) -> bool {
        matches!(
            (self.page, row),
            (Page::Offline, 0 | 1 | 3)
                | (Page::Direct | Page::Replay, 1)
                | (Page::Settings, 0..=9)
                | (Page::Controls, DEFAULT_ZOOM)
        )
    }

    fn close_controls(&mut self) {
        self.page = Page::Settings;
        self.selected = SETTINGS_CONTROLS;
        self.message.clear();
    }

    fn press(&mut self, key: KeyCode, text: Option<&str>, config: &mut Config) -> Action {
        if self.capturing() {
            if key == KeyCode::Escape {
                self.cancel_binding();
                return Action::Stay;
            }
            return self.capture(Binding::Key(key), config);
        }
        match key {
            KeyCode::Escape => match self.page {
                Page::Pause => return Action::Resume,
                Page::Title => return Action::Quit,
                Page::Controls => self.close_controls(),
                _ => self.back_with_settings(config),
            },
            KeyCode::ArrowUp | KeyCode::ArrowDown | KeyCode::Tab => {
                let count = self.row_count();
                self.selected = (self.selected
                    + if key == KeyCode::ArrowUp {
                        count - 1
                    } else {
                        1
                    })
                    % count;
            }
            KeyCode::ArrowLeft | KeyCode::ArrowRight => {
                self.adjust(if key == KeyCode::ArrowLeft { -1 } else { 1 }, config)
            }
            KeyCode::Enter | KeyCode::NumpadEnter => match (self.page, self.selected) {
                (Page::Title, 0) => self.open(Page::Offline),
                (Page::Title, 1) => self.open(Page::Direct),
                (Page::Title, 2) => self.open(Page::Replay),
                (Page::Title, 3) | (Page::Pause, 4) => {
                    self.settings_before = Some(config.clone());
                    self.audio_devices = crate::audio::devices();
                    self.open(Page::Settings);
                }
                (Page::Title, 4) => return Action::Quit,
                (Page::Pause, 0) => return Action::Resume,
                (Page::Pause, 1) => return Action::Restart,
                (Page::Pause, 2) => return Action::Title,
                (Page::Pause, 3) => self.open(Page::Replay),
                (Page::Replay, 3) | (Page::Offline | Page::Direct, 4) => return Action::Launch,
                (Page::Direct, 5) => return Action::Discover,
                (Page::Settings, SETTINGS_CONTROLS) => {
                    self.page = Page::Controls;
                    self.selected = 0;
                    self.message.clear();
                }
                (Page::Settings, 11) => return Action::Save,
                (Page::Settings, 12) => {
                    *config = Config::default();
                    return Action::Save;
                }
                (Page::Controls, DEFAULT_ZOOM) => self.adjust(1, config),
                (Page::Controls, RESET_CONTROLS) => {
                    config.bindings = Bindings::default();
                    config.aim_zoom = Config::default().aim_zoom;
                    self.message = "Defaults restored. Save from Settings to apply.".into();
                }
                (Page::Controls, CONTROLS_BACK) => self.close_controls(),
                (Page::Controls, index) if index < CONTROL_COUNT => {
                    self.binding_target = Some(Control::ALL[index]);
                    self.message = "Press a key or mouse button".into();
                }
                (Page::Replay, 4)
                | (Page::Offline, 5)
                | (Page::Direct, 6)
                | (Page::Settings, 13) => self.back_with_settings(config),
                _ => (),
            },
            _ => {
                let field = match (self.page, self.selected) {
                    (Page::Direct, 0) => &mut self.endpoint,
                    (Page::Direct, 2) => &mut self.token_file,
                    (Page::Direct, 3) | (Page::Replay, 2) => &mut self.map_path,
                    (Page::Offline, 2) | (Page::Replay, 0) => &mut self.path,
                    _ => return Action::Stay,
                };
                match key {
                    KeyCode::Backspace => {
                        field.pop();
                    }
                    KeyCode::Delete => field.clear(),
                    _ => field.extend(
                        text.unwrap_or_default()
                            .chars()
                            .filter(|character| !character.is_control())
                            .take(512_usize.saturating_sub(field.chars().count())),
                    ),
                }
            }
        }
        Action::Stay
    }

    fn adjust(&mut self, direction: i32, config: &mut Config) {
        match (self.page, self.selected) {
            (Page::Controls, DEFAULT_ZOOM) => config.aim_zoom = 6 - config.aim_zoom,
            (Page::Controls, index) if index < CONTROL_COUNT => {
                let column = self.control_columns();
                self.selected = (index + column) % CONTROL_COUNT;
            }
            (Page::Offline, 0) => {
                self.mode = (self.mode as i32 + direction).rem_euclid(MODES.len() as i32) as usize
            }
            (Page::Offline | Page::Direct | Page::Replay, 1) => {
                let count = MAPS.len()
                    + usize::from(self.page == Page::Replay && self.parent == Page::Pause);
                self.map = (self.map as i32 + direction).rem_euclid(count as i32) as usize;
            }
            (Page::Offline, 3) => {
                self.difficulty = (self.difficulty as i32 + direction)
                    .rem_euclid(Difficulty::ALL.len() as i32)
                    as usize;
            }
            (Page::Settings, 0) => {
                config.sensitivity =
                    (config.sensitivity + direction as f32 * 0.0002).clamp(0.0001, 0.025)
            }
            (Page::Settings, 1) => {
                config.fov = (config.fov + direction as f32 * 2.0).clamp(50.0, 110.0)
            }
            (Page::Settings, 2) => {
                config.volume = (config.volume + direction as f32 * 0.05).clamp(0.0, 1.0)
            }
            (Page::Settings, 3) => {
                config.interface_scale =
                    (config.interface_scale + direction as f32 * 0.05).clamp(0.75, 1.25)
            }
            (Page::Settings, 4) => config.high_contrast = !config.high_contrast,
            (Page::Settings, 5) => config.detailed_materials = !config.detailed_materials,
            (Page::Settings, 6..=8) => {
                let volume = match self.selected {
                    6 => &mut config.effects_volume,
                    7 => &mut config.interface_volume,
                    _ => &mut config.ambience_volume,
                };
                *volume = (*volume + direction as f32 * 0.05).clamp(0.0, 1.0);
            }
            (Page::Settings, 9) => {
                let current = self
                    .audio_devices
                    .iter()
                    .position(|device| Some(device) == config.audio_device.as_ref())
                    .map_or(0, |index| index + 1);
                let next =
                    (current as i32 + direction).rem_euclid(self.audio_devices.len() as i32 + 1);
                config.audio_device = self
                    .audio_devices
                    .get(next.wrapping_sub(1) as usize)
                    .cloned();
            }
            _ => (),
        }
    }

    pub fn selection(&self, session_arena: &Arena) -> Result<(Arena, SessionKind)> {
        let map_path = if self.page == Page::Offline {
            &self.path
        } else {
            &self.map_path
        };
        let arena = if !map_path.trim().is_empty() {
            Arena::load(Path::new(map_path.trim()))?
        } else if self.map == SESSION_MAP {
            session_arena.clone()
        } else {
            bundled_arena(self.map)?
        };
        let kind = match self.page {
            Page::Offline if self.mode == 2 => SessionKind::Training,
            Page::Offline => {
                ensure!(
                    self.mode != 0 || arena.operation().is_some(),
                    "This arena has no operation. Choose Breakwater Terminal, Furnace Quay, or Skirmish."
                );
                SessionKind::Skirmish {
                    count: arena.team_spawns(Team::Amber).count().min(4),
                    seed: crate::random_seed(),
                    operation: self.mode == 0,
                    difficulty: Difficulty::ALL[self.difficulty],
                }
            }
            Page::Direct => SessionKind::Online(
                self.address()?,
                (!self.token_file.trim().is_empty())
                    .then(|| crate::read_token(Path::new(self.token_file.trim())))
                    .transpose()?,
            ),
            Page::Replay => {
                ensure!(
                    !self.path.trim().is_empty(),
                    "Enter the path to a replay file"
                );
                SessionKind::Replay(PathBuf::from(self.path.trim()))
            }
            _ => unreachable!("selection only launches sessions"),
        };
        Ok((arena, kind))
    }
}

fn bundled_arena(index: usize) -> Result<Arena> {
    Ok(match index {
        0 => Arena::breakwater_terminal(),
        1 => Arena::bundled(),
        2 => Arena::furnace_quay(),
        _ => Arena::parse(include_str!("../../../assets/maps/switchyard.toml"))?,
    })
}

fn file_label(path: &str, fallback: &str) -> String {
    if path.is_empty() {
        return fallback.into();
    }
    let tail: Vec<_> = path.chars().rev().take(35).collect();
    tail.into_iter().rev().collect()
}

pub(super) fn settings_path() -> PathBuf {
    let base = if cfg!(target_os = "windows") {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|base| PathBuf::from(base).join("Library/Application Support"))
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .filter(|base| Path::new(base).is_absolute())
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|base| PathBuf::from(base).join(".config")))
    };
    base.unwrap_or_else(std::env::temp_dir)
        .join("ruststrike/client.toml")
}

pub(super) fn save_settings(path: &Path, config: &Config) -> Result<()> {
    let parent = path.parent().context("settings path has no parent")?;
    fs::create_dir_all(parent)?;
    let mut name = OsString::from("client.toml.");
    name.push(format!("{:016x}.tmp", crate::random_seed()));
    let temporary = parent.join(name);
    let source = toml::to_string(config)?;
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&temporary)?;
    let written = file
        .write_all(source.as_bytes())
        .and_then(|()| file.sync_all());
    drop(file);
    if let Err(error) = written.and_then(|()| fs::rename(&temporary, path)) {
        let _ = fs::remove_file(temporary);
        return Err(error).with_context(|| format!("save settings to {}", path.display()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_opens_offline_selection_and_pause_can_return_to_title() -> Result<()> {
        let mut menu = Menu::title(String::new());
        let mut config = Config::default();
        assert_eq!(
            menu.press(KeyCode::Enter, None, &mut config) as u8,
            Action::Stay as u8
        );
        let arena = Arena::breakwater_terminal();
        let (_, kind) = menu.selection(&arena)?;
        assert!(matches!(
            kind,
            SessionKind::Skirmish {
                operation: true,
                ..
            }
        ));
        menu.path = "missing-test-arena.toml".into();
        assert!(menu.selection(&arena).is_err());
        menu.press(KeyCode::Escape, None, &mut config);
        assert_eq!(menu.page as u8, Page::Title as u8);
        let mut pause = Menu::pause();
        pause.selected = 2;
        assert!(matches!(
            pause.press(KeyCode::Enter, None, &mut config),
            Action::Title
        ));
        Ok(())
    }

    #[test]
    fn replay_from_session_uses_the_current_arena_and_can_select_another() -> Result<()> {
        let mut config = Config::default();
        let source = include_str!("../../../assets/maps/switchyard.toml")
            .replace("Switchyard", "Test Switchyard");
        let current = Arena::parse(&source)?;
        let mut menu = Menu::pause();
        menu.selected = 3;
        menu.press(KeyCode::Enter, None, &mut config);
        menu.path = "match.jsonl".into();
        assert_eq!(
            menu.selection(&current)?.0.fingerprint(),
            current.fingerprint()
        );

        menu.press(KeyCode::ArrowDown, None, &mut config);
        menu.press(KeyCode::ArrowRight, None, &mut config);
        assert_eq!(menu.selection(&current)?.0.name(), "Breakwater Terminal");
        menu.press(KeyCode::ArrowLeft, None, &mut config);
        assert_eq!(
            menu.selection(&current)?.0.fingerprint(),
            current.fingerprint()
        );
        Ok(())
    }

    #[test]
    fn settings_round_trip_and_reject_bad_values_and_bindings() -> Result<()> {
        let directory =
            std::env::temp_dir().join(format!("ruststrike-settings-{}", crate::random_seed()));
        let path = directory.join("client.toml");
        let mut config = Config {
            high_contrast: true,
            interface_scale: 1.2,
            aim_zoom: 4,
            ..Config::default()
        };
        config.bindings.assign(Control::Aim, "MouseMiddle".into());
        let result = (|| -> Result<()> {
            save_settings(&path, &config)?;
            let restored = Config::load(Some(&path))?;
            assert!(restored.high_contrast);
            assert_eq!(restored.interface_scale, 1.2);
            assert_eq!(restored.aim_zoom, 4);
            assert!(
                restored.bindings.resolve()?[Control::Aim as usize]
                    == Binding::parse("MouseMiddle").unwrap()
            );
            fs::write(&path, "volume = 2.0")?;
            assert!(Config::load(Some(&path)).is_err());
            fs::write(&path, "[bindings]\nforward = 'Invalid'")?;
            assert!(Config::load(Some(&path)).is_err());
            fs::write(&path, "aim_zoom = 3")?;
            assert!(Config::load(Some(&path)).is_err());
            Ok(())
        })();
        fs::remove_dir_all(directory)?;
        result
    }

    #[test]
    fn controls_reject_duplicates_and_reserved_keys_then_save_from_pause() -> Result<()> {
        let mut menu = Menu::pause();
        let mut config = Config::default();
        menu.click(4, 0, &mut config);
        menu.click(SETTINGS_CONTROLS, 0, &mut config);
        menu.click(Control::Aim as usize, 0, &mut config);
        menu.capture(Binding::parse("MouseLeft").unwrap(), &mut config);
        assert!(menu.capturing() && menu.message.contains("assigned to Fire"));
        menu.press(KeyCode::F5, None, &mut config);
        assert!(menu.capturing() && menu.message.contains("Reserved"));
        menu.press(KeyCode::Escape, None, &mut config);
        assert!(!menu.capturing());
        assert_eq!(config.bindings.aim, "MouseRight");
        menu.click(Control::Aim as usize, 0, &mut config);
        menu.capture(Binding::parse("MouseBack").unwrap(), &mut config);
        menu.click(DEFAULT_ZOOM, 1, &mut config);
        menu.press(KeyCode::Escape, None, &mut config);
        assert!(menu.page == Page::Settings);
        assert!(menu.click(11, 0, &mut config) == Action::Save);
        menu.settings_saved(&config);
        menu.click(SETTINGS_CONTROLS, 0, &mut config);
        menu.click(RESET_CONTROLS, 0, &mut config);
        assert_eq!(config.bindings.aim, "MouseRight");
        menu.press(KeyCode::Escape, None, &mut config);
        menu.press(KeyCode::Escape, None, &mut config);
        assert!(menu.page == Page::Pause);
        assert_eq!(config.bindings.aim, "MouseBack");
        assert_eq!(config.aim_zoom, 4);
        config.validate()
    }
}
