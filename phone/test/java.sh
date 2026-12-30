#!/usr/bin/env bash
# The app's real Java, with the real engine, on the framework code of several Android versions, without a phone (Robolectric). First run fetches about 1 GB.
# MIRROR: another copy of Maven Central, if the main one is slow.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd); root=$(cd "$here/../.." && pwd); T=${FILEHOLE_ANDROID_TOOLS:-$(dirname "$root")/tools/android}
M=${MIRROR:-https://repo1.maven.org/maven2}; W=$(mktemp -d); trap 'rm -rf "$W"' EXIT
(cd "$root" && cargo build -q --locked -p hole-phone && cargo build -q --locked -p hole-core --example tracker)
"$root/phone/build.sh" stage "$W" > /dev/null
mkdir -p "$W/config/com/android/tools"
printf 'android_merged_manifest=%s\nandroid_resource_apk=%s\nandroid_merged_assets=%s\nandroid_custom_package=io.github.chode_industries.filehole\n' "$W/AndroidManifest.xml" "$W/resources.apk" "$W/assets" > "$W/config/com/android/tools/test_config.properties"
printf '<settings><localRepository>%s</localRepository><mirrors><mirror><id>m</id><mirrorOf>central</mirrorOf><url>%s</url></mirror></mirrors></settings>' "$T/robo/repo" "$M" > "$W/settings.xml"
A="$T/robo/aars"; mkdir -p "$A"
for a in androidx/test/monitor/1.8.0/monitor-1.8.0 androidx/tracing/tracing/1.1.0/tracing-1.1.0 androidx/test/espresso/espresso-idling-resource/3.7.0/espresso-idling-resource-3.7.0; do
  n=$(basename "$(dirname "$(dirname "$a")")"); [ -s "$A/$n.jar" ] || { curl -sSfL -o "$W/a.aar" "https://dl.google.com/dl/android/maven2/$a.aar"; unzip -p "$W/a.aar" classes.jar > "$A/$n.jar"; }
done
mvn -q -B -s "$W/settings.xml" -f "$here/java/pom.xml" -Dframework="$T/fetched/android-all-17-robolectric-16653203.jar" -Daars="$A" -Dwork="$W" -Dengine="$root/target/debug/hole-phone" -Dtracker="$root/target/debug/examples/tracker" -Dmirror="$M" test
grep -h '^Tests run' "$W"/target/surefire-reports/*.txt
