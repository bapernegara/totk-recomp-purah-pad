//! CLI entry point for the Rust Purah Pad companion server.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::process::Command;

use clap::Parser;
use purah_pad::config::{get_game_dir, load_settings};
use purah_pad::server::{AppState, ServerConfig, build_router};
use tokio::sync::watch;
use tracing::{error, info, warn};

#[derive(Debug, Parser)]
#[command(
    name = "purah-pad",
    version,
    about = "Second-screen companion server for totk-pc-recomp"
)]
struct Cli {
    /// Local HTTP port to listen on
    #[arg(long, default_value_t = purah_pad::DEFAULT_PORT)]
    port: u16,

    /// Bind to 0.0.0.0 for phone/tablet access on the local network
    #[arg(long)]
    lan: bool,

    /// Allow in-game pin/stamp memory writes from non-loopback LAN clients
    #[arg(long)]
    lan_allow_writes: bool,

    /// Path to the totk-pc-recomp installation directory
    #[arg(long, env = "TOTK_GAME_DIR")]
    game_dir: Option<PathBuf>,

    /// Force rebuilding the local asset cache from RomFS on startup
    #[arg(long)]
    rebuild: bool,

    /// Spawn totk as a child process for direct live read/write under ptrace_scope=1
    #[arg(long)]
    launch: bool,

    /// Ignore totk.ini [mods] RomFS overlays (base RomFS only)
    #[arg(long)]
    no_mod_overlays: bool,
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let cli = Cli::parse();
    let root_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(PathBuf::from))
        .filter(|d| d.join("web").is_dir())
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));

    let saved = load_settings(&root_dir.join("data/settings.json"));
    let saved_game_dir = (!saved.game_dir.is_empty()).then(|| PathBuf::from(&saved.game_dir));
    let game_dir = get_game_dir(
        cli.game_dir.as_deref(),
        &root_dir,
        saved_game_dir.as_deref(),
    );

    let (shutdown_tx, shutdown_rx) = watch::channel(false);

    // Optional --launch: spawn totk as a child so process_vm_readv/writev works under ptrace_scope=1.
    let mut pinned_pid = None;
    if cli.launch {
        let exe_name = if cfg!(windows) { "totk.exe" } else { "totk" };
        let exe_path = game_dir.join(exe_name);
        if !exe_path.is_file() {
            error!("Game executable not found: {}", exe_path.display());
            std::process::exit(1);
        }
        match Command::new(&exe_path).current_dir(&game_dir).spawn() {
            Ok(mut child) => {
                let pid = child.id();
                pinned_pid = Some(pid);
                info!("Launched {} (PID {pid})", exe_path.display());
                let tx = shutdown_tx.clone();
                std::thread::spawn(move || {
                    let _ = child.wait();
                    info!("Game exited (PID {pid}); shutting down Purah Pad.");
                    let _ = tx.send(true);
                });
            }
            Err(err) => {
                error!("Failed to launch {}: {err}", exe_path.display());
                std::process::exit(1);
            }
        }
    }

    let cfg = ServerConfig {
        root_dir,
        game_dir: game_dir.clone(),
        port: cli.port,
        lan: cli.lan,
        lan_allow_writes: cli.lan_allow_writes,
        use_mod_overlays: !cli.no_mod_overlays,
        force_rebuild: cli.rebuild,
        pinned_pid,
    };

    let state = AppState::new(cfg);

    // Trigger initial cache build if requested or missing.
    let needs_build = cli.rebuild || state.statics.read().unwrap().meta_json.is_none();
    if needs_build {
        state.trigger_rebuild(cli.rebuild);
    }

    let poll_state = state.clone();
    let poll_rx = shutdown_rx.clone();
    let poll_handle = tokio::spawn(async move {
        poll_state.run_poll_loop(poll_rx).await;
    });

    let bind_ip = if cli.lan {
        IpAddr::V4(Ipv4Addr::UNSPECIFIED)
    } else {
        IpAddr::V4(Ipv4Addr::LOCALHOST)
    };
    let addr = SocketAddr::new(bind_ip, cli.port);
    let listener = match tokio::net::TcpListener::bind(addr).await {
        Ok(l) => l,
        Err(err) => {
            error!("Failed to bind {addr}: {err}");
            std::process::exit(1);
        }
    };

    info!(
        "Purah Pad (Rust) listening on http://127.0.0.1:{}",
        cli.port
    );
    if let Some(ref url) = state.lan_url {
        info!("LAN access: {url}");
        if !cli.lan_allow_writes {
            info!("LAN memory writes disabled (use --lan-allow-writes to enable)");
        }
    }
    info!("Game directory: {}", game_dir.display());

    // Ctrl+C / SIGTERM stops server gracefully WITHOUT killing the launched game process.
    let sse_hub = state.sse.clone();
    let sig_tx = shutdown_tx.clone();
    let sig_sse = sse_hub.clone();
    tokio::spawn(async move {
        let got_signal = {
            #[cfg(unix)]
            {
                use tokio::signal::unix::{SignalKind, signal};
                let mut term = signal(SignalKind::terminate()).ok();
                tokio::select! {
                    res = tokio::signal::ctrl_c() => res.is_ok(),
                    _ = async {
                        if let Some(ref mut s) = term {
                            s.recv().await
                        } else {
                            std::future::pending::<Option<()>>().await
                        }
                    } => true,
                }
            }
            #[cfg(not(unix))]
            {
                tokio::signal::ctrl_c().await.is_ok()
            }
        };
        if got_signal {
            if let Some(pid) = pinned_pid {
                warn!("Server interrupted; leaving game running (PID {pid}).");
            }
            sig_sse.close();
            let _ = sig_tx.send(true);
            if tokio::signal::ctrl_c().await.is_ok() {
                warn!("Force exiting.");
                std::process::exit(130);
            }
        }
    });

    let app = build_router(state).into_make_service_with_connect_info::<SocketAddr>();
    let mut srv_rx = shutdown_rx;
    if let Err(err) = axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            let _ = srv_rx.wait_for(|&v| v).await;
            sse_hub.close();
        })
        .await
    {
        error!("Server error: {err}");
    }

    let _ = shutdown_tx.send(true);
    let _ = poll_handle.await;
}
