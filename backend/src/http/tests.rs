use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use futures_util::{SinkExt, StreamExt};
use http_body_util::BodyExt;
use tokio::net::TcpListener;
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::tungstenite::Message as ClientMessage;
use tower::ServiceExt;

use super::contract::{
    API_VERSION, API_VERSION_HEADER, Envelope, PROBLEM_JSON_CONTENT_TYPE, PlayerStateView, Problem,
    ProblemCode, ServerInfo, TransportAccepted, WsEvent,
};
use super::{ServerState, build_openapi, build_router, render_openapi_json};
use crate::artwork::ArtworkStore;
use crate::coordinator::{AppHandle, spawn_coordinator};
use crate::mock::build_mock_sources;
use crate::model::{
    PlaybackState, SourceCapabilities, SourceId, SourceStatus, TrackMetadata, TransportAction,
    VolumeLevel, VolumePatch, VolumeState,
};
use crate::output::MockOutput;
use crate::settings::{Settings, SettingsView};
use crate::source::{BoxFuture, SourceAdapter, SourceCommand, SourceEvent};

const TINY_PNG: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00];

#[derive(Debug)]
struct StubAdapter {
    id: SourceId,
    received: Arc<Mutex<Vec<SourceCommand>>>,
}

impl StubAdapter {
    fn new(id: SourceId) -> (Arc<Self>, Arc<Mutex<Vec<SourceCommand>>>) {
        let received = Arc::new(Mutex::new(Vec::new()));
        (
            Arc::new(Self {
                id,
                received: Arc::clone(&received),
            }),
            received,
        )
    }
}

impl SourceAdapter for StubAdapter {
    fn can_disable(&self) -> bool {
        self.id == SourceId::Bluetooth
    }

    fn send_command(&self, command: SourceCommand) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async move {
            self.received.lock().unwrap().push(command);
            Ok(())
        })
    }
}

struct DeterministicFixture {
    router: axum::Router,
    app: AppHandle,
    airplay_cmds: Arc<Mutex<Vec<SourceCommand>>>,
    shutdown_tx: watch::Sender<bool>,
    settings_dir: PathBuf,
    /// Unix seconds seen by the settings lock-out; tests move it by hand.
    clock: Arc<AtomicU64>,
}

fn make_deterministic_router() -> DeterministicFixture {
    let artwork = ArtworkStore::new();
    let volume = Arc::new(MockOutput::default());
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let (event_tx, event_rx) = mpsc::channel(64);

    let (airplay, airplay_cmds) = StubAdapter::new(SourceId::Airplay);

    let mut adapters: BTreeMap<SourceId, Arc<dyn SourceAdapter>> = BTreeMap::new();
    adapters.insert(SourceId::Airplay, airplay);
    adapters.insert(SourceId::Bluetooth, StubAdapter::new(SourceId::Bluetooth).0);

    let settings_dir = temp_settings_dir();
    let app = spawn_coordinator(
        adapters,
        volume.clone(),
        artwork,
        VolumeState::default(),
        settings_dir.join("sources-enabled"),
        (event_tx, event_rx),
        shutdown_rx.clone(),
    );

    let clock = Arc::new(AtomicU64::new(1_000_000));
    let settings_clock = Arc::clone(&clock);
    let router = build_router(ServerState {
        app: app.clone(),
        output: volume,
        mock: None,
        shutdown: shutdown_rx,
        allowed_hosts: Vec::new(),
        settings: Arc::new(
            Settings::open(settings_dir.clone())
                .unwrap()
                .with_apply_command(stub_apply_command(&settings_dir))
                .with_apply_timeout(Duration::from_secs(1))
                .with_clock(move || settings_clock.load(Ordering::Relaxed)),
        ),
        wifi: crate::wifi::Wifi::system(),
    })
    .unwrap();

    DeterministicFixture {
        router,
        app,
        airplay_cmds,
        shutdown_tx,
        settings_dir,
        clock,
    }
}

async fn seed_playing_airplay(fixture: &DeterministicFixture) {
    let events = fixture.app.event_sender();
    let mut rx = fixture.app.subscribe();
    let art_key = fixture
        .app
        .artwork()
        .put(SourceId::Airplay, "image/png", TINY_PNG.to_vec());

    events
        .send(SourceEvent::AvailabilityChanged {
            source: SourceId::Airplay,
            available: true,
            capabilities: SourceCapabilities {
                can_play_pause: true,
                can_next: false,
                can_previous: true,
            },
        })
        .await
        .unwrap();
    events
        .send(SourceEvent::MetadataChanged {
            source: SourceId::Airplay,
            track: Some(TrackMetadata {
                title: "Teardrop".into(),
                artist: "Massive Attack".into(),
                album: "Mezzanine".into(),
                duration_ms: Some(330_000),
                position_ms: Some(12_000),
                artwork: Some(art_key),
            }),
        })
        .await
        .unwrap();
    events
        .send(SourceEvent::PlaybackChanged {
            source: SourceId::Airplay,
            state: PlaybackState::Playing,
        })
        .await
        .unwrap();

    while rx.borrow().active_source != Some(SourceId::Airplay) {
        rx.changed().await.unwrap();
    }
}

/// A fresh, empty settings directory per call.
fn temp_settings_dir() -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "cantina-test-settings-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

/// A stub `cantina-apply-settings` in `dir`: each run appends the `DEVICE_NAME` line it read to
/// `apply-runs`, and it exits 1 while `apply-fail` exists
/// and sleeps 30 s while `apply-sleep` exists.
fn stub_apply_command(dir: &std::path::Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;

    let stub = dir.join("apply-stub.sh");
    std::fs::write(
        &stub,
        "#!/bin/sh\nd=$(dirname \"$0\")\ngrep DEVICE_NAME \"$d/settings.env\" >> \"$d/apply-runs\"\n\
         if [ -e \"$d/apply-sleep\" ]; then sleep 30; fi\n\
         if [ -e \"$d/apply-fail\" ]; then echo 'receivers down' >&2; exit 1; fi\n",
    )
    .unwrap();
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
    stub
}

async fn read_json<T: serde::de::DeserializeOwned>(res: axum::response::Response) -> T {
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap()
}

#[test]
fn openapi_spec_matches_checked_in_file_and_omits_mock_routes() {
    let rendered = render_openapi_json(false).unwrap();
    let checked_in_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("openapi.json");
    let checked_in = std::fs::read_to_string(&checked_in_path)
        .expect("run `cargo run -p cantina-server --bin export_openapi` to generate openapi.json");

    assert_eq!(
        rendered, checked_in,
        "openapi.json is out of date; regenerate with `cargo run -p cantina-server --bin export_openapi`"
    );
    assert!(!rendered.contains("/api/v1/"));
    assert!(!rendered.contains("/api/mock/"));
    assert!(rendered.contains("\"WsEvent\""));
    assert!(rendered.contains("\"Problem\""));
    assert!(rendered.contains("\"maximum\": 100"));
}

#[test]
fn mock_mode_openapi_includes_mock_routes() {
    let doc = serde_json::to_string(&build_openapi(true)).unwrap();
    assert!(doc.contains("/api/mock/cast/{source}"));
    assert!(doc.contains("/api/mock/sources/{source}/availability"));
}

#[tokio::test]
async fn info_player_and_artwork_routes_return_versioned_responses() {
    let fixture = make_deterministic_router();
    seed_playing_airplay(&fixture).await;

    let res = fixture
        .router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/info")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers().get(API_VERSION_HEADER).unwrap(), API_VERSION);
    let info: Envelope<ServerInfo> = read_json(res).await;
    assert_eq!(info.version, API_VERSION);
    assert!(!info.data.mock_mode);
    assert_eq!(info.data.server_version, env!("CARGO_PKG_VERSION"));

    let res = fixture
        .router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/player")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let player: Envelope<PlayerStateView> = read_json(res).await;
    assert_eq!(player.data.active_source, Some(SourceId::Airplay));
    let art_url = player
        .data
        .track
        .as_ref()
        .and_then(|t| t.artwork_url.as_deref())
        .unwrap();
    assert!(art_url.starts_with("/api/artwork/airplay/"));

    let art_res = fixture
        .router
        .clone()
        .oneshot(Request::builder().uri(art_url).body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(art_res.status(), StatusCode::OK);
    assert_eq!(
        art_res.headers().get(header::CONTENT_TYPE).unwrap(),
        "image/png"
    );
    assert_eq!(
        art_res
            .headers()
            .get(header::X_CONTENT_TYPE_OPTIONS)
            .unwrap(),
        "nosniff"
    );
    assert_eq!(
        art_res.headers().get(API_VERSION_HEADER).unwrap(),
        API_VERSION
    );

    let miss_res = fixture
        .router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/artwork/airplay/doesnotexist")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(miss_res.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        miss_res.headers().get(header::CONTENT_TYPE).unwrap(),
        PROBLEM_JSON_CONTENT_TYPE
    );
    let miss_problem: Problem = read_json(miss_res).await;
    assert_eq!(miss_problem.code, ProblemCode::NotFound);

    let _ = fixture.shutdown_tx.send(true);
}

#[tokio::test]
async fn volume_source_and_transport_mutations_enforce_validation_and_status_codes() {
    let fixture = make_deterministic_router();
    seed_playing_airplay(&fixture).await;

    let vol_res = fixture
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PATCH)
                .uri("/api/player/volume")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"level":40,"muted":true}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(vol_res.status(), StatusCode::OK);
    let vol_env: Envelope<VolumeState> = read_json(vol_res).await;
    assert_eq!(vol_env.data.level.get(), 40);
    assert!(vol_env.data.muted);

    for invalid_body in [r#"{"level":101}"#, r"{}"] {
        let res = fixture
            .router
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::PATCH)
                    .uri("/api/player/volume")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(invalid_body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(
            res.headers().get(header::CONTENT_TYPE).unwrap(),
            PROBLEM_JSON_CONTENT_TYPE
        );
        let problem: Problem = read_json(res).await;
        assert_eq!(problem.code, ProblemCode::InvalidRequest);
    }

    let transport_ok = fixture
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/player/transport")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"action":"play_pause"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(transport_ok.status(), StatusCode::ACCEPTED);
    let accepted: Envelope<TransportAccepted> = read_json(transport_ok).await;
    assert_eq!(accepted.data.source, SourceId::Airplay);
    assert_eq!(accepted.data.action, TransportAction::PlayPause);
    // The level patch above also pushes a fire-and-forget `SetVolume`; only transport matters here.
    let transport_cmds: Vec<_> = fixture
        .airplay_cmds
        .lock()
        .unwrap()
        .iter()
        .copied()
        .filter(|cmd| !matches!(cmd, SourceCommand::SetVolume(_)))
        .collect();
    assert_eq!(transport_cmds, vec![SourceCommand::PlayPause]);

    let transport_unsupported = fixture
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/player/transport")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"action":"next"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(transport_unsupported.status(), StatusCode::CONFLICT);
    let unsupported_problem: Problem = read_json(transport_unsupported).await;
    assert_eq!(unsupported_problem.code, ProblemCode::UnsupportedCapability);

    let _ = fixture.shutdown_tx.send(true);
}

#[tokio::test]
async fn select_source_switches_available_and_rejects_offline() {
    let fixture = make_deterministic_router();

    let bad_source = fixture
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PUT)
                .uri("/api/player/source")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"source":"airplay"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_source.status(), StatusCode::CONFLICT);
    let bad_source_problem: Problem = read_json(bad_source).await;
    assert_eq!(bad_source_problem.code, ProblemCode::SourceUnavailable);

    let mut rx = fixture.app.subscribe();
    fixture
        .app
        .event_sender()
        .send(SourceEvent::AvailabilityChanged {
            source: SourceId::Airplay,
            available: true,
            capabilities: SourceCapabilities::default(),
        })
        .await
        .unwrap();
    while !rx
        .borrow()
        .sources
        .get(&SourceId::Airplay)
        .is_some_and(|status| status.available)
    {
        rx.changed().await.unwrap();
    }

    let ok_source = fixture
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PUT)
                .uri("/api/player/source")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"source":"airplay"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(ok_source.status(), StatusCode::OK);
    let switched: Envelope<PlayerStateView> = read_json(ok_source).await;
    assert_eq!(switched.data.active_source, Some(SourceId::Airplay));

    let _ = fixture.shutdown_tx.send(true);
}

#[tokio::test]
async fn extractor_rejections_unknown_api_and_origin_guard_return_problem_json() {
    let fixture = make_deterministic_router();

    let prod_mock = fixture
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/mock/cast/airplay")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(prod_mock.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        prod_mock.headers().get(header::CONTENT_TYPE).unwrap(),
        PROBLEM_JSON_CONTENT_TYPE
    );

    let unknown = fixture
        .router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/does-not-exist")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        read_json::<Problem>(unknown).await.code,
        ProblemCode::NotFound
    );

    let traversal = fixture
        .router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/foo/../Cargo.toml")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(traversal.status(), StatusCode::BAD_REQUEST);

    let no_ct = fixture
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PATCH)
                .uri("/api/player/volume")
                .body(Body::from(r#"{"level":50}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(no_ct.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert_eq!(
        no_ct.headers().get(header::CONTENT_TYPE).unwrap(),
        PROBLEM_JSON_CONTENT_TYPE
    );

    let bad_path = fixture
        .router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/artwork/not-a-source/abc")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_path.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        read_json::<Problem>(bad_path).await.code,
        ProblemCode::InvalidRequest
    );

    let _ = fixture.shutdown_tx.send(true);
}

#[tokio::test]
async fn wrong_http_method_on_api_route_returns_405_problem_with_allow_header() {
    let fixture = make_deterministic_router();

    let wrong_method = fixture
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/api/player/volume")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(wrong_method.status(), StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(
        wrong_method.headers().get(header::CONTENT_TYPE).unwrap(),
        PROBLEM_JSON_CONTENT_TYPE
    );
    assert_eq!(
        wrong_method.headers().get(API_VERSION_HEADER).unwrap(),
        API_VERSION
    );
    let allow = wrong_method
        .headers()
        .get(header::ALLOW)
        .unwrap()
        .to_str()
        .unwrap();
    assert!(
        allow.contains("PATCH"),
        "expected Allow header to include PATCH, got {allow}"
    );
    assert_eq!(
        read_json::<Problem>(wrong_method).await.code,
        ProblemCode::MethodNotAllowed
    );

    let _ = fixture.shutdown_tx.send(true);
}

#[tokio::test]
async fn origin_guard_rejects_cross_origin_mutations_and_ws() {
    let fixture = make_deterministic_router();

    let cross_origin_patch = fixture
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PATCH)
                .uri("/api/player/volume")
                .header(header::HOST, "cantina.local:3000")
                .header(header::ORIGIN, "https://evil.example")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"level":50}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cross_origin_patch.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        read_json::<Problem>(cross_origin_patch).await.code,
        ProblemCode::ForbiddenOrigin
    );

    let cross_origin_ws = fixture
        .router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/ws")
                .header(header::HOST, "cantina.local:3000")
                .header(header::ORIGIN, "http://[::1]:5173")
                .header(header::CONNECTION, "upgrade")
                .header(header::UPGRADE, "websocket")
                .header("sec-websocket-version", "13")
                .header("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ==")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cross_origin_ws.status(), StatusCode::FORBIDDEN);

    // DNS rebinding: attacker Host matching Origin must still be rejected on GET and PATCH.
    let rebind_get = fixture
        .router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/player")
                .header(header::HOST, "evil.example:3000")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(rebind_get.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        read_json::<Problem>(rebind_get).await.code,
        ProblemCode::ForbiddenOrigin
    );

    let rebind_patch = fixture
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PATCH)
                .uri("/api/player/volume")
                .header(header::HOST, "evil.example:3000")
                .header(header::ORIGIN, "http://evil.example:3000")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"level":100}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(rebind_patch.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        read_json::<Problem>(rebind_patch).await.code,
        ProblemCode::ForbiddenOrigin
    );

    let _ = fixture.shutdown_tx.send(true);
}

#[tokio::test]
async fn mock_mode_mounts_mock_routes_and_permits_ipv6_loopback() {
    let artwork = ArtworkStore::new();
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let (event_tx, event_rx) = mpsc::channel(64);
    let (adapters, mock) = build_mock_sources(&artwork, &event_tx, shutdown_rx.clone());
    let app = spawn_coordinator(
        adapters,
        Arc::new(MockOutput::default()),
        artwork,
        VolumeState::default(),
        temp_settings_dir().join("sources-enabled"),
        (event_tx, event_rx),
        shutdown_rx.clone(),
    );
    let mock_router = build_router(ServerState {
        app,
        output: Arc::new(MockOutput::default()),
        mock: Some(mock),
        shutdown: shutdown_rx,
        allowed_hosts: Vec::new(),
        settings: Arc::new(Settings::open(temp_settings_dir()).unwrap()),
        wifi: crate::wifi::Wifi::system(),
    })
    .unwrap();

    let mock_cast = mock_router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/mock/cast/airplay")
                .header(header::HOST, "127.0.0.1:3000")
                .header(header::ORIGIN, "http://[::1]:5173")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(mock_cast.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        mock_cast.headers().get(API_VERSION_HEADER).unwrap(),
        API_VERSION
    );

    let mock_avail = mock_router
        .oneshot(
            Request::builder()
                .method(Method::PUT)
                .uri("/api/mock/sources/airplay/availability")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"available":false}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(mock_avail.status(), StatusCode::NO_CONTENT);
    let _ = shutdown_tx.send(true);
}

#[tokio::test]
async fn live_websocket_streams_hello_initial_state_updates_and_closes_on_shutdown() {
    let fixture = make_deterministic_router();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let server_task = tokio::spawn(async move {
        let _ = axum::serve(listener, fixture.router).await;
    });

    let ws_url = format!("ws://{addr}/api/ws");
    let (mut ws, _) = tokio::time::timeout(
        Duration::from_secs(2),
        tokio_tungstenite::connect_async(&ws_url),
    )
    .await
    .unwrap()
    .unwrap();

    let frame1 = tokio::time::timeout(Duration::from_secs(2), ws.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let ClientMessage::Text(hello_text) = frame1 else {
        panic!("expected text hello frame, got {frame1:?}");
    };
    let hello: WsEvent = serde_json::from_str(hello_text.as_str()).unwrap();
    assert_eq!(
        hello,
        WsEvent::Hello {
            version: API_VERSION.to_owned(),
            data: ServerInfo {
                mock_mode: false,
                server_version: env!("CARGO_PKG_VERSION").to_owned(),
            },
        }
    );

    let frame2 = tokio::time::timeout(Duration::from_secs(2), ws.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let ClientMessage::Text(state_text) = frame2 else {
        panic!("expected text state frame, got {frame2:?}");
    };
    let WsEvent::State { version, data } = serde_json::from_str(state_text.as_str()).unwrap()
    else {
        panic!("expected WsEvent::State");
    };
    assert_eq!(version, API_VERSION);
    assert_eq!(data.volume.level.get(), 55);

    fixture
        .app
        .patch_volume(VolumePatch {
            level: Some(VolumeLevel::new(80).unwrap()),
            muted: None,
        })
        .await
        .unwrap();

    let frame3 = tokio::time::timeout(Duration::from_secs(2), ws.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let ClientMessage::Text(updated_text) = frame3 else {
        panic!("expected updated state frame, got {frame3:?}");
    };
    let WsEvent::State { data: updated, .. } = serde_json::from_str(updated_text.as_str()).unwrap()
    else {
        panic!("expected WsEvent::State after volume patch");
    };
    assert_eq!(updated.volume.level.get(), 80);

    ws.send(ClientMessage::Ping(bytes::Bytes::from_static(b"hi")))
        .await
        .unwrap();
    let pong = tokio::time::timeout(Duration::from_secs(2), ws.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(pong, ClientMessage::Pong(bytes::Bytes::from_static(b"hi")));

    fixture.shutdown_tx.send(true).unwrap();
    let close = tokio::time::timeout(Duration::from_secs(2), ws.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(matches!(close, ClientMessage::Close(_)));

    server_task.abort();
}

async fn settings_request(
    router: &axum::Router,
    method: Method,
    uri: &str,
    cookie: Option<&str>,
    body: Option<&str>,
) -> axum::response::Response {
    let mut req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(cookie) = cookie {
        req = req.header(header::COOKIE, cookie);
    }
    let body = body.map_or_else(Body::empty, |json| Body::from(json.to_owned()));
    router
        .clone()
        .oneshot(req.body(body).unwrap())
        .await
        .unwrap()
}

#[tokio::test]
async fn settings_first_pin_is_hashed_private_and_set_once() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = make_deterministic_router();
    let router = &fixture.router;
    let dir = &fixture.settings_dir;
    let pin_file = dir.join("settings-pin");

    // No session: settings are closed, playback is open.
    let res = settings_request(router, Method::GET, "/api/settings", None, None).await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        read_json::<Problem>(res).await.code,
        ProblemCode::Unauthorized
    );
    let res = settings_request(router, Method::GET, "/api/player", None, None).await;
    assert_eq!(res.status(), StatusCode::OK);

    let res = settings_request(router, Method::GET, "/api/settings/session", None, None).await;
    let status: Envelope<serde_json::Value> = read_json(res).await;
    assert_eq!(
        status.data,
        serde_json::json!({"pin_set": false, "logged_in": false, "locked_until": null})
    );

    // No PIN yet: login is refused, a malformed first PIN is a 400 and writes nothing.
    let res = settings_request(
        router,
        Method::POST,
        "/api/settings/session",
        None,
        Some(r#"{"pin":"1234"}"#),
    )
    .await;
    assert_eq!(read_json::<Problem>(res).await.code, ProblemCode::WrongPin);
    for bad in ["123", "123456789", "12a4", ""] {
        let body = format!(r#"{{"pin":"{bad}"}}"#);
        let res =
            settings_request(router, Method::PUT, "/api/settings/pin", None, Some(&body)).await;
        assert_eq!(res.status(), StatusCode::BAD_REQUEST, "pin {bad:?}");
        assert!(!pin_file.exists());
    }

    // First PIN: hashed, mode 0600, never the plain PIN.
    let res = settings_request(
        router,
        Method::PUT,
        "/api/settings/pin",
        None,
        Some(r#"{"pin":"482916"}"#),
    )
    .await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    let stored = std::fs::read_to_string(&pin_file).unwrap();
    assert!(stored.starts_with("$argon2id$"), "{stored}");
    assert!(!stored.contains("482916"));
    assert_eq!(
        std::fs::metadata(&pin_file).unwrap().permissions().mode() & 0o777,
        0o600
    );

    // A second first-PIN is refused without a session.
    let res = settings_request(
        router,
        Method::PUT,
        "/api/settings/pin",
        None,
        Some(r#"{"pin":"1111"}"#),
    )
    .await;
    assert_eq!(
        read_json::<Problem>(res).await.code,
        ProblemCode::Unauthorized
    );

    let res = settings_request(
        router,
        Method::POST,
        "/api/settings/session",
        None,
        Some(r#"{"pin":"000000"}"#),
    )
    .await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(read_json::<Problem>(res).await.code, ProblemCode::WrongPin);

    let _ = fixture.shutdown_tx.send(true);
}

#[tokio::test]
async fn settings_first_pin_write_failure_leaves_no_pin_file() {
    let fixture = make_deterministic_router();
    let router = &fixture.router;
    // A directory where the temporary file goes makes the write fail.
    std::fs::create_dir(fixture.settings_dir.join("settings-pin.tmp")).unwrap();

    let res = settings_request(
        router,
        Method::PUT,
        "/api/settings/pin",
        None,
        Some(r#"{"pin":"482916"}"#),
    )
    .await;
    assert_eq!(res.status(), StatusCode::INTERNAL_SERVER_ERROR);
    // Still no PIN, so the first PIN can be set again once the fault is gone.
    assert!(!fixture.settings_dir.join("settings-pin").exists());

    let _ = fixture.shutdown_tx.send(true);
}

#[tokio::test]
async fn settings_session_cookie_read_and_lock() {
    let fixture = make_deterministic_router();
    let router = &fixture.router;
    let dir = &fixture.settings_dir;
    let pin_file = dir.join("settings-pin");
    let res = settings_request(
        router,
        Method::PUT,
        "/api/settings/pin",
        None,
        Some(r#"{"pin":"482916"}"#),
    )
    .await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);

    // Login sets the session cookie with the agreed attributes.
    let res = settings_request(
        router,
        Method::POST,
        "/api/settings/session",
        None,
        Some(r#"{"pin":"482916"}"#),
    )
    .await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    let set_cookie = res.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .to_owned();
    let parts: Vec<&str> = set_cookie.split("; ").collect();
    assert!(
        parts.contains(&"HttpOnly")
            && parts.contains(&"SameSite=Strict")
            && parts.contains(&"Path=/api/settings"),
        "{set_cookie}"
    );
    assert!(!set_cookie.contains("Secure"));
    let cookie = parts[0];
    assert!(cookie.len() > "cantina_settings=".len() + 16, "{cookie}");

    let res = settings_request(
        router,
        Method::GET,
        "/api/settings/session",
        Some(cookie),
        None,
    )
    .await;
    let status: Envelope<serde_json::Value> = read_json(res).await;
    assert_eq!(
        status.data,
        serde_json::json!({"pin_set": true, "logged_in": true, "locked_until": null})
    );

    // With a session, a new PIN without the current one is refused.
    let before = std::fs::read_to_string(&pin_file).unwrap();
    let res = settings_request(
        router,
        Method::PUT,
        "/api/settings/pin",
        Some(cookie),
        Some(r#"{"pin":"1111"}"#),
    )
    .await;
    assert_eq!(read_json::<Problem>(res).await.code, ProblemCode::WrongPin);
    assert_eq!(std::fs::read_to_string(&pin_file).unwrap(), before);

    // Settings come from settings.env: last key wins.
    std::fs::write(
        dir.join("settings.env"),
        "# comment\nDEVICE_NAME=Old\nDEVICE_NAME=Kitchen\nOTHER=1\n",
    )
    .unwrap();
    let res = settings_request(router, Method::GET, "/api/settings", Some(cookie), None).await;
    assert_eq!(res.status(), StatusCode::OK);
    let view: Envelope<SettingsView> = read_json(res).await;
    assert_eq!(
        view.data,
        SettingsView {
            device_name: Some("Kitchen".into()),
        }
    );

    // Lock settings: the cookie is cleared and the old session no longer works.
    let res = settings_request(
        router,
        Method::DELETE,
        "/api/settings/session",
        Some(cookie),
        None,
    )
    .await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    assert!(
        res.headers()[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .contains("Max-Age=0")
    );
    let res = settings_request(router, Method::GET, "/api/settings", Some(cookie), None).await;
    assert_eq!(
        read_json::<Problem>(res).await.code,
        ProblemCode::Unauthorized
    );

    let _ = fixture.shutdown_tx.send(true);
}

#[tokio::test]
async fn settings_routes_reject_cross_origin_requests() {
    let fixture = make_deterministic_router();
    let router = &fixture.router;
    // The Origin check covers the settings routes.
    let res = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PATCH)
                .uri("/api/settings")
                .header(header::HOST, "cantina.local")
                .header(header::ORIGIN, "https://evil.example")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"device_name":"x"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        read_json::<Problem>(res).await.code,
        ProblemCode::ForbiddenOrigin
    );

    let _ = fixture.shutdown_tx.send(true);
}

/// Sets a first PIN and logs in; returns the `name=value` session cookie.
async fn settings_login(router: &axum::Router) -> String {
    let pin = Some(r#"{"pin":"482916"}"#);
    let res = settings_request(router, Method::PUT, "/api/settings/pin", None, pin).await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    let res = settings_request(router, Method::POST, "/api/settings/session", None, pin).await;
    let set_cookie = res.headers()[header::SET_COOKIE].to_str().unwrap();
    set_cookie.split("; ").next().unwrap().to_owned()
}

#[tokio::test]
async fn settings_rename_rewrites_only_the_name_and_applies_once() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = make_deterministic_router();
    let router = &fixture.router;
    let dir = &fixture.settings_dir;
    let env = dir.join("settings.env");
    let runs = dir.join("apply-runs");
    let cookie = settings_login(router).await;
    std::fs::write(
        &env,
        "# keep me\nDEVICE_NAME=Old\nOTHER=t\nDEVICE_NAME=Kitchen\nEXTRA=1\n",
    )
    .unwrap();
    std::fs::set_permissions(&env, std::fs::Permissions::from_mode(0o600)).unwrap();
    let patch = |body: &'static str| {
        settings_request(
            router,
            Method::PATCH,
            "/api/settings",
            Some(&cookie),
            Some(body),
        )
    };

    // Invalid names: 400 naming the field, the file byte-identical, no apply.
    let long = format!(r#"{{"device_name":"{}"}}"#, "a".repeat(51));
    for body in [
        r#"{"device_name":""}"#,
        r#"{"device_name":"Bad/Name"}"#,
        r#"{"device_name":"Kök"}"#,
        r#"{"device_name":"a\nDEVICE_NAME=b"}"#,
        long.as_str(),
    ] {
        let before = std::fs::read(&env).unwrap();
        let res = settings_request(
            router,
            Method::PATCH,
            "/api/settings",
            Some(&cookie),
            Some(body),
        )
        .await;
        assert_eq!(res.status(), StatusCode::BAD_REQUEST, "{body}");
        let problem = read_json::<Problem>(res).await;
        assert_eq!(problem.code, ProblemCode::InvalidRequest);
        assert!(
            problem.detail.starts_with("device_name:"),
            "{}",
            problem.detail
        );
        assert_eq!(std::fs::read(&env).unwrap(), before, "{body}");
    }
    assert!(!runs.exists());

    // Without a session nothing is written.
    let res = settings_request(
        router,
        Method::PATCH,
        "/api/settings",
        None,
        Some(r#"{"device_name":"Hall"}"#),
    )
    .await;
    assert_eq!(
        read_json::<Problem>(res).await.code,
        ProblemCode::Unauthorized
    );

    // A rename replaces the last DEVICE_NAME in place, drops the earlier one, keeps the rest.
    let res = patch(r#"{"device_name":"Living Room 2.0"}"#).await;
    assert_eq!(res.status(), StatusCode::OK);
    let view: Envelope<SettingsView> = read_json(res).await;
    assert_eq!(view.data.device_name.as_deref(), Some("Living Room 2.0"));
    assert_eq!(
        std::fs::read_to_string(&env).unwrap(),
        "# keep me\nOTHER=t\nDEVICE_NAME=Living Room 2.0\nEXTRA=1\n"
    );
    assert_eq!(
        std::fs::metadata(&env).unwrap().permissions().mode() & 0o777,
        0o600
    );
    // The apply command ran once, after the write.
    assert_eq!(
        std::fs::read_to_string(&runs).unwrap(),
        "DEVICE_NAME=Living Room 2.0\n"
    );

    // No-op saves (same name, empty patch) write nothing and do not apply.
    for body in [r#"{"device_name":"Living Room 2.0"}"#, "{}"] {
        let res = patch(body).await;
        assert_eq!(res.status(), StatusCode::OK, "{body}");
    }
    assert_eq!(
        std::fs::read_to_string(&runs).unwrap(),
        "DEVICE_NAME=Living Room 2.0\n"
    );

    let _ = fixture.shutdown_tx.send(true);
}

#[tokio::test]
async fn settings_apply_failure_keeps_the_written_file() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = make_deterministic_router();
    let router = &fixture.router;
    let dir = &fixture.settings_dir;
    let env = dir.join("settings.env");
    let cookie = settings_login(router).await;
    std::fs::write(dir.join("apply-fail"), "").unwrap();

    // No settings.env yet: the save creates it, then the apply fails.
    let res = settings_request(
        router,
        Method::PATCH,
        "/api/settings",
        Some(&cookie),
        Some(r#"{"device_name":"Kitchen"}"#),
    )
    .await;
    assert_eq!(res.status(), StatusCode::INTERNAL_SERVER_ERROR);
    let problem = read_json::<Problem>(res).await;
    assert_eq!(problem.code, ProblemCode::ApplyFailed);
    assert!(
        problem.detail.contains("receivers down"),
        "{}",
        problem.detail
    );
    assert_eq!(
        std::fs::read_to_string(&env).unwrap(),
        "DEVICE_NAME=Kitchen\n"
    );
    assert_eq!(
        std::fs::metadata(&env).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("apply-runs")).unwrap(),
        "DEVICE_NAME=Kitchen\n"
    );

    let res = settings_request(router, Method::GET, "/api/settings", Some(&cookie), None).await;
    let view: Envelope<SettingsView> = read_json(res).await;
    assert_eq!(view.data.device_name.as_deref(), Some("Kitchen"));

    let _ = fixture.shutdown_tx.send(true);
}

#[tokio::test]
async fn settings_apply_timeout_fails_and_frees_the_save_lock() {
    let fixture = make_deterministic_router();
    let router = &fixture.router;
    let dir = &fixture.settings_dir;
    let cookie = settings_login(router).await;
    let save = |name: &'static str| {
        settings_request(
            router,
            Method::PATCH,
            "/api/settings",
            Some(&cookie),
            Some(name),
        )
    };

    // The stub sleeps past the 1 s test limit: killed, apply_failed, file kept.
    std::fs::write(dir.join("apply-sleep"), "").unwrap();
    let res = save(r#"{"device_name":"Slow"}"#).await;
    assert_eq!(res.status(), StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(
        read_json::<Problem>(res).await.code,
        ProblemCode::ApplyFailed
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("settings.env")).unwrap(),
        "DEVICE_NAME=Slow\n"
    );

    // The lock is free: the next save runs.
    std::fs::remove_file(dir.join("apply-sleep")).unwrap();
    let res = save(r#"{"device_name":"Fast"}"#).await;
    assert_eq!(res.status(), StatusCode::OK);

    let _ = fixture.shutdown_tx.send(true);
}

#[tokio::test]
async fn settings_reads_keys_like_the_apply_script() {
    let fixture = make_deterministic_router();
    let router = &fixture.router;
    let env = fixture.settings_dir.join("settings.env");
    let cookie = settings_login(router).await;
    // The script only matches a line that starts with `DEVICE_NAME=`.
    std::fs::write(&env, "  DEVICE_NAME=x\n").unwrap();

    let res = settings_request(router, Method::GET, "/api/settings", Some(&cookie), None).await;
    let view: Envelope<SettingsView> = read_json(res).await;
    assert_eq!(view.data.device_name, None);

    let res = settings_request(
        router,
        Method::PATCH,
        "/api/settings",
        Some(&cookie),
        Some(r#"{"device_name":"New"}"#),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(
        std::fs::read_to_string(&env).unwrap(),
        "  DEVICE_NAME=x\nDEVICE_NAME=New\n"
    );

    let _ = fixture.shutdown_tx.send(true);
}

#[tokio::test]
async fn settings_accepts_a_50_character_name() {
    let fixture = make_deterministic_router();
    let cookie = settings_login(&fixture.router).await;
    let name = "aZ0 ._-".repeat(8)[..50].to_owned();
    let body = format!(r#"{{"device_name":"{name}"}}"#);
    let res = settings_request(
        &fixture.router,
        Method::PATCH,
        "/api/settings",
        Some(&cookie),
        Some(&body),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let view: Envelope<SettingsView> = read_json(res).await;
    assert_eq!(view.data.device_name, Some(name));

    let _ = fixture.shutdown_tx.send(true);
}

#[tokio::test]
async fn five_wrong_pins_lock_every_client_for_five_minutes() {
    let fixture = make_deterministic_router();
    let router = &fixture.router;
    let login = |pin: &'static str| async move {
        let body = format!(r#"{{"pin":"{pin}"}}"#);
        settings_request(
            router,
            Method::POST,
            "/api/settings/session",
            None,
            Some(&body),
        )
        .await
    };
    let res = settings_request(
        router,
        Method::PUT,
        "/api/settings/pin",
        None,
        Some(r#"{"pin":"482916"}"#),
    )
    .await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);

    // A correct login resets the counter: four wrong, one right, four wrong do not lock.
    for _ in 0..4 {
        assert_eq!(login("000000").await.status(), StatusCode::UNAUTHORIZED);
    }
    assert_eq!(login("482916").await.status(), StatusCode::NO_CONTENT);
    for _ in 0..4 {
        assert_eq!(login("000000").await.status(), StatusCode::UNAUTHORIZED);
    }

    // The fifth wrong PIN locks at once; later logins, right or wrong, get 429 with Retry-After.
    let res = login("000000").await;
    assert_eq!(res.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(res.headers()[header::RETRY_AFTER], "300");
    assert_eq!(read_json::<Problem>(res).await.code, ProblemCode::Locked);
    fixture.clock.fetch_add(100, Ordering::Relaxed);
    let res = login("482916").await;
    assert_eq!(res.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(res.headers()[header::RETRY_AFTER], "200");

    // Every client sees the lock; playback stays open.
    let res = settings_request(router, Method::GET, "/api/settings/session", None, None).await;
    let status: Envelope<serde_json::Value> = read_json(res).await;
    assert_eq!(status.data["locked_until"], 1_000_300);
    let res = settings_request(router, Method::GET, "/api/player", None, None).await;
    assert_eq!(res.status(), StatusCode::OK);

    // After the lock time the right PIN works, the lock is gone, and the counter starts again.
    fixture.clock.fetch_add(200, Ordering::Relaxed);
    let res = settings_request(router, Method::GET, "/api/settings/session", None, None).await;
    let status: Envelope<serde_json::Value> = read_json(res).await;
    assert_eq!(status.data["locked_until"], serde_json::Value::Null);
    assert_eq!(login("482916").await.status(), StatusCode::NO_CONTENT);
    assert_eq!(login("000000").await.status(), StatusCode::UNAUTHORIZED);

    let _ = fixture.shutdown_tx.send(true);
}

async fn change_pin(router: &axum::Router, cookie: &str, current: &str, new: &str) -> StatusCode {
    let body = format!(r#"{{"current_pin":"{current}","pin":"{new}"}}"#);
    settings_request(
        router,
        Method::PUT,
        "/api/settings/pin",
        Some(cookie),
        Some(&body),
    )
    .await
    .status()
}

async fn fixture_with_session() -> (DeterministicFixture, String) {
    let fixture = make_deterministic_router();
    let cookie = settings_login(&fixture.router).await;
    (fixture, cookie)
}

#[tokio::test]
async fn wrong_current_pins_in_pin_change_count_toward_the_lockout() {
    let (fixture, cookie) = fixture_with_session().await;
    let router = &fixture.router;

    // Four wrong current PINs through Change PIN, then one wrong login: the fifth locks.
    for _ in 0..4 {
        let status = change_pin(router, &cookie, "000000", "7351").await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
    assert_eq!(
        login(router, "000000").await.status(),
        StatusCode::TOO_MANY_REQUESTS
    );

    // Locked: Change PIN with the right current PIN is refused, with Retry-After.
    let body = r#"{"current_pin":"482916","pin":"7351"}"#;
    let res = settings_request(
        router,
        Method::PUT,
        "/api/settings/pin",
        Some(&cookie),
        Some(body),
    )
    .await;
    assert_eq!(res.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(res.headers()[header::RETRY_AFTER], "300");
    assert_eq!(read_json::<Problem>(res).await.code, ProblemCode::Locked);

    // After the lock time the change works.
    fixture.clock.fetch_add(300, Ordering::Relaxed);
    assert_eq!(
        change_pin(router, &cookie, "482916", "7351").await,
        StatusCode::NO_CONTENT
    );

    let _ = fixture.shutdown_tx.send(true);
}

#[tokio::test]
async fn fifth_wrong_current_pin_in_pin_change_locks_and_a_correct_one_resets() {
    let (fixture, cookie) = fixture_with_session().await;
    let router = &fixture.router;

    // A correct current PIN resets the counter: four wrong, one right, four wrong do not lock.
    for _ in 0..4 {
        let status = change_pin(router, &cookie, "000000", "7351").await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
    assert_eq!(
        change_pin(router, &cookie, "482916", "7351").await,
        StatusCode::NO_CONTENT
    );
    for _ in 0..4 {
        let status = change_pin(router, &cookie, "000000", "2468").await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }

    // The fifth wrong current PIN locks at once.
    assert_eq!(
        change_pin(router, &cookie, "000000", "2468").await,
        StatusCode::TOO_MANY_REQUESTS
    );

    let _ = fixture.shutdown_tx.send(true);
}

async fn login(router: &axum::Router, pin: &str) -> axum::response::Response {
    let body = format!(r#"{{"pin":"{pin}"}}"#);
    settings_request(
        router,
        Method::POST,
        "/api/settings/session",
        None,
        Some(&body),
    )
    .await
}

async fn login_cookie(router: &axum::Router, pin: &str) -> String {
    let res = login(router, pin).await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    let set_cookie = res.headers()[header::SET_COOKIE].to_str().unwrap();
    set_cookie.split("; ").next().unwrap().to_owned()
}

async fn settings_status(router: &axum::Router, cookie: &str) -> StatusCode {
    settings_request(router, Method::GET, "/api/settings", Some(cookie), None)
        .await
        .status()
}

#[tokio::test]
async fn settings_pin_change_needs_current_pin_and_ends_other_sessions() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = make_deterministic_router();
    let router = &fixture.router;
    let pin_file = fixture.settings_dir.join("settings-pin");
    let res = settings_request(
        router,
        Method::PUT,
        "/api/settings/pin",
        None,
        Some(r#"{"pin":"482916"}"#),
    )
    .await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    let caller = login_cookie(router, "482916").await;
    let other = login_cookie(router, "482916").await;
    let original = std::fs::read_to_string(&pin_file).unwrap();

    // No session: a change with the right current PIN is still refused.
    let change = r#"{"current_pin":"482916","pin":"7351"}"#;
    let res = settings_request(router, Method::PUT, "/api/settings/pin", None, Some(change)).await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        read_json::<Problem>(res).await.code,
        ProblemCode::Unauthorized
    );

    // A wrong current PIN and a malformed new PIN change nothing.
    for (body, status, code) in [
        (
            r#"{"current_pin":"000000","pin":"7351"}"#,
            StatusCode::UNAUTHORIZED,
            ProblemCode::WrongPin,
        ),
        (
            r#"{"current_pin":"482916","pin":"73a1"}"#,
            StatusCode::BAD_REQUEST,
            ProblemCode::InvalidRequest,
        ),
    ] {
        let res = settings_request(
            router,
            Method::PUT,
            "/api/settings/pin",
            Some(&caller),
            Some(body),
        )
        .await;
        assert_eq!(res.status(), status, "{body}");
        assert_eq!(read_json::<Problem>(res).await.code, code, "{body}");
        assert_eq!(std::fs::read_to_string(&pin_file).unwrap(), original);
        assert_eq!(settings_status(router, &other).await, StatusCode::OK);
    }

    // The change: the other session ends, the caller's continues.
    let res = settings_request(
        router,
        Method::PUT,
        "/api/settings/pin",
        Some(&caller),
        Some(change),
    )
    .await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    assert_eq!(settings_status(router, &caller).await, StatusCode::OK);
    let res = settings_request(router, Method::GET, "/api/settings", Some(&other), None).await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        read_json::<Problem>(res).await.code,
        ProblemCode::Unauthorized
    );
    // An ended session cannot change the PIN, even with the right current PIN.
    let res = settings_request(
        router,
        Method::PUT,
        "/api/settings/pin",
        Some(&other),
        Some(r#"{"current_pin":"7351","pin":"1111"}"#),
    )
    .await;
    assert_eq!(
        read_json::<Problem>(res).await.code,
        ProblemCode::Unauthorized
    );

    // The file is replaced, still private and hashed.
    let stored = std::fs::read_to_string(&pin_file).unwrap();
    assert_ne!(stored, original);
    assert!(stored.starts_with("$argon2id$"), "{stored}");
    assert!(!stored.contains("7351"));
    assert_eq!(
        std::fs::metadata(&pin_file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert!(!fixture.settings_dir.join("settings-pin.tmp").exists());

    // The new PIN logs in; the old one does not.
    let res = login(router, "482916").await;
    assert_eq!(read_json::<Problem>(res).await.code, ProblemCode::WrongPin);
    let fresh = login_cookie(router, "7351").await;
    assert_eq!(settings_status(router, &fresh).await, StatusCode::OK);

    let _ = fixture.shutdown_tx.send(true);
}

#[tokio::test]
async fn settings_sessions_end_when_the_pin_file_changes_on_disk() {
    let fixture = make_deterministic_router();
    let router = &fixture.router;
    let pin_file = fixture.settings_dir.join("settings-pin");
    let res = settings_request(
        router,
        Method::PUT,
        "/api/settings/pin",
        None,
        Some(r#"{"pin":"482916"}"#),
    )
    .await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    let first = login_cookie(router, "482916").await;
    let second = login_cookie(router, "482916").await;
    assert_eq!(settings_status(router, &first).await, StatusCode::OK);

    // Another process (later `set-pin`) writes a different hash: every session ends.
    let original = std::fs::read_to_string(&pin_file).unwrap();
    std::fs::write(&pin_file, original.replacen("$argon2id$", "$argon2id$x", 1)).unwrap();
    for cookie in [&first, &second] {
        assert_eq!(
            settings_status(router, cookie).await,
            StatusCode::UNAUTHORIZED
        );
    }
    // Writing the old hash back does not revive them.
    std::fs::write(&pin_file, &original).unwrap();
    assert_eq!(
        settings_status(router, &first).await,
        StatusCode::UNAUTHORIZED
    );

    let _ = fixture.shutdown_tx.send(true);
}

#[tokio::test]
async fn set_pin_ends_existing_sessions() {
    let fixture = make_deterministic_router();
    let router = &fixture.router;
    let res = settings_request(
        router,
        Method::PUT,
        "/api/settings/pin",
        None,
        Some(r#"{"pin":"482916"}"#),
    )
    .await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    let old = login_cookie(router, "482916").await;
    assert_eq!(settings_status(router, &old).await, StatusCode::OK);

    // The CLI's code path, in this process, against the same directory.
    crate::settings::set_pin(&fixture.settings_dir, &b"1234\n"[..]).unwrap();

    assert_eq!(
        settings_status(router, &old).await,
        StatusCode::UNAUTHORIZED
    );
    let new = login_cookie(router, "1234").await;
    assert_eq!(settings_status(router, &new).await, StatusCode::OK);

    let _ = fixture.shutdown_tx.send(true);
}

#[tokio::test]
async fn device_details_need_a_session_and_mock_mode_returns_the_sample() {
    let artwork = ArtworkStore::new();
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let (event_tx, event_rx) = mpsc::channel(64);
    let (adapters, mock) = build_mock_sources(&artwork, &event_tx, shutdown_rx.clone());
    let app = spawn_coordinator(
        adapters,
        Arc::new(MockOutput::default()),
        artwork,
        VolumeState::default(),
        temp_settings_dir().join("sources-enabled"),
        (event_tx, event_rx),
        shutdown_rx.clone(),
    );
    let router = build_router(ServerState {
        app,
        output: Arc::new(MockOutput::default()),
        mock: Some(mock),
        shutdown: shutdown_rx,
        allowed_hosts: Vec::new(),
        settings: Arc::new(Settings::open(temp_settings_dir()).unwrap()),
        wifi: crate::wifi::Wifi::system(),
    })
    .unwrap();
    let cookie = settings_login(&router).await;
    let cookie = cookie.as_str();

    let res = settings_request(&router, Method::GET, "/api/settings/device", None, None).await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        read_json::<Problem>(res).await.code,
        ProblemCode::Unauthorized
    );

    let res = settings_request(
        &router,
        Method::GET,
        "/api/settings/device",
        Some(cookie),
        None,
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let device: Envelope<crate::device::DeviceView> = read_json(res).await;
    assert_eq!(device.data, crate::device::sample());

    let _ = shutdown_tx.send(true);
}

#[tokio::test]
async fn device_details_outside_mock_mode_read_this_machine() {
    let fixture = make_deterministic_router();
    let cookie = settings_login(&fixture.router).await;
    let cookie = cookie.as_str();

    let res = settings_request(
        &fixture.router,
        Method::GET,
        "/api/settings/device",
        Some(cookie),
        None,
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let device: Envelope<crate::device::DeviceView> = read_json(res).await;
    assert!(device.data.disk.is_some_and(|d| d.total_bytes > 0));

    let _ = fixture.shutdown_tx.send(true);
}

/// A non-mock router whose Wi-Fi reads `dir` and runs the stub `nmcli` script `script`, with the
/// settings cookie.
async fn wifi_router(dir: &std::path::Path, script: &str) -> (axum::Router, String) {
    wifi_router_with(dir, script, |w| w).await
}

/// [`wifi_router`] with `configure` applied to its `Wifi`.
async fn wifi_router_with(
    dir: &std::path::Path,
    script: &str,
    configure: impl FnOnce(crate::wifi::Wifi) -> crate::wifi::Wifi,
) -> (axum::Router, String) {
    use std::os::unix::fs::PermissionsExt;

    let stub = dir.join("nmcli-stub.sh");
    std::fs::write(
        &stub,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"{}/calls\"\n{script}",
            dir.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::create_dir_all(dir.join("proc/sys/kernel")).unwrap();
    std::fs::write(dir.join("proc/sys/kernel/hostname"), "pi-kitchen\n").unwrap();

    let artwork = ArtworkStore::new();
    let (_shutdown_tx, shutdown_rx) = watch::channel(false);
    let (event_tx, event_rx) = mpsc::channel(64);
    let (adapters, _mock) = build_mock_sources(&artwork, &event_tx, shutdown_rx.clone());
    let app = spawn_coordinator(
        adapters,
        Arc::new(MockOutput::default()),
        artwork,
        VolumeState::default(),
        temp_settings_dir().join("sources-enabled"),
        (event_tx, event_rx),
        shutdown_rx.clone(),
    );
    let router = build_router(ServerState {
        app,
        output: Arc::new(MockOutput::default()),
        mock: None,
        shutdown: shutdown_rx,
        allowed_hosts: Vec::new(),
        settings: Arc::new(Settings::open(temp_settings_dir()).unwrap()),
        wifi: configure(
            crate::wifi::Wifi::system()
                .with_program(stub)
                .with_root(dir)
                .with_runtime_dir(dir)
                .with_timeout(Duration::from_secs(1)),
        ),
    })
    .unwrap();
    let cookie = settings_login(&router).await;
    (router, cookie)
}

const WIFI_STUB: &str = r#"case "$*" in
  *"dev wifi list"*) printf ' :45:WPA2:Crait\n*:70:WPA2:Hoth\n :88:WPA2:Hoth\n :60::Cafe Guest\n :50:WPA2:\n' ;;
  *"UUID,TYPE,NAME"*) printf 'u-1:802-11-wireless:netplan-wlan0-Hoth\nu-2:802-3-ethernet:Wired\nu-3:802-11-wireless:Old Place\n' ;;
  *"con show u-1") printf 'Hoth\n' ;;
  *"con show u-3") printf 'Old\\: Place\n' ;;
  *) exit 2 ;;
esac
"#;

async fn get_wifi_view(router: &axum::Router, cookie: &str) -> axum::response::Response {
    settings_request(
        router,
        Method::GET,
        "/api/settings/wifi",
        Some(cookie),
        None,
    )
    .await
}

#[tokio::test]
async fn wifi_needs_a_session_and_mock_mode_returns_the_sample() {
    let artwork = ArtworkStore::new();
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let (event_tx, event_rx) = mpsc::channel(64);
    let (adapters, mock) = build_mock_sources(&artwork, &event_tx, shutdown_rx.clone());
    let app = spawn_coordinator(
        adapters,
        Arc::new(MockOutput::default()),
        artwork,
        VolumeState::default(),
        temp_settings_dir().join("sources-enabled"),
        (event_tx, event_rx),
        shutdown_rx.clone(),
    );
    let router = build_router(ServerState {
        app,
        output: Arc::new(MockOutput::default()),
        mock: Some(mock),
        shutdown: shutdown_rx,
        allowed_hosts: Vec::new(),
        settings: Arc::new(Settings::open(temp_settings_dir()).unwrap()),
        // Mock mode must not run anything: this program does not exist.
        wifi: crate::wifi::Wifi::system().with_program("/nonexistent/nmcli"),
    })
    .unwrap();
    let cookie = settings_login(&router).await;
    let cookie = cookie.as_str();

    let res = settings_request(&router, Method::GET, "/api/settings/wifi", None, None).await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        read_json::<Problem>(res).await.code,
        ProblemCode::Unauthorized
    );

    let res = get_wifi_view(&router, cookie).await;
    assert_eq!(res.status(), StatusCode::OK);
    let wifi: Envelope<crate::wifi::WifiView> = read_json(res).await;
    assert_eq!(wifi.data, crate::wifi::sample());

    let connect = |body| settings_request(&router, Method::POST, WIFI_CONNECT, Some(cookie), body);
    let res = settings_request(
        &router,
        Method::POST,
        WIFI_CONNECT,
        None,
        Some(r#"{"ssid":"Crait","password":"hunter2hunter2"}"#),
    )
    .await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    let res = connect(Some(r#"{"ssid":"Crait"}"#)).await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        read_json::<Problem>(res).await.code,
        ProblemCode::WifiWrongPassword
    );
    let res = connect(Some(r#"{"ssid":"Crait","password":"wrong-password"}"#)).await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    let problem = read_json::<Problem>(res).await;
    assert_eq!(problem.code, ProblemCode::WifiWrongPassword);
    assert_eq!(problem.detail, "the password for Crait was not accepted");
    let res = get_wifi_view(&router, cookie).await;
    let unchanged: Envelope<crate::wifi::WifiView> = read_json(res).await;
    assert_eq!(unchanged.data, crate::wifi::sample());
    let res = connect(Some(r#"{"ssid":"Crait","password":"hunter2hunter2"}"#)).await;
    assert_eq!(res.status(), StatusCode::OK);
    let joined: Envelope<crate::wifi::WifiView> = read_json(res).await;
    assert_eq!(joined.data.current.as_deref(), Some("Crait"));
    assert!(joined.data.saved.iter().any(|s| s.ssid == "Crait"));
    let res = get_wifi_view(&router, cookie).await;
    let again: Envelope<crate::wifi::WifiView> = read_json(res).await;
    assert_eq!(again.data, joined.data);

    // Forget removes the network from the sample, and a later read still shows it removed.
    let coruscant = crate::wifi::sample().saved[1].id.clone();
    assert_eq!(
        forget(&router, None, &coruscant).await.0,
        StatusCode::UNAUTHORIZED
    );
    let (status, _) = forget(&router, Some(cookie), "nope").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, text) = forget(&router, Some(cookie), &coruscant).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    for view in [
        serde_json::from_str::<Envelope<crate::wifi::WifiView>>(&text).unwrap(),
        read_json(get_wifi_view(&router, cookie).await).await,
    ] {
        assert!(view.data.saved.iter().all(|s| s.ssid != "Coruscant"));
        let net = view
            .data
            .networks
            .iter()
            .find(|n| n.ssid == "Coruscant")
            .unwrap();
        assert!(!net.saved);
    }

    let _ = shutdown_tx.send(true);
}

#[tokio::test]
async fn wifi_lists_nearby_and_saved_networks_from_nmcli() {
    let dir = temp_settings_dir();
    std::fs::create_dir_all(dir.join("sys/class/net/wlan0")).unwrap();
    std::fs::create_dir_all(dir.join("sys/class/net/eth0")).unwrap();
    std::fs::write(dir.join("sys/class/net/eth0/operstate"), "up\n").unwrap();
    let (router, cookie) = wifi_router(&dir, WIFI_STUB).await;

    let res = get_wifi_view(&router, &cookie).await;
    assert_eq!(res.status(), StatusCode::OK);
    let wifi: Envelope<crate::wifi::WifiView> = read_json(res).await;
    let wifi = wifi.data;
    assert!(wifi.present && wifi.lan_connected);
    assert_eq!(wifi.hostname, "pi-kitchen");
    assert_eq!(wifi.current.as_deref(), Some("Hoth"));
    let nets: Vec<_> = wifi
        .networks
        .iter()
        .map(|n| {
            (
                n.ssid.as_str(),
                n.signal_percent,
                n.secured,
                n.saved,
                n.in_use,
            )
        })
        .collect();
    assert_eq!(
        nets,
        [
            ("Hoth", 88, true, true, true),
            ("Cafe Guest", 60, false, false, false),
            ("Crait", 45, true, false, false),
        ]
    );
    // The saved list uses the SSID inside the profile, not the profile's name.
    let saved: Vec<_> = wifi
        .saved
        .iter()
        .map(|s| (s.id.as_str(), s.ssid.as_str()))
        .collect();
    assert_eq!(saved, [("u-1", "Hoth"), ("u-3", "Old: Place")]);
    let calls = std::fs::read_to_string(dir.join("calls")).unwrap();
    assert!(
        calls
            .contains("-t -f IN-USE,SIGNAL,SECURITY,SSID dev wifi list ifname wlan0 --rescan auto")
    );
}

#[tokio::test]
async fn wifi_without_wlan0_is_not_present_and_nmcli_is_not_run() {
    let dir = temp_settings_dir();
    std::fs::create_dir_all(dir.join("sys/class/net/eth0")).unwrap();
    let (router, cookie) = wifi_router(&dir, "exit 1\n").await;

    let res = get_wifi_view(&router, &cookie).await;
    assert_eq!(res.status(), StatusCode::OK);
    let wifi: Envelope<crate::wifi::WifiView> = read_json(res).await;
    let wifi = wifi.data;
    assert!(!wifi.present && !wifi.lan_connected);
    assert!(wifi.current.is_none() && wifi.networks.is_empty() && wifi.saved.is_empty());
    assert!(!dir.join("calls").exists());
}

#[tokio::test]
async fn wifi_is_unavailable_when_nmcli_fails_or_hangs() {
    for script in ["echo broken >&2\nexit 1\n", "exec sleep 30\n"] {
        let dir = temp_settings_dir();
        std::fs::create_dir_all(dir.join("sys/class/net/wlan0")).unwrap();
        let (router, cookie) = wifi_router(&dir, script).await;

        let res = get_wifi_view(&router, &cookie).await;
        assert_eq!(res.status(), StatusCode::SERVICE_UNAVAILABLE, "{script}");
        assert_eq!(
            read_json::<Problem>(res).await.code,
            ProblemCode::WifiUnavailable
        );
    }
}

const WIFI_CONNECT: &str = "/api/settings/wifi/connect";
const CRAIT_UUID: &str = "0b6c1e0e-52f5-4a43-9a3c-3f7d8f0a00ff";

/// The read stub plus `connection add`, `up`, `down`, `delete` and `dev show wlan0`; `up` runs
/// `on_up` after saving the `passwd-file` it was given (contents and `ls -l` mode) next to the
/// stub, and `dev show` prints the file `state` next to the stub.
fn connect_stub(on_up: &str) -> String {
    format!(
        r#"d=$(dirname "$0")
case "$*" in
  *"connection add"*) echo "Connection 'x' ({CRAIT_UUID}) successfully added."; exit 0 ;;
  *"connection delete"*|*"connection down"*) exit 0 ;;
  *"dev show wlan0") cat "$d/state" 2>/dev/null; exit 0 ;;
  *"connection up"*)
    case "$*" in *passwd-file*)
      f=$(printf '%s\n' "$*" | sed 's/.*passwd-file //')
      cp "$f" "$d/seen"; ls -l "$f" | cut -c1-10 > "$d/mode" ;;
    esac
    {on_up} ;;
esac
{WIFI_STUB}"#
    )
}

async fn connect_router(dir: &std::path::Path, on_up: &str) -> (axum::Router, String) {
    std::fs::create_dir_all(dir.join("sys/class/net/wlan0")).unwrap();
    wifi_router(dir, &connect_stub(on_up)).await
}

fn nmcli_calls(dir: &std::path::Path) -> Vec<String> {
    std::fs::read_to_string(dir.join("calls"))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

async fn post_connect(router: &axum::Router, cookie: &str, body: &str) -> (StatusCode, String) {
    let res = settings_request(router, Method::POST, WIFI_CONNECT, Some(cookie), Some(body)).await;
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (status, String::from_utf8(bytes.to_vec()).unwrap())
}

#[tokio::test]
async fn wifi_connect_new_secured_network_passes_the_password_only_in_a_0600_file() {
    let dir = temp_settings_dir();
    let (router, cookie) = connect_router(&dir, "exit 0").await;
    let password = "hunter2hunter2";

    let (status, body) = post_connect(
        &router,
        &cookie,
        &format!(r#"{{"ssid":"Crait","password":"{password}"}}"#),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!body.contains(password));
    assert!(
        body.contains("\"current\":\"Hoth\""),
        "re-read view: {body}"
    );

    let calls = nmcli_calls(&dir);
    let file = dir.join(format!("cantina-wifi/{CRAIT_UUID}.passwd"));
    assert!(calls.contains(&"connection add type wifi ifname wlan0 con-name Crait ssid Crait wifi-sec.key-mgmt wpa-psk".to_owned()), "{calls:?}");
    assert!(
        calls.contains(&format!(
            "--wait 30 connection up uuid {CRAIT_UUID} passwd-file {}",
            file.display()
        )),
        "{calls:?}"
    );
    assert!(calls.iter().all(|c| !c.contains(password)));
    assert_eq!(
        std::fs::read_to_string(dir.join("seen")).unwrap(),
        format!("802-11-wireless-security.psk:{password}\n")
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("mode")).unwrap().trim(),
        "-rw-------"
    );
    assert!(!file.exists());
}

#[tokio::test]
async fn wifi_connect_open_and_saved_networks_use_no_password_file() {
    let dir = temp_settings_dir();
    let (router, cookie) = connect_router(&dir, "exit 0").await;

    let (status, _) = post_connect(&router, &cookie, r#"{"ssid":"Cafe Guest"}"#).await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = post_connect(
        &router,
        &cookie,
        r#"{"ssid":"Hoth","password":"ignored-secret"}"#,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(!body.contains("ignored-secret"));

    let calls = nmcli_calls(&dir);
    assert!(
        calls.contains(
            &"connection add type wifi ifname wlan0 con-name Cafe Guest ssid Cafe Guest".to_owned()
        ),
        "{calls:?}"
    );
    assert!(calls.contains(&format!("--wait 30 connection up uuid {CRAIT_UUID}")));
    assert!(calls.contains(&"--wait 30 connection up uuid u-1".to_owned()));
    assert_eq!(
        calls
            .iter()
            .filter(|c| c.contains("connection add"))
            .count(),
        1
    );
    assert!(
        calls
            .iter()
            .all(|c| !c.contains("passwd-file") && !c.contains("ignored-secret"))
    );
    assert!(!dir.join("seen").exists());
}

#[tokio::test]
async fn wifi_connect_rejects_invalid_input_before_running_nmcli() {
    let dir = temp_settings_dir();
    let (router, cookie) = connect_router(&dir, "exit 0").await;
    let long_ssid = "s".repeat(33);
    let bad_hex = "g".repeat(64);
    let bodies = [
        ("ssid", r#"{"ssid":""}"#.to_owned()),
        ("ssid", format!(r#"{{"ssid":"{long_ssid}"}}"#)),
        (
            "password",
            r#"{"ssid":"Crait","password":"1234567"}"#.to_owned(),
        ),
        (
            "password",
            format!(r#"{{"ssid":"Crait","password":"{bad_hex}"}}"#),
        ),
        (
            "password",
            r#"{"ssid":"Crait","password":"abc\u0007defgh"}"#.to_owned(),
        ),
        (
            "password",
            r#"{"ssid":"Crait","password":"åäöåäöåäö"}"#.to_owned(),
        ),
    ];
    for (field, body) in bodies {
        let (status, text) = post_connect(&router, &cookie, &body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        let problem: Problem = serde_json::from_str(&text).unwrap();
        assert_eq!(problem.code, ProblemCode::InvalidRequest);
        assert!(
            problem.detail.starts_with(field),
            "{body}: {}",
            problem.detail
        );
    }
    assert_eq!(nmcli_calls(&dir), [""; 0]);
}

#[tokio::test]
async fn wifi_connect_secured_unsaved_without_password_adds_nothing() {
    let dir = temp_settings_dir();
    let (router, cookie) = connect_router(&dir, "exit 0").await;

    let (status, text) = post_connect(&router, &cookie, r#"{"ssid":"Crait"}"#).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let problem: Problem = serde_json::from_str(&text).unwrap();
    assert_eq!(problem.code, ProblemCode::WifiWrongPassword);
    assert!(nmcli_calls(&dir).iter().all(|c| !c.contains("connection")));
}

#[tokio::test]
async fn wifi_connect_failure_returns_nmclis_message_and_removes_the_file() {
    let dir = temp_settings_dir();
    let (router, cookie) = connect_router(
        &dir,
        "echo 'Error: Connection activation failed: Secrets were required' >&2; exit 4",
    )
    .await;

    let (status, text) = post_connect(
        &router,
        &cookie,
        r#"{"ssid":"Crait","password":"hunter2hunter2"}"#,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert!(!text.contains("hunter2hunter2"));
    let problem: Problem = serde_json::from_str(&text).unwrap();
    assert_eq!(problem.code, ProblemCode::WifiConnectFailed);
    assert_eq!(
        problem.detail,
        "Error: Connection activation failed: Secrets were required"
    );
    assert!(
        !dir.join(format!("cantina-wifi/{CRAIT_UUID}.passwd"))
            .exists()
    );
}

#[tokio::test]
async fn wifi_connect_while_another_runs_is_a_conflict() {
    let dir = temp_settings_dir();
    let (router, cookie) = connect_router(&dir, "sleep 2; exit 0").await;

    let first = {
        let (router, cookie) = (router.clone(), cookie.clone());
        tokio::spawn(
            async move { post_connect(&router, &cookie, r#"{"ssid":"Cafe Guest"}"#).await },
        )
    };
    for _ in 0..100 {
        if nmcli_calls(&dir)
            .iter()
            .any(|c| c.contains("connection up"))
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let (status, text) = post_connect(&router, &cookie, r#"{"ssid":"Hoth"}"#).await;
    assert_eq!(status, StatusCode::CONFLICT);
    let problem: Problem = serde_json::from_str(&text).unwrap();
    assert_eq!(problem.code, ProblemCode::Conflict);
    // Reads are not blocked.
    assert_eq!(
        get_wifi_view(&router, &cookie).await.status(),
        StatusCode::OK
    );
    assert_eq!(first.await.unwrap().0, StatusCode::OK);
}

/// Posts a connect, expects `status` and `code`, and returns the Problem.
async fn failed_connect(
    router: &axum::Router,
    cookie: &str,
    body: &str,
    status: StatusCode,
    code: ProblemCode,
) -> Problem {
    let (got, text) = post_connect(router, cookie, body).await;
    assert_eq!(got, status, "{text}");
    let problem: Problem = serde_json::from_str(&text).unwrap();
    assert_eq!(problem.code, code, "{text}");
    problem
}

const CRAIT_WITH_PASSWORD: &str = r#"{"ssid":"Crait","password":"hunter2hunter2"}"#;
const DEV_SHOW: &str = "-t -f GENERAL.STATE,GENERAL.CONNECTION dev show wlan0";

#[tokio::test]
async fn wifi_connect_wrong_password_reads_the_state_then_deletes_the_new_profile() {
    let dir = temp_settings_dir();
    let (router, cookie) = connect_router(
        &dir,
        "echo 'Error: Timeout expired (30 seconds)' >&2; exit 3",
    )
    .await;
    std::fs::write(
        dir.join("state"),
        "GENERAL.STATE:60 (need authentication)\nGENERAL.CONNECTION:Crait\n",
    )
    .unwrap();

    let problem = failed_connect(
        &router,
        &cookie,
        CRAIT_WITH_PASSWORD,
        StatusCode::BAD_REQUEST,
        ProblemCode::WifiWrongPassword,
    )
    .await;
    assert_eq!(problem.detail, "the password for Crait was not accepted");
    let calls = nmcli_calls(&dir);
    let at = |call: &str| calls.iter().position(|c| c == call);
    let delete = format!("connection delete uuid {CRAIT_UUID}");
    assert!(at(DEV_SHOW).unwrap() < at(&delete).unwrap(), "{calls:?}");
    assert!(
        !dir.join(format!("cantina-wifi/{CRAIT_UUID}.passwd"))
            .exists()
    );
}

#[tokio::test]
async fn wifi_connect_other_failure_deletes_the_new_profile_and_returns_the_reason() {
    let dir = temp_settings_dir();
    let (router, cookie) = connect_router(
        &dir,
        "echo 'Error: Connection activation failed: No network with SSID' >&2; exit 4",
    )
    .await;
    // State 60 on another profile is not a wrong password for this one.
    for state in [
        "GENERAL.STATE:30 (disconnected)\nGENERAL.CONNECTION:\n",
        "GENERAL.STATE:60 (need authentication)\nGENERAL.CONNECTION:Hoth\n",
    ] {
        std::fs::write(dir.join("state"), state).unwrap();
        let problem = failed_connect(
            &router,
            &cookie,
            CRAIT_WITH_PASSWORD,
            StatusCode::BAD_GATEWAY,
            ProblemCode::WifiConnectFailed,
        )
        .await;
        assert_eq!(
            problem.detail,
            "Error: Connection activation failed: No network with SSID"
        );
    }
    let delete = format!("connection delete uuid {CRAIT_UUID}");
    assert_eq!(
        nmcli_calls(&dir).iter().filter(|c| **c == delete).count(),
        2
    );
}

#[tokio::test]
async fn wifi_connect_server_timeout_still_deletes_the_new_profile() {
    let dir = temp_settings_dir();
    std::fs::create_dir_all(dir.join("sys/class/net/wlan0")).unwrap();
    let (router, cookie) = wifi_router_with(&dir, &connect_stub("exec sleep 30"), |w| {
        w.with_connect_timeout(Duration::from_millis(500))
    })
    .await;

    let problem = failed_connect(
        &router,
        &cookie,
        CRAIT_WITH_PASSWORD,
        StatusCode::BAD_GATEWAY,
        ProblemCode::WifiConnectFailed,
    )
    .await;
    assert_eq!(problem.detail, "nmcli timed out after 0.5 s");
    assert!(nmcli_calls(&dir).contains(&format!("connection delete uuid {CRAIT_UUID}")));
}

#[tokio::test]
async fn wifi_connect_failing_saved_network_is_taken_down_not_deleted() {
    let dir = temp_settings_dir();
    let (router, cookie) = connect_router(
        &dir,
        "echo 'Error: Timeout expired (30 seconds)' >&2; exit 3",
    )
    .await;
    std::fs::write(
        dir.join("state"),
        "GENERAL.STATE:60 (need authentication)\nGENERAL.CONNECTION:netplan-wlan0-Hoth\n",
    )
    .unwrap();

    let problem = failed_connect(
        &router,
        &cookie,
        r#"{"ssid":"Hoth"}"#,
        StatusCode::BAD_GATEWAY,
        ProblemCode::WifiConnectFailed,
    )
    .await;
    assert_eq!(
        problem.detail,
        "the saved password for Hoth was not accepted: Error: Timeout expired (30 seconds)"
    );
    let calls = nmcli_calls(&dir);
    assert!(
        calls.contains(&"connection down uuid u-1".to_owned()),
        "{calls:?}"
    );
    assert!(calls.iter().all(|c| !c.contains("delete")), "{calls:?}");
}

#[tokio::test]
async fn wifi_connect_finishes_its_cleanup_when_the_client_goes_away() {
    let dir = temp_settings_dir();
    let (router, cookie) = connect_router(&dir, "sleep 1; exit 4").await;

    let dropped = tokio::time::timeout(
        Duration::from_millis(300),
        post_connect(&router, &cookie, CRAIT_WITH_PASSWORD),
    )
    .await;
    assert!(dropped.is_err(), "the request should still be running");
    let delete = format!("connection delete uuid {CRAIT_UUID}");
    for _ in 0..100 {
        if nmcli_calls(&dir).contains(&delete) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        nmcli_calls(&dir).contains(&delete),
        "{:?}",
        nmcli_calls(&dir)
    );
    // The lock is released once the cleanup ends: the next connect is not refused.
    let mut status = StatusCode::CONFLICT;
    for _ in 0..20 {
        status = post_connect(&router, &cookie, r#"{"ssid":"Hoth"}"#).await.0;
        if status != StatusCode::CONFLICT {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_ne!(status, StatusCode::CONFLICT);
}

fn wifi_saved(id: &str) -> String {
    format!("/api/settings/wifi/saved/{id}")
}

async fn forget(router: &axum::Router, cookie: Option<&str>, id: &str) -> (StatusCode, String) {
    let res = settings_request(router, Method::DELETE, &wifi_saved(id), cookie, None).await;
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (status, String::from_utf8(bytes.to_vec()).unwrap())
}

fn delete_calls(dir: &std::path::Path) -> Vec<String> {
    nmcli_calls(dir)
        .into_iter()
        .filter(|c| c.contains("connection delete"))
        .collect()
}

#[tokio::test]
async fn wifi_forget_deletes_the_saved_profile_and_returns_the_view() {
    let dir = temp_settings_dir();
    let (router, cookie) = connect_router(&dir, "exit 0").await;

    assert_eq!(
        forget(&router, None, "u-3").await.0,
        StatusCode::UNAUTHORIZED
    );
    let (status, text) = forget(&router, Some(&cookie), "u-3").await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let view: Envelope<crate::wifi::WifiView> = serde_json::from_str(&text).unwrap();
    assert_eq!(view.data.hostname, "pi-kitchen");
    assert_eq!(delete_calls(&dir), ["connection delete uuid u-3"]);
}

#[tokio::test]
async fn wifi_forget_unknown_or_wired_id_is_not_found_and_deletes_nothing() {
    let dir = temp_settings_dir();
    let (router, cookie) = connect_router(&dir, "exit 0").await;

    for id in ["no-such-id", "u-2"] {
        let (status, text) = forget(&router, Some(&cookie), id).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{id}: {text}");
        let problem: Problem = serde_json::from_str(&text).unwrap();
        assert_eq!(problem.code, ProblemCode::NotFound);
    }
    assert_eq!(delete_calls(&dir), [""; 0]);
}

#[tokio::test]
async fn wifi_forget_failed_delete_is_unavailable_with_nmclis_message() {
    let dir = temp_settings_dir();
    let stub = format!(
        "case \"$*\" in *\"connection delete\"*) echo 'Error: cannot delete' >&2; exit 1 ;; esac\n{WIFI_STUB}"
    );
    std::fs::create_dir_all(dir.join("sys/class/net/wlan0")).unwrap();
    let (router, cookie) = wifi_router(&dir, &stub).await;

    let (status, text) = forget(&router, Some(&cookie), "u-3").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    let problem: Problem = serde_json::from_str(&text).unwrap();
    assert_eq!(problem.code, ProblemCode::WifiUnavailable);
    assert_eq!(problem.detail, "Error: cannot delete");
}

#[tokio::test]
async fn wifi_forget_while_a_connect_runs_is_a_conflict() {
    let dir = temp_settings_dir();
    let (router, cookie) = connect_router(&dir, "sleep 2; exit 0").await;

    let first = {
        let (router, cookie) = (router.clone(), cookie.clone());
        tokio::spawn(
            async move { post_connect(&router, &cookie, r#"{"ssid":"Cafe Guest"}"#).await },
        )
    };
    for _ in 0..100 {
        if nmcli_calls(&dir)
            .iter()
            .any(|c| c.contains("connection up"))
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let (status, text) = forget(&router, Some(&cookie), "u-3").await;
    assert_eq!(status, StatusCode::CONFLICT);
    let problem: Problem = serde_json::from_str(&text).unwrap();
    assert_eq!(problem.code, ProblemCode::Conflict);
    assert_eq!(delete_calls(&dir), [""; 0]);
    assert_eq!(first.await.unwrap().0, StatusCode::OK);
}

const AUDIO: &str = "/api/settings/audio";

/// A router over `output` with a settings session; returns the cookie. The coordinator stops
/// when the shutdown sender is dropped, so the caller keeps it.
async fn audio_router(
    output: Arc<dyn crate::output::AudioOutput>,
) -> (axum::Router, String, watch::Sender<bool>) {
    let artwork = ArtworkStore::new();
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let (event_tx, event_rx) = mpsc::channel(64);
    let app = spawn_coordinator(
        BTreeMap::new(),
        output.clone(),
        artwork,
        VolumeState::default(),
        temp_settings_dir().join("sources-enabled"),
        (event_tx, event_rx),
        shutdown_rx.clone(),
    );
    let router = build_router(ServerState {
        app,
        output,
        mock: None,
        shutdown: shutdown_rx,
        allowed_hosts: Vec::new(),
        settings: Arc::new(Settings::open(temp_settings_dir()).unwrap()),
        wifi: crate::wifi::Wifi::system(),
    })
    .unwrap();
    let cookie = settings_login(&router).await;
    (router, cookie, shutdown_tx)
}

#[tokio::test]
async fn a_switch_that_does_not_complete_is_adapter_failed_and_keeps_the_volume() {
    use crate::output::tests::{HDMI, JACK_AND_HDMI, stub_pipewire};

    let (output, _dir) = stub_pipewire(JACK_AND_HDMI, JACK_AND_HDMI);
    let output = output.with_timeouts(Duration::from_secs(5), Duration::from_millis(200));
    let (router, cookie, _shutdown) = audio_router(Arc::new(output)).await;
    let before = player_volume(&router).await;

    let res = put_audio(&router, Some(&cookie), HDMI).await;
    assert_eq!(res.status(), StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(
        read_json::<Problem>(res).await.code,
        ProblemCode::AdapterFailed
    );
    assert_eq!(player_volume(&router).await, before);
}

async fn put_audio(
    router: &axum::Router,
    cookie: Option<&str>,
    id: &str,
) -> axum::response::Response {
    let body = serde_json::json!({ "output": id }).to_string();
    settings_request(router, Method::PUT, AUDIO, cookie, Some(&body)).await
}

async fn player_volume(router: &axum::Router) -> u8 {
    let res = router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/player")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    read_json::<Envelope<PlayerStateView>>(res)
        .await
        .data
        .volume
        .level
        .get()
}

#[tokio::test]
async fn audio_needs_a_session_and_switching_moves_the_player_volume() {
    let (router, cookie, _shutdown) = audio_router(Arc::new(MockOutput::default())).await;

    let res = settings_request(&router, Method::GET, AUDIO, None, None).await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        read_json::<Problem>(res).await.code,
        ProblemCode::Unauthorized
    );
    let res = put_audio(&router, None, "mock-hdmi").await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    let res = settings_request(&router, Method::GET, AUDIO, Some(&cookie), None).await;
    assert_eq!(res.status(), StatusCode::OK);
    let body: serde_json::Value = read_json(res).await;
    assert_eq!(
        body["data"],
        serde_json::json!({ "outputs": [
            { "id": "mock-jack", "label": "Jack", "kind": "jack", "connected": true, "active": true },
            { "id": "mock-hdmi", "label": "HDMI", "kind": "hdmi", "connected": true, "active": false },
        ]})
    );
    let jack_volume = player_volume(&router).await;

    let res = put_audio(&router, Some(&cookie), "mock-hdmi").await;
    assert_eq!(res.status(), StatusCode::OK);
    let switched: Envelope<crate::output::AudioView> = read_json(res).await;
    assert_eq!(
        switched.data.outputs.iter().find(|o| o.active).unwrap().id,
        "mock-hdmi"
    );
    assert_ne!(player_volume(&router).await, jack_volume);

    let res = put_audio(&router, Some(&cookie), "mock-jack").await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(player_volume(&router).await, jack_volume);
}

#[tokio::test]
async fn audio_refuses_unknown_and_unplugged_outputs_and_switches_nothing() {
    let dir = temp_settings_dir();
    std::fs::create_dir_all(&dir).unwrap();
    let fixture = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/pw-dump-hdmi-unplugged.json"
    );
    let pw_dump = dir.join("pw-dump");
    std::fs::write(&pw_dump, format!("#!/bin/sh\ncat \"{fixture}\"\n")).unwrap();
    std::fs::set_permissions(
        &pw_dump,
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .unwrap();
    let pw_metadata = dir.join("pw-metadata");
    std::fs::write(
        &pw_metadata,
        format!(
            "#!/bin/sh\n[ \"$1\" = -m ] && exec sleep 60\nprintf '%s\\n' \"$*\" >> \"{}/calls\"\n",
            dir.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(
        &pw_metadata,
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .unwrap();
    let output = crate::output::PipeWireOutput::with_programs(
        "/nonexistent/wpctl",
        pw_dump.display().to_string(),
        pw_metadata.display().to_string(),
    );
    let (router, cookie, _shutdown) = audio_router(Arc::new(output)).await;

    let res = settings_request(&router, Method::GET, AUDIO, Some(&cookie), None).await;
    assert_eq!(res.status(), StatusCode::OK);
    let listed: Envelope<crate::output::AudioView> = read_json(res).await;
    let hdmi = listed
        .data
        .outputs
        .iter()
        .find(|o| o.label == "HDMI")
        .unwrap();
    assert!(!hdmi.connected && !hdmi.active);
    let hdmi_id = hdmi.id.clone();

    let res = put_audio(&router, Some(&cookie), &hdmi_id).await;
    assert_eq!(res.status(), StatusCode::CONFLICT);
    assert_eq!(
        read_json::<Problem>(res).await.code,
        ProblemCode::OutputUnavailable
    );
    let res = put_audio(&router, Some(&cookie), "no-such-sink").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert_eq!(read_json::<Problem>(res).await.code, ProblemCode::NotFound);
    assert!(!dir.join("calls").exists());
}

#[tokio::test]
async fn enabling_bluetooth_needs_a_session_shows_in_the_player_and_is_saved() {
    let fixture = make_deterministic_router();
    let router = &fixture.router;
    let on = Some(r#"{"enabled":true}"#);
    let bluetooth_enabled = || async {
        let res = settings_request(router, Method::GET, "/api/player", None, None).await;
        let player = read_json::<Envelope<PlayerStateView>>(res).await.data;
        assert!(player.sources.airplay.enabled);
        player.sources.bluetooth.enabled
    };
    assert!(!bluetooth_enabled().await);

    let uri = "/api/settings/sources/bluetooth";
    let res = settings_request(router, Method::PUT, uri, None, on).await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        read_json::<Problem>(res).await.code,
        ProblemCode::Unauthorized
    );
    assert!(!bluetooth_enabled().await);

    let cookie = settings_login(router).await;
    let cookie = Some(cookie.as_str());
    let res = settings_request(router, Method::PUT, uri, cookie, on).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert!(read_json::<Envelope<SourceStatus>>(res).await.data.enabled);
    assert!(bluetooth_enabled().await);
    let saved = std::fs::read_to_string(fixture.settings_dir.join("sources-enabled")).unwrap();
    assert_eq!(saved, "bluetooth");

    let res = settings_request(
        router,
        Method::PUT,
        "/api/settings/sources/airplay",
        cookie,
        Some(r#"{"enabled":false}"#),
    )
    .await;
    assert_eq!(res.status(), StatusCode::CONFLICT);
    assert_eq!(read_json::<Problem>(res).await.code, ProblemCode::Conflict);
}

#[tokio::test]
async fn pairing_needs_a_session_and_bluetooth_on_and_shows_in_the_player() {
    let fixture = make_deterministic_router();
    let router = &fixture.router;
    let uri = "/api/settings/sources/bluetooth/pairing";

    let res = settings_request(router, Method::POST, uri, None, None).await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        read_json::<Problem>(res).await.code,
        ProblemCode::Unauthorized
    );

    let cookie = settings_login(router).await;
    let cookie = Some(cookie.as_str());
    let res = settings_request(router, Method::POST, uri, cookie, None).await;
    assert_eq!(res.status(), StatusCode::CONFLICT);
    assert_eq!(
        read_json::<Problem>(res).await.code,
        ProblemCode::SourceUnavailable
    );

    let on = Some(r#"{"enabled":true}"#);
    let bluetooth = "/api/settings/sources/bluetooth";
    let res = settings_request(router, Method::PUT, bluetooth, cookie, on).await;
    assert_eq!(res.status(), StatusCode::OK);

    // On, but no controller: no phone could find Cantina, so no window either.
    let res = settings_request(router, Method::POST, uri, cookie, None).await;
    assert_eq!(res.status(), StatusCode::CONFLICT);
    assert_eq!(
        read_json::<Problem>(res).await.code,
        ProblemCode::SourceUnavailable
    );

    let mut rx = fixture.app.subscribe();
    fixture
        .app
        .event_sender()
        .send(SourceEvent::AvailabilityChanged {
            source: SourceId::Bluetooth,
            available: true,
            capabilities: SourceCapabilities::default(),
        })
        .await
        .unwrap();
    while !rx.borrow_and_update().sources[&SourceId::Bluetooth].available {
        rx.changed().await.unwrap();
    }
    let res = settings_request(router, Method::POST, uri, cookie, None).await;
    assert_eq!(res.status(), StatusCode::OK);
    let status = read_json::<Envelope<SourceStatus>>(res).await.data;
    let until = status.pairing_until.unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    assert!((now + 170..=now + 181).contains(&until));

    let res = settings_request(router, Method::GET, "/api/player", None, None).await;
    let player = read_json::<Envelope<PlayerStateView>>(res).await.data;
    assert_eq!(player.sources.bluetooth.pairing_until, Some(until));
}

#[tokio::test]
async fn paired_phones_need_a_session_list_while_off_and_forget_by_id() {
    use crate::model::PairedDevicesView;

    let artwork = ArtworkStore::new();
    let (_shutdown_tx, shutdown_rx) = watch::channel(false);
    let (event_tx, event_rx) = mpsc::channel(64);
    let (adapters, _mock) = build_mock_sources(&artwork, &event_tx, shutdown_rx.clone());
    let app = spawn_coordinator(
        adapters,
        Arc::new(MockOutput::default()),
        artwork,
        VolumeState::default(),
        temp_settings_dir().join("sources-enabled"),
        (event_tx, event_rx),
        shutdown_rx.clone(),
    );
    let router = &build_router(ServerState {
        app,
        output: Arc::new(MockOutput::default()),
        mock: None,
        shutdown: shutdown_rx,
        allowed_hosts: Vec::new(),
        settings: Arc::new(Settings::open(temp_settings_dir()).unwrap()),
        wifi: crate::wifi::Wifi::system(),
    })
    .unwrap();
    let list = "/api/settings/sources/bluetooth/devices";
    let forget = "/api/settings/sources/bluetooth/devices/mock-1";

    for (method, uri) in [(Method::GET, list), (Method::DELETE, forget)] {
        let res = settings_request(router, method, uri, None, None).await;
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(
            read_json::<Problem>(res).await.code,
            ProblemCode::Unauthorized
        );
    }

    let cookie = settings_login(router).await;
    let cookie = Some(cookie.as_str());
    // Bluetooth starts off; BlueZ keeps its paired phones then too.
    let res = settings_request(router, Method::GET, list, cookie, None).await;
    assert_eq!(res.status(), StatusCode::OK);
    let names = |view: PairedDevicesView| -> Vec<String> {
        view.devices.into_iter().map(|d| d.name).collect()
    };
    let listed = read_json::<Envelope<PairedDevicesView>>(res).await.data;
    assert_eq!(names(listed), ["Leia's iPhone", "Pixel 8"]);

    let res = settings_request(router, Method::DELETE, forget, cookie, None).await;
    assert_eq!(res.status(), StatusCode::OK);
    let left = read_json::<Envelope<PairedDevicesView>>(res).await.data;
    assert_eq!(names(left), ["Pixel 8"]);

    let res = settings_request(router, Method::DELETE, forget, cookie, None).await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert_eq!(read_json::<Problem>(res).await.code, ProblemCode::NotFound);

    // Personal data stays behind the session: not in the public player state.
    let res = settings_request(router, Method::GET, "/api/player", None, None).await;
    let body = res.into_body().collect().await.unwrap().to_bytes();
    assert!(!String::from_utf8_lossy(&body).contains("Pixel"));
}
