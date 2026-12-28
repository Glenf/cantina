# Cantina

Cantina turns a Raspberry Pi 2B or 3B into an AirPlay 2 speaker with a web interface.

Any browser on your network can see what is playing, with cover art and track progress. It can also pause, skip and change the volume. Cantina runs as one Rust binary that serves the web UI from inside the binary, and it is light enough for a Pi with 1 GB of RAM.

## Features

- **AirPlay 2 receiver** through [shairport-sync](https://github.com/mikebrady/shairport-sync) and PipeWire.
- **Now playing:** track, artist, album, cover art and progress, sent live over a WebSocket.
- **Control:** play, pause, next and previous, and a master volume that stays in sync with the sender's volume.
- **Settings behind a PIN:** speaker name, audio output (3.5 mm jack, HDMI or a USB or I2S DAC), Wi-Fi networks and device details (CPU, memory, network).
- **Themes:** Lounge, Imperial and Hi-Fi, each in light and dark mode.
- **Mock mode:** develop on macOS without a Pi or audio hardware.

## Screenshots

Now playing in each Theme, dark and light:

| Theme    | Dark                                                         | Light                                                          |
| -------- | ------------------------------------------------------------ | -------------------------------------------------------------- |
| Lounge   | ![Lounge, dark](docs/screenshots/now-playing-lounge-dark.png)     | ![Lounge, light](docs/screenshots/now-playing-lounge-light.png)     |
| Imperial | ![Imperial, dark](docs/screenshots/now-playing-imperial-dark.png) | ![Imperial, light](docs/screenshots/now-playing-imperial-light.png) |
| Hi-Fi    | ![Hi-Fi, dark](docs/screenshots/now-playing-hifi-dark.png)        | ![Hi-Fi, light](docs/screenshots/now-playing-hifi-light.png)        |

On a phone:

<p>
  <img src="docs/screenshots/mobile-lounge-dark.png" alt="Lounge, dark, on a phone" width="260">
  <img src="docs/screenshots/mobile-imperial-light.png" alt="Imperial, light, on a phone" width="260">
</p>

Settings: the PIN screen, the overview and the Cantina page:

| PIN                                                  | Overview                                                       | Cantina                                                      |
| ---------------------------------------------------- | -------------------------------------------------------------- | ------------------------------------------------------------ |
| ![Settings PIN](docs/screenshots/settings-pin.png) | ![Settings overview](docs/screenshots/settings-overview.png) | ![Settings, Cantina](docs/screenshots/settings-cantina.png) |

## Install on a Raspberry Pi

You need:

- A Raspberry Pi 2B or 3B, flashed with **Raspberry Pi OS Lite (Trixie)**. Use the 32-bit image on a Pi 2B and the 64-bit image on a Pi 3B.
- In Raspberry Pi Imager, set the hostname to `cantina` and the user to `cantina`, and turn on SSH with key authentication.
- A Mac or Linux machine with `ssh`, `rsync` and `curl`, and a checkout of this repository.

Then run one command from the repository root:

```bash
./deploy/rpi/deploy.sh --setup --release
```

The command asks for the Pi's SSH address and a speaker name, and saves them in `deploy/rpi/site.env`, which git ignores. It then does these steps:

1. Downloads the latest release for the Pi's architecture and checks its checksum.
2. Sets up the base OS and PipeWire, and reboots the Pi if it needs to.
3. Installs shairport-sync and the Cantina service.
4. Checks that everything runs.

When it finishes, open `http://cantina.local`. The first time you open Settings, you choose a PIN. If you forget the PIN, reset it on the Pi with `cantina-server set-pin`.

To update later, run `./deploy/rpi/deploy.sh --release`. To install a specific version, add it: `--release v1.2.3`.

For a manual install and a description of what the setup installs, read [docs/raspberry-pi.md](docs/raspberry-pi.md).

### Build it yourself

To install your own build instead of a release, you need a Mac with Rust, [Vite+](https://viteplus.dev), `pnpm`, and the cross-compile tools:

```bash
brew install zig cargo-zigbuild cmake
rustup target add armv7-unknown-linux-gnueabihf aarch64-unknown-linux-gnu
```

Then leave out `--release`: `./deploy/rpi/deploy.sh --setup` for the first install, and `./deploy/rpi/deploy.sh` to deploy a new build.

## Development

Requirements: Rust (stable, edition 2024) and [Vite+](https://viteplus.dev) (`curl -fsSL https://vite.plus | bash`).

On macOS the backend starts in mock mode by default (`CANTINA_MOCK=false` turns it off). Mock mode simulates AirPlay playback and cover art.

```bash
# Terminal 1: backend on 127.0.0.1:3000
cargo run -p cantina-server

# Terminal 2: frontend dev server, which proxies /api to the backend
cd frontend && vp install && vp dev
```

### API contract

The Rust types in `backend/src/http/` define the HTTP and WebSocket API. Both [`openapi.json`](openapi.json) and the frontend's TypeScript types are generated from these types. After you change the API, regenerate both files:

```bash
cargo run -p cantina-server --bin export_openapi
(cd frontend && vp run generate:api)
```

The running server serves the OpenAPI document at `/api/openapi.json`. To get an interactive API reference at `/api/docs`, build with `--features docs-ui`.

### Checks

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace

cd frontend
vp run check     # format, lint, svelte-check
vp test --run
```

CI (`.github/workflows/ci.yml`) runs these checks on every pull request. It also checks that `openapi.json` and `api.generated.ts` are up to date, and it runs ShellCheck and the deploy script tests.

For faster feedback, turn on the git hooks once per clone:

```bash
git config core.hooksPath .githooks
```

The pre-commit hook checks formatting and lint for the parts you staged. The pre-push hook runs Clippy and, if the API types changed, the OpenAPI checks.

### Project layout

| Path | Contents |
| --- | --- |
| `backend/` | The Rust server (`cantina-server`): sources, coordinator, HTTP and WebSocket API, settings. |
| `frontend/` | The SvelteKit static web app. It is built into `frontend/build` and embedded in the server binary. |
| `deploy/rpi/` | Cross-build, deploy and Pi setup scripts, and systemd and config templates. |
| `docs/` | The [Raspberry Pi guide](docs/raspberry-pi.md), the [theming guide](docs/theming.md), and [architecture decisions](docs/adr/). |
| `GLOSSARY.md` | Domain terms used in the code. |

## License

[MIT](LICENSE)
