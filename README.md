# android-usb-monitor

Use an Android phone, foldable or tablet as a low-latency touchscreen monitor for a GNOME desktop, over USB.

Instead of a video codec, frames are compressed on the PC's GPU to [ASTC](https://registry.khronos.org/DataFormat/specs/1.3/dataformat.1.3.html#ASTC), a texture format mobile GPUs draw directly. The device has no decode step, and only the parts of the screen that changed are sent.

> Early prototype. It works, but expect rough edges.

## How it works

1. The host asks GNOME for a virtual monitor with the device's exact resolution, refresh rate and a matching scale.
2. Frames arrive over PipeWire as dma-bufs. A Vulkan compute shader encodes them and flags changed tiles.
3. Changed tiles travel over USB through the local `adb` server.
4. The app uploads them as textures. Small changes are drawn straight into the visible (front) buffer, skipping Android's display queue. Large ones go through the queue, so fast motion does not tear.
5. Touches go back to GNOME as real touch events, and a pen as a pen tablet with pressure, tilt and eraser.

Small changes use 4x4 blocks (8 bits per pixel, close to lossless for text). Large changes use 6x6 blocks (3.56 bits per pixel), then are sharpened to 4x4 when motion stops.

When nearly everything changes for several frames in a row (video, games), whole frames are sent instead of separate tiles. That skips the search for changed tiles on the PC and most of the drawing work on the device.

While the picture moves, the app keeps a few of the device's processor cores awake with lowest-priority threads. Otherwise they slow down between frames, and the next large frame takes up to three times as long to arrive. This uses more battery during motion, and stops when the picture is still or the device gets warm.

Rotating or folding the device resizes the live monitor, so the picture is always 1:1 and windows stay on it.

## Measurements

Time from GNOME's frame timestamp to the device finishing drawing. The panel's own refresh (up to about 8 ms at 120 Hz) is extra. Measured on one setup: an AMD Radeon 8060S host and a Snapdragon 8 Elite Gen 5 foldable on 5 Gbps USB.

| | 2448x1848 | 1248x1972 |
|---|---|---|
| Small updates | ~2 ms | ~1.8 ms |
| Full-screen scrolling, 120 fps | ~9 ms | ~7 ms |

## Requirements

- **PC:** Linux with GNOME on Wayland (developed on GNOME 50) and a Vulkan 1.3 GPU with dma-buf import (only tested on AMD)
- **PC build tools:** Rust, a C compiler, `glslc`, `pkg-config`, development headers for PipeWire, GTK 4 and libadwaita 1.6+, JDK 17+
- **Android SDK:** platform 37.1, NDK 27.1.12297006 and CMake 3.22.1. Gradle downloads what is missing if `ANDROID_HOME` is set and the licenses are accepted.
- **Device:** Android 12+, a GPU with ASTC support (front-buffer rendering gives the lowest delay), USB debugging on. A USB 3 cable and port are strongly recommended.

## Install

```sh
(cd android && ./gradlew installRelease)
host/install.sh
```

Then log out and back in once, so GNOME loads the extension that keeps windows on the device.

`host/install.sh` builds the PC side and runs it as a systemd user service, `monitor-host`. It watches for USB devices:

- **Open the Monitor app** on a connected device and the display appears. The first time, the PC shows a pattern to draw on the device.
- **Unplug it** and the display goes away. Plug it in again and it comes back with its windows.
- **Lock it or switch apps** and the display stays for 60 seconds.
- **Go back** (Android's Back gesture or button) while the desktop is showing to open settings or disconnect.

`journalctl --user -u monitor-host -f` shows what it is doing, and `host/install.sh --uninstall` removes it.

To run it by hand, stop the service and run `host/target/release/monitor-host`. Options: `--scale 1.5` sets the desktop scale, `--grace SECONDS` changes the 60 seconds, `--stats` prints frame rates and latency.

## Pairing

Other apps on the device must not be able to show a fake desktop or receive the real one, so both sides prove who they are before anything is sent:

- The app only accepts connections from `adb`.
- The first time, a random pattern is checked with a password-authenticated key exchange (SPEKE over the 2048-bit group of RFC 3526). An impostor gets one guess per pattern and nothing to test guesses against later.
- Both sides then keep a 256-bit key, and use it to recognise each other from then on.

To pair again, use "Forget paired PCs" in the app's settings. The PC's keys are in `~/.local/share/monitor-host`. The design has not been independently reviewed, and the stream itself is not encrypted: it travels over the cable and the local `adb` server.

## Testing

| | Checks | Needs |
|---|---|---|
| `tests/windows.sh` | Windows stay through rotating, folding and hiding, and return after unplugging | GNOME |
| `tests/pairing.sh` | Pairing happens once, impostors are refused | GNOME |
| `tests/app.sh SERIAL` | The real app and pairing window, end to end. Clears the app's data. | an emulator or device |
| `tests/pen.sh` | Position, pressure, tilt, eraser. Adds a monitor to your desktop for about 10 seconds. | GNOME, `/dev/uinput` |
| `tests/whole.sh` | After full-screen motion the picture is sharp and exactly right | GNOME, `numpy` |
| `tests/tearing.sh SERIAL` | No torn pictures at full speed | a connected device, `ffmpeg` |

`windows.sh`, `pairing.sh` and `whole.sh` run in a hidden GNOME session. `tools/fakephone.py PORT` stands in for a device (connect with `monitor-host --port PORT`). `tools/testpattern.py scroll|type|still|video|freeze|frozen|flash|split [seconds]` shows test content on the virtual monitor.

## Known limitations

- Without the GNOME extension, windows that an app placed on the display itself move to the main monitor when the device changes shape, and windows do not return after unplugging.
- Pen input has only been tested with simulated events, not with a real pen.
- With "Smooth fast motion" on, large changes wait for the device's next screen refresh. Turning it off avoids that and can tear.
- It uses GNOME's private Mutter D-Bus interfaces, which can change between releases.

## Layout

- `host/`: PC side (Rust, with a small C PipeWire client, the encoder shader, the libadwaita pairing window and the GNOME extension)
- `android/`: device app (Kotlin, Compose Material 3 and C++)
- `tests/`: regression tests
- `tools/`: test content
- `bench/`: the standalone encoder and USB link benchmarks used to choose the design. For `bench/astc-encode`, first run `glslc --target-env=vulkan1.3 -O shaders/astc.comp -o shaders/astc.spv`.

## License

[BSD 3-Clause](LICENSE). The icons in `android/app/src/main/res/drawable` (Google Material Symbols) and the Gradle wrapper are under the Apache License 2.0.
