mod rule_mod;

use std::fs::{self, File, OpenOptions};
use std::io::{BufWriter, Write};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, ensure};
use clap::Parser;
use log::info;
use ruststrike_api::ReplayRecorder;
use ruststrike_api::net::{DedicatedServer, PlayerToken, ServerConfig, ServerMetrics, ServerMode};
use ruststrike_gameplay::{Arena, MatchRules};
use serde::{Deserialize, Serialize};

#[derive(Parser)]
#[command(
    name = "ruststrike-server",
    version,
    about = "Run the headless RustStrike dedicated server",
    after_help = "TOML keys include map, rotation, record, and metrics. The [rules] table accepts warmup_ticks, round_ticks, between_ticks, score_limit, relay_control, requisition, and cooperative. Relative paths in TOML resolve from the configuration file. The optional rotation list adds maps after the starting map.\n\nPrivate mode requires a shared player_token. Restrict the config file's OS permissions to the operator. Discovery is open in both modes. The service uses plaintext TCP for loopback or trusted LANs, and anyone who can observe its traffic can reuse the credentials."
)]
struct Options {
    #[arg(
        long,
        help = "Validate settings, map, and rule module without starting the server"
    )]
    check_config: bool,
    #[arg(long, value_name = "PATH", help = "Load local TOML configuration")]
    config: Option<PathBuf>,
    #[arg(long, help = "Bind address (default 127.0.0.1:4000)")]
    listen: Option<SocketAddr>,
    #[arg(
        long,
        value_name = "PATH",
        help = "Load an arena instead of the bundled map"
    )]
    map: Option<PathBuf>,
    #[arg(
        long,
        help = "Play relay control on an arena with operation relay sites"
    )]
    relay_control: bool,
    #[arg(long, help = "Enable round requisition and equipment credits")]
    requisition: bool,
    #[arg(long, help = "Play synchronized cooperative calibration")]
    cooperative: bool,
    #[arg(
        long,
        value_name = "PATH",
        help = "Write an authoritative replay to a local file"
    )]
    record: Option<PathBuf>,
    #[arg(
        long,
        value_name = "COUNT",
        help = "Stop after this many simulation ticks"
    )]
    ticks: Option<u64>,
    #[arg(
        long,
        value_name = "PATH",
        help = "Write metrics to a new local JSONL file"
    )]
    metrics: Option<PathBuf>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct ServerFile {
    listen: Option<SocketAddr>,
    map: Option<PathBuf>,
    rotation: Vec<PathBuf>,
    record: Option<PathBuf>,
    ticks: Option<u64>,
    metrics: Option<PathBuf>,
    mode: ServerMode,
    player_token: Option<PlayerToken>,
    seed: Option<u64>,
    rules: RuleOverrides,
    rule_mod: Option<PathBuf>,
    handshake_timeout_ms: Option<u64>,
    idle_timeout_ms: Option<u64>,
    rejoin_window_ms: Option<u64>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct RuleOverrides {
    warmup_ticks: Option<u64>,
    round_ticks: Option<u64>,
    between_ticks: Option<u64>,
    score_limit: Option<u8>,
    relay_control: bool,
    requisition: bool,
    cooperative: bool,
}

impl ServerFile {
    fn load(path: &Path) -> Result<Self> {
        let source = fs::read_to_string(path)
            .with_context(|| format!("read server config {}", path.display()))?;
        let mut file: Self = toml::from_str(&source).map_err(|error| {
            let prefix = error.span().and_then(|span| source.get(..span.start));
            let location = prefix.map_or_else(String::new, |prefix| {
                let line = prefix.bytes().filter(|&byte| byte == b'\n').count() + 1;
                let column = prefix
                    .rsplit('\n')
                    .next()
                    .unwrap_or_default()
                    .chars()
                    .count()
                    + 1;
                format!(" at line {line}, column {column}")
            });
            anyhow::anyhow!("invalid server config {}{location}", path.display())
        })?;
        if let Some(parent) = path.parent() {
            for local_path in [
                &mut file.map,
                &mut file.record,
                &mut file.metrics,
                &mut file.rule_mod,
            ]
            .into_iter()
            .flatten()
            .chain(file.rotation.iter_mut())
            {
                if local_path.is_relative() {
                    *local_path = parent.join(&*local_path);
                }
            }
        }
        Ok(file)
    }

    fn settings(&self, listen_override: Option<SocketAddr>) -> ServerConfig {
        let defaults = ServerConfig::default();
        ServerConfig {
            listen: listen_override.or(self.listen).unwrap_or(defaults.listen),
            mode: self.mode,
            player_token: self.player_token.clone(),
            seed: self.seed.unwrap_or(defaults.seed),
            rules: MatchRules {
                warmup_ticks: self
                    .rules
                    .warmup_ticks
                    .unwrap_or(defaults.rules.warmup_ticks),
                round_ticks: self.rules.round_ticks.unwrap_or(defaults.rules.round_ticks),
                between_ticks: self
                    .rules
                    .between_ticks
                    .unwrap_or(defaults.rules.between_ticks),
                score_limit: self.rules.score_limit.unwrap_or(defaults.rules.score_limit),
                relay_control: self.rules.relay_control,
                requisition: self.rules.requisition,
                cooperative: self.rules.cooperative,
            },
            handshake_timeout: self
                .handshake_timeout_ms
                .map_or(defaults.handshake_timeout, Duration::from_millis),
            idle_timeout: self
                .idle_timeout_ms
                .map_or(defaults.idle_timeout, Duration::from_millis),
            rejoin_window: self
                .rejoin_window_ms
                .map_or(defaults.rejoin_window, Duration::from_millis),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict_config_supports_partial_rules_and_listen_override() {
        let file: ServerFile = toml::from_str(
            r#"
            listen = "127.0.0.1:4200"
            mode = "private"
            player_token = "private-test-value"
            seed = 42
            idle_timeout_ms = 800
            [rules]
            round_ticks = 900
            "#,
        )
        .unwrap();
        let config = file.settings(Some("127.0.0.1:4400".parse().unwrap()));
        assert_eq!(config.listen.port(), 4400);
        assert_eq!(config.mode, ServerMode::Private);
        assert_eq!(config.seed, 42);
        assert_eq!(config.idle_timeout, Duration::from_millis(800));
        assert_eq!(config.rules.round_ticks, 900);
        assert_eq!(config.rules.score_limit, MatchRules::default().score_limit);
        assert!(!format!("{config:?}").contains("private-test-value"));
        for invalid in [
            "admin_token = 'secret'",
            "[rules]\nround_tick = 60",
            "ticks = -1",
            "mode = 'unknown'",
            "player_token = ''",
        ] {
            assert!(
                toml::from_str::<ServerFile>(invalid).is_err(),
                "accepted {invalid}"
            );
        }
    }
}

fn main() -> Result<()> {
    let options = Options::parse();
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let file = options
        .config
        .as_deref()
        .map(ServerFile::load)
        .transpose()?
        .unwrap_or_default();
    let mut config = file.settings(options.listen);
    config.validate()?;
    if let Some(path) = &file.rule_mod {
        match rule_mod::load(path, config.rules) {
            Ok(rules) => {
                log::info!("applied rule mod {}", path.display());
                config.rules = rules;
            }
            Err(error) if options.check_config => {
                return Err(error).with_context(|| format!("validate rule mod {}", path.display()));
            }
            Err(error) => log::warn!(
                "rule mod {} disabled, using configured rules: {error:#}",
                path.display(),
            ),
        }
    }
    let arena = match options.map.or(file.map) {
        Some(path) => {
            Arena::load(&path).with_context(|| format!("load arena {}", path.display()))?
        }
        None => Arena::bundled(),
    };
    ensure!(
        file.rotation.len() <= 15,
        "map rotation may contain at most 15 additional arenas"
    );
    let mut arenas = vec![arena];
    for path in file.rotation {
        arenas.push(Arena::load(&path)?);
    }
    config.rules.relay_control |= options.relay_control;
    config.rules.requisition |= options.requisition;
    config.rules.cooperative |= options.cooperative;
    if config.rules.requisition && file.rules.warmup_ticks.is_none() {
        config.rules.warmup_ticks = 8 * u64::from(ruststrike_core::TICK_HZ);
    }
    for arena in &arenas {
        config
            .rules
            .validate_arena(arena)
            .with_context(|| format!("validate rules for {}", arena.name()))?;
    }
    if options.check_config {
        println!(
            "Valid configuration for {} ({:?}, initial map {}, {} arena(s), score limit {})",
            config.listen,
            config.mode,
            arenas[0].fingerprint(),
            arenas.len(),
            config.rules.score_limit,
        );
        return Ok(());
    }
    let shutdown = Arc::new(AtomicBool::new(false));
    let signal = Arc::clone(&shutdown);
    ctrlc::set_handler(move || signal.store(true, Ordering::Relaxed))
        .context("install Ctrl-C handler")?;
    let (rules, seed) = (config.rules, config.seed);
    let mut server = DedicatedServer::bind(config, arenas[0].clone())?;
    let metrics_path = options.metrics.or(file.metrics);
    let mut reporter = MetricsReporter::start(metrics_path.as_deref())?;
    let record = options.record.or(file.record);
    let capabilities = server.capabilities();
    eprintln!(
        "Listening on {} at {} Hz ({:?}, protocol {}, map {})",
        server.local_addr()?,
        capabilities.tick_hz,
        capabilities.mode,
        capabilities.protocol_version,
        capabilities.map_fingerprint,
    );
    let mut ticks = options.ticks.or(file.ticks);
    let mut leg = 0_usize;
    let metrics = loop {
        let arena = &arenas[leg % arenas.len()];
        if let Some(path) = &record {
            let path = rotation_record_path(path, leg)?;
            server = server.with_recorder(ReplayRecorder::create_with_rules(
                &path, arena, rules, seed,
            )?);
        }
        let (metrics, completed) =
            server.run_map(&shutdown, ticks, arenas.len() > 1, |sample| {
                reporter.report(sample.clone());
            })?;
        ticks = ticks.map(|remaining| remaining.saturating_sub(metrics.ticks));
        if !completed || ticks == Some(0) || shutdown.load(Ordering::Relaxed) {
            break metrics;
        }
        reporter.report(metrics);
        leg += 1;
        let next = &arenas[leg % arenas.len()];
        server.rotate_to(next.clone())?;
        eprintln!("Rotated to {} (map {})", next.name(), next.fingerprint());
    };
    reporter
        .finish(metrics)
        .with_context(|| match metrics_path {
            Some(path) => format!("write metrics to {}", path.display()),
            None => "report server metrics".to_string(),
        })?;
    eprintln!("Server stopped");
    Ok(())
}

fn rotation_record_path(path: &Path, leg: usize) -> Result<PathBuf> {
    if leg == 0 {
        return Ok(path.to_owned());
    }
    let mut name = path
        .file_name()
        .context("record path needs a filename")?
        .to_os_string();
    name.push(format!(".{leg:04}.jsonl"));
    Ok(path.with_file_name(name))
}

#[derive(Serialize)]
struct MetricsSample {
    timestamp_unix_ms: u128,
    final_sample: bool,
    dropped_samples: u64,
    #[serde(flatten)]
    metrics: ServerMetrics,
}

struct MetricsReporter {
    sender: SyncSender<MetricsSample>,
    worker: JoinHandle<Result<()>>,
    dropped_samples: u64,
}

impl MetricsReporter {
    fn start(path: Option<&Path>) -> Result<Self> {
        let mut output = path
            .map(|path| {
                let mut options = OpenOptions::new();
                options.write(true).create_new(true);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::OpenOptionsExt;
                    options.mode(0o600);
                }
                options
                    .open(path)
                    .map(BufWriter::<File>::new)
                    .with_context(|| format!("create metrics file {}", path.display()))
            })
            .transpose()?;
        let (sender, receiver) = mpsc::sync_channel::<MetricsSample>(4);
        let worker = thread::Builder::new()
            .name("ruststrike-metrics".into())
            .spawn(move || {
                for sample in receiver {
                    if let Some(output) = &mut output {
                        serde_json::to_writer(&mut *output, &sample)?;
                        output.write_all(b"\n")?;
                        output.flush()?;
                    }
                    info!("{}", serde_json::to_string(&sample)?);
                }
                Ok(())
            })?;
        Ok(Self {
            sender,
            worker,
            dropped_samples: 0,
        })
    }

    fn sample(&self, metrics: ServerMetrics, final_sample: bool) -> MetricsSample {
        MetricsSample {
            timestamp_unix_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis(),
            final_sample,
            dropped_samples: self.dropped_samples,
            metrics,
        }
    }

    fn report(&mut self, metrics: ServerMetrics) {
        if let Err(TrySendError::Full(_)) = self.sender.try_send(self.sample(metrics, false)) {
            self.dropped_samples += 1;
        }
    }

    fn finish(self, metrics: ServerMetrics) -> Result<()> {
        let sent = self.sender.send(self.sample(metrics, true));
        drop(self.sender);
        self.worker
            .join()
            .map_err(|_| anyhow::anyhow!("metrics worker panicked"))??;
        sent.context("metrics worker stopped before final sample")?;
        Ok(())
    }
}
