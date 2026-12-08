---
status: accepted
---

# Unversioned `/api/*` paths with response-body versioning and RFC 9457 Problem Details

Cantina v1 initially placed `/v1` in every route path (`/api/v1/*`), returned bare domain structs on HTTP and WebSocket, mixed three incompatible error formats, and multiplexed transport, volume, and source selection behind one `POST /api/v1/command` endpoint (which also returned stale pre-command state for async receiver transport commands). We remove version segments from all URL paths (`/api/*`), split mutations into resource-oriented routes (`GET /api/player`, `PATCH /api/player/volume`, `PUT /api/player/source`, `POST /api/player/transport`, `GET /api/info`, `ANY /api/ws`, `GET /api/artwork/{source}/{hash}`, `GET /api/openapi.json`), carry `"version": "1.0"` inside a uniform outer envelope on HTTP JSON and WebSocket frames (plus a `Cantina-Api-Version` header for binary and `204` responses), and route every non-2xx failure — including Axum extractor rejections — through RFC 9457 `application/problem+json` with a typed error `code` enum.

## Considered Options

- **Path versioning (`/api/v1/*`)**: Hardcodes version prefixes across routes, artwork URLs, Vite proxy config, and clients while still leaving WebSocket frames unversioned.
- **Inline version field on domain structs**: Pollutes internal domain models with wire-protocol metadata and keeps WebSocket frames flat and hard to extend with new event types.
- **Single `POST /api/command` RPC**: Blurs synchronous mutations (`200 OK`) with asynchronous receiver transport calls (`202 Accepted`) and weakens OpenAPI operation clarity.

## Consequences

- Supersedes the `/api/v1/*` path and `POST /api/v1/command` wire sections of the original v1 design.
- Static `mock_mode` leaves `Player State` and moves to `Server Info` (`GET /api/info` and the initial WebSocket `hello` frame); `/api/mock/*` routes are conditionally merged only when mock mode is enabled.
- `ArtworkStore` returns an opaque `Artwork Key` instead of a formatted URL string; only the HTTP projection module constructs `/api/artwork/{source}/{hash}`.
