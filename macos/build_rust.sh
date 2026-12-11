#!/usr/bin/env bash
# Builds the Rust core as a static library for macOS and generates the Swift
# UniFFI bindings into macos/TerraLink/Generated. Invoked by the Xcode pre-build
# phase; can also be run by hand. Release (or ARCHS=universal) builds a universal
# arm64+x86_64 library, Debug builds only the host architecture.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
RUST_DIR="$ROOT_DIR/core-rust"
OUT_DIR="$ROOT_DIR/macos/TerraLink/Generated"
CONFIGURATION="${CONFIGURATION:-Release}"

# Toolchain discovery (Xcode runs scripts with a minimal PATH).
TOOL_PATH="$HOME/.cargo/bin:/opt/homebrew/opt/rustup/bin:/opt/homebrew/bin:/usr/local/bin"
for d in "$HOME"/Library/Android/sdk/cmake/*/bin; do [ -d "$d" ] && TOOL_PATH="$TOOL_PATH:$d"; done
TOOL_PATH="$TOOL_PATH:/usr/bin:/bin:/usr/sbin:/sbin"

# Run cargo in a clean environment: Xcode exports SDK/arch variables that confuse
# C build scripts (libopus, SQLite) when cross-compiling.
run_cargo() {
    env -i HOME="$HOME" USER="${USER:-}" PATH="$TOOL_PATH" \
        MACOSX_DEPLOYMENT_TARGET=12.0 \
        cargo "$@"
}

if [ "$CONFIGURATION" = "Release" ] || [ "${TERRALINK_UNIVERSAL:-0}" = "1" ]; then
    TARGETS=(aarch64-apple-darwin x86_64-apple-darwin)
else
    case "$(uname -m)" in
        arm64) TARGETS=(aarch64-apple-darwin) ;;
        *) TARGETS=(x86_64-apple-darwin) ;;
    esac
fi

cd "$RUST_DIR"
LIBS=()
for t in "${TARGETS[@]}"; do
    run_cargo rustc --release --lib --target "$t" --crate-type staticlib
    LIBS+=("$RUST_DIR/target/$t/release/libterralink_core.a")
done

mkdir -p "$OUT_DIR"
lipo -create "${LIBS[@]}" -output "$OUT_DIR/libterralink_core.a.tmp"
if ! cmp -s "$OUT_DIR/libterralink_core.a.tmp" "$OUT_DIR/libterralink_core.a" 2>/dev/null; then
    mv "$OUT_DIR/libterralink_core.a.tmp" "$OUT_DIR/libterralink_core.a"
else
    rm "$OUT_DIR/libterralink_core.a.tmp"
fi

GEN_TMP="$(mktemp -d)"
run_cargo run --quiet --release --features bindgen --bin uniffi-bindgen -- \
    generate "$RUST_DIR/src/terralink.udl" --language swift --out-dir "$GEN_TMP"
cp "$RUST_DIR/include/terralink_audio.h" "$GEN_TMP/"
# Only touch files that changed so Xcode does not recompile needlessly.
for f in "$GEN_TMP"/*; do
    name="$(basename "$f")"
    cmp -s "$f" "$OUT_DIR/$name" 2>/dev/null || cp "$f" "$OUT_DIR/$name"
done
rm -rf "$GEN_TMP"

echo "TerraLink core ready: ${TARGETS[*]} -> $OUT_DIR"
