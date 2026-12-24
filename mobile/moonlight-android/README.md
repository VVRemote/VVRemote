# VV Remote for Android

[Project overview](../../README.md) · [简体中文](../../README.zh-CN.md) · [Releases](https://github.com/VVRemote/VVRemote/releases)

VV Remote controls Windows and Linux hosts from an Android phone or tablet. It builds on [Artemis](https://github.com/ClassicOldSong/moonlight-android), [Moonlight Android](https://github.com/moonlight-stream/moonlight-android) and [Moonlight Common C](https://github.com/moonlight-stream/moonlight-common-c). See [credits](../../THIRD_PARTY.md), the [license](LICENSE.txt) and [upstream source notices](app/src/main/jni/moonlight-core/moonlight-common-c/LICENSE.txt).

Main builds and releases share `com.github.vvremote.app` and the same signing certificate. Install a higher version code to update in place. Local debug builds use the `.debug` suffix. The Java namespace remains `com.limelight` because the native bridge binds to those class names.

## Build the ARM64 debug APK

Start in this directory with JDK 21, Android SDK 36, NDK 27.0.12077973, Rust, cargo-ndk, protoc, Python 3 and readelf. Configure `ANDROID_HOME` and `ANDROID_NDK_HOME`. The shared Rust workspace is included in this checkout.

```sh
bash scripts/build_easytier_android.sh
./gradlew -PabiFilter=arm64-v8a :app:assembleNonRoot_gameDebug
```

The shell script builds the JNI library from the in-tree source. Supply `ABIS` to select other targets and `READELF` to select llvm-readelf. The [Android workflow](../../.github/workflows/android-apk.yml) builds a host JNI library for the JVM tests, checks the native exports, runs the release suite and validates the final APK. Only trusted main builds and release tag pushes in the official repository use the project's signing identity. Pull requests run the same tests without publishing an installable APK.

## Original Moonlight authors

* [Cameron Gutman](https://github.com/cgutman)
* [Diego Waxemberg](https://github.com/dwaxemberg)
* [Aaron Neyer](https://github.com/Aaronneyer)
* [Andrew Hennessy](https://github.com/yetanothername)

Moonlight is the work of students at [Case Western](http://case.edu) and was
started as a project at [MHacks](http://mhacks.org).
