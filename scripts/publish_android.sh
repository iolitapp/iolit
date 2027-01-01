#!/bin/sh
# Publishes a test APK: to the release v<version>, then to the channel the app
# updates itself from, then to its mirrors. Run after the release exists.
# Usage: publish_android.sh <Iolit-X.Y.Z-android-test.apk>
# Needs gh, ANDROID_HOME, and the APK signed with the same key as before.
set -eu
cd "$(dirname "$0")/.."
apk=$1
repo=iolitapp/iolit
# The key of every published test version: phones refuse any other.
key=980df22fb3aa9eaf11ea5e2c5e957d41d5052bcbc7d7f26eb31e986517590ca8
tools=$(ls -d "$ANDROID_HOME"/build-tools/* | tail -1)
"$tools/apksigner" verify --print-certs "$apk" | grep -q "SHA-256 digest: $key" \
    || { echo "wrong signing key" >&2; exit 1; }
info=$("$tools/aapt2" dump badging "$apk" | head -1)
field() { echo "$info" | sed -n "s/.* $1='\([^']*\)'.*/\1/p"; }
code=$(field versionCode) version=$(field versionName)
number=${version%-test}
name=Iolit-$number-android-test.apk
[ "$(field name)" = io.github.iolitapp.iolit.test ] && [ "$(basename "$apk")" = "$name" ] \
    || { echo "not a test APK of $number" >&2; exit 1; }
work=$(mktemp -d)
cp "$apk" "$work/$name"
size=$(wc -c < "$apk" | tr -d ' ')
sum=$(shasum -a 256 "$apk" | cut -d' ' -f1)
printf '{"version_code":%s,"version":"%s","file":"%s","size":%s,"sha256":"%s"}\n' \
    "$code" "$number" "$name" "$size" "$sum" > "$work/android-test.json"
cat "$work/android-test.json"
[ -z "${DRY_RUN:-}" ] || { echo "$work"; exit 0; }
gh release upload "v$number" --repo "$repo" --clobber "$work/$name"
# The APK first: the manifest never names a missing file.
gh release upload app --repo "$repo" --clobber "$work/$name"
gh release upload app --repo "$repo" --clobber "$work/android-test.json"
for old in $(gh release view app --repo "$repo" --json assets --jq '.assets[].name' \
    | grep -E '^Iolit-.*-android-test\.apk$' | grep -vxF "$name"); do
    gh release delete-asset app "$old" --repo "$repo" --yes
done
GH_TOKEN=$(gh auth token) GITHUB_REPOSITORY=$repo \
    sh scripts/push_mirror.sh mirror-android "$work/android-test.json" "$work/$name"
