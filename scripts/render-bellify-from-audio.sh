#!/usr/bin/env bash
set -euo pipefail

export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:$PATH"
ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

AUDIO_IN="${1:?Usage: $0 <clean_input_audio.(aif|wav|mp3)> [output.mp4]}"
OUT_MP4="${2:-$ROOT_DIR/bellify_stinger.mp4}"
TMP_DIR="$ROOT_DIR/target/render_tmp"
RAW_STEREO="$TMP_DIR/bellify_live_stereo.raw"
OUT_WAV="$TMP_DIR/bellify_processed.wav"
OUT_VIDEO_ONLY="$TMP_DIR/bellify_video_only.mp4"
PREVIEW_DIR="$TMP_DIR/previews"
mkdir -p "$PREVIEW_DIR"
rm -f "$PREVIEW_DIR"/frame_*.ppm "$PREVIEW_DIR"/frame_*.png "$OUT_WAV" "$OUT_VIDEO_ONLY"

echo "==> Building release Bellify PureBell + Phase-Vocoder renderer..."
cargo build --release -p bellify --example render_from_audio

echo "==> Extracting 44.1 kHz stereo float stream from $AUDIO_IN..."
ffmpeg -y -loglevel error -i "$AUDIO_IN" -ac 2 -ar 44100 -f f32le "$RAW_STEREO"

echo "==> Processing clean audio through BellifyEngine & rendering 1080x1920 @ 60fps..."
./target/release/examples/render_from_audio "$RAW_STEREO" --out-wav "$OUT_WAV" --preview-dir "$PREVIEW_DIR" \
  | ffmpeg -y -loglevel error \
      -f rawvideo -pix_fmt bgra -s 1080x1920 -r 60 -i pipe:0 \
      -c:v libx264 -preset fast -crf 17 -pix_fmt yuv420p \
      "$OUT_VIDEO_ONLY"

echo "==> Muxing synced Bellify PureBell audio + video..."
ffmpeg -y -loglevel error \
  -i "$OUT_VIDEO_ONLY" \
  -i "$OUT_WAV" \
  -af "alimiter=limit=0.95" \
  -c:v copy \
  -c:a aac -ac 2 -b:a 256k \
  -shortest -movflags +faststart \
  "$OUT_MP4"

echo "Done! Wrote PureBell live-processed stinger to $OUT_MP4"
