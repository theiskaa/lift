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
mobile=Apps/Mobile
work=$LIFT_SCRATCH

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

expect CFBundleDisplayName Echo

# iOS 26.0 at least, in the Info.plist and in the binary itself.
binary=$app/$(value CFBundleExecutable)
minimum=$(value MinimumOSVersion)
built_for=$(vtool -show-build "$binary" 2> /dev/null | awk '$1 == "minos" { print $2; exit }')
if [ "$minimum" = 26.0 ] && [ "$built_for" = 26.0 ]; then
  pass "minimum iOS 26.0 (Info.plist and binary)"
else
  fail "minimum iOS is ${minimum:-unset} in Info.plist and ${built_for:-unknown} in the binary, not 26.0"
fi

# iPhone and iPad. An iPad app that takes part in multitasking turns all four ways, or Apple refuses it.
families=$(value UIDeviceFamily | awk '$1 ~ /^[0-9]+$/ { print $1 }' | sort -n | tr '\n' ' ')
if [ "$families" = "1 2 " ]; then
  pass "for iPhone and iPad (UIDeviceFamily 1, 2)"
else
  fail "UIDeviceFamily is ${families:-unset}, not iPhone and iPad (1, 2)"
fi
turns=$(value 'UISupportedInterfaceOrientations~ipad')
turned=0
for way in Portrait PortraitUpsideDown LandscapeLeft LandscapeRight; do
  if printf '%s\n' "$turns" | grep -qx " *UIInterfaceOrientation$way"; then
    turned=$((turned + 1))
  fi
done
if [ "$turned" -eq 4 ] || [ "$(value UIRequiresFullScreen)" = true ]; then
  pass "the iPad turns all four ways, as multitasking needs"
else
  fail "the iPad turns $turned ways: multitasking needs all four, or UIRequiresFullScreen"
fi
if /usr/libexec/PlistBuddy -c 'Print :UILaunchScreen' "$info" > /dev/null 2>&1; then
  pass "a launch screen (UILaunchScreen)"
else
  fail "no launch screen: UILaunchScreen is missing"
fi

# The usage descriptions, one for each permission Echo asks for: iOS ends an app that asks without one.
for key in NSCameraUsageDescription NSLocalNetworkUsageDescription NSPhotoLibraryAddUsageDescription; do
  text=$(value "$key")
  if [ -n "$text" ]; then
    pass "$key: $text"
  else
    fail "$key is missing"
  fi
done

# Answers App Store Connect and the Files app read. With no non-exempt encryption declared, no build asks about
# export compliance.
expect ITSAppUsesNonExemptEncryption false
expect UIFileSharingEnabled true
expect LSSupportsOpeningDocumentsInPlace true
services=$(value NSBonjourServices)
case $services in
  *"_echo-mac._udp"*) pass "NSBonjourServices names _echo-mac._udp" ;;
  *) fail "NSBonjourServices doesn't name _echo-mac._udp, so iOS hides the Macs on the network" ;;
esac
if [ "$(value NSAppTransportSecurity:NSAllowsArbitraryLoads)" = true ]; then
  fail "NSAllowsArbitraryLoads is on, which App Review asks to justify"
fi

# The entitlements the archive is signed with: the app's id and team, and nothing a capability would add unasked.
# get-task-allow is a development signature's own; the export signs again without it.
if ! entitlements=$(codesign -d --entitlements - --xml "$app" 2> /dev/null) || [ -z "$entitlements" ]; then
  fail "Echo.app's entitlements can't be read"
elif ! entitled=$(printf '%s' "$entitlements" | keys) || [ -z "$entitled" ]; then
  fail "Echo.app's entitlements aren't a property list that can be read"
else
  granted=$(printf '%s' "$entitlements" | plutil -extract application-identifier raw -o - - 2> /dev/null || true)
  if [ "$granted" = "$team.$bundle" ]; then
    pass "entitled as $granted"
  else
    fail "Echo.app is entitled as ${granted:-nothing}, not $team.$bundle"
  fi
  # grep finds a line (0), finds none (1) or fails (2): only the second says nothing more is granted.
  scanned=0
  others=$(printf '%s\n' "$entitled" | grep -vx -e application-identifier -e com.apple.developer.team-identifier \
    -e get-task-allow -e keychain-access-groups) || scanned=$?
  if [ "$scanned" -gt 1 ]; then
    fail "the entitlements' keys couldn't be scanned (grep $scanned)"
  elif [ -n "$others" ]; then
    fail "entitlements beyond the app's id, team and keychain group: $(echo "$others" | tr '\n' ' ')"
  else
    pass "no entitlement beyond the app's id, team and keychain group"
  fi
fi

# The privacy manifest, as written: no tracking and no data collected, which is what the privacy answers say.
manifest=$app/PrivacyInfo.xcprivacy
if [ ! -f "$manifest" ]; then
  fail "PrivacyInfo.xcprivacy isn't in Echo.app"
elif ! cmp -s "$manifest" "$mobile/Shell/PrivacyInfo.xcprivacy"; then
  fail "Echo.app's PrivacyInfo.xcprivacy differs from $mobile/Shell/PrivacyInfo.xcprivacy"
elif [ "$(plutil -extract NSPrivacyTracking raw -o - "$manifest")" != false ] ||
  [ "$(plutil -extract NSPrivacyCollectedDataTypes raw -o - "$manifest")" != 0 ]; then
  fail "the privacy manifest declares tracking or collected data"
else
  pass "PrivacyInfo.xcprivacy is inside: no tracking, no data collected"
fi
extra=$(find "$app" -name '*.xcprivacy' ! -path "$manifest")
if [ -n "$extra" ]; then
  note "other privacy manifests in the app, which the privacy report also reads:"
  printf '%s\n' "$extra" | sed "s|^$app/|          |"
fi

# The icon: named for iPhone and iPad in the Info.plist, drawn in the asset catalog at the 1024 pixels each idiom's
# home screen sizes are made from, opaque, as App Store Connect refuses a marketing icon with transparency, and with
# the small images Xcode writes beside it for the home screen's first draw.
icons=""
for plist_key in CFBundleIcons CFBundleIcons~ipad; do
  icons="$icons $(value "$plist_key:CFBundlePrimaryIcon:CFBundleIconName")"
done
drawn=$(xcrun assetutil --info "$app/Assets.car" 2> /dev/null | perl -MJSON::PP -0777 -ne '
  for (@{decode_json($_)}) {
    next unless ($_->{Name} // "") eq "AppIcon" && ($_->{PixelWidth} // 0) == 1024;
    print "$_->{Idiom}\n" if $_->{Opaque};
  }
' 2> /dev/null | sort -u | tr '\n' ' ')
if [ "$icons" != " AppIcon AppIcon" ]; then
  fail "the icon isn't named AppIcon for iPhone and iPad (CFBundleIcons, CFBundleIcons~ipad:$icons)"
elif [ "$drawn" != "pad phone " ]; then
  fail "Assets.car has no opaque 1024-pixel AppIcon for both iPad and iPhone (it has: ${drawn:-none})"
elif [ ! -f "$app/AppIcon60x60@2x.png" ] || [ ! -f "$app/AppIcon76x76@2x~ipad.png" ]; then
  fail "Echo.app lacks AppIcon60x60@2x.png or AppIcon76x76@2x~ipad.png, which CFBundleIconFiles names"
else
  pass "the icon AppIcon: opaque at 1024 pixels for iPhone and iPad, with its home screen images"
fi

# No debug sample, probe or test launch in the Release binary. Each is fenced in #if DEBUG and reads its launch
# arguments from the argument domain, which nothing else reads: a broken fence would import NSArgumentDomain and leave
# the distinctive argument names and the types' names in the binary's strings. MobileRoot, always built, proves the
# types' names are there to find. Generic argument names (sample, width, stage) are left out: other code has them.
names="SampleLaunch SampleRoot SampleFeed SampleStream SampleCaret StageSample ForeignKeyboard KeyboardProbe"
names="$names GlancePin ScanPin SavingPin SpeakerProbe speakerProbe holdScan MobileGallery"
machos=$work/machos.txt
strings=$work/strings.txt
imports=$work/imports.txt
find "$app" -type f -perm -u+x > "$machos" || fail "the app's executables can't be listed"
[ -s "$machos" ] || fail "find lists no executable in Echo.app"
: > "$strings"
: > "$imports"
while IFS= read -r file; do
  strings -a "$file" >> "$strings" || fail "strings can't read $file"
  nm -u "$file" >> "$imports" || fail "nm can't read the imports of $file"
done < "$machos"
if ! grep -q MobileRoot "$strings"; then
  fail "the binary's strings hold no type names, so the debug check below proves nothing"
fi
found=""
for name in $names; do
  if grep -q "$name" "$strings"; then
    found="$found $name"
  fi
done
if grep -q NSArgumentDomain "$imports"; then
  found="$found NSArgumentDomain"
fi
for file in Echo.debug.dylib __preview.dylib; do
  if [ -e "$app/$file" ]; then
    found="$found $file"
  fi
done
if [ -n "$found" ]; then
  fail "debug-only code is in the Release binary:$found"
else
  pass "no sample, probe or test launch in the binary ($(echo "$names" | wc -w | tr -d ' ') names, no NSArgumentDomain)"
fi
rm -f "$machos" "$strings" "$imports"
# Nor sample or test data shipped as files.
samples=$(find "$app" \( -iname '*sample*' -o -iname '*fixture*' -o -iname '*preview*' -o -iname '*.xctest' \) |
  sed "s|^$app/||")
if [ -n "$samples" ]; then
  fail "sample or test files in Echo.app: $(echo "$samples" | tr '\n' ' ')"
else
  pass "no sample, preview or test files in Echo.app"
fi
