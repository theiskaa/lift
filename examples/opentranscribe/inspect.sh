#!/bin/sh
# Project-specific archive checks from the app's local TestFlight runner.
set -eu
app=$LIFT_APP
info=$app/Info.plist
team=$LIFT_TEAM
bundle=$LIFT_BUNDLE
binary=$app/$(/usr/libexec/PlistBuddy -c 'Print :CFBundleExecutable' "$info")
pass() { :; }
note() { :; }
fail() { echo "$1" >&2; exit 1; }
version=$LIFT_VERSION
build=$LIFT_BUILD
extension_bundle=xyz.opentranscribe.RecorderActivity
display_name=OpenTranscribe
deployment=$LIFT_DEPLOYMENT
missing_privacy=false
[ "${#STORAGE_KEY}" = 32 ] || fail "STORAGE_KEY must have 32 characters"
dev_key=$(sed -n "s/^const _devStorageKey = '\(.*\)';$/\1/p" lib/core/app/deps.dart)
[ -n "$dev_key" ] && [ "$STORAGE_KEY" != "$dev_key" ] || fail "storage configuration is unsuitable for a release"

value() {
  /usr/libexec/PlistBuddy -c "Print :$1" "$info" 2> /dev/null || true
}
expect() {
  if [ "$(value "$1")" = "$2" ]; then
    pass "$1 is $2"
  else
    fail "$1 is $(value "$1" | tr '\n' ' '), not $2"
  fi
}
# The top-level keys of the property list on standard input, one per line. Fails when the list can't be read, never
# printing nothing for it.
keys() {
  json=$(plutil -convert json -o - -) || return 1
  printf '%s' "$json" | perl -MJSON::PP -0777 -e 'print "$_\n" for sort keys %{decode_json(<STDIN>)}'
}

holds_key() {
  perl -e 'open my $f, "<", $ARGV[0] or exit 2; binmode $f; local $/; my $d = <$f>; exit(index($d, $ENV{STORAGE_KEY}) >= 0 ? 0 : 1)' "$1"
}

entitlements_of() {
  label=$1
  bundle_path=$2
  expected_id=$3
  if ! entitlements=$(codesign -d --entitlements - --xml "$bundle_path" 2> /dev/null) || [ -z "$entitlements" ]; then
    fail "$label's entitlements can't be read"
    return
  fi
  if ! entitled=$(printf '%s' "$entitlements" | keys) || [ -z "$entitled" ]; then
    fail "$label's entitlements aren't a property list that can be read"
    return
  fi
  granted=$(printf '%s' "$entitlements" | plutil -extract application-identifier raw -o - - 2> /dev/null || true)
  if [ "$granted" = "$team.$expected_id" ]; then
    pass "$label entitled as $granted"
  else
    fail "$label is entitled as ${granted:-nothing}, not $team.$expected_id"
  fi
  # grep finds a line (0), finds none (1) or fails (2): only the second says nothing more is granted.
  scanned=0
  others=$(printf '%s\n' "$entitled" | grep -vx -e application-identifier -e com.apple.developer.team-identifier \
    -e get-task-allow -e keychain-access-groups) || scanned=$?
  if [ "$scanned" -gt 1 ]; then
    fail "$label's entitlement keys couldn't be scanned (grep $scanned)"
  elif [ -n "$others" ]; then
    fail "$label has entitlements beyond its id, team and keychain group: $(echo "$others" | tr '\n' ' ')"
  else
    pass "$label has no entitlement beyond its id, team and keychain group"
  fi
}

expect CFBundleDisplayName "$display_name"

# The Live Activity widget, inside the app, with its own id and the app's version and build.
appex=$(find "$app/PlugIns" -maxdepth 1 -name '*.appex' 2> /dev/null | head -1)
if [ -z "$appex" ]; then
  fail "no extension in Runner.app/PlugIns: the Live Activity widget is missing"
else
  app_info=$info
  info=$appex/Info.plist
  extension_named="$(value CFBundleIdentifier) $(value CFBundleShortVersionString) ($(value CFBundleVersion))"
  info=$app_info
  if [ "$extension_named" = "$extension_bundle $version ($build)" ]; then
    pass "PlugIns/$(basename "$appex") is $extension_named"
  else
    fail "PlugIns/$(basename "$appex") is $extension_named, not $extension_bundle $version ($build)"
  fi
fi

# The minimum iOS, in the Info.plist and in the binary itself, as the project sets it.
binary=$app/$(value CFBundleExecutable)
minimum=$(value MinimumOSVersion)
built_for=$(vtool -show-build "$binary" 2> /dev/null | awk '$1 == "minos" { print $2; exit }')
if [ -n "$deployment" ] && [ "$minimum" = "$deployment" ] && [ "$built_for" = "$deployment" ]; then
  pass "minimum iOS $deployment (Info.plist and binary)"
else
  fail "minimum iOS is ${minimum:-unset} in Info.plist and ${built_for:-unknown} in the binary, not ${deployment:-the deployment target}"
fi

# Answers App Store Connect reads. With no non-exempt encryption declared, no build asks about export compliance.
expect ITSAppUsesNonExemptEncryption false
expect NSSupportsLiveActivities true
# The usage descriptions: iOS ends an app that asks for a permission without one.
for key in NSMicrophoneUsageDescription NSSpeechRecognitionUsageDescription; do
  if [ -n "$(value "$key")" ]; then
    pass "$key is present"
  else
    fail "$key is missing or empty"
  fi
done
others=$(plutil -convert json -o - "$info" 2> /dev/null |
  perl -MJSON::PP -0777 -ne 'my $p = decode_json($_); print "$_\n" for grep { /UsageDescription$/ && !length $p->{$_} } sort keys %$p' 2> /dev/null || true)
if [ -n "$others" ]; then
  fail "empty usage descriptions: $(echo "$others" | tr '\n' ' ')"
fi
if [ "$(value NSAppTransportSecurity:NSAllowsArbitraryLoads)" = true ]; then
  fail "NSAllowsArbitraryLoads is on, which App Review asks to justify"
fi

# The entitlements the archive is signed with: each bundle's id and team, and nothing a capability would add unasked.
# get-task-allow is a development signature's own; the export signs again without it.
entitlements_of Runner.app "$app" "$bundle"
if [ -n "$appex" ]; then
  entitlements_of "$(basename "$appex")" "$appex" "$extension_bundle"
fi

# Privacy manifests: none may declare tracking. The app has none of its own yet; one is due before a public build.
manifest_list=$LIFT_SCRATCH/privacy-paths.txt
find "$app" -name PrivacyInfo.xcprivacy > "$manifest_list"
while IFS= read -r manifest; do
  plutil -lint -s "$manifest" || fail "Unreadable privacy manifest"
  tracking=$(plutil -extract NSPrivacyTracking raw -o - "$manifest" 2>/dev/null || echo false)
  [ "$tracking" = false ] || fail "Privacy manifest declares tracking"
done < "$manifest_list"
[ -f "$app/PrivacyInfo.xcprivacy" ] || missing_privacy=true

# The icon: opaque at 1024 pixels, as App Store Connect refuses a marketing icon with transparency.
drawn=$(xcrun assetutil --info "$app/Assets.car" 2> /dev/null | perl -MJSON::PP -0777 -ne '
  for (@{decode_json($_)}) {
    next unless ($_->{Name} // "") eq "AppIcon" && ($_->{PixelWidth} // 0) == 1024;
    print(($_->{Opaque} ? "opaque" : "transparent"), "\n");
  }
' 2> /dev/null | sort -u | tr '\n' ' ')
if [ "$drawn" = "opaque " ]; then
  pass "the icon AppIcon is opaque at 1024 pixels"
else
  fail "Assets.car's 1024-pixel AppIcon isn't only opaque (it is: ${drawn:-missing})"
fi

# STORAGE_KEY is compiled into the Dart code, or the build can't read what earlier builds stored. Never printed.
dart=$app/Frameworks/App.framework/App
set +e
holds_key "$dart"
held=$?
set -e
case $held in
  0) pass "STORAGE_KEY compiled in: found" ;;
  1) fail "STORAGE_KEY compiled in: not found in App.framework" ;;
  *) fail "App.framework can't be read to look for STORAGE_KEY" ;;
esac

# whisper.cpp, linked by the transcriber plugin, inside and signed.
whisper=$(find "$app/Frameworks" -maxdepth 1 -iname 'whisper*.framework' | head -1)
if [ -z "$whisper" ]; then
  fail "no whisper framework in Runner.app/Frameworks"
elif codesign --verify --strict "$whisper" 2> /dev/null; then
  pass "$(basename "$whisper") is inside and signed"
else
  fail "$(basename "$whisper") is inside but its signature doesn't verify"
fi

# A Release Flutter build: the Dart code compiled ahead of time, with no JIT kernel, nor any debug or test files.
found=$(find "$app" \( -name 'kernel_blob.bin' -o -name '*.xctest' -o -name '*.debug.dylib' -o -name '__preview.dylib' \
  -o -iname '*fixture*' \) | sed "s|^$app/||")
if [ -n "$found" ]; then
  fail "debug or test files in Runner.app: $(echo "$found" | tr '\n' ' ')"
elif strings -a "$dart" 2> /dev/null | grep -q -e seedDebugJournal -e debug-journal-preview; then
  fail "the debug journal seed is compiled into App.framework"
else
  pass "AOT Dart, and no debug seed, kernel, test or preview files"
fi

if $missing_privacy; then exit 10; fi
