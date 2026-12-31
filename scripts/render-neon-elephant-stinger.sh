#!/usr/bin/env bash
set -euo pipefail

export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:$PATH"
ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

OUT_MP4="${1:-$ROOT_DIR/neon_elephant_stinger.mp4}"
TMP_DIR="$ROOT_DIR/target/neon_elephant_stinger_tmp"
OUT_WAV="$TMP_DIR/neon_elephant_audio.wav"
OUT_VIDEO_ONLY="$TMP_DIR/neon_elephant_video_only.mp4"
PREVIEW_DIR="$TMP_DIR/previews"
mkdir -p "$PREVIEW_DIR"
rm -f "$PREVIEW_DIR"/neon_stinger_*.ppm "$PREVIEW_DIR"/neon_stinger_*.png "$OUT_WAV" "$OUT_VIDEO_ONLY"

echo "==> Building release Neon Elephant process stinger renderer..."
cargo build --release -p neon_elephant --example render_stinger

echo "==> Synthesizing live audio through ElephantEngine & streaming 1080x1920 @ 60fps..."
./target/release/examples/render_stinger --out-wav "$OUT_WAV" --preview-dir "$PREVIEW_DIR" \
  | ffmpeg -y -loglevel error \
      -f rawvideo -pix_fmt bgra -s 1080x1920 -r 60 -i pipe:0 \
      -c:v libx264 -preset fast -crf 17 -pix_fmt yuv420p \
      "$OUT_VIDEO_ONLY"

echo "==> Muxing synced Neon Elephant stereo audio + video..."
ffmpeg -y -loglevel error \
  -i "$OUT_VIDEO_ONLY" \
  -i "$OUT_WAV" \
  -af "alimiter=limit=0.95" \
  -c:v copy \
  -c:a aac -ac 2 -b:a 256k \
  -shortest -movflags +faststart \
  "$OUT_MP4"

for f in "$PREVIEW_DIR"/neon_stinger_*.ppm; do
  ffmpeg -y -loglevel error -i "$f" "${f%.ppm}.png"
done

echo "Done! Wrote Neon Elephant Reel stinger to $OUT_MP4"
