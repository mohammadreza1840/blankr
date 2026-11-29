#!/usr/bin/env bash
# Records a build machine's screen and checks what comes out, the panel's absence from
# the video included. It captures whatever is on the screen, so it refuses to run
# anywhere but on a GitHub build machine.
#
#   scripts/test-macos-recorder.sh <output folder>
set -euo pipefail
[[ ${GITHUB_ACTIONS:-} == true ]] || { echo "this records the whole screen: build machines only" >&2; exit 2; }

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
mkdir -p "${1:?usage: test-macos-recorder.sh <output folder>}"
OUT="$(cd "$1" && pwd)"
WORK="$(mktemp -d)"

# The recorder by itself: whole screen, an area, and recovery after dying.
cargo build --locked -p blankr-recorder --example record
RECORD="${CARGO_TARGET_DIR:-target}/debug/examples/record"
status=0
"$RECORD" "$WORK/screen" screen | tee "$OUT/recorder.txt" || status=$?
if [[ $status == 2 ]]; then
  echo "::warning::This build machine may not record its screen, so recording was not tested on macOS."
  exit 0
fi
[[ $status == 0 ]]
"$RECORD" "$WORK/area" area | tee -a "$OUT/recorder.txt"
"$RECORD" "$WORK/die" die && { echo "FAILED: 'die' did not die" >&2; exit 1; }
"$RECORD" "$WORK/die" recover | tee -a "$OUT/recorder.txt"

# The panel: shown on screen during a recording, absent from the video.
BLANKR_TEST_HOOKS=1 BLANKR_BUNDLE_ID=com.blankr.test scripts/build-macos.sh >/dev/null
xcrun swiftc -suppress-warnings -o "$WORK/tool" scripts/test-macos-recorder.swift
post() { "$WORK/tool" post "com.blankr.test.testCapture" "$1"; }
mkdir -p "$WORK/home/Desktop"
CFFIXED_USER_HOME="$WORK/home" BLANKR_TEST_PASTEBOARD=blankr-test-board \
  "dist/blankr.app/Contents/Library/LoginItems/blankr. panel.app/Contents/MacOS/blankr-panel" --show recorder \
  >"$OUT/panel.txt" 2>&1 &
PANEL=$!
trap 'kill $PANEL 2>/dev/null || true' EXIT
sleep 5
post record
sleep 4
screencapture -x "$OUT/mac-without-panel.png"
post show
sleep 3
screencapture -x "$OUT/mac-with-panel.png"
read -r -a part <<<"$("$WORK/tool" window "$PANEL")"
sleep 2
post stop
sleep 8
videos=("$WORK/home/Desktop/"*.mp4)
[[ -f ${videos[0]} ]] || { echo "FAILED: the panel saved no video" >&2; exit 1; }
# About a second before the end, when the panel was on screen.
length="$("$RECORD" "${videos[0]}" describe | awk '{print $3}')"
"$WORK/tool" frame "${videos[0]}" "$(awk -v l="$length" 'BEGIN { print l - 1.5 }')" "$OUT/mac-video-frame.png"
on_screen="$("$WORK/tool" differ "$OUT/mac-without-panel.png" "$OUT/mac-with-panel.png" "${part[@]}")"
in_video="$("$WORK/tool" differ "$OUT/mac-without-panel.png" "$OUT/mac-video-frame.png" "${part[@]}")"
echo "panel area: screen changed by $on_screen, video differs by $in_video (video ${length}s)" | tee -a "$OUT/recorder.txt"
if (( on_screen < 12 )); then echo "FAILED: the panel can't be told apart from what is behind it" >&2; exit 1; fi
if (( in_video * 3 > on_screen )); then echo "FAILED: the panel appears in the video" >&2; exit 1; fi
echo "PASSED: the panel was on screen and is not in the video" | tee -a "$OUT/recorder.txt"
