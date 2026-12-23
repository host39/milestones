#!/usr/bin/env bash
# Installs a simulator build of the iPhone app, starts it, and checks that it keeps running and
# shows the text it should: a web view that fails to load stays blank without ending the app.
# Usage: scripts/ios-smoke.sh path/to/App.app "Text on the screen" (macOS with Xcode). Writes ios-screen.png.
set -euo pipefail

usage='usage: scripts/ios-smoke.sh path/to/App.app "Text on the screen"'
app=${1:?$usage}
expected=${2:?$usage}
identifier=$(plutil -extract CFBundleIdentifier raw "$app/Info.plist")
device=$(xcrun simctl list devices available -j |
  jq -r '[.devices[][] | select(.name | startswith("iPhone"))][0].udid // empty')
[ -n "$device" ] || { echo "ios-smoke: no iPhone simulator is installed"; exit 1; }

xcrun simctl bootstatus "$device" -b
xcrun simctl install "$device" "$app"
# Prints "<identifier>: <pid>"; the simulator's processes are processes of the Mac.
pid=$(xcrun simctl launch "$device" "$identifier" | awk '{print $NF}')

for _ in $(seq 1 30); do
  if ! kill -0 "$pid" 2>/dev/null; then
    echo "ios-smoke: $identifier ended after it started"
    xcrun simctl spawn "$device" log show --last 2m --style compact \
      --predicate "processID == $pid" | tail -100
    exit 1
  fi
  sleep 1
done

xcrun simctl io "$device" screenshot ios-screen.png
text=$(swift - ios-screen.png <<'SWIFT'
import Foundation
import Vision

let request = VNRecognizeTextRequest()
let image = URL(fileURLWithPath: CommandLine.arguments[1])
try VNImageRequestHandler(url: image).perform([request])
// The status bar at the top always shows the time.
for line in request.results ?? [] where line.boundingBox.minY < 0.92 {
  print(line.topCandidates(1)[0].string)
}
SWIFT
)
xcrun simctl shutdown "$device"
grep -qF "$expected" <<< "$text" || { printf 'ios-smoke: the screen of %s lacks "%s" and shows:\n%s\n' "$identifier" "$expected" "$text"; exit 1; }
printf 'ios-smoke: %s kept running and shows:\n%s\n' "$identifier" "$text"
