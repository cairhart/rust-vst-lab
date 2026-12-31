#!/usr/bin/env bash
set -euo pipefail

export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:$PATH"
ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

OUT_MP4="${1:-$ROOT_DIR/orbit_arp_reel.mp4}"
WAV_PATH="$ROOT_DIR/target/stinger_audio.wav"
PREVIEW_DIR="/tmp/orbit_previews"
mkdir -p "$PREVIEW_DIR"

echo "==> Building release stinger renderer..."
cargo build --release -p orbit_arp --example render_stinger

echo "==> Pass 1: Generating synced 48 kHz audio..."
./target/release/examples/render_stinger "$WAV_PATH" --audio-only

echo "==> Pass 2: Streaming 1800 frames (1080x1920 @ 60fps) into ffmpeg..."
./target/release/examples/render_stinger "$WAV_PATH" --stream-bgra --preview-dir "$PREVIEW_DIR" \
  | ffmpeg -y \
      -f rawvideo -pix_fmt bgra -s 1080x1920 -r 60 -i pipe:0 \
      -i "$WAV_PATH" \
      -c:v libx264 -preset fast -crf 17 -pix_fmt yuv420p \
      -c:a aac -ac 2 -b:a 256k \
      -movflags +faststart \
      "$OUT_MP4"

echo "Done! Wrote Reel MP4 to $OUT_MP4"
