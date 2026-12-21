//! Process assembly: opens the database, restores the games, starts the
//! background tasks and serves the API until a shutdown signal arrives.
//!
//! # Runtime flavour
//! A single-threaded tokio runtime. The server is I/O bound and SQLite is the
//! serialization point anyway (one writer, `synchronous=FULL`), so extra
//! worker threads would only add memory and context switches. All blocking
//! work (database, game mutations) runs on tokio's blocking pool, so the event
//! loop is never stalled. Every such task ends up waiting for the one SQLite
//! connection or the game registry lock, so the pool is kept small
//! ([`BLOCKING_THREADS`]): more threads would only hold stacks (memory in a
//! small container) while queueing on the same locks.
//!
//! # Shutdown
//! On SIGTERM or SIGINT the listener stops accepting, in-flight requests are
//! drained (bounded by `server.request_timeout_secs`), WebSocket connections
//! are closed with code 1001, voice peers get `bye` ("shutdown"), the driver finishes its current tick, the payout
//! workers stop, and the WAL is checkpointed. Every
//! game change is committed before it is acknowledged, so nothing else needs
//! flushing.

use std::{future::Future, net::SocketAddr, sync::Arc, time::Duration};

use axum::serve::ListenerExt as _;
use tokio::{net::TcpListener, sync::watch};

mod listener;

use crate::{
    api::{self, AppState, StartupError},
    chain::{HttpRpc, tx::parse_private_key},
    clock::Clock,
    config::{Config, LoadError, LogFormat, Secrets},
    games,
    payout::PayoutWorker,
    store::{Store, StoreError},
};

/// Why the server could not start or stopped abnormally.
#[derive(Debug, thiserror::Error)]
pub enum AppError {
    /// Configuration or secrets could not be loaded.
    #[error("{0}")]
    Load(#[from] LoadError),
    /// The application could not be assembled.
    #[error("{0}")]
    Startup(#[from] StartupError),
    /// The database could not be opened.
    #[error("database: {0}")]
    Store(#[from] StoreError),
    /// Socket or runtime failure.
    #[error("{0}")]
    Io(#[from] std::io::Error),
    /// The payout worker could not be built.
    #[error("payout worker: {0}")]
    Payout(String),
}

/// Initializes logging: `RUST_LOG` filter (default `info`), text or JSON lines.
pub fn init_tracing(format: LogFormat) {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    let builder = tracing_subscriber::fmt().with_env_filter(filter);
    // A second initialization (tests) is harmless.
    let _ = match format {
        LogFormat::Text => builder.try_init(),
        LogFormat::Json => builder.json().try_init(),
    };
}

/// Resolves on SIGTERM or SIGINT (Ctrl-C elsewhere).
pub async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let term = signal(SignalKind::terminate());
        let int = signal(SignalKind::interrupt());
        match (term, int) {
            (Ok(mut term), Ok(mut int)) => {
                tokio::select! {
                    _ = term.recv() => tracing::info!("SIGTERM received"),
                    _ = int.recv() => tracing::info!("SIGINT received"),
                }
            }
            _ => {
                let _ = tokio::signal::ctrl_c().await;
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

/// Threads of the blocking pool: enough to overlap a database commit with
/// reads of the games, few enough to stay cheap on one core.
const BLOCKING_THREADS: usize = 8;

/// Builds the runtime described in the module docs and runs the server.
pub fn run(cfg: Config, secrets: Secrets) -> Result<(), AppError> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(BLOCKING_THREADS)
        .build()?;
    runtime.block_on(async { serve(cfg, secrets, shutdown_signal()).await })
}

/// Opens the database, binds `server.bind` and serves until `shutdown` resolves.
pub async fn serve(
    cfg: Config,
    secrets: Secrets,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> Result<(), AppError> {
    let store = Store::open(&cfg.database)?;
    let payout = secrets.payout_active(&cfg);
    let state = AppState::new(cfg, &secrets, store, Clock::system())?;
    let listener = TcpListener::bind(&state.config().server.bind).await?;
    let workers = if payout {
        payout_workers(&state, &secrets)?
    } else {
        tracing::info!(
            "payout workers disabled (no payout key, no chain, or payout.enabled = false)"
        );
        Vec::new()
    };
    serve_on(state, listener, workers, shutdown).await
}

/// One payout worker per configured chain, all signing with the hot wallet key.
fn payout_workers(
    state: &AppState,
    secrets: &Secrets,
) -> Result<Vec<PayoutWorker<HttpRpc>>, AppError> {
    let cfg = state.config();
    let key = secrets
        .payout_private_key
        .as_ref()
        .ok_or_else(|| AppError::Payout("no payout key".into()))?;
    cfg.chains
        .iter()
        .map(|chain| {
            let signer =
                parse_private_key(key.expose()).map_err(|e| AppError::Payout(e.to_string()))?;
            let rpc = HttpRpc::new(&chain.rpc_url, Duration::from_secs(chain.rpc_timeout_secs))
                .map_err(|e| AppError::Payout(e.to_string()))?;
            PayoutWorker::new(state.store().clone(), rpc, signer, cfg, chain.id)
                .map_err(|e| AppError::Payout(e.to_string()))
        })
        .collect()
}

/// Serves `state` on `listener` together with the game driver and the payout
/// workers; returns after `shutdown` resolved and everything stopped.
pub async fn serve_on(
    state: AppState,
    listener: TcpListener,
    workers: Vec<PayoutWorker<HttpRpc>>,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> Result<(), AppError> {
    let (stop_tx, stop_rx) = watch::channel(false);
    let voice = match state.voice() {
        Some(v) => {
            v.start(None, None, Arc::clone(state.games()), stop_rx.clone())
                .await?
        }
        None => {
            if state.config().voice.enabled.is_none() {
                tracing::info!(
                    "voice chat off: set voice.public_addr (or NLH_VOICE_PUBLIC_ADDR) to turn it on"
                );
            }
            None
        }
    };
    let driver = tokio::spawn(games::run_driver(
        Arc::clone(state.games()),
        state.clock().clone(),
        stop_rx.clone(),
    ));
    let payouts: Vec<_> = workers
        .into_iter()
        .map(|w| {
            let worker = w
                .with_drain(state.drain_gate())
                .with_clock(state.clock().clone());
            tokio::spawn(worker.run(stop_rx.clone()))
        })
        .collect();

    let prices = state.start_prices(stop_rx.clone());
    let app = api::router(state.clone());
    let graceful = {
        let mut rx = stop_rx.clone();
        async move {
            let _ = rx.wait_for(|stop| *stop).await;
        }
    };
    tracing::info!(
        bind = %listener.local_addr()?,
        version = env!("CARGO_PKG_VERSION"),
        "nlh listening"
    );
    // Small frames (WebSocket pushes, JSON replies) go out at once instead of
    // waiting for Nagle's algorithm to meet a delayed ACK.
    let listener = listener::Limited::new(listener, state.config()).tap_io(|tcp| {
        if let Err(e) = tcp.stream.set_nodelay(true) {
            tracing::debug!(error = %e, "cannot set TCP_NODELAY");
        }
    });
    let mut server = tokio::spawn(std::future::IntoFuture::into_future(
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .with_graceful_shutdown(graceful),
    ));

    let mut early_exit = None;
    tokio::select! {
        () = shutdown => {}
        result = &mut server => {
            early_exit = Some(result);
        }
    }
    let _ = stop_tx.send(true);
    // Upgraded connections outlive the HTTP server's own bookkeeping, so they
    // are told to leave explicitly (close code 1001) and awaited below.
    state.close_websockets();
    let grace = Duration::from_secs(state.config().server.request_timeout_secs);
    let served = match early_exit {
        Some(result) => result,
        None => match tokio::time::timeout(grace, &mut server).await {
            Ok(result) => result,
            Err(_) => {
                tracing::warn!("requests still running after the grace period; closing");
                server.abort();
                Ok(Ok(()))
            }
        },
    };
    if !state.drain_websockets(grace).await {
        tracing::warn!("websocket connections still open after the grace period");
    }
    if let Err(e) = driver.await {
        tracing::error!(error = %e, "driver task failed");
    }
    if let Some(task) = voice
        && let Err(e) = task.await
    {
        tracing::error!(error = %e, "voice task failed");
    }
    if let Some(task) = prices
        && let Err(e) = task.await
    {
        tracing::error!(error = %e, "price task failed");
    }
    for task in payouts {
        if let Err(e) = task.await {
            tracing::error!(error = %e, "payout task failed");
        }
    }
    let store = state.store().clone();
    match tokio::task::spawn_blocking(move || store.checkpoint()).await {
        Ok(Ok(())) => {}
        Ok(Err(e)) => tracing::warn!(error = %e, "final WAL checkpoint failed"),
        Err(e) => tracing::warn!(error = %e, "final WAL checkpoint panicked"),
    }
    tracing::info!("nlh stopped");
    match served {
        Ok(Ok(())) => Ok(()),
        Ok(Err(e)) => Err(e.into()),
        Err(e) => Err(AppError::Io(std::io::Error::other(e.to_string()))),
    }
}
