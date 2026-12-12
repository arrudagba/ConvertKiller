#!/usr/bin/env sh
# Regenerates the audio fixtures used by the integration tests (requires ffmpeg).
# Every file is 0.5 s of 44.1 kHz stereo: 440 Hz on the left channel, 660 Hz on the right.
set -eu
cd "$(dirname "$0")"
src="-f lavfi -i sine=frequency=440:sample_rate=44100:duration=0.5 -f lavfi -i sine=frequency=660:sample_rate=44100:duration=0.5 -filter_complex [0][1]amerge=inputs=2"
ff="ffmpeg -hide_banner -loglevel error -y -bitexact"
$ff $src -c:a libmp3lame -b:a 96k stereo.mp3
$ff $src -c:a flac stereo.flac
$ff $src -c:a libvorbis -q:a 2 stereo.ogg
$ff $src -c:a aac -b:a 96k -f adts stereo.aac
$ff $src -c:a aac -b:a 96k stereo.m4a
$ff $src -c:a alac stereo_alac.m4a
$ff $src -c:a libopus -b:a 48k -f ogg opus.ogg
