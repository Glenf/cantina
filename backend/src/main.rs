use std::collections::BTreeMap;
use std::env;
use std::io::Write as _;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use tokio::net::TcpListener;
use tokio::sync::{mpsc, watch};
use tracing::{info, warn};
use tracing_subscriber::EnvFilter;

use cantina_server::adapters::airplay::{AirPlayAdapter, AirPlayConfig, DbusBus};
use cantina_server::artwork::ArtworkStore;
use cantina_server::coordinator::spawn_coordinator;
use cantina_server::http::{ServerState, build_router};
use cantina_server::mock::build_mock_sources;
use cantina_server::model::{SourceId, VolumeState};
use cantina_server::output::{AudioOutput, MockOutput, PipeWireOutput};
use cantina_server::settings::{Settings, set_pin};
use cantina_server::source::{SourceAdapter, SourceEvent};
use cantina_server::wifi::Wifi;

/// The Sources a Settings user enabled, kept apart from `settings.env` because saving that file
/// restarts Cantina's services.
const ENABLED_SOURCES_FILE: &str = "sources-enabled";

fn resolve_mock_mode() -> bool {
    env::var("CANTINA_MOCK").map_or(cfg!(target_os = "macos"), |value| {
        matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    })
}

fn non_empty_env(key: &str) -> Option<String> {
    env::var(key).ok().and_then(|val| {
        let trimmed = val.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_owned())
    })
}

#[cfg_attr(
    not(target_os = "linux"),
    expect(
        unused_variables,
        reason = "only the Linux Bluetooth adapter uses the name"
    )
)]
fn build_linux_adapters(
    device_name: &str,
    artwork: &ArtworkStore,
    event_tx: &mpsc::Sender<SourceEvent>,
    shutdown_rx: &watch::Receiver<bool>,
) -> BTreeMap<SourceId, Arc<dyn SourceAdapter>> {
    let mut airplay_cfg = AirPlayConfig::default();
    if let Some(bus_str) = non_empty_env("CANTINA_DBUS_BUS") {
        airplay_cfg.bus = DbusBus::from_env_str(&bus_str);
    }
    if let Some(dir) = non_empty_env("CANTINA_AIRPLAY_ART_DIR") {
        airplay_cfg.cover_art_dir = Some(PathBuf::from(dir));
    }

    let mut adapters: BTreeMap<SourceId, Arc<dyn SourceAdapter>> = BTreeMap::new();
    adapters.insert(
        SourceId::Airplay,
        AirPlayAdapter::spawn(
            airplay_cfg,
            artwork.clone(),
            event_tx.clone(),
            shutdown_rx.clone(),
        ),
    );
    #[cfg(target_os = "linux")]
    adapters.insert(
        SourceId::Bluetooth,
        cantina_server::adapters::bluetooth::BluetoothAdapter::spawn(
            device_name.to_owned(),
            event_tx.clone(),
            shutdown_rx.clone(),
        ),
    );
    adapters
}

struct RuntimeWiring {
    output: Arc<dyn AudioOutput>,
    initial_volume: VolumeState,
    adapters: BTreeMap<SourceId, Arc<dyn SourceAdapter>>,
    mock_controller: Option<cantina_server::mock::MockController>,
}

/// The directory of `settings.env` and `settings-pin`, for the server and for `set-pin`. Mock mode
/// keeps settings in a scratch directory so a dev run never touches the Pi path.
fn resolve_settings_dir(mock_mode: bool) -> PathBuf {
    non_empty_env("CANTINA_SETTINGS_DIR").map_or_else(
        || {
            if mock_mode {
                env::temp_dir().join("cantina-settings")
            } else {
                PathBuf::from("/var/lib/cantina")
            }
        },
        PathBuf::from,
    )
}

fn main() -> Result<ExitCode, Box<dyn std::error::Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    match args.as_slice() {
        [] => tokio::runtime::Runtime::new()?
            .block_on(serve())
            .map(|()| ExitCode::SUCCESS),
        [cmd] if cmd == "set-pin" => {
            let dir = resolve_settings_dir(resolve_mock_mode());
            Ok(match set_pin(&dir, std::io::stdin().lock()) {
                Ok(()) => {
                    let _ = writeln!(
                        std::io::stdout(),
                        "PIN set; open settings sessions end on their next request"
                    );
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    let _ = writeln!(std::io::stderr(), "set-pin: {err}");
                    ExitCode::FAILURE
                }
            })
        }
        _ => {
            let _ = writeln!(
                std::io::stderr(),
                "usage: cantina-server [set-pin]  (set-pin reads the new PIN from stdin)"
            );
            Ok(ExitCode::from(2))
        }
    }
}

async fn serve() -> Result<(), Box<dyn std::error::Error>> {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("cantina_server=debug,tower_http=info"));
    tracing_subscriber::fmt().with_env_filter(filter).init();

    let bind_addr: SocketAddr = env::var("CANTINA_BIND")
        .unwrap_or_else(|_| "127.0.0.1:3000".to_owned())
        .parse()?;
    let mock_mode = resolve_mock_mode();

    let artwork = ArtworkStore::new();
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let (event_tx, event_rx) = mpsc::channel(256);

    let settings_dir = resolve_settings_dir(mock_mode);
    let settings = Settings::open(settings_dir.clone())?;

    let wiring = if mock_mode {
        let initial_volume = VolumeState::default();
        let output: Arc<dyn AudioOutput> = Arc::new(MockOutput::new(initial_volume));
        let (adapters, controller) = build_mock_sources(&artwork, &event_tx, shutdown_rx.clone());
        RuntimeWiring {
            output,
            initial_volume,
            adapters,
            mock_controller: Some(controller),
        }
    } else {
        let output: Arc<dyn AudioOutput> = Arc::new(PipeWireOutput::default());
        let initial_volume = match output.get_volume().await {
            Ok(vol) => vol,
            Err(err) => {
                warn!(error = %err, "initial wpctl get-volume failed; falling back to default");
                VolumeState::default()
            }
        };
        // Changing the name restarts Cantina, so reading it once is enough.
        let device_name = settings
            .read_values()
            .ok()
            .and_then(|view| view.device_name)
            .unwrap_or_else(|| "Cantina".to_owned());
        let adapters = build_linux_adapters(&device_name, &artwork, &event_tx, &shutdown_rx);
        RuntimeWiring {
            output,
            initial_volume,
            adapters,
            mock_controller: None,
        }
    };

    let output = wiring.output.clone();
    let app = spawn_coordinator(
        wiring.adapters,
        wiring.output,
        artwork,
        wiring.initial_volume,
        settings_dir.join(ENABLED_SOURCES_FILE),
        (event_tx, event_rx),
        shutdown_rx.clone(),
    );

    let allowed_hosts = non_empty_env("CANTINA_ALLOWED_HOSTS")
        .map(|raw| {
            raw.split(',')
                .filter_map(|item| {
                    let trimmed = item.trim();
                    (!trimmed.is_empty()).then(|| trimmed.to_owned())
                })
                .collect()
        })
        .unwrap_or_default();

    let settings = Arc::new(if mock_mode {
        settings
    } else {
        settings.with_apply_command(PathBuf::from("/opt/cantina/bin/cantina-apply-settings"))
    });

    let router = build_router(ServerState {
        app,
        output,
        mock: wiring.mock_controller,
        shutdown: shutdown_rx,
        allowed_hosts,
        settings,
        wifi: Wifi::system(),
    })?;

    let listener = TcpListener::bind(bind_addr).await?;
    info!(%bind_addr, mock_mode, "Cantina server listening");

    axum::serve(listener, router)
        .with_graceful_shutdown(shutdown_signal(shutdown_tx))
        .await?;

    Ok(())
}

async fn shutdown_signal(shutdown_tx: watch::Sender<bool>) {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut signal) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            let _ = signal.recv().await;
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {}
        () = terminate => {}
    }

    info!("shutdown signal received");
    let _ = shutdown_tx.send(true);
}
