---
status: accepted
---

# Code-first OpenAPI 3.1 via `aide` + `schemars` with host-exported TypeScript codegen

Cantina's wire contract previously lived in four manually synced places (Rust structs, hand-written TypeScript types, a 162-line hand-written runtime parser with drift bugs, and test fixtures) while targeting 1 GB Raspberry Pi 2B (`armv7`) and 3B (`aarch64`) single-binary builds where the SvelteKit 3 frontend is built *before* cross-compiling Rust. We make the Rust contract module the single source of truth using `aide` + `schemars` (pure Rust, code-first OpenAPI 3.1 + JSON Schema 2020-12), explicitly register `WsEvent` in `components.schemas`, export a checked-in `openapi.json` on the host (verified against drift by `cargo test`), and generate erasable TypeScript types via `openapi-typescript` to replace the manual parser.

## Considered Options

- **`utoipa` + `utoipa-axum`**: Annotation-heavy proc-macros (`#[utoipa::path]`, custom `ToSchema`) that duplicate handler signatures and add more friction under Edition 2024 strict Clippy and `unsafe_code = "forbid"`.
- **`schemars`-only JSON Schema**: Smaller dependency tree, but omits HTTP paths, verbs, status codes, and Problem response contracts.
- **Runtime browser JSON Schema validator (`ajv`/`valibot`)**: Duplicates compile-time checking in the SPA bundle for a single-appliance frontend already built from the same commit as the server.

## Consequences

- `/api/openapi.json` is pre-serialized once at startup into static `Bytes` so production Pi steady-state memory stays within its 15–25 MB budget; any interactive docs UI (Scalar) is gated behind an opt-in Cargo feature (`docs-ui`) and omitted from Pi release builds.
- Generated TypeScript output must satisfy TypeScript 6 `erasableSyntaxOnly`, `verbatimModuleSyntax`, and `@cloudflare/oxlint-config` checks (with a single per-file override for `quality/no-unsafe-dictionary-type` on `openapi-typescript`'s generated `headers: { readonly [name: string]: unknown }` index signatures).
- Build order in `deploy/rpi/build.sh` stays intact because `openapi.json` and generated TS types are produced on the host during development and drift-checked in CI before ARM cross-compilation.
