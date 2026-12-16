# android-usb-monitor

Use an Android phone, foldable or tablet as a low-latency touchscreen monitor for a GNOME desktop, over USB.

Instead of a video codec, frames are compressed on the PC's GPU to [ASTC](https://registry.khronos.org/DataFormat/specs/1.3/dataformat.1.3.html#ASTC), a texture format mobile GPUs draw directly. The device has no decode step, and only the parts of the screen that changed are sent.

> Early prototype. It works, but expect rough edges.

## How it works

1. The host asks GNOME for a virtual monitor with the device's exact resolution, refresh rate and a matching scale.
2. Frames arrive over PipeWire as dma-bufs. A Vulkan compute shader encodes them and flags changed tiles.
3. Changed tiles travel over USB through an `adb` port forward.
4. The app uploads them as textures and draws straight into the visible (front) buffer, skipping Android's display queue.
5. Touches go back to GNOME as real touch events.

Small changes use 4x4 blocks (8 bits per pixel, close to lossless for text). Large changes use 6x6 blocks (3.56 bits per pixel), then are sharpened to 4x4 when motion stops.

Rotating or folding the device resizes the live monitor, so the picture is always 1:1.

## Measurements

Time from GNOME's frame timestamp to the device finishing drawing. The panel's own refresh (up to about 8 ms at 120 Hz) is extra. Measured on one setup: an AMD Radeon 8060S host and a Snapdragon 8 Elite Gen 5 foldable on 5 Gbps USB.

| | 2448x1848 | 1248x1972 |
|---|---|---|
| Small updates | ~2 ms | ~1.8 ms |
| Full-screen scrolling, 120 fps | ~9 ms | ~7 ms |

## Requirements

- **PC:** Linux with GNOME on Wayland (developed on GNOME 50) and a Vulkan 1.3 GPU with dma-buf import (only tested on AMD)
- **PC build tools:** Rust, a C compiler, `glslc`, `pkg-config`, PipeWire development headers, JDK 17+, `zip`
- **Android SDK:** platform 36, build-tools 36.0.0 and NDK 27.1.12297006 (paths are set in `android/build.sh`)
- **Device:** Android 12+, arm64, a GPU with ASTC and front-buffer rendering support, USB debugging on. A USB 3 cable and port are strongly recommended.

## Build and run

```sh
android/build.sh
adb install -r android/monitor.apk
(cd host && cargo build --release)

# Open the Monitor app on the device, then:
adb forward tcp:9918 localabstract:monitor
host/target/release/monitor-host
```

Press Ctrl+C to remove the monitor. Options: `--scale 1.5` sets the desktop scale, `--port N` changes the port. Run `adb forward` again after replugging the cable.

`tools/testpattern.py scroll|type|still [seconds]` shows test content on the virtual monitor.

## Known limitations

- Windows jump to the main monitor when the device rotates or folds.
- Front-buffer drawing can tear during fast motion.
- Stylus pressure and tilt are not supported yet.
- The connection has no authentication: any app on the device can connect to the app's local socket.
- It uses GNOME's private Mutter D-Bus interfaces, which can change between releases.

## Layout

- `host/`: PC side (Rust, with a small C PipeWire client and the encoder shader)
- `android/`: device app (Java and C++, built without Gradle)
- `tools/`: test content
- `bench/`: the standalone encoder and USB link benchmarks used to choose the design. For `bench/astc-encode`, first run `glslc --target-env=vulkan1.3 -O shaders/astc.comp -o shaders/astc.spv`.
