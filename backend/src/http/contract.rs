use aide::generate::GenContext;
use aide::openapi::{MediaType, Operation, Response as OpenApiResponse};
use aide::{OperationInput, OperationOutput};
use axum::extract::rejection::JsonRejection;
use axum::extract::{FromRequest, FromRequestParts, Json, Path, Request};
use axum::http::StatusCode;
use axum::http::header::{self, HeaderName, HeaderValue};
use axum::http::request::Parts;
use axum::response::{IntoResponse, Response};
use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::artwork::ArtworkKey;
use crate::coordinator::CommandError;
use crate::model::{
    PlaybackState, PlayerState, SourceId, SourceStatus, TrackMetadata, TransportAction, VolumeState,
};
use crate::settings::SettingsError;
use crate::wifi::{ConnectError, ForgetError};

/// Semantic contract version embedded in every response envelope, Problem payload, and header.
pub const API_VERSION: &str = "1.0";

/// HTTP header carrying [`API_VERSION`] on every `/api/*` response (including binary & `204`).
pub const API_VERSION_HEADER: HeaderName = HeaderName::from_static("cantina-api-version");

/// MIME type for RFC 9457 Problem Details error payloads.
pub const PROBLEM_JSON_CONTENT_TYPE: &str = "application/problem+json";

/// Formats an opaque [`ArtworkKey`] into its unversioned HTTP artwork route.
#[must_use]
pub fn artwork_url(key: &ArtworkKey) -> String {
    format!("/api/artwork/{}/{}", key.source(), key.hash())
}

/// Uniform versioned JSON envelope for HTTP success responses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Envelope<T> {
    pub version: String,
    pub data: T,
}

impl<T> Envelope<T> {
    /// Wraps `data` with the current [`API_VERSION`].
    #[must_use]
    pub fn new(data: T) -> Self {
        Self {
            version: API_VERSION.to_owned(),
            data,
        }
    }
}

/// HTTP `200 OK` JSON response wrapped in [`Envelope<T>`] with [`API_VERSION_HEADER`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiOk<T>(pub T);

impl<T: Serialize> IntoResponse for ApiOk<T> {
    fn into_response(self) -> Response {
        (
            StatusCode::OK,
            [(API_VERSION_HEADER, HeaderValue::from_static(API_VERSION))],
            Json(Envelope::new(self.0)),
        )
            .into_response()
    }
}

impl<T: JsonSchema> OperationOutput for ApiOk<T> {
    type Inner = Envelope<T>;

    fn operation_response(
        ctx: &mut GenContext,
        operation: &mut Operation,
    ) -> Option<OpenApiResponse> {
        Json::<Envelope<T>>::operation_response(ctx, operation)
    }

    fn inferred_responses(
        ctx: &mut GenContext,
        operation: &mut Operation,
    ) -> Vec<(Option<u16>, OpenApiResponse)> {
        Self::operation_response(ctx, operation)
            .map(|res| vec![(Some(200), res)])
            .unwrap_or_default()
    }
}

/// HTTP `202 Accepted` JSON response wrapped in [`Envelope<T>`] with [`API_VERSION_HEADER`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiAccepted<T>(pub T);

impl<T: Serialize> IntoResponse for ApiAccepted<T> {
    fn into_response(self) -> Response {
        (
            StatusCode::ACCEPTED,
            [(API_VERSION_HEADER, HeaderValue::from_static(API_VERSION))],
            Json(Envelope::new(self.0)),
        )
            .into_response()
    }
}

impl<T: JsonSchema> OperationOutput for ApiAccepted<T> {
    type Inner = Envelope<T>;

    fn operation_response(
        ctx: &mut GenContext,
        operation: &mut Operation,
    ) -> Option<OpenApiResponse> {
        Json::<Envelope<T>>::operation_response(ctx, operation)
    }

    fn inferred_responses(
        ctx: &mut GenContext,
        operation: &mut Operation,
    ) -> Vec<(Option<u16>, OpenApiResponse)> {
        Self::operation_response(ctx, operation)
            .map(|res| vec![(Some(202), res)])
            .unwrap_or_default()
    }
}

/// HTTP `204 No Content` response carrying [`API_VERSION_HEADER`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ApiNoContent;

impl IntoResponse for ApiNoContent {
    fn into_response(self) -> Response {
        (
            StatusCode::NO_CONTENT,
            [(API_VERSION_HEADER, HeaderValue::from_static(API_VERSION))],
        )
            .into_response()
    }
}

impl OperationOutput for ApiNoContent {
    type Inner = ();

    fn operation_response(
        _ctx: &mut GenContext,
        _operation: &mut Operation,
    ) -> Option<OpenApiResponse> {
        Some(OpenApiResponse {
            description: "No content".to_owned(),
            ..Default::default()
        })
    }

    fn inferred_responses(
        ctx: &mut GenContext,
        operation: &mut Operation,
    ) -> Vec<(Option<u16>, OpenApiResponse)> {
        Self::operation_response(ctx, operation)
            .map(|res| vec![(Some(204), res)])
            .unwrap_or_default()
    }
}

/// Closed, machine-readable error codes embedded in RFC 9457 [`Problem`] responses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProblemCode {
    InvalidRequest,
    ForbiddenOrigin,
    NotFound,
    MethodNotAllowed,
    NoActiveSource,
    SourceUnavailable,
    UnsupportedCapability,
    Conflict,
    AdapterFailed,
    InternalError,
    Unauthorized,
    WrongPin,
    ApplyFailed,
    Locked,
    WifiUnavailable,
    WifiWrongPassword,
    WifiConnectFailed,
    OutputUnavailable,
}

impl ProblemCode {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InvalidRequest => "invalid_request",
            Self::ForbiddenOrigin => "forbidden_origin",
            Self::NotFound => "not_found",
            Self::MethodNotAllowed => "method_not_allowed",
            Self::NoActiveSource => "no_active_source",
            Self::SourceUnavailable => "source_unavailable",
            Self::UnsupportedCapability => "unsupported_capability",
            Self::Conflict => "conflict",
            Self::AdapterFailed => "adapter_failed",
            Self::InternalError => "internal_error",
            Self::Unauthorized => "unauthorized",
            Self::WrongPin => "wrong_pin",
            Self::ApplyFailed => "apply_failed",
            Self::Locked => "locked",
            Self::WifiUnavailable => "wifi_unavailable",
            Self::WifiWrongPassword => "wifi_wrong_password",
            Self::WifiConnectFailed => "wifi_connect_failed",
            Self::OutputUnavailable => "output_unavailable",
        }
    }
}

/// RFC 9457 Problem Details payload (`application/problem+json`) returned for all API errors.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Problem {
    pub version: String,
    #[serde(rename = "type")]
    pub problem_type: String,
    pub title: String,
    pub status: u16,
    pub code: ProblemCode,
    pub detail: String,
    /// Seconds until a `locked` request may be retried; also sent as the `Retry-After` header.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after: Option<u64>,
}

impl Problem {
    /// Builds a Problem Details payload for `status`, `code`, and `detail`.
    #[must_use]
    pub fn new(status: StatusCode, code: ProblemCode, detail: impl Into<String>) -> Self {
        Self {
            version: API_VERSION.to_owned(),
            problem_type: format!("urn:cantina:problem:{}", code.as_str()),
            title: status.canonical_reason().unwrap_or("Error").to_owned(),
            status: status.as_u16(),
            code,
            detail: detail.into(),
            retry_after: None,
        }
    }

    /// `400 Bad Request` / `422 Unprocessable Entity` invalid request Problem.
    #[must_use]
    pub fn invalid_request(status: StatusCode, detail: impl Into<String>) -> Self {
        Self::new(status, ProblemCode::InvalidRequest, detail)
    }

    /// `403 Forbidden` cross-origin Problem.
    #[must_use]
    pub fn forbidden_origin(detail: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, ProblemCode::ForbiddenOrigin, detail)
    }

    /// `404 Not Found` Problem.
    #[must_use]
    pub fn not_found(detail: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, ProblemCode::NotFound, detail)
    }

    /// `405 Method Not Allowed` Problem.
    #[must_use]
    pub fn method_not_allowed(detail: impl Into<String>) -> Self {
        Self::new(
            StatusCode::METHOD_NOT_ALLOWED,
            ProblemCode::MethodNotAllowed,
            detail,
        )
    }

    /// `500 Internal Server Error` Problem.
    #[must_use]
    pub fn internal(detail: impl Into<String>) -> Self {
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            ProblemCode::InternalError,
            detail,
        )
    }

    /// `401 Unauthorized` Problem for a settings request without a live session.
    #[must_use]
    pub fn unauthorized() -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            ProblemCode::Unauthorized,
            "settings are locked; enter the PIN",
        )
    }

    /// `503 Service Unavailable` Problem: no Wi-Fi interface, or `NetworkManager` cannot be asked.
    #[must_use]
    pub fn wifi_unavailable(detail: impl Into<String>) -> Self {
        Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            ProblemCode::WifiUnavailable,
            detail,
        )
    }

    /// `409 Conflict` Problem.
    #[must_use]
    pub fn conflict(detail: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, ProblemCode::Conflict, detail)
    }
}

impl From<ForgetError> for Problem {
    fn from(err: ForgetError) -> Self {
        match err {
            ForgetError::Busy => Self::conflict("another Wi-Fi action is running"),
            ForgetError::NotFound => Self::not_found("no saved Wi-Fi network has that id"),
            ForgetError::Unavailable(detail) => Self::wifi_unavailable(detail),
        }
    }
}

impl From<ConnectError> for Problem {
    fn from(err: ConnectError) -> Self {
        match err {
            ConnectError::Invalid("ssid") => {
                Self::invalid_request(StatusCode::BAD_REQUEST, "ssid: use 1 to 32 bytes")
            }
            ConnectError::Invalid(_) => Self::invalid_request(
                StatusCode::BAD_REQUEST,
                "password: use 8 to 63 printable ASCII characters or 64 hex digits",
            ),
            ConnectError::Busy => Self::conflict("another Wi-Fi action is running"),
            ConnectError::PasswordRequired => Self::new(
                StatusCode::BAD_REQUEST,
                ProblemCode::WifiWrongPassword,
                "this network needs a password",
            ),
            ConnectError::WrongPassword(detail) => Self::new(
                StatusCode::BAD_REQUEST,
                ProblemCode::WifiWrongPassword,
                detail,
            ),
            ConnectError::Unavailable(detail) => Self::wifi_unavailable(detail),
            ConnectError::Failed(detail) => Self::new(
                StatusCode::BAD_GATEWAY,
                ProblemCode::WifiConnectFailed,
                detail,
            ),
        }
    }
}

impl From<SettingsError> for Problem {
    fn from(err: SettingsError) -> Self {
        match err {
            SettingsError::InvalidPin => {
                Self::invalid_request(StatusCode::BAD_REQUEST, "pin: must be 4 to 8 digits")
            }
            SettingsError::WrongPin => Self::new(
                StatusCode::UNAUTHORIZED,
                ProblemCode::WrongPin,
                "the PIN is not correct",
            ),
            SettingsError::Locked { retry_after } => Self {
                retry_after: Some(retry_after),
                ..Self::new(
                    StatusCode::TOO_MANY_REQUESTS,
                    ProblemCode::Locked,
                    format!("too many wrong PINs; try again in {retry_after} seconds"),
                )
            },
            SettingsError::PinAlreadySet => Self::conflict("a settings PIN is already set"),
            SettingsError::InvalidDeviceName => Self::invalid_request(
                StatusCode::BAD_REQUEST,
                "device_name: use 1 to 50 letters, digits, spaces, '.', '_' or '-'",
            ),
            SettingsError::ApplyFailed(detail) => Self::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                ProblemCode::ApplyFailed,
                format!("settings were saved, but cantina-apply-settings failed: {detail}"),
            ),
            SettingsError::Unauthorized => Self::unauthorized(),
            SettingsError::Io(err) => Self::internal(format!("settings storage failed: {err}")),
            SettingsError::Hash(detail) => Self::internal(format!("PIN hashing failed: {detail}")),
        }
    }
}

impl From<CommandError> for Problem {
    fn from(err: CommandError) -> Self {
        match &err {
            CommandError::EmptyVolumePatch => {
                Self::invalid_request(StatusCode::UNPROCESSABLE_ENTITY, err.to_string())
            }
            CommandError::NoActiveSource => Self::new(
                StatusCode::CONFLICT,
                ProblemCode::NoActiveSource,
                err.to_string(),
            ),
            CommandError::SourceUnavailable(_) | CommandError::SourceDisabled(_) => Self::new(
                StatusCode::CONFLICT,
                ProblemCode::SourceUnavailable,
                err.to_string(),
            ),
            CommandError::UnsupportedCapability(_) => Self::new(
                StatusCode::CONFLICT,
                ProblemCode::UnsupportedCapability,
                err.to_string(),
            ),
            CommandError::AdapterFailed(_) => Self::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                ProblemCode::AdapterFailed,
                err.to_string(),
            ),
            CommandError::CannotDisable(_) => Self::conflict(err.to_string()),
            CommandError::StorageFailed(_) => Self::internal(err.to_string()),
            CommandError::OutputNotFound | CommandError::DeviceNotFound => {
                Self::not_found(err.to_string())
            }
            CommandError::OutputUnavailable => Self::new(
                StatusCode::CONFLICT,
                ProblemCode::OutputUnavailable,
                err.to_string(),
            ),
            CommandError::CoordinatorClosed => Self::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                ProblemCode::InternalError,
                err.to_string(),
            ),
        }
    }
}

impl IntoResponse for Problem {
    fn into_response(self) -> Response {
        let status = StatusCode::from_u16(self.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        let body = serde_json::to_vec(&self).unwrap_or_else(|_| {
            br#"{"version":"1.0","type":"urn:cantina:problem:internal_error","title":"Internal Server Error","status":500,"code":"internal_error","detail":"failed to serialize problem response"}"#.to_vec()
        });
        let mut res = (
            status,
            [
                (
                    header::CONTENT_TYPE,
                    HeaderValue::from_static(PROBLEM_JSON_CONTENT_TYPE),
                ),
                (API_VERSION_HEADER, HeaderValue::from_static(API_VERSION)),
            ],
            body,
        )
            .into_response();
        if let Some(seconds) = self.retry_after {
            res.headers_mut()
                .insert(header::RETRY_AFTER, seconds.into());
        }
        res
    }
}

impl OperationOutput for Problem {
    type Inner = Self;

    fn operation_response(
        ctx: &mut GenContext,
        _operation: &mut Operation,
    ) -> Option<OpenApiResponse> {
        let schema = ctx.schema.subschema_for::<Self>();
        let mut response = OpenApiResponse {
            description: "RFC 9457 Problem Details error response".to_owned(),
            ..Default::default()
        };
        response.content.insert(
            PROBLEM_JSON_CONTENT_TYPE.to_owned(),
            MediaType {
                schema: Some(aide::openapi::SchemaObject {
                    json_schema: schema,
                    external_docs: None,
                    example: None,
                }),
                ..Default::default()
            },
        );
        Some(response)
    }

    fn inferred_responses(
        ctx: &mut GenContext,
        operation: &mut Operation,
    ) -> Vec<(Option<u16>, OpenApiResponse)> {
        Self::operation_response(ctx, operation)
            .map(|res| vec![(None, res)])
            .unwrap_or_default()
    }
}

/// JSON request extractor that turns every Axum [`JsonRejection`] into an RFC 9457 [`Problem`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ApiJson<T>(pub T);

impl<S, T> FromRequest<S> for ApiJson<T>
where
    S: Send + Sync,
    T: DeserializeOwned,
{
    type Rejection = Problem;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        match Json::<T>::from_request(req, state).await {
            Ok(Json(value)) => Ok(Self(value)),
            Err(rejection) => {
                let status = match &rejection {
                    JsonRejection::MissingJsonContentType(_) => StatusCode::UNSUPPORTED_MEDIA_TYPE,
                    JsonRejection::JsonDataError(_) => StatusCode::UNPROCESSABLE_ENTITY,
                    _ => rejection.status(),
                };
                Err(Problem::invalid_request(status, rejection.body_text()))
            }
        }
    }
}

impl<T: JsonSchema> OperationInput for ApiJson<T> {
    fn operation_input(ctx: &mut GenContext, operation: &mut Operation) {
        Json::<T>::operation_input(ctx, operation);
    }

    fn inferred_early_responses(
        ctx: &mut GenContext,
        operation: &mut Operation,
    ) -> Vec<(Option<u16>, OpenApiResponse)> {
        Problem::operation_response(ctx, operation)
            .map(|res| vec![(Some(422), res)])
            .unwrap_or_default()
    }
}

/// Path extractor that turns every Axum [`PathRejection`] into an RFC 9457 [`Problem`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ApiPath<T>(pub T);

impl<S, T> FromRequestParts<S> for ApiPath<T>
where
    S: Send + Sync,
    T: DeserializeOwned + Send,
{
    type Rejection = Problem;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        match Path::<T>::from_request_parts(parts, state).await {
            Ok(Path(value)) => Ok(Self(value)),
            Err(rejection) => Err(Problem::invalid_request(
                rejection.status(),
                rejection.body_text(),
            )),
        }
    }
}

impl<T: JsonSchema> OperationInput for ApiPath<T> {
    fn operation_input(ctx: &mut GenContext, operation: &mut Operation) {
        Path::<T>::operation_input(ctx, operation);
    }

    fn inferred_early_responses(
        ctx: &mut GenContext,
        operation: &mut Operation,
    ) -> Vec<(Option<u16>, OpenApiResponse)> {
        Problem::operation_response(ctx, operation)
            .map(|res| vec![(Some(400), res)])
            .unwrap_or_default()
    }
}

/// Static appliance runtime metadata (`GET /api/info` and WebSocket `hello` event).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ServerInfo {
    pub mock_mode: bool,
    /// Release version of the running Cantina build. The envelope's `version` is the API contract
    /// version instead.
    pub server_version: String,
}

/// Wire projection of active track metadata with HTTP artwork URL resolved at the seam.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TrackView {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_ms: Option<u64>,
    pub position_ms: Option<u64>,
    pub artwork_url: Option<String>,
}

impl From<&TrackMetadata> for TrackView {
    fn from(track: &TrackMetadata) -> Self {
        Self {
            title: track.title.clone(),
            artist: track.artist.clone(),
            album: track.album.clone(),
            duration_ms: track.duration_ms,
            position_ms: track.position_ms,
            artwork_url: track.artwork.as_ref().map(artwork_url),
        }
    }
}

/// Wire projection of per-source status keyed explicitly by each known [`SourceId`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
pub struct SourcesView {
    pub airplay: SourceStatus,
    pub bluetooth: SourceStatus,
}

/// Wire projection of [`PlayerState`] returned by `GET /api/player`, `PUT /api/player/source`,
/// and WebSocket `state` frames.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PlayerStateView {
    pub active_source: Option<SourceId>,
    pub playback: PlaybackState,
    pub track: Option<TrackView>,
    pub volume: VolumeState,
    pub sources: SourcesView,
}

impl From<&PlayerState> for PlayerStateView {
    fn from(state: &PlayerState) -> Self {
        let status = |id| state.sources.get(&id).cloned().unwrap_or_default();
        Self {
            active_source: state.active_source,
            playback: state.playback,
            track: state.track.as_ref().map(TrackView::from),
            volume: state.volume,
            sources: SourcesView {
                airplay: status(SourceId::Airplay),
                bluetooth: status(SourceId::Bluetooth),
            },
        }
    }
}

/// Request body for `PUT /api/player/source`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SelectSourceRequest {
    pub source: SourceId,
}

/// Request body for `POST /api/player/transport`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TransportRequest {
    pub action: TransportAction,
}

/// Payload inside `202 Accepted` response for `POST /api/player/transport`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TransportAccepted {
    pub source: SourceId,
    pub action: TransportAction,
}

/// Path parameters for `GET /api/artwork/{source}/{hash}`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
pub struct ArtworkPath {
    pub source: SourceId,
    pub hash: String,
}

/// Path parameter for routes about one Source, such as `PUT /api/settings/sources/{source}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
pub struct SourcePath {
    pub source: SourceId,
}

/// Path parameter for `DELETE /api/settings/wifi/saved/{id}`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
pub struct WifiSavedPath {
    /// The `NetworkManager` connection UUID.
    pub id: String,
}

/// Path parameter for `DELETE /api/settings/sources/bluetooth/devices/{id}`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
pub struct DevicePath {
    /// A paired phone's id from `GET /api/settings/sources/bluetooth/devices`.
    pub id: String,
}

/// Request body for `PUT /api/settings/audio`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
pub struct SelectOutputRequest {
    /// The Output's `id`, as listed by `GET /api/settings/audio`.
    pub output: String,
}

/// Request body for `PUT /api/settings/sources/{source}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SourceEnabledRequest {
    pub enabled: bool,
}

/// Request body for `PUT /api/mock/sources/{source}/availability`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct MockAvailabilityRequest {
    pub available: bool,
}

/// Payload of `GET /api/settings/session`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SettingsSessionView {
    pub pin_set: bool,
    pub logged_in: bool,
    /// Unix seconds when the wrong-PIN lock-out ends; null when settings are not locked.
    pub locked_until: Option<u64>,
}

/// Request body for `POST /api/settings/session`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
pub struct PinRequest {
    /// 4 to 8 digits.
    pub pin: String,
}

/// Request body for `PUT /api/settings/pin`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
pub struct SetPinRequest {
    /// The new PIN, 4 to 8 digits.
    pub pin: String,
    /// The PIN in use. Required once a PIN exists; ignored for the first PIN.
    pub current_pin: Option<String>,
}

/// Request body for `POST /api/settings/wifi/connect`.
#[derive(Clone, PartialEq, Eq, Deserialize, JsonSchema)]
pub struct WifiConnectRequest {
    /// The network name, 1 to 32 bytes.
    pub ssid: String,
    /// 8 to 63 printable ASCII characters, or 64 hex digits. Needed for a secured network that is
    /// not saved; ignored for a saved one.
    pub password: Option<String>,
}

// Not derived: the password must not reach a log.
impl std::fmt::Debug for WifiConnectRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WifiConnectRequest")
            .field("ssid", &self.ssid)
            .finish_non_exhaustive()
    }
}

/// Versioned WebSocket event frame pushed from server to clients on `/api/ws`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum WsEvent {
    /// Sent once immediately upon WebSocket connection with static [`ServerInfo`].
    Hello { version: String, data: ServerInfo },
    /// Sent immediately after `hello` and on every canonical [`PlayerState`] change.
    State {
        version: String,
        data: PlayerStateView,
    },
}

impl WsEvent {
    /// Constructs a versioned `hello` frame.
    #[must_use]
    pub fn hello(info: ServerInfo) -> Self {
        Self::Hello {
            version: API_VERSION.to_owned(),
            data: info,
        }
    }

    /// Constructs a versioned `state` frame from canonical [`PlayerState`].
    #[must_use]
    pub fn state(state: &PlayerState) -> Self {
        Self::State {
            version: API_VERSION.to_owned(),
            data: PlayerStateView::from(state),
        }
    }
}

/// Helper registering a Problem Details response status on an `aide` operation builder.
pub fn document_problem_status<'a, const STATUS: u16>(
    op: aide::transform::TransformOperation<'a>,
    description: &str,
) -> aide::transform::TransformOperation<'a> {
    op.response_with::<STATUS, Problem, _>(|res| res.description(description))
}
