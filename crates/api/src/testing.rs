//! Loopback fixtures for SDK and wire-protocol tests.

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};

use anyhow::{Context, Result, anyhow, ensure};
use ruststrike_gameplay::Arena;

use crate::net::{DedicatedServer, ServerConfig, ServerMetrics};

/// Runs the production protocol against an isolated headless test match.
/// Dropping the fixture stops and joins the server thread.
pub struct TestServer {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<Result<ServerMetrics>>>,
}

impl TestServer {
    /// Binds an OS-assigned IPv4 loopback port, ignoring `config.listen`.
    pub fn start(arena: Arena, mut config: ServerConfig) -> Result<Self> {
        config.listen = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
        Self::from_server(DedicatedServer::bind(config, arena)?)
    }

    /// Starts a preconfigured fixture, such as a server with a replay recorder.
    /// Only servers already bound to loopback are accepted.
    pub fn from_server(server: DedicatedServer) -> Result<Self> {
        let addr = server.local_addr()?;
        ensure!(addr.ip().is_loopback(), "test server must bind to loopback");
        let stop = Arc::new(AtomicBool::new(false));
        let signal = Arc::clone(&stop);
        let worker = thread::Builder::new()
            .name("ruststrike-test-server".into())
            .spawn(move || server.run(&signal, None))?;
        Ok(Self {
            addr,
            stop,
            worker: Some(worker),
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    /// Stops the match and reports server errors and final metrics.
    pub fn finish(mut self) -> Result<ServerMetrics> {
        self.stop.store(true, Ordering::Relaxed);
        self.worker
            .take()
            .context("test server is not running")?
            .join()
            .map_err(|_| anyhow!("test server thread panicked"))?
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
