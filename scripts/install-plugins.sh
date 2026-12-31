#!/usr/bin/env bash
set -euo pipefail

export PATH="$HOME/.cargo/bin:$PATH"
ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

PLUGINS=("poly_synth" "chord_gen" "node_dsp" "orbit_arp" "bellify")
if [ "$#" -gt 0 ]; then
  PLUGINS=("$@")
fi

VST3_DIR="$HOME/Library/Audio/Plug-Ins/VST3"
CLAP_DIR="$HOME/Library/Audio/Plug-Ins/CLAP"
mkdir -p "$VST3_DIR" "$CLAP_DIR"

for plugin in "${PLUGINS[@]}"; do
  echo "==> Bundling $plugin (release)..."
  cargo xtask bundle "$plugin" --release
done

echo "==> Installing bundles into ~/Library/Audio/Plug-Ins/..."
for bundle in target/bundled/*.vst3; do
  [ -e "$bundle" ] || continue
  name="$(basename "$bundle")"
  rm -rf "$VST3_DIR/$name"
  cp -R "$bundle" "$VST3_DIR/$name"
  echo "  Installed VST3: $VST3_DIR/$name"
done

for bundle in target/bundled/*.clap; do
  [ -e "$bundle" ] || continue
  name="$(basename "$bundle")"
  rm -rf "$CLAP_DIR/$name"
  cp -R "$bundle" "$CLAP_DIR/$name"
  echo "  Installed CLAP: $CLAP_DIR/$name"
done

echo "Done! Rescan plugins in your DAW to pick up the latest builds."
