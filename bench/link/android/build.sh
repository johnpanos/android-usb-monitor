#!/bin/bash
# Builds bench.apk with the SDK tools directly (no Gradle)
set -e; cd "$(dirname "$0")"
SDK=${ANDROID_HOME:-$HOME/Android/Sdk}; BT=$SDK/build-tools/36.0.0; AJ=$SDK/platforms/android-36/android.jar
rm -rf build; mkdir -p build/{cls,lib/arm64-v8a}
$SDK/ndk/27.1.12297006/toolchains/llvm/prebuilt/linux-x86_64/bin/aarch64-linux-android31-clang++ -O2 -std=c++17 -shared -fPIC -static-libstdc++ \
  -Wl,-z,max-page-size=16384 cpp/bench.cpp -o build/lib/arm64-v8a/libbench.so -landroid -llog -lEGL -lGLESv3
javac --release 17 -nowarn -cp $AJ -d build/cls java/dev/monitor/bench/*.java
$BT/d8 --min-api 31 --lib $AJ --output build $(find build/cls -name '*.class')
$BT/aapt2 compile --dir res -o build/res.zip
$BT/aapt2 link -I $AJ --manifest AndroidManifest.xml build/res.zip -o build/u.apk
(cd build && zip -q u.apk classes.dex && zip -q -0 u.apk lib/arm64-v8a/libbench.so)
$BT/zipalign -f -P 16 4 build/u.apk build/a.apk
[ -f bench.keystore ] || keytool -genkeypair -keystore bench.keystore -storepass android -keypass android -alias k -keyalg RSA -validity 10000 -dname CN=bench 2>/dev/null
$BT/apksigner sign --ks bench.keystore --ks-pass pass:android --out bench.apk build/a.apk
