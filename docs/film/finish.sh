#!/usr/bin/env bash
# Join rendered parts, mux the score with two-pass loudness normalisation (-16 LUFS, -1.5 dBTP),
# and export the end-card poster. Usage: finish.sh <score.wav> <out.mp4> <part1.mp4> [part2.mp4 ...]
set -euo pipefail
wav=$1; out=$2; shift 2
tmp=$(mktemp -d)
for p in "$@"; do echo "file '$(realpath "$p")'" >> "$tmp/list.txt"; done
ffmpeg -y -loglevel error -f concat -safe 0 -i "$tmp/list.txt" -c copy "$tmp/video.mp4"
m=$(ffmpeg -hide_banner -nostats -i "$wav" -af loudnorm=I=-16:TP=-1.5:LRA=11:print_format=json -f null - 2>&1 | sed -n '/^{/,/^}/p')
get() { echo "$m" | python3 -c "import sys,json; print(json.load(sys.stdin)['$1'])"; }
ffmpeg -y -loglevel error -i "$tmp/video.mp4" -i "$wav" -map 0:v -map 1:a -c:v copy \
  -af "loudnorm=I=-16:TP=-1.5:LRA=11:measured_I=$(get input_i):measured_TP=$(get input_tp):measured_LRA=$(get input_lra):measured_thresh=$(get input_thresh):offset=$(get target_offset):linear=true,aresample=48000" \
  -c:a aac -b:a 192k -ar 48000 -movflags +faststart -shortest "$out"
rm -rf "$tmp"
echo "$out"
