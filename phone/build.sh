#!/usr/bin/env bash
# Builds and checks "phone/dist/File-Hole.apk". Needs Rust with the aarch64-unknown-linux-musl target, cargo-zigbuild with zig, a JDK (17 or later), curl, unzip and python3.
# Everything fetched is openly licensed (Apache 2.0 or BSD) and pinned by hash. Google's own SDK and NDK aren't used,
# because they come with an agreement that someone would have to accept.
#   phone/build.sh            the app
#   phone/build.sh stage DIR  sources and resources for test/screens, without making an app
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd); root=$(dirname "$here"); app="$here/app"
T=${FILEHOLE_ANDROID_TOOLS:-$(dirname "$root")/tools/android}; mkdir -p "$T/fetched"
VERSION_NAME=$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/Cargo.toml" | head -1) VERSION_CODE=1002
mode=${1:-app}; stage_dir=${2:-}
umask 022

fetch() { # url sha256
  local f="$T/fetched/$(basename "$1")"
  if ! echo "$2  $f" | sha256sum -c --status 2>/dev/null; then
    curl -sSfL --retry 5 --retry-delay 5 -o "$f.new" "$1"
    echo "$2  $f.new" | sha256sum -c --status || { echo "$(basename "$1") isn't the file that was pinned" >&2; exit 1; }
    mv "$f.new" "$f"
  fi
}
G=https://dl.google.com/dl/android/maven2/com/android/tools
FW=android-all-17-robolectric-16653203 AAPT=aapt2-9.5.3-16666295-linux
fetch $G/r8/9.6.3/r8-9.6.3.jar 1b6a1ae2e088c7821256c71e1e5df7b0d0b1e4ed397bede779bfe116754895ac
fetch $G/build/aapt2/9.5.3-16666295/$AAPT.jar fa1014cb1431622d292ef55ba870e75882ea19987bec541698b912f446a2d08f
fetch $G/build/apksig/9.5.3/apksig-9.5.3.jar 7ae2e5980c77d853e3513074ee7c822bbdcdcde1668889d17faa7fe8bc8aa821
fetch https://repo1.maven.org/maven2/org/robolectric/android-all/17-robolectric-16653203/$FW.jar 60f983b8bf180fa0790596c22a130c79ecf18b6d991b719de23100d4d6ff61a1
F="$T/fetched"; FW="$F/$FW.jar"
[ -x "$T/$AAPT/aapt2" ] || { mkdir -p "$T/$AAPT"; unzip -qo "$F/$AAPT.jar" aapt2 -d "$T/$AAPT"; chmod +x "$T/$AAPT/aapt2"; }
aapt2="$T/$AAPT/aapt2"
api() { # tag path name: Android's own lists of what's public
  [ -s "$F/$3" ] || { curl -sSfL --retry 5 "https://android.googlesource.com/platform/frameworks/base/+/refs/$1/$2?format=TEXT" | base64 -d > "$F/$3.new"; mv "$F/$3.new" "$F/$3"; }
}
api heads/android16-release core/api/current.txt api-36.txt
api tags/android-11.0.0_r1 api/current.txt api-30.txt # the newer list leaves out Java itself and the media store
api tags/android-10.0.0_r1 api/current.txt api-29.txt

W=$(mktemp -d); trap 'rm -rf "$W"' EXIT
mkdir -p "$W/src" "$W/gen" "$W/res" "$W/classes" "$W/dex" "$W/tools" "$W/assets"
cp -r "$app/src/." "$W/src/"; cp "$app/AndroidManifest.xml" "$W/"
python3 - "$app/page/index.html" "$app/page/logo.svg" "$W/assets/index.html" <<'PY'
import base64, sys
page, logo = open(sys.argv[1], encoding='utf-8').read(), open(sys.argv[2], 'rb').read()
assert page.count("'LOGO'") == 1
open(sys.argv[3], 'w', encoding='utf-8').write(page.replace("'LOGO'", "'data:image/svg+xml;base64," + base64.b64encode(logo).decode() + "'"))
PY
"$aapt2" compile --dir "$app/res" -o "$W/res/res.zip"
"$aapt2" link -o "$W/app.apk" -I "$FW" --manifest "$W/AndroidManifest.xml" --java "$W/gen" --version-name "$VERSION_NAME" --version-code $VERSION_CODE -A "$W/assets" \
  --no-auto-version --no-version-vectors "$W/res/res.zip"

jdk=$(dirname "$(dirname "$(readlink -f "$(command -v javac)")")") # Java's own classes; which of them Android has is ApiCheck's job
nojdk() { "$@" 2> >(grep -v '^Picked up ' >&2); }
if [ "$mode" = stage ]; then cp -r "$W/src" "$W/gen" "$W/assets" "$W/AndroidManifest.xml" "$stage_dir/"; cp "$W/app.apk" "$stage_dir/resources.apk"; exit; fi
nojdk javac -nowarn -Xlint:-options -Xlint:deprecation -source 17 -target 17 -encoding UTF-8 -cp "$FW" -d "$W/classes" $(find "$W/src" "$W/gen" -name '*.java')
nojdk javac -encoding UTF-8 -cp "$F/apksig-9.5.3.jar" -d "$W/tools" "$here/tools/"*.java
nojdk java -cp "$W/tools:$W/classes:$FW" ApiCheck "$F/api-36.txt,$F/api-30.txt" "$F/api-29.txt" "$here/tools/newer.txt" "$W/classes"
nojdk java -cp "$F/r8-9.6.3.jar" com.android.tools.r8.D8 --release --min-api 29 --lib "$FW" --lib "$jdk" --output "$W/dex" $(find "$W/classes" -name '*.class')
(cd "$root" && cargo zigbuild --quiet --release --locked -p hole-phone --target aarch64-unknown-linux-musl)
python3 - "$W/app.apk" "$W/dex/classes.dex" "${CARGO_TARGET_DIR:-$root/target}/aarch64-unknown-linux-musl/release/hole-phone" <<'PY'
import sys, zipfile
with zipfile.ZipFile(sys.argv[1], 'a') as z:
    for name, path in (('classes.dex', sys.argv[2]), ('lib/arm64-v8a/libhole.so', sys.argv[3])):
        i = zipfile.ZipInfo(name, (1980, 1, 1, 0, 0, 0)); i.compress_type = zipfile.ZIP_DEFLATED; i.external_attr = 0o755 << 16
        z.writestr(i, open(path, 'rb').read())
PY

# The signing key is made once and stays with the tools. Phones only accept an update signed with the same one, so keep it.
if [ ! -s "$T/chode.p12" ]; then
  (umask 077; head -c 24 /dev/urandom | base64 | tr -d '\n' > "$T/chode.pass"
  nojdk keytool -genkeypair -alias app -keyalg EC -groupname secp256r1 -sigalg SHA256withECDSA -validity 10950 -dname "CN=Chode Industries" -storetype PKCS12 -keystore "$T/chode.p12" -storepass:file "$T/chode.pass")
fi
mkdir -p "$here/dist"; out="$here/dist/File-Hole.apk"
nojdk java -cp "$W/tools:$F/apksig-9.5.3.jar" Sign "$W/app.apk" "$W/signed.apk" "$T/chode.p12" "$T/chode.pass"
python3 "$here/tools/inspect_apk.py" "$aapt2" "$W/signed.apk"
mv "$W/signed.apk" "$out"
ls -l "$out"
