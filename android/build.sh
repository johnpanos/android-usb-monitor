#!/bin/bash
# Builds monitor.apk with the SDK tools directly (no Gradle)
set -e; cd "$(dirname "$0")"
SDK=${ANDROID_HOME:-$HOME/Android/Sdk}; BT=$SDK/build-tools/36.0.0; AJ=$SDK/platforms/android-36/android.jar
rm -rf build; mkdir -p build/{cls,lib/arm64-v8a}
$SDK/ndk/27.1.12297006/toolchains/llvm/prebuilt/linux-x86_64/bin/aarch64-linux-android31-clang++ -O2 -std=c++17 -shared -fPIC -static-libstdc++ \
  -Wl,-z,max-page-size=16384 cpp/monitor.cpp -o build/lib/arm64-v8a/libmonitor.so -landroid -llog -lEGL -lGLESv3
javac --release 17 -nowarn -cp $AJ -d build/cls java/dev/monitor/app/*.java
$BT/d8 --min-api 31 --lib $AJ --output build $(find build/cls -name '*.class')
$BT/aapt2 link -I $AJ --manifest AndroidManifest.xml -o build/u.apk
(cd build && zip -q u.apk classes.dex && zip -q -0 u.apk lib/arm64-v8a/libmonitor.so)
$BT/zipalign -f -P 16 4 build/u.apk build/a.apk
[ -f debug.keystore ] || keytool -genkeypair -keystore debug.keystore -storepass android -keypass android -alias k -keyalg RSA -validity 10000 -dname CN=monitor 2>/dev/null
$BT/apksigner sign --ks debug.keystore --ks-pass pass:android --out monitor.apk build/a.apk
