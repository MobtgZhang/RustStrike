#[derive(Clone, Copy)]
pub enum Cue {
    Fire,
    Hit,
    Hurt,
    Reload,
    Round,
}

pub struct Audio {
    #[cfg(feature = "audio")]
    stream: Option<rodio::OutputStream>,
    #[cfg(feature = "audio")]
    samples: [Vec<f32>; 5],
}

impl Audio {
    pub fn new(volume: f32) -> Self {
        #[cfg(feature = "audio")]
        {
            let stream = if volume > 0.0 {
                match rodio::OutputStreamBuilder::open_default_stream() {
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
            let samples = [Cue::Fire, Cue::Hit, Cue::Hurt, Cue::Reload, Cue::Round]
                .map(|cue| synthesize(cue, volume));
            Self { stream, samples }
        }
        #[cfg(not(feature = "audio"))]
        {
            let _ = volume;
            Self {}
        }
    }

    pub fn play(&self, cue: Cue) {
        #[cfg(feature = "audio")]
        if let Some(stream) = &self.stream {
            stream.mixer().add(rodio::buffer::SamplesBuffer::new(
                1,
                24_000,
                self.samples[cue as usize].clone(),
            ));
        }
        #[cfg(not(feature = "audio"))]
        let _ = cue;
    }
}

#[cfg(feature = "audio")]
fn synthesize(cue: Cue, volume: f32) -> Vec<f32> {
    let duration = match cue {
        Cue::Fire => 0.12,
        Cue::Hit => 0.10,
        Cue::Hurt => 0.16,
        Cue::Reload => 0.19,
        Cue::Round => 0.30,
    };
    let mut seed = 65_u32;
    (0..(24000.0 * duration) as usize)
        .map(|index| {
            let time = index as f32 / 24000.0;
            let phase = time / duration;
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let noise = (seed >> 16) as f32 / 32768.0 - 1.0;
            let tone = |frequency: f32| (std::f32::consts::TAU * frequency * time).sin();
            let sample = match cue {
                Cue::Fire => tone(95.0 + 80.0 * (1.0 - phase)) * 0.42 + noise * 0.58,
                Cue::Hit => tone(820.0) * 0.55 + tone(1372.0) * 0.30,
                Cue::Hurt => tone(65.0) * 0.62 + noise * 0.22,
                Cue::Reload => (tone(360.0) * 0.25 + noise * 0.60) * (phase * 22.0).sin().abs(),
                Cue::Round => (tone(440.0) + tone(660.0) * phase) * 0.45,
            };
            sample * (phase * 40.0).min(1.0) * (1.0 - phase).powi(3) * volume
        })
        .collect()
}
