# Building OpenGuyzware

## Prerequisites (All Platforms)

- **Rust** (stable, edition 2021 / rustc 1.85+): install via [rustup.rs](https://rustup.rs/)
- **Git**

## Desktop (Windows, macOS, Linux)

```bash
# Build all workspace crates
cargo build --workspace

# Run unit tests (no ROMs required)
cargo test --workspace --all-targets

# Build optimized release binaries
cargo build --release -p ogw-cli -p ogw-desktop
```

### Platform-Specific Notes

- **macOS (Apple Silicon & Intel)**: Xcode Command Line Tools (`xcode-select --install`). `wgpu` targets **Metal** natively; `rfd` uses native macOS AppKit file/folder pickers. Optional: install `ffmpeg` (`brew install ffmpeg`) to enable live `.pmf` H.264 + ATRAC3plus cutscene playback in `ogw-desktop` (falls back gracefully to a skippable cutscene card when absent).
- **Windows (x86_64 / ARM64)**: Visual Studio Build Tools with C++ workload (MSVC toolchain). `wgpu` targets **DirectX 12** and **Vulkan**; `rfd` uses native Win32 dialogs. Optional: place `ffmpeg.exe` on `PATH` for live `.pmf` cutscene playback.
- **Linux / Steam Deck**: `build-essential`, `pkg-config`, `libasound2-dev` (ALSA audio output), and `libudev-dev` (`gilrs` gamepad support). `wgpu` targets **Vulkan** (Wayland & X11); `rfd` uses `xdg-desktop-portal` (pure Rust D-Bus, no GTK C headers required). Optional: install `ffmpeg` for live `.pmf` cutscene playback.

## Android (`crates/ogw-android` & `android/`)

### Cross-Check (No Android NDK Required)

All library crates plus `crates/ogw-android` (using its pure-Rust default `native-activity` feature) cross-check cleanly for `aarch64-linux-android` on any host:

```bash
rustup target add aarch64-linux-android
cargo check --target aarch64-linux-android \
  -p ogw-vfs -p ogw-gfx -p ogw-audio -p ogw-video -p ogw-script \
  -p ogw-live2d -p ogw-motionportrait -p ogw-engine -p ogw-android
```

### Android NDK `game-activity` Check (Matching CI)

When an Android NDK (r26+/r27+) is installed (`ANDROID_NDK_HOME`), verify the AGDK `game-activity` C++ glue compilation directly (matching `.github/workflows/ci.yml`):

```bash
TOOLCHAIN="$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/bin" # or darwin-x86_64 on macOS
CC_aarch64_linux_android="$TOOLCHAIN/aarch64-linux-android26-clang" \
CXX_aarch64_linux_android="$TOOLCHAIN/aarch64-linux-android26-clang++" \
AR_aarch64_linux_android="$TOOLCHAIN/llvm-ar" \
CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$TOOLCHAIN/aarch64-linux-android26-clang" \
  cargo check --target aarch64-linux-android -p ogw-android --no-default-features --features game-activity
```

### Full Android APK Build (`arm64-v8a` with `GameActivity` & Native `MediaCodec` Cutscenes)

#### Additional Android Prerequisites
- **Android SDK** (API 35) & **Android NDK** (r26+ / r27+) with `ANDROID_HOME` and `ANDROID_NDK_HOME` configured
- **Java 17** (JDK 17) & **Gradle 8.11+**
- **`cargo-ndk`**: `cargo install cargo-ndk`

#### Build via Gradle (`android/`)

`android/app/build.gradle.kts` automatically invokes `cargo ndk` with `--no-default-features --features game-activity` to compile `crates/ogw-android` (`libogw_android.so`) for `arm64-v8a` into `android/app/src/main/jniLibs/arm64-v8a/`:

```bash
cd android
gradle assembleDebug    # or: gradle assembleRelease
```

To build or verify Kotlin & Gradle packaging when `libogw_android.so` has already been placed in `android/app/src/main/jniLibs/arm64-v8a/` (used by CI & Release workflows):

```bash
gradle -p android assembleRelease -PskipRustBuild=true
```

Optional release signing uses `OGW_KEYSTORE_PATH`, `OGW_KEYSTORE_PASSWORD`, `OGW_KEY_ALIAS`, and `OGW_KEY_PASSWORD`; when unset, `assembleRelease` signs with the Android debug keystore so the produced APK is immediately sideloadable.

On first launch (or whenever selecting **Game Library** from the native Title Screen), Kotlin `MainActivity` (`GameActivity`) opens Android's Storage Access Framework (SAF) picker to select `.iso` images, extracted UMD folders, Disc 2 `.iso` attachments, loose-file mod/translation override folders, and custom `.ttf`/`.otf` fonts. Saves, `160×90` PNG thumbnails, `android_session.json`, `system.json`, and `settings.json` are stored locally under `filesDir/saves`. Cutscenes (`.pmf`) are demuxed in pure Rust via `ogw-video::PsmfDemuxer` and played natively through Android `MediaCodec` + `AudioTrack` without `ffmpeg`.

## Automated Release Packaging (`.github/workflows/release.yml`)

Pushing a version tag (`git tag v0.1.0 && git push origin v0.1.0`) or running the `Release` workflow manually builds and publishes:
- `openguyzware-macos-arm64.tar.gz` (`ogw-cli` + `ogw-desktop` for Apple Silicon)
- `openguyzware-macos-x86_64.tar.gz` (`ogw-cli` + `ogw-desktop` for Intel macOS)
- `openguyzware-linux-x86_64.tar.gz` (`ogw-cli` + `ogw-desktop` for Linux / Steam Deck)
- `openguyzware-windows-x86_64.zip` (`ogw-cli.exe` + `ogw-desktop.exe` for Windows)
- `openguyzware-android-arm64-v8a.apk` (signed, sideloadable Android `arm64-v8a` APK)
- `libogw_android-arm64-v8a.so` & `openguyzware-android-arm64-v8a.tar.gz` (standalone `arm64-v8a` `game-activity` native library)
- `SHA256SUMS.txt`
