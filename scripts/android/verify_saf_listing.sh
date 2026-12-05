#!/usr/bin/env bash
# Run on a booted Android 11+ test device with DocumentsUI and a fresh Rune
# installation. Use Rune's Android build environment and set ANDROID_SERIAL.
# RUNE_ANDROID_PACKAGE selects a separately configured test application ID.
set -euo pipefail
: "${ANDROID_SERIAL:?Set ANDROID_SERIAL to the Android test device}"
: "${JAVA_HOME:?Set JAVA_HOME to the Android build JDK}"
cd "$(dirname "$0")/../.."

pkg=${RUNE_ANDROID_PACKAGE:-ci.not.rune}
provider=ci.not.rune.testing.saflisting
provider_sources="$PWD/scripts/android/saf_listing_provider"
configured=$(sed -nE 's/^[[:space:]]*applicationId[[:space:]]*=[[:space:]]*"([^"]+)".*$/\1/p' android/app/build.gradle)
if [[ $pkg != "$configured" ]]; then
    echo "The configured applicationId is $configured; expected $pkg." >&2
    exit 1
fi
user_id=$(adb shell am get-current-user | tr -d '\r')
fixture="/storage/emulated/$user_id/Documents/rune-saf-listing-fixture"
package_installed() {
    adb shell pm path --user "$user_id" "$1" | grep -q '^package:'
}
if package_installed "$pkg" || package_installed "$provider" || adb shell test -e "$fixture"; then
    echo "The app, provider, or fixture already exists. Select a clean test installation." >&2
    exit 1
fi

sdk=${ANDROID_SDK_ROOT:-${ANDROID_HOME:?Set ANDROID_SDK_ROOT or ANDROID_HOME}}
tools="$sdk/build-tools/${ANDROID_BUILD_TOOLS_VERSION:-36.0.0}"
jar="$sdk/platforms/${ANDROID_PLATFORM:-android-36}/android.jar"
mkdir -p build
work=$(mktemp -d "$PWD/build/android-saf-listing.XXXXXX")
echo "Android SAF listing evidence in $work"
mkdir "$work/classes" "$work/dex"
"$JAVA_HOME/bin/javac" --release 8 -classpath "$jar" -d "$work/classes" \
    "$provider_sources/ListingProvider.java"
"$tools/d8" --min-api 30 --lib "$jar" --output "$work/dex" \
    "$work/classes/ci/not/rune/testing/saflisting/ListingProvider.class"
"$tools/aapt" package -f -M "$provider_sources/AndroidManifest.xml" \
    -I "$jar" -F "$work/provider-unsigned.apk"
(cd "$work/dex" && "$tools/aapt" add "$work/provider-unsigned.apk" classes.dex)
"$tools/zipalign" -f 4 "$work/provider-unsigned.apk" "$work/provider-aligned.apk"
"$JAVA_HOME/bin/keytool" -genkeypair -keystore "$work/provider.p12" -storepass android \
    -alias test -keyalg RSA -validity 7 -dname 'CN=Rune SAF Listing Test'
"$tools/apksigner" sign --ks "$work/provider.p12" --ks-pass pass:android \
    --out "$work/provider.apk" "$work/provider-aligned.apk"

picker=''
fixture_created=false
cleanup() {
    local status=$?
    if [[ -n $picker ]]; then
        kill "$picker" 2>/dev/null || true
        wait "$picker" 2>/dev/null || true
    fi
    # Another run can win the fixture mkdir after both pass preflight.
    if $fixture_created; then
        for package in "$pkg" "$provider"; do
            if package_installed "$package"; then
                adb shell pm uninstall --user "$user_id" "$package" || status=1
            fi
        done
        adb shell rm -rf "$fixture" || status=1
    fi
    exit "$status"
}
trap cleanup EXIT
adb shell mkdir "$fixture"
fixture_created=true
adb shell mkdir "$fixture/library"
adb install --user "$user_id" "$work/provider.apk"
adb shell appops set --user "$user_id" --uid "$provider" MANAGE_EXTERNAL_STORAGE allow

rinf gen
flutter gen-l10n
(
    until adb shell pidof -s "$pkg" >/dev/null 2>&1; do sleep 0.5; done
    adb shell appops set --user "$user_id" --uid "$pkg" MANAGE_EXTERNAL_STORAGE allow
    exec python3 scripts/android/confirm_saf_tree.py 'Rune SAF Listing Test' \
        --package "$pkg" --provider-root
) &
picker=$!
started=$(adb shell "date '+%m-%d %H:%M:%S.000'" | tr -d '\r')
flutter test integration_test/android_saf_listing_test.dart \
    -d "$ANDROID_SERIAL" --device-user "$user_id" --reporter expanded 2>&1 | tee "$work/flutter.log"
adb logcat -d -T "$started" -s RuneSafListingTest:I '*:S' > "$work/provider.log"
grep -F 'Returning null cursor for fixture album' "$work/provider.log"
grep -F 'Verified Android SAF listing:' "$work/flutter.log"
