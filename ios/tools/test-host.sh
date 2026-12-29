#!/bin/sh
# macOS host only. No device connection, VPN, credentials, signing, or XcodeGen.
set -eu
cd "$(dirname "$0")/../.."
test "$(uname -s)" = Darwin || { echo 'Requires macOS and Xcode' >&2; exit 2; }
if [ -z "${MIMO_HOST_ENGINE:-}" ]; then
  cargo build -p mimo-engine --release --locked
  MIMO_HOST_ENGINE="${CARGO_TARGET_DIR:-target}/release/libmimo_engine.a"
fi
test -f "$MIMO_HOST_ENGINE"
work=$(mktemp -d "${TMPDIR:-/tmp}/mimo-swift.XXXXXX")
trap 'rm -f "$work/profiles" "$work/index" "$work/rules" "$work/rulefile" "$work/status" "$work/groups" "$work/consent" "$work/rulegroup" "$work/transfer"; rmdir "$work"' EXIT
check() {
  name=$1
  shift
  xcrun swiftc -swift-version 5 -I engine/include ios/Core/Locale.swift ios/Core/Engine.swift "$@" "$MIMO_HOST_ENGINE" -o "$work/$name"
  "$work/$name"
}
check profiles ios/Core/Profiles.swift ios/Tests/ProfilesTests.swift
check index ios/Core/Profiles.swift ios/App/NodeIndex.swift ios/App/SmartGroups.swift ios/Tests/NodeIndexTests.swift
check groups ios/Core/Profiles.swift ios/App/SmartGroups.swift ios/Tests/SmartGroupsTests.swift
check rules ios/App/RuleQuick.swift ios/Tests/RulesQuickTests.swift
check rulegroup ios/App/RuleGroupModel.swift ios/Tests/RuleGroupTests.swift
check rulefile ios/App/RuleFile.swift ios/Tests/RuleFileTests.swift
check transfer ios/Core/Profiles.swift ios/App/NodeIndex.swift ios/App/SmartGroups.swift ios/App/RuleFile.swift ios/App/RuleGroupModel.swift ios/App/ConfigTransfer.swift ios/Tests/ConfigTransferTests.swift
xcrun swiftc -swift-version 5 ios/Core/Locale.swift ios/Core/ConnectionStatus.swift ios/Tests/StatusTests.swift -o "$work/status"
"$work/status"

check consent ios/Core/Profiles.swift ios/App/NodeIndex.swift ios/App/SmartGroups.swift ios/App/VPNConsent.swift ios/Tests/VPNConsentTests.swift
