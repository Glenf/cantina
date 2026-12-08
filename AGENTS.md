# AGENTS.md

## Frontend toolchain (`vp` vs `pnpm`)

- Run frontend commands from `frontend/` using Vite+ (`vp`): `vp install`, `vp dev`, `vp build`, `vp test --run`, `vp fmt`, `vp run generate:api`, `vp run check`.
- Use `vp run check` (the `package.json` script) for the full frontend gate; bare `vp check` runs Oxfmt/Oxlint only and omits `svelte-check` and template-only ESLint.
- Keep shell scripts under `deploy/rpi/` on `pnpm` so cross-builds work without a global `vp` install.

## OpenAPI contract & build order

- Rust HTTP types under `backend/src/http/` are the single source of truth for the wire contract. After changing HTTP or WebSocket types, regenerate both checked-in artifacts:
  ```bash
  cargo run -p cantina-server --bin export_openapi
  (cd frontend && vp run generate:api)
  ```
- `cantina-server` embeds `../frontend/build` via `rust-embed`, so the frontend SPA builds before cross-compiling Rust. `deploy/rpi/build.sh` verifies `openapi.json` and `api.generated.ts` drift without editing tracked files.

## CI & git hooks

- `.github/workflows/ci.yml` is the gate: Rust fmt/clippy/test, frontend `vp run check` and tests, both OpenAPI drift checks, ShellCheck and `deploy/rpi/tests`. Keep it green.
- `.githooks/` (enable with `git config core.hooksPath .githooks`) runs the fast subset: pre-commit fmt/lint, pre-push clippy and drift checks.

## Reference pointers

- Domain terminology and preferred names: [GLOSSARY.md](GLOSSARY.md)
- HTTP/WS contract, Problem errors, and OpenAPI codegen decisions: [docs/adr/0001-response-versioned-unversioned-paths.md](docs/adr/0001-response-versioned-unversioned-paths.md), [docs/adr/0002-code-first-openapi-schema-pipeline.md](docs/adr/0002-code-first-openapi-schema-pipeline.md)
- Raspberry Pi install, process topology, `settings.env` ownership, and `deploy.sh --setup`: [docs/raspberry-pi.md](docs/raspberry-pi.md)
- Themes, Modes, design tokens and cascade layers; how to add a Theme: [docs/theming.md](docs/theming.md)

## Svelte MCP

You are able to use the Svelte MCP server, where you have access to comprehensive Svelte 5 and SvelteKit documentation. Here's how to use the available tools effectively:

### Available Svelte MCP Tools

#### 1. list-sections

Use this FIRST to discover all available documentation sections. Returns a structured list with titles, use_cases, and paths.
When asked about Svelte or SvelteKit topics, ALWAYS use this tool at the start of the chat to find relevant sections.

#### 2. get-documentation

Retrieves full documentation content for specific sections. Accepts single or multiple sections.
After calling the list-sections tool, you MUST analyze the returned documentation sections (especially the use_cases field) and then use the get-documentation tool to fetch ALL documentation sections that are relevant for the user's task.

#### 3. svelte-autofixer

Analyzes Svelte code and returns issues and suggestions.
You MUST use this tool whenever writing Svelte code before sending it to the user. Keep calling it until no issues or suggestions are returned.

#### 4. playground-link

Generates a Svelte Playground link with the provided code.
After completing the code, ask the user if they want a playground link. Only call this tool after user confirmation and NEVER if code was written to files in their project.
