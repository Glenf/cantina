pub mod contract;
mod handlers;
pub mod origin;
mod spa;
#[cfg(test)]
mod tests;

use aide::axum::ApiRouter;
use std::sync::Arc;

use aide::axum::routing::{delete_with, get_with, patch_with, post_with, put_with};
use aide::openapi::{Components, Info, OpenApi, SchemaObject, Tag};
use aide::transform::TransformOpenApi;
use axum::routing::{any, get};
use axum::{Router, middleware};
use bytes::Bytes;
use schemars::JsonSchema;
use tokio::sync::watch;
use tower_http::trace::TraceLayer;

use crate::coordinator::AppHandle;
use crate::device;
use crate::http::contract::{API_VERSION, Problem, ServerInfo, WsEvent};
use crate::http::origin::{OriginPolicy, enforce_origin};
use crate::mock::MockController;
use crate::output;
use crate::settings::Settings;
use crate::wifi::{self, Wifi};

/// Shared state wired into the Cantina HTTP/WebSocket router.
#[derive(Debug, Clone)]
pub struct ServerState {
    pub app: AppHandle,
    /// The same instance the coordinator holds; listing Outputs runs here, not in its loop.
    pub output: Arc<dyn output::AudioOutput>,
    pub mock: Option<MockController>,
    pub shutdown: watch::Receiver<bool>,
    pub allowed_hosts: Vec<String>,
    pub settings: Arc<Settings>,
    pub wifi: Wifi,
}

impl ServerState {
    /// Static runtime metadata served by `GET /api/info` and WebSocket `hello` frames.
    #[must_use]
    pub fn info(&self) -> ServerInfo {
        ServerInfo {
            mock_mode: self.mock.is_some(),
            server_version: env!("CARGO_PKG_VERSION").to_owned(),
        }
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "the route table, one entry per route"
)]
fn build_api_routes(include_mock_routes: bool) -> ApiRouter<ServerState> {
    let mut router = ApiRouter::new()
        .api_route(
            "/api/info",
            get_with(handlers::get_info, handlers::get_info_docs),
        )
        .api_route(
            "/api/player",
            get_with(handlers::get_player, handlers::get_player_docs),
        )
        .api_route(
            "/api/player/volume",
            patch_with(handlers::patch_volume, handlers::patch_volume_docs),
        )
        .api_route(
            "/api/player/source",
            put_with(handlers::put_source, handlers::put_source_docs),
        )
        .api_route(
            "/api/player/transport",
            post_with(handlers::post_transport, handlers::post_transport_docs),
        )
        .api_route(
            "/api/artwork/{source}/{hash}",
            get_with(handlers::get_artwork, handlers::get_artwork_docs),
        )
        .api_route(
            "/api/settings/session",
            get_with(
                handlers::get_settings_session,
                handlers::get_settings_session_docs,
            )
            .post_with(
                handlers::post_settings_session,
                handlers::post_settings_session_docs,
            )
            .delete_with(
                handlers::delete_settings_session,
                handlers::delete_settings_session_docs,
            ),
        )
        .api_route(
            "/api/settings/pin",
            put_with(handlers::put_settings_pin, handlers::put_settings_pin_docs),
        )
        .api_route(
            "/api/settings",
            get_with(handlers::get_settings, handlers::get_settings_docs)
                .patch_with(handlers::patch_settings, handlers::patch_settings_docs),
        )
        .api_route(
            "/api/settings/device",
            get_with(handlers::get_device, handlers::get_device_docs),
        )
        .api_route(
            "/api/settings/audio",
            get_with(handlers::get_audio, handlers::get_audio_docs)
                .put_with(handlers::put_audio, handlers::put_audio_docs),
        )
        .api_route(
            "/api/settings/sources/{source}",
            put_with(
                handlers::put_source_enabled,
                handlers::put_source_enabled_docs,
            ),
        )
        .api_route(
            "/api/settings/sources/bluetooth/pairing",
            post_with(handlers::post_pairing, handlers::post_pairing_docs),
        )
        .api_route(
            "/api/settings/sources/bluetooth/devices",
            get_with(
                handlers::get_paired_devices,
                handlers::get_paired_devices_docs,
            ),
        )
        .api_route(
            "/api/settings/sources/bluetooth/devices/{id}",
            delete_with(
                handlers::delete_paired_device,
                handlers::delete_paired_device_docs,
            ),
        )
        .api_route(
            "/api/settings/wifi",
            get_with(handlers::get_wifi, handlers::get_wifi_docs),
        )
        .api_route(
            "/api/settings/wifi/connect",
            post_with(
                handlers::post_wifi_connect,
                handlers::post_wifi_connect_docs,
            ),
        )
        .api_route(
            "/api/settings/wifi/saved/{id}",
            delete_with(
                handlers::delete_wifi_saved,
                handlers::delete_wifi_saved_docs,
            ),
        )
        .route("/api/ws", any(handlers::ws_upgrade));

    if include_mock_routes {
        router = router
            .api_route(
                "/api/mock/cast/{source}",
                post_with(handlers::mock_cast, handlers::mock_cast_docs),
            )
            .api_route(
                "/api/mock/sources/{source}/availability",
                put_with(
                    handlers::mock_availability,
                    handlers::mock_availability_docs,
                ),
            );
    }

    router
}

fn configure_openapi(api: TransformOpenApi<'_>, include_mock_routes: bool) -> TransformOpenApi<'_> {
    let mut api = api
        .title("Cantina Audio Appliance")
        .summary("Unversioned HTTP & WebSocket interface for the Cantina receiver appliance")
        .version(API_VERSION)
        .tag(Tag {
            name: "system".to_owned(),
            description: Some("Static server runtime metadata and schema discovery".to_owned()),
            ..Default::default()
        })
        .tag(Tag {
            name: "player".to_owned(),
            description: Some(
                "Canonical player state, master volume, source selection, and transport".to_owned(),
            ),
            ..Default::default()
        })
        .tag(Tag {
            name: "artwork".to_owned(),
            description: Some("Proxied track cover art bytes".to_owned()),
            ..Default::default()
        })
        .tag(Tag {
            name: "settings".to_owned(),
            description: Some("PIN-protected appliance settings and sessions".to_owned()),
            ..Default::default()
        });

    if include_mock_routes {
        api = api.tag(Tag {
            name: "mock".to_owned(),
            description: Some("Development-only mock source triggers".to_owned()),
            ..Default::default()
        });
    }

    api
}

fn register_component_schema<T: JsonSchema>(api: &mut OpenApi, name: &str) {
    let mut generator = schemars::generate::SchemaSettings::openapi3().into_generator();
    let root = generator.root_schema_for::<T>();

    let components = api.components.get_or_insert_with(Components::default);

    if let Some(defs) = root
        .as_object()
        .and_then(|obj| obj.get("components"))
        .and_then(|c| c.get("schemas"))
        .and_then(serde_json::Value::as_object)
    {
        for (def_name, def_schema) in defs {
            if !components.schemas.contains_key(def_name)
                && let Ok(parsed) = serde_json::from_value::<schemars::Schema>(def_schema.clone())
            {
                components.schemas.insert(
                    def_name.clone(),
                    SchemaObject {
                        json_schema: parsed,
                        external_docs: None,
                        example: None,
                    },
                );
            }
        }
    }

    let mut root_val = root.to_value();
    if let Some(obj) = root_val.as_object_mut() {
        obj.remove("$schema");
        obj.remove("components");
    }
    if let Ok(parsed) = serde_json::from_value::<schemars::Schema>(root_val) {
        components.schemas.insert(
            name.to_owned(),
            SchemaObject {
                json_schema: parsed,
                external_docs: None,
                example: None,
            },
        );
    }
}

fn mark_nullable_properties_required(api: &mut OpenApi, schema_names: &[&str]) {
    let Some(components) = api.components.as_mut() else {
        return;
    };
    for &name in schema_names {
        let Some(schema_obj) = components.schemas.get_mut(name) else {
            continue;
        };
        if let Some(obj) = schema_obj.json_schema.as_object_mut() {
            let keys: Vec<serde_json::Value> = obj
                .get("properties")
                .and_then(serde_json::Value::as_object)
                .map(|props| {
                    props
                        .keys()
                        .map(|k| serde_json::Value::String(k.clone()))
                        .collect()
                })
                .unwrap_or_default();
            if !keys.is_empty() {
                obj.insert("required".to_owned(), serde_json::Value::Array(keys));
            }
        }
    }
}

fn finalize_openapi(
    router: ApiRouter<ServerState>,
    include_mock_routes: bool,
) -> (Router<ServerState>, OpenApi) {
    let mut api = OpenApi {
        info: Info {
            title: "Cantina Audio Appliance".to_owned(),
            version: API_VERSION.to_owned(),
            ..Default::default()
        },
        ..Default::default()
    };

    let axum_router =
        router.finish_api_with(&mut api, |t| configure_openapi(t, include_mock_routes));
    // Register WebSocket event frames & Problem Details into components.schemas so
    // openapi-typescript generates both HTTP and WebSocket types from one OpenAPI 3.1 file.
    register_component_schema::<WsEvent>(&mut api, "WsEvent");
    register_component_schema::<Problem>(&mut api, "Problem");
    // Rust always serializes every field on these response views (as null when None).
    mark_nullable_properties_required(
        &mut api,
        &[
            "PlayerStateView",
            "TrackView",
            "SettingsView",
            "SourceStatus",
        ],
    );
    mark_nullable_properties_required(&mut api, &device::VIEW_SCHEMAS);
    mark_nullable_properties_required(&mut api, &wifi::VIEW_SCHEMAS);
    mark_nullable_properties_required(&mut api, &output::VIEW_SCHEMAS);

    (axum_router, api)
}

/// Builds the deterministic `OpenAPI` 3.1 document without starting any server or background tasks.
#[must_use]
pub fn build_openapi(include_mock_routes: bool) -> OpenApi {
    let router = build_api_routes(include_mock_routes);
    let (_, api) = finalize_openapi(router, include_mock_routes);
    api
}

/// Serializes the `OpenAPI` 3.1 document as pretty-printed JSON with a trailing newline.
pub fn render_openapi_json(include_mock_routes: bool) -> Result<String, serde_json::Error> {
    let mut json = serde_json::to_string_pretty(&build_openapi(include_mock_routes))?;
    json.push('\n');
    Ok(json)
}

/// Builds the complete Cantina Axum router (unversioned `/api/*` + WebSocket + `OpenAPI` + SPA fallback).
pub fn build_router(state: ServerState) -> Result<Router, serde_json::Error> {
    let include_mock_routes = state.mock.is_some();
    let origin_policy = OriginPolicy::new(include_mock_routes, state.allowed_hosts.clone());

    let (api_router, openapi) =
        finalize_openapi(build_api_routes(include_mock_routes), include_mock_routes);

    // Pre-serialize OpenAPI once at startup so GET /api/openapi.json serves static Bytes with
    // zero per-request allocation on 1 GB RPi 2B/3B hardware.
    let openapi_bytes = Bytes::from(serde_json::to_vec(&openapi)?);

    let router = api_router.with_state(state).route(
        "/api/openapi.json",
        get(handlers::get_openapi).with_state(openapi_bytes),
    );

    #[cfg(feature = "docs-ui")]
    let router = router.route(
        "/api/docs",
        get(aide::scalar::Scalar::new("/api/openapi.json").axum_handler()),
    );

    Ok(router
        .fallback(spa::spa_fallback)
        .layer(middleware::from_fn_with_state(
            origin_policy,
            enforce_origin,
        ))
        .layer(TraceLayer::new_for_http()))
}
