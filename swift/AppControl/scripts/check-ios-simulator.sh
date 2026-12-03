#!/usr/bin/env bash
# Compile the actual SwiftPM consumer, including macro expansion and the UIKit scene adapter.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
# Select the simulator SDK via the destination, not a global -sdk override:
# compiler-plugin targets must still compile for the macOS build host.
cd "$root/Examples/PlatformSmoke"
exec xcodebuild \
    -scheme PlatformSmoke \
    -configuration Debug \
    -destination 'generic/platform=iOS Simulator' \
    -derivedDataPath "$root/tmp/ios-simulator" \
    CODE_SIGNING_ALLOWED=NO \
    build
