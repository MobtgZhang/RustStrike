use crate::Config;

#[cfg(feature = "audio")]
use rodio::{DeviceTrait, Source, buffer::SamplesBuffer, cpal::traits::HostTrait};

#[derive(Clone, Copy)]
pub enum Cue {
    Fire,
    Hit,
    Hurt,
    Reload,
    Round,
    Menu,
}

pub struct Audio {
    #[cfg(feature = "audio")]
    stream: Option<rodio::OutputStream>,
    #[cfg(feature = "audio")]
    samples: [SamplesBuffer; 6],
}

impl Audio {
    pub fn new(config: &Config, muted: bool) -> Self {
        #[cfg(feature = "audio")]
        {
            Self::with_output(config, muted, || {
                open_output(config.audio_device.as_deref())
            })
        }
        #[cfg(not(feature = "audio"))]
        {
            let _ = (config, muted);
            Self {}
        }
    }

    #[cfg(feature = "audio")]
    fn with_output<E: std::fmt::Display>(
        config: &Config,
        muted: bool,
        open: impl FnOnce() -> Result<rodio::OutputStream, E>,
    ) -> Self {
        let stream = if !muted && config.volume > 0.0 {
            match open() {
                Ok(mut stream) => {
                    stream.log_on_drop(false);
                    Some(stream)
                }
                Err(error) => {
                    log::warn!("audio output unavailable: {error}");
                    None
                }
            }
        } else {
            None
        };
        let score = score();
        let samples = [
            Cue::Fire,
            Cue::Hit,
            Cue::Hurt,
            Cue::Reload,
            Cue::Round,
            Cue::Menu,
        ]
        .map(|cue| {
            let category = match cue {
                Cue::Round | Cue::Menu => config.interface_volume,
                _ => config.effects_volume,
            };
            SamplesBuffer::new(
                1,
                24_000,
                synthesize(cue, config.volume * category, &score.interface),
            )
        });
        if let Some(stream) = &stream
            && config.ambience_volume > 0.0
        {
            let ambience = score.ambience.sample(|time, _| {
                let tones = score
                    .ambience
                    .frequencies
                    .map(|frequency| wave(frequency, time));
                (tones[0] * 0.56 + tones[1] * 0.30 + tones[2] * 0.14)
                    * (0.7 + 0.3 * wave(0.25, time))
                    * 0.22
            });
            stream.mixer().add(
                SamplesBuffer::new(1, 24_000, ambience)
                    .amplify(config.volume * config.ambience_volume)
                    .repeat_infinite(),
            );
        }
        Self { stream, samples }
    }

    pub fn play(&self, cue: Cue) {
        #[cfg(feature = "audio")]
        self.play_panned(cue, 0.0, 1.0);
        #[cfg(not(feature = "audio"))]
        let _ = cue;
    }

    pub fn play_panned(&self, cue: Cue, pan: f32, gain: f32) {
        #[cfg(feature = "audio")]
        if let Some(stream) = &self.stream {
            let source = self.samples[cue as usize].clone().amplify(gain);
            if pan.abs() > 0.01 {
                stream.mixer().add(rodio::source::ChannelVolume::new(
                    source,
                    vec![1.0 - pan.max(0.0), 1.0 + pan.min(0.0)],
                ));
            } else {
                stream.mixer().add(source);
            }
        }
        #[cfg(not(feature = "audio"))]
        let _ = (cue, pan, gain);
    }
}

pub fn devices() -> Vec<String> {
    #[cfg(feature = "audio")]
    if let Ok(devices) = rodio::cpal::default_host().output_devices() {
        let mut names: Vec<_> = devices
            .filter_map(|device| device.name().ok())
            .take(64)
            .collect();
        names.sort_unstable();
        names.dedup();
        return names;
    }
    Vec::new()
}

#[cfg(feature = "audio")]
fn open_output(name: Option<&str>) -> anyhow::Result<rodio::OutputStream> {
    if let Some(name) = name {
        if let Ok(mut devices) = rodio::cpal::default_host().output_devices()
            && let Some(device) =
                devices.find(|device| device.name().is_ok_and(|value| value == name))
        {
            return Ok(rodio::OutputStreamBuilder::from_device(device)?.open_stream()?);
        }
        log::warn!("audio device {name:?} unavailable, using the system default");
    }
    Ok(rodio::OutputStreamBuilder::open_default_stream()?)
}

#[cfg(all(test, feature = "audio"))]
mod tests {
    use super::*;

    #[test]
    fn unavailable_sound_device_keeps_event_cues_safe() {
        let audio = Audio::with_output(&Config::default(), false, || Err("no sound device"));
        assert!(audio.stream.is_none());
        audio.play(Cue::Round);
    }
}

#[cfg(feature = "audio")]
fn synthesize(cue: Cue, volume: f32, interface: &Voice) -> Vec<f32> {
    let duration = match cue {
        Cue::Fire => 0.12,
        Cue::Hit => 0.10,
        Cue::Hurt => 0.16,
        Cue::Reload => 0.19,
        Cue::Round | Cue::Menu => interface.seconds,
    };
    let mut seed = 65_u32;
    (0..(24000.0 * duration) as usize)
        .map(|index| {
            let time = index as f32 / 24000.0;
            let phase = time / duration;
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let noise = (seed >> 16) as f32 / 32768.0 - 1.0;
            let tone = |frequency: f32| wave(frequency, time);
            let sample = match cue {
                Cue::Fire => tone(95.0 + 80.0 * (1.0 - phase)) * 0.42 + noise * 0.58,
                Cue::Hit => tone(820.0) * 0.55 + tone(1372.0) * 0.30,
                Cue::Hurt => tone(65.0) * 0.62 + noise * 0.22,
                Cue::Reload => (tone(360.0) * 0.25 + noise * 0.60) * (phase * 22.0).sin().abs(),
                Cue::Round => {
                    (tone(interface.frequencies[0]) + tone(interface.frequencies[1]) * phase) * 0.45
                }
                Cue::Menu => tone(interface.frequencies[2]) * 0.40,
            };
            sample * (phase * 40.0).min(1.0) * (1.0 - phase).powi(3) * volume
        })
        .collect()
}

#[cfg(feature = "audio")]
#[derive(serde::Deserialize)]
struct Score {
    version: u16,
    ambience: Voice,
    interface: Voice,
}

#[cfg(feature = "audio")]
#[derive(serde::Deserialize)]
struct Voice {
    frequencies: [f32; 3],
    seconds: f32,
}

#[cfg(feature = "audio")]
impl Voice {
    fn sample(&self, draw: impl Fn(f32, f32) -> f32) -> Vec<f32> {
        (0..(24_000.0 * self.seconds) as usize)
            .map(|index| {
                let time = index as f32 / 24_000.0;
                draw(time, time / self.seconds)
            })
            .collect()
    }
}

#[cfg(feature = "audio")]
fn score() -> Score {
    let score: Score = toml::from_str(include_str!("../../../assets/audio/field-station.toml"))
        .expect("bundled audio score must parse");
    assert_eq!(score.version, 1);
    score
}

#[cfg(feature = "audio")]
fn wave(frequency: f32, time: f32) -> f32 {
    (std::f32::consts::TAU * frequency * time).sin()
}
