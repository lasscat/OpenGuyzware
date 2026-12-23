# Building OpenGuyzware

## Prerequisites (All Platforms)

- **Rust** (stable, edition 2021 / rustc 1.85+): install via [rustup.rs](https://rustup.rs/)
- **Git**

## Desktop (Windows, macOS, Linux)

```bash
# Build all workspace crates
cargo build --workspace

# Run unit tests (no ROMs required)
cargo test --workspace

# Build optimized release binary for ogw-cli
cargo build --release -p ogw-cli
```

### Platform-Specific Notes

- **macOS (Apple Silicon & Intel)**: Xcode Command Line Tools (`xcode-select --install`). Future `wgpu` builds target **Metal** natively.
- **Windows (x86_64 / ARM64)**: Visual Studio Build Tools with C++ workload (MSVC toolchain). Future `wgpu` builds target **DirectX 12** and **Vulkan**.
- **Linux / Steam Deck**: `build-essential`, `pkg-config`, `libasound2-dev` (for ALSA audio output in `ogw-desktop`). `wgpu` targets **Vulkan** (Wayland & X11).

## Android (Cross-Check Today, Full APK in Milestone 6)

Core library crates (`ogw-vfs`, `ogw-gfx`, `ogw-audio`, `ogw-video`, `ogw-script`, `ogw-live2d`, `ogw-motionportrait`, `ogw-engine`) are kept 100% pure-Rust and Android-compatible:

```bash
rustup target add aarch64-linux-android
cargo check --target aarch64-linux-android -p ogw-vfs -p ogw-gfx -p ogw-audio -p ogw-video -p ogw-script -p ogw-live2d -p ogw-motionportrait -p ogw-engine
```

Full Android APK builds (Milestone 6) will use Android NDK + `cargo-ndk` + Gradle with Kotlin `GameActivity` and Vulkan rendering via `wgpu`.
