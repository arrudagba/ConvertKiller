#!/usr/bin/env sh
# Regenerates the image fixtures used by the integration tests (requires ffmpeg with libwebp).
# animated.webp: 3 frames of 32x32 (red, green, blue), 100 ms each, looping.
set -eu
cd "$(dirname "$0")"
ffmpeg -hide_banner -loglevel error -y \
  -f lavfi -i "color=c=red:s=32x32:d=0.1:r=10" \
  -f lavfi -i "color=c=lime:s=32x32:d=0.1:r=10" \
  -f lavfi -i "color=c=blue:s=32x32:d=0.1:r=10" \
  -filter_complex "[0][1][2]concat=n=3:v=1:a=0" \
  -c:v libwebp_anim -lossless 1 -loop 0 animated.webp
