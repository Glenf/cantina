#!/usr/bin/env bash
set -euo pipefail

# Cross-compile Cantina (SvelteKit 3 SPA embedded in cantina-server) for Raspberry Pi 2B/3B.

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"

TARGET_CHOICE="all"
SKIP_FRONTEND=false
PRINT_BIN_PATH=false
GLIBC_VERSION="2.36"

usage() {
  cat <<EOF
Usage: $(basename "$0") [OPTIONS]

Verify the OpenAPI/TypeScript contract, typecheck and build the SvelteKit 3 static SPA,
and cross-compile cantina-server for Raspberry Pi 2B (armv7) and/or Raspberry Pi 3B (arm64)
using cargo-zigbuild pinned to glibc ${GLIBC_VERSION}.

Options:
  --target armv7|arm64|all  Target architecture(s) to build (default: all)
  --skip-frontend           Skip TS contract check, typecheck, and SPA build (reuse existing frontend/build)
  --glibc <version>         Override glibc floor version (default: ${GLIBC_VERSION})
  --print-bin-path          Print the release binary path for --target armv7|arm64 and exit
  -h, --help                Show this help
EOF
}

require_option_value() {
  local flag="$1"
  if [[ $# -lt 2 || -z "$2" || "$2" == -* ]]; then
    echo "ERROR: Option '${flag}' requires a value." >&2
    usage >&2
    exit 1
  fi
}

resolve_target_dir() {
  if [[ -z "${CARGO_TARGET_DIR:-}" ]]; then
    printf '%s\n' "${REPO_ROOT}/target"
  elif [[ "${CARGO_TARGET_DIR}" == /* ]]; then
    printf '%s\n' "${CARGO_TARGET_DIR}"
  else
    printf '%s\n' "${REPO_ROOT}/${CARGO_TARGET_DIR}"
  fi
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --target)
      require_option_value "$@"
      TARGET_CHOICE="$2"
      shift 2
      ;;
    --skip-frontend)
      SKIP_FRONTEND=true
      shift
      ;;
    --glibc)
      require_option_value "$@"
      GLIBC_VERSION="$2"
      shift 2
      ;;
    --print-bin-path)
      PRINT_BIN_PATH=true
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "ERROR: Unknown option: $1" >&2
      usage >&2
      exit 1
      ;;
  esac
done

declare -a RUST_TARGETS=()
case "${TARGET_CHOICE}" in
  armv7) RUST_TARGETS=("armv7-unknown-linux-gnueabihf") ;;
  arm64) RUST_TARGETS=("aarch64-unknown-linux-gnu") ;;
  all)   RUST_TARGETS=("armv7-unknown-linux-gnueabihf" "aarch64-unknown-linux-gnu") ;;
  *)
    echo "ERROR: Invalid --target '${TARGET_CHOICE}' (expected armv7, arm64, or all)" >&2
    exit 1
    ;;
esac

if [[ ! "${GLIBC_VERSION}" =~ ^[0-9]+\.[0-9]+$ ]]; then
  echo "ERROR: Invalid --glibc '${GLIBC_VERSION}' (expected MAJOR.MINOR, e.g. 2.36)" >&2
  exit 1
fi

TARGET_DIR="$(resolve_target_dir)"

if [[ "${PRINT_BIN_PATH}" == "true" ]]; then
  if [[ ${#RUST_TARGETS[@]} -ne 1 ]]; then
    echo "ERROR: --print-bin-path requires --target armv7 or --target arm64" >&2
    exit 1
  fi
  printf '%s\n' "${TARGET_DIR}/${RUST_TARGETS[0]}/release/cantina-server"
  exit 0
fi

missing_tools=()
missing_brew=()
missing_rust=()
missing_pnpm=false

if [[ "${SKIP_FRONTEND}" != "true" ]] && ! command -v pnpm >/dev/null 2>&1; then
  missing_tools+=("pnpm")
  missing_pnpm=true
fi
for tool in rustup cargo; do
  if ! command -v "${tool}" >/dev/null 2>&1; then
    missing_tools+=("${tool}")
    missing_rust+=("${tool}")
  fi
done
for tool in zig cargo-zigbuild cmake; do
  if ! command -v "${tool}" >/dev/null 2>&1; then
    missing_tools+=("${tool}")
    missing_brew+=("${tool}")
  fi
done

if [[ ${#missing_tools[@]} -gt 0 ]]; then
  echo "ERROR: Missing host tools: ${missing_tools[*]}" >&2
  if [[ ${#missing_brew[@]} -gt 0 ]]; then
    echo "Install via Homebrew: brew install ${missing_brew[*]}" >&2
  fi
  if [[ "${missing_pnpm}" == "true" ]]; then
    echo "Install pnpm:         brew install pnpm  (or corepack enable)" >&2
  fi
  if [[ ${#missing_rust[@]} -gt 0 ]]; then
    echo "Install Rust:         https://rustup.rs" >&2
  fi
  exit 1
fi

installed_targets="$(rustup target list --installed)"
missing_targets=()
for target in "${RUST_TARGETS[@]}"; do
  if ! grep -qx "${target}" <<< "${installed_targets}"; then
    missing_targets+=("${target}")
  fi
done

if [[ ${#missing_targets[@]} -gt 0 ]]; then
  echo "ERROR: Missing Rust target(s): ${missing_targets[*]}" >&2
  echo "Install with:" >&2
  echo "  rustup target add ${missing_targets[*]}" >&2
  exit 1
fi

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "${TMP_DIR}"' EXIT

echo "==> Checking OpenAPI contract (openapi.json)"
mkdir -p "${REPO_ROOT}/frontend/build"
(
  cd "${REPO_ROOT}"
  cargo run --quiet --package cantina-server --bin export_openapi -- "${TMP_DIR}/openapi.json"
)
if [[ ! -f "${REPO_ROOT}/openapi.json" ]] || ! cmp -s "${REPO_ROOT}/openapi.json" "${TMP_DIR}/openapi.json"; then
  echo "ERROR: openapi.json is out of date with the Rust API." >&2
  echo "Run:" >&2
  echo "  cargo run -p cantina-server --bin export_openapi" >&2
  echo "  pnpm --dir frontend generate:api" >&2
  exit 1
fi

if [[ "${SKIP_FRONTEND}" != "true" ]]; then
  echo "==> Checking generated TypeScript contract (api.generated.ts)"
  pnpm --dir "${REPO_ROOT}/frontend" exec openapi-typescript ../openapi.json \
    -o "${TMP_DIR}/api.generated.ts" --immutable --alphabetize >/dev/null
  if [[ ! -f "${REPO_ROOT}/frontend/src/lib/types/api.generated.ts" ]] || \
    ! cmp -s "${REPO_ROOT}/frontend/src/lib/types/api.generated.ts" "${TMP_DIR}/api.generated.ts"; then
    echo "ERROR: frontend/src/lib/types/api.generated.ts is out of date with openapi.json." >&2
    echo "Run:" >&2
    echo "  pnpm --dir frontend generate:api" >&2
    exit 1
  fi

  echo "==> Typechecking SvelteKit 3 frontend"
  pnpm --dir "${REPO_ROOT}/frontend" typecheck

  echo "==> Building SvelteKit 3 static SPA"
  pnpm --dir "${REPO_ROOT}/frontend" build
fi

if [[ ! -f "${REPO_ROOT}/frontend/build/index.html" ]]; then
  echo "ERROR: ${REPO_ROOT}/frontend/build/index.html not found; build frontend first." >&2
  exit 1
fi

verify_elf() {
  local bin_path="$1"
  local rust_target="$2"
  local file_info
  file_info="$(file -b "${bin_path}")"

  case "${rust_target}" in
    armv7-unknown-linux-gnueabihf)
      if [[ "${file_info}" != *"ELF 32-bit LSB"* || "${file_info}" != *"ARM"* ]]; then
        echo "ERROR: Unexpected ELF format for ${rust_target}: ${file_info}" >&2
        exit 1
      fi
      ;;
    aarch64-unknown-linux-gnu)
      if [[ "${file_info}" != *"ELF 64-bit LSB"* || "${file_info}" != *"ARM aarch64"* ]]; then
        echo "ERROR: Unexpected ELF format for ${rust_target}: ${file_info}" >&2
        exit 1
      fi
      ;;
  esac

  local size_h
  size_h="$(du -h "${bin_path}" | cut -f1)"
  echo "    OK (${size_h}): ${bin_path}"
  echo "    ELF: ${file_info}"
}

for target in "${RUST_TARGETS[@]}"; do
  echo "==> Cross-compiling cantina-server for ${target}.${GLIBC_VERSION}"
  (
    cd "${REPO_ROOT}"
    cargo zigbuild --release --package cantina-server --bin cantina-server --target "${target}.${GLIBC_VERSION}"
  )
  verify_elf "${TARGET_DIR}/${target}/release/cantina-server" "${target}"
done
