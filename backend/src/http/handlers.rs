use std::sync::Arc;
use std::time::Duration;

use aide::transform::TransformOperation;
use axum::extract::State;
use axum::extract::ws::rejection::WebSocketUpgradeRejection;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use tokio::sync::watch;
use tokio::time::MissedTickBehavior;
use tracing::debug;

use crate::artwork::ArtworkKey;
use crate::coordinator::{AppHandle, CommandError};
use crate::device::{self, DeviceView};
use crate::http::ServerState;
use crate::http::contract::{
    API_VERSION, API_VERSION_HEADER, ApiAccepted, ApiJson, ApiNoContent, ApiOk, ApiPath,
    ArtworkPath, DevicePath, MockAvailabilityRequest, PinRequest, PlayerStateView, Problem,
    SelectOutputRequest, SelectSourceRequest, ServerInfo, SetPinRequest, SettingsSessionView,
    SourceEnabledRequest, SourcePath, TransportAccepted, TransportRequest, WifiConnectRequest,
    WifiSavedPath, WsEvent, document_problem_status,
};
use crate::model::{PairedDevicesView, SourceStatus, VolumePatch, VolumeState};
use crate::output::AudioView;
use crate::settings::{SettingsError, SettingsPatch, SettingsView};
use crate::wifi::WifiView;

const WS_MAX_MESSAGE_BYTES: usize = 4 * 1024;
const WS_PING_INTERVAL: Duration = Duration::from_secs(30);

pub(super) async fn get_info(State(state): State<ServerState>) -> ApiOk<ServerInfo> {
    ApiOk(state.info())
}

pub(super) fn get_info_docs(op: TransformOperation<'_>) -> TransformOperation<'_> {
    op.id("getInfo")
        .summary("Get static server runtime information")
        .tag("system")
}

pub(super) async fn get_player(State(state): State<ServerState>) -> ApiOk<PlayerStateView> {
    ApiOk(PlayerStateView::from(&state.app.snapshot()))
}

pub(super) fn get_player_docs(op: TransformOperation<'_>) -> TransformOperation<'_> {
    op.id("getPlayer")
        .summary("Get canonical player state snapshot")
        .tag("player")
}

pub(super) async fn patch_volume(
    State(state): State<ServerState>,
    ApiJson(patch): ApiJson<VolumePatch>,
) -> Result<ApiOk<VolumeState>, Problem> {
    state
        .app
        .patch_volume(patch)
        .await
        .map(ApiOk)
        .map_err(Problem::from)
}

pub(super) fn patch_volume_docs(op: TransformOperation<'_>) -> TransformOperation<'_> {
    let op = op
        .id("patchVolume")
        .summary("Update master output volume and/or mute state")
        .tag("player");
    let op = document_problem_status::<422>(op, "Empty patch or volume level outside 0..=100");
    document_problem_status::<500>(op, "Volume controller failed")
}

pub(super) async fn put_source(
    State(state): State<ServerState>,
    ApiJson(body): ApiJson<SelectSourceRequest>,
) -> Result<ApiOk<PlayerStateView>, Problem> {
    state
        .app
        .select_source(body.source)
        .await
        .map(|snapshot| ApiOk(PlayerStateView::from(&snapshot)))
        .map_err(Problem::from)
}

pub(super) fn put_source_docs(op: TransformOperation<'_>) -> TransformOperation<'_> {
    let op = op
        .id("selectSource")
        .summary("Select an available audio source as active")
        .tag("player");
    let op = document_problem_status::<409>(op, "Requested source is unavailable");
    document_problem_status::<500>(op, "Coordinator failure")
}

pub(super) async fn post_transport(
    State(state): State<ServerState>,
    ApiJson(body): ApiJson<TransportRequest>,
) -> Result<ApiAccepted<TransportAccepted>, Problem> {
    state
        .app
        .send_transport(body.action)
        .await
        .map(|source| {
            ApiAccepted(TransportAccepted {
                source,
                action: body.action,
            })
        })
        .map_err(Problem::from)
}

pub(super) fn post_transport_docs(op: TransformOperation<'_>) -> TransformOperation<'_> {
    let op = op
        .id("sendTransport")
        .summary("Dispatch an asynchronous transport action to the active source")
        .tag("player");
    let op = document_problem_status::<409>(
        op,
        "No active source, source unavailable, or capability unsupported",
    );
    document_problem_status::<500>(op, "Receiver adapter failed")
}

pub(super) async fn get_artwork(
    ApiPath(path): ApiPath<ArtworkPath>,
    State(state): State<ServerState>,
) -> Response {
    let key = ArtworkKey::new(path.source, path.hash);
    state.app.artwork().get(&key).map_or_else(
        || Problem::not_found("artwork asset not found").into_response(),
        |asset| {
            (
                StatusCode::OK,
                [
                    (
                        header::CONTENT_TYPE,
                        HeaderValue::from_static(asset.content_type),
                    ),
                    (
                        header::CACHE_CONTROL,
                        HeaderValue::from_static("public, max-age=31536000, immutable"),
                    ),
                    (
                        header::X_CONTENT_TYPE_OPTIONS,
                        HeaderValue::from_static("nosniff"),
                    ),
                    (API_VERSION_HEADER, HeaderValue::from_static(API_VERSION)),
                ],
                asset.bytes,
            )
                .into_response()
        },
    )
}

pub(super) fn get_artwork_docs(op: TransformOperation<'_>) -> TransformOperation<'_> {
    let op = op
        .id("getArtwork")
        .summary("Fetch cached track cover art bytes")
        .tag("artwork")
        .response_with::<200, Vec<u8>, _>(|res| res.description("Cached image bytes"));
    document_problem_status::<404>(op, "Artwork not found")
}

pub(super) async fn get_openapi(State(spec): State<Bytes>) -> Response {
    (
        StatusCode::OK,
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json"),
            ),
            (API_VERSION_HEADER, HeaderValue::from_static(API_VERSION)),
        ],
        spec,
    )
        .into_response()
}

pub(super) async fn ws_upgrade(
    State(state): State<ServerState>,
    ws: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Response {
    let ws = match ws {
        Ok(ws) => ws,
        Err(rejection) => {
            return Problem::invalid_request(rejection.status(), rejection.body_text())
                .into_response();
        }
    };

    let info = state.info();
    let app = state.app;
    let shutdown = state.shutdown;
    ws.max_message_size(WS_MAX_MESSAGE_BYTES)
        .max_frame_size(WS_MAX_MESSAGE_BYTES)
        .on_upgrade(move |socket| handle_ws(socket, info, app, shutdown))
}

async fn handle_ws(
    mut socket: WebSocket,
    info: ServerInfo,
    app: AppHandle,
    mut shutdown: watch::Receiver<bool>,
) {
    let mut rx = app.subscribe();

    if send_ws_event(&mut socket, &WsEvent::hello(info))
        .await
        .is_err()
    {
        return;
    }

    let initial = rx.borrow_and_update().clone();
    if send_ws_event(&mut socket, &WsEvent::state(&initial))
        .await
        .is_err()
    {
        return;
    }

    let mut ping_interval = tokio::time::interval(WS_PING_INTERVAL);
    ping_interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
    // Consume the immediate first tick so the first Ping fires after WS_PING_INTERVAL.
    let _ = ping_interval.tick().await;

    loop {
        if *shutdown.borrow() {
            let _ = socket.send(Message::Close(None)).await;
            break;
        }
        tokio::select! {
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    let _ = socket.send(Message::Close(None)).await;
                    break;
                }
            }
            changed = rx.changed() => {
                // The coordinator also exits on shutdown, closing this channel,
                // so this branch can win the race against `shutdown.changed()`.
                if changed.is_err() {
                    let _ = socket.send(Message::Close(None)).await;
                    break;
                }
                let snapshot = rx.borrow_and_update().clone();
                if send_ws_event(&mut socket, &WsEvent::state(&snapshot)).await.is_err() {
                    break;
                }
            }
            _ = ping_interval.tick() => {
                if socket.send(Message::Ping(Bytes::new())).await.is_err() {
                    break;
                }
            }
            incoming = socket.recv() => {
                match incoming {
                    Some(Ok(Message::Close(_)) | Err(_)) | None => break,
                    Some(Ok(Message::Ping(payload))) => {
                        if socket.send(Message::Pong(payload)).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(Message::Text(text))) => {
                        debug!(bytes = text.len(), "ignoring client ws text frame");
                    }
                    Some(Ok(_)) => {}
                }
            }
        }
    }
}

async fn send_ws_event(socket: &mut WebSocket, event: &WsEvent) -> Result<(), ()> {
    let json = serde_json::to_string(event).map_err(|_| ())?;
    socket
        .send(Message::Text(json.into()))
        .await
        .map_err(|_| ())
}

pub(super) async fn mock_cast(
    ApiPath(path): ApiPath<SourcePath>,
    State(state): State<ServerState>,
) -> Result<ApiNoContent, Problem> {
    let mock = state
        .mock
        .as_ref()
        .ok_or_else(|| Problem::not_found("mock mode is not enabled"))?;
    mock.trigger_cast(path.source)
        .await
        .map(|()| ApiNoContent)
        .map_err(Problem::conflict)
}

pub(super) fn mock_cast_docs(op: TransformOperation<'_>) -> TransformOperation<'_> {
    let op = op
        .id("mockCast")
        .summary("Simulate an incoming cast on a mock source")
        .tag("mock");
    document_problem_status::<409>(op, "Mock source is offline")
}

pub(super) async fn mock_availability(
    ApiPath(path): ApiPath<SourcePath>,
    State(state): State<ServerState>,
    ApiJson(body): ApiJson<MockAvailabilityRequest>,
) -> Result<ApiNoContent, Problem> {
    let mock = state
        .mock
        .as_ref()
        .ok_or_else(|| Problem::not_found("mock mode is not enabled"))?;
    mock.set_availability(path.source, body.available)
        .await
        .map(|()| ApiNoContent)
        .map_err(Problem::conflict)
}

pub(super) fn mock_availability_docs(op: TransformOperation<'_>) -> TransformOperation<'_> {
    let op = op
        .id("mockAvailability")
        .summary("Toggle simulated online/offline availability for a mock source")
        .tag("mock");
    document_problem_status::<409>(op, "Mock availability update failed")
}

const SESSION_COOKIE: &str = "cantina_settings";
const COOKIE_ATTRS: &str = "HttpOnly; SameSite=Strict; Path=/api/settings";

fn session_token(headers: &HeaderMap) -> Option<&str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .find_map(|pair| pair.trim().strip_prefix(SESSION_COOKIE)?.strip_prefix('='))
}

fn logged_in(state: &ServerState, headers: &HeaderMap) -> bool {
    session_token(headers).is_some_and(|token| state.settings.has_session(token))
}

/// The guard every settings read and write starts with.
fn require_session(state: &ServerState, headers: &HeaderMap) -> Result<(), Problem> {
    if logged_in(state, headers) {
        Ok(())
    } else {
        Err(Problem::unauthorized())
    }
}

type WithCookie = ([(header::HeaderName, HeaderValue); 1], ApiNoContent);

fn set_cookie(value: String) -> Result<WithCookie, Problem> {
    HeaderValue::try_from(value)
        .map(|value| ([(header::SET_COOKIE, value)], ApiNoContent))
        .map_err(|err| Problem::internal(err.to_string()))
}

/// Runs a blocking (argon2) settings call off the async runtime.
async fn blocking<T: Send + 'static>(
    call: impl FnOnce() -> Result<T, SettingsError> + Send + 'static,
) -> Result<T, Problem> {
    tokio::task::spawn_blocking(call)
        .await
        .map_err(|err| Problem::internal(err.to_string()))?
        .map_err(Problem::from)
}

pub(super) async fn get_settings_session(
    State(state): State<ServerState>,
    headers: HeaderMap,
) -> ApiOk<SettingsSessionView> {
    ApiOk(SettingsSessionView {
        pin_set: state.settings.pin_set(),
        logged_in: logged_in(&state, &headers),
        locked_until: state.settings.locked_until(),
    })
}

pub(super) fn get_settings_session_docs(op: TransformOperation<'_>) -> TransformOperation<'_> {
    op.id("getSettingsSession")
        .summary("Whether a settings PIN exists, whether this client holds a session, and until when settings are locked")
        .tag("settings")
}

pub(super) async fn post_settings_session(
    State(state): State<ServerState>,
    ApiJson(body): ApiJson<PinRequest>,
) -> Result<WithCookie, Problem> {
    let settings = Arc::clone(&state.settings);
    let token = blocking(move || settings.login(&body.pin)).await?;
    set_cookie(format!("{SESSION_COOKIE}={token}; {COOKIE_ATTRS}"))
}

pub(super) fn post_settings_session_docs(op: TransformOperation<'_>) -> TransformOperation<'_> {
    let op = op
        .id("startSettingsSession")
        .summary("Start a settings session with the PIN; sets the session cookie")
        .tag("settings")
        .response_with::<204, (), _>(|res| res.description("Session started"));
    let op = document_problem_status::<400>(op, "PIN is not 4 to 8 digits");
    let op = document_problem_status::<401>(op, "Wrong PIN, or no PIN is set (wrong_pin)");
    document_problem_status::<429>(
        op,
        "Five wrong PINs: settings are locked for 5 minutes (locked); `Retry-After` is in seconds",
    )
}

pub(super) async fn delete_settings_session(
    State(state): State<ServerState>,
    headers: HeaderMap,
) -> Result<WithCookie, Problem> {
    if let Some(token) = session_token(&headers) {
        state.settings.logout(token);
    }
    set_cookie(format!("{SESSION_COOKIE}=; Max-Age=0; {COOKIE_ATTRS}"))
}

pub(super) fn delete_settings_session_docs(op: TransformOperation<'_>) -> TransformOperation<'_> {
    op.id("endSettingsSession")
        .summary("End this client's settings session (Lock settings)")
        .tag("settings")
        .response_with::<204, (), _>(|res| res.description("Session ended"))
}

pub(super) async fn put_settings_pin(
    State(state): State<ServerState>,
    headers: HeaderMap,
    ApiJson(body): ApiJson<SetPinRequest>,
) -> Result<ApiNoContent, Problem> {
    let settings = Arc::clone(&state.settings);
    let token = session_token(&headers).map(str::to_owned);
    blocking(move || {
        if !settings.pin_set() {
            return settings.set_first_pin(&body.pin);
        }
        let token = token.ok_or(SettingsError::Unauthorized)?;
        settings.change_pin(&token, &body.current_pin.unwrap_or_default(), &body.pin)
    })
    .await?;
    Ok(ApiNoContent)
}

pub(super) fn put_settings_pin_docs(op: TransformOperation<'_>) -> TransformOperation<'_> {
    let op = op
        .id("setSettingsPin")
        .summary(
            "Set the first settings PIN, or change it with the current PIN; other sessions end",
        )
        .tag("settings");
    let op = document_problem_status::<400>(op, "New PIN is not 4 to 8 digits");
    let op = document_problem_status::<401>(
        op,
        "A PIN exists and there is no session (unauthorized), or the current PIN is wrong (wrong_pin)",
    );
    document_problem_status::<409>(op, "Another request set the first PIN meanwhile")
}

pub(super) async fn get_settings(
    State(state): State<ServerState>,
    headers: HeaderMap,
) -> Result<ApiOk<SettingsView>, Problem> {
    require_session(&state, &headers)?;
    state
        .settings
        .read_values()
        .map(ApiOk)
        .map_err(|err| Problem::from(SettingsError::Io(err)))
}

pub(super) fn get_settings_docs(op: TransformOperation<'_>) -> TransformOperation<'_> {
    let op = op
        .id("getSettings")
        .summary("Read the editable settings")
        .tag("settings");
    document_problem_status::<401>(op, "No session (unauthorized)")
}

pub(super) async fn patch_settings(
    State(state): State<ServerState>,
    headers: HeaderMap,
    ApiJson(patch): ApiJson<SettingsPatch>,
) -> Result<ApiOk<SettingsView>, Problem> {
    require_session(&state, &headers)?;
    let settings = Arc::clone(&state.settings);
    blocking(move || settings.save(&patch)).await.map(ApiOk)
}

pub(super) fn patch_settings_docs(op: TransformOperation<'_>) -> TransformOperation<'_> {
    let op = op
        .id("patchSettings")
        .summary("Save the changed settings; a name change runs cantina-apply-settings")
        .tag("settings");
    let op = document_problem_status::<400>(op, "A field is invalid; nothing was written");
    let op = document_problem_status::<401>(op, "No session (unauthorized)");
    document_problem_status::<500>(
        op,
        "settings.env was written, but cantina-apply-settings failed (apply_failed)",
    )
}

pub(super) async fn get_device(
    State(state): State<ServerState>,
    headers: HeaderMap,
) -> Result<ApiOk<DeviceView>, Problem> {
    require_session(&state, &headers)?;
    Ok(ApiOk(if state.mock.is_some() {
        device::sample()
    } else {
        device::read().await
    }))
}

pub(super) fn get_device_docs(op: TransformOperation<'_>) -> TransformOperation<'_> {
    let op = op
        .id("getDevice")
        .summary("Read the Pi's board, CPU, memory, disk and network details now")
        .tag("settings");
    document_problem_status::<401>(op, "No session (unauthorized)")
}

pub(super) async fn get_wifi(
    State(state): State<ServerState>,
    headers: HeaderMap,
) -> Result<ApiOk<WifiView>, Problem> {
    require_session(&state, &headers)?;
    if state.mock.is_some() {
        return Ok(ApiOk(state.wifi.mock_view().await));
    }
    state
        .wifi
        .read()
        .await
        .map(ApiOk)
        .map_err(|err| Problem::wifi_unavailable(err.0))
}

pub(super) fn get_wifi_docs(op: TransformOperation<'_>) -> TransformOperation<'_> {
    let op = op
        .id("getWifi")
        .summary("List the nearby and saved Wi-Fi networks")
        .tag("settings");
    let op = document_problem_status::<401>(op, "No session (unauthorized)");
    document_problem_status::<503>(op, "NetworkManager cannot be asked (wifi_unavailable)")
}

pub(super) async fn post_wifi_connect(
    State(state): State<ServerState>,
    headers: HeaderMap,
    ApiJson(body): ApiJson<WifiConnectRequest>,
) -> Result<ApiOk<WifiView>, Problem> {
    require_session(&state, &headers)?;
    let (ssid, password) = (body.ssid.as_str(), body.password.as_deref());
    let view = if state.mock.is_some() {
        state.wifi.connect_mock(ssid, password).await
    } else {
        state.wifi.connect(ssid, password).await
    };
    view.map(ApiOk).map_err(Problem::from)
}

pub(super) fn post_wifi_connect_docs(op: TransformOperation<'_>) -> TransformOperation<'_> {
    let op = op
        .id("connectWifi")
        .summary(
            "Join a network, adding a profile when it is not saved; returns the new Wi-Fi view",
        )
        .tag("settings");
    let op = document_problem_status::<400>(
        op,
        "ssid or password is invalid (invalid_request), or a secured network that is not saved has no password or a wrong one (wifi_wrong_password)",
    );
    let op = document_problem_status::<401>(op, "No session (unauthorized)");
    let op = document_problem_status::<409>(op, "Another Wi-Fi action is running (conflict)");
    let op =
        document_problem_status::<502>(op, "NetworkManager did not connect (wifi_connect_failed)");
    document_problem_status::<503>(op, "NetworkManager cannot be asked (wifi_unavailable)")
}

pub(super) async fn delete_wifi_saved(
    State(state): State<ServerState>,
    headers: HeaderMap,
    ApiPath(WifiSavedPath { id }): ApiPath<WifiSavedPath>,
) -> Result<ApiOk<WifiView>, Problem> {
    require_session(&state, &headers)?;
    let view = if state.mock.is_some() {
        state.wifi.forget_mock(&id).await
    } else {
        state.wifi.forget(&id).await
    };
    view.map(ApiOk).map_err(Problem::from)
}

pub(super) fn delete_wifi_saved_docs(op: TransformOperation<'_>) -> TransformOperation<'_> {
    let op = op
        .id("forgetWifi")
        .summary("Forget a saved Wi-Fi network; returns the new Wi-Fi view")
        .tag("settings");
    let op = document_problem_status::<401>(op, "No session (unauthorized)");
    let op = document_problem_status::<404>(op, "No saved Wi-Fi network has that id (not_found)");
    let op = document_problem_status::<409>(op, "Another Wi-Fi action is running (conflict)");
    document_problem_status::<503>(
        op,
        "NetworkManager cannot be asked or refused the delete (wifi_unavailable)",
    )
}

pub(super) async fn get_audio(
    State(state): State<ServerState>,
    headers: HeaderMap,
) -> Result<ApiOk<AudioView>, Problem> {
    require_session(&state, &headers)?;
    let outputs = state
        .output
        .list_outputs()
        .await
        .map_err(CommandError::AdapterFailed)?;
    Ok(ApiOk(AudioView { outputs }))
}

pub(super) fn get_audio_docs(op: TransformOperation<'_>) -> TransformOperation<'_> {
    let op = op
        .id("getAudio")
        .summary("List the audio Outputs and which one plays")
        .tag("settings");
    let op = document_problem_status::<401>(op, "No session (unauthorized)");
    document_problem_status::<500>(op, "PipeWire cannot be asked (adapter_failed)")
}

pub(super) async fn put_audio(
    State(state): State<ServerState>,
    headers: HeaderMap,
    ApiJson(body): ApiJson<SelectOutputRequest>,
) -> Result<ApiOk<AudioView>, Problem> {
    require_session(&state, &headers)?;
    let outputs = state.app.select_output(body.output).await?;
    Ok(ApiOk(AudioView { outputs }))
}

pub(super) fn put_audio_docs(op: TransformOperation<'_>) -> TransformOperation<'_> {
    let op = op
        .id("putAudio")
        .summary(
            "Switch to an Output; the volume in the player state becomes that Output's own level",
        )
        .tag("settings");
    let op = document_problem_status::<401>(op, "No session (unauthorized)");
    let op = document_problem_status::<404>(op, "No Output has that id (not_found)");
    let op = document_problem_status::<409>(op, "The Output is not connected (output_unavailable)");
    document_problem_status::<500>(
        op,
        "PipeWire cannot be asked or did not switch (adapter_failed)",
    )
}

pub(super) async fn put_source_enabled(
    State(state): State<ServerState>,
    headers: HeaderMap,
    ApiPath(path): ApiPath<SourcePath>,
    ApiJson(body): ApiJson<SourceEnabledRequest>,
) -> Result<ApiOk<SourceStatus>, Problem> {
    require_session(&state, &headers)?;
    let status = state.app.set_enabled(path.source, body.enabled).await?;
    Ok(ApiOk(status))
}

pub(super) fn put_source_enabled_docs(op: TransformOperation<'_>) -> TransformOperation<'_> {
    let op = op
        .id("putSourceEnabled")
        .summary("Enable or disable a Source; the choice is kept across restarts")
        .tag("settings");
    let op = document_problem_status::<401>(op, "No session (unauthorized)");
    let op = document_problem_status::<409>(op, "The Source cannot be disabled (conflict)");
    document_problem_status::<500>(op, "The choice could not be saved (internal_error)")
}

pub(super) async fn post_pairing(
    State(state): State<ServerState>,
    headers: HeaderMap,
) -> Result<ApiOk<SourceStatus>, Problem> {
    require_session(&state, &headers)?;
    Ok(ApiOk(state.app.open_pairing().await?))
}

pub(super) fn post_pairing_docs(op: TransformOperation<'_>) -> TransformOperation<'_> {
    let op = op
        .id("postBluetoothPairing")
        .summary(
            "Let new phones find and pair with Cantina for three minutes; returns Bluetooth's \
             status with `pairing_until`",
        )
        .tag("settings");
    let op = document_problem_status::<401>(op, "No session (unauthorized)");
    document_problem_status::<409>(
        op,
        "Bluetooth is disabled or unavailable (source_unavailable)",
    )
}

pub(super) async fn get_paired_devices(
    State(state): State<ServerState>,
    headers: HeaderMap,
) -> Result<ApiOk<PairedDevicesView>, Problem> {
    require_session(&state, &headers)?;
    let devices = state.app.paired_devices().await?;
    Ok(ApiOk(PairedDevicesView { devices }))
}

pub(super) fn get_paired_devices_docs(op: TransformOperation<'_>) -> TransformOperation<'_> {
    let op = op
        .id("getPairedDevices")
        .summary("List the phones paired with Bluetooth, also while it is off")
        .tag("settings");
    let op = document_problem_status::<401>(op, "No session (unauthorized)");
    document_problem_status::<500>(op, "BlueZ cannot be asked (adapter_failed)")
}

pub(super) async fn delete_paired_device(
    State(state): State<ServerState>,
    headers: HeaderMap,
    ApiPath(DevicePath { id }): ApiPath<DevicePath>,
) -> Result<ApiOk<PairedDevicesView>, Problem> {
    require_session(&state, &headers)?;
    let devices = state.app.forget_device(id).await?;
    Ok(ApiOk(PairedDevicesView { devices }))
}

pub(super) fn delete_paired_device_docs(op: TransformOperation<'_>) -> TransformOperation<'_> {
    let op = op
        .id("forgetPairedDevice")
        .summary(
            "Forget a paired phone, disconnecting it; it must pair again to connect. Returns the \
             phones left",
        )
        .tag("settings");
    let op = document_problem_status::<401>(op, "No session (unauthorized)");
    let op = document_problem_status::<404>(op, "No paired phone has that id (not_found)");
    document_problem_status::<500>(op, "BlueZ cannot be asked or refused (adapter_failed)")
}
