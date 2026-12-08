use axum::extract::OriginalUri;
use axum::http::{StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use rust_embed::Embed;

use crate::http::contract::Problem;

#[derive(Embed)]
#[folder = "../frontend/build"]
struct FrontendAssets;

/// Serves embedded `SvelteKit` 3 static assets or `index.html`, rejecting unknown `/api/*` paths
/// with RFC 9457 `404` Problem Details and traversal attempts with `400`.
pub(super) async fn spa_fallback(OriginalUri(uri): OriginalUri) -> Response {
    let path = uri.path().trim_start_matches('/');
    if path == "api" || path.starts_with("api/") {
        return Problem::not_found(format!("unknown API route '/{path}'")).into_response();
    }
    if path.contains('\\') || path.contains('\0') || path.split('/').any(|segment| segment == "..")
    {
        return StatusCode::BAD_REQUEST.into_response();
    }

    if !path.is_empty() {
        if let Some(file) = FrontendAssets::get(path) {
            return (
                [(header::CONTENT_TYPE, file.metadata.mimetype().to_string())],
                file.data,
            )
                .into_response();
        }
        // Missing hashed assets (.js, .css, .svg, etc.) must return 404 rather than index.html.
        if path.contains('.') {
            return StatusCode::NOT_FOUND.into_response();
        }
    }

    FrontendAssets::get("index.html").map_or_else(
        || {
            (
                StatusCode::NOT_FOUND,
                "Cantina frontend has not been built yet (run `vp build` inside frontend/)",
            )
                .into_response()
        },
        |index| Html(index.data).into_response(),
    )
}
