# Packaging the companion app

The companion app is the `ffwheel-app` crate in `app/`. These notes describe
how to build release binaries by hand; there is no release CI yet.

All builds use the toolchain pinned in `rust-toolchain.toml`.

## Linux

```sh
cargo build --release -p ffwheel-app      # target/release/ffwheel-app
cargo build --release -p ffwheel-tools    # target/release/ffwheel (CLI)
```

The app uses the `glow` (OpenGL) renderer and loads X11/Wayland, EGL/GL and
xkbcommon at runtime. No `-dev` packages are needed to build. At runtime the
usual desktop libraries must be present (they are on any desktop install).
File dialogs go through the XDG desktop portal (`xdg-desktop-portal` plus a
backend such as `-gtk`/`-kde`). There is no GTK dependency. If no portal is
running, type the path into the text fields next to the "Browse…" buttons.

### udev rules

Without them only root can open the device. Install
[`linux/99-ffwheel.rules`](linux/99-ffwheel.rules):

```sh
sudo cp packaging/linux/99-ffwheel.rules /etc/udev/rules.d/
sudo udevadm control --reload-rules && sudo udevadm trigger
```

The rules cover the wheel (1209:0001, a placeholder test ID) and the STM32 DFU
bootloader (0483:df11).

### AppImage

[`cargo-appimage`](https://crates.io/crates/cargo-appimage) wraps a cargo
binary into an AppImage. It needs `appimagetool` on `PATH`:

```sh
cargo install cargo-appimage
cd app
# Add an icon (icon.png) and, optionally, metadata:
#   [package.metadata.appimage]
#   auto_link = true
cargo appimage --release
```

An alternative is `linuxdeploy`. Build the release binary, then run
`linuxdeploy --appdir AppDir -e target/release/ffwheel-app -d ffwheel-app.desktop -i icon.png --output appimage`.

Build on the oldest distribution you want to support (glibc is linked
dynamically). An AppImage cannot install udev rules, so ship
`99-ffwheel.rules` next to it and tell users to install it once.

Firmware updates need `dfu-util` on `PATH` (package `dfu-util` on all major
distributions). You can bundle it in the AppDir's `usr/bin`.

## Windows

Build natively on Windows with the MSVC toolchain:

```powershell
cargo build --release -p ffwheel-app      # target\release\ffwheel-app.exe
```

You can also cross-build from Linux with
[`cargo-xwin`](https://github.com/rust-cross/cargo-xwin):
`cargo xwin build --release -p ffwheel-app --target x86_64-pc-windows-msvc`.

For distribution, make a zip with `ffwheel-app.exe`, `ffwheel.exe` (CLI) and
`dfu-util.exe` with its DLLs (from dfu-util.sourceforge.net). The app finds
`dfu-util.exe` on `PATH`; put the bundled one on `PATH` or start the app from
that folder. An installer (e.g. `cargo-wix` / WiX, or Inno Setup) can come
later.

### Drivers

- **Wheel:** the vendor bulk interface needs the WinUSB driver. If the
  firmware does not provide Microsoft OS 2.0 descriptors (automatic WinUSB
  binding), use [Zadig](https://zadig.akeo.ie/) to install WinUSB for the
  vendor interface only. Do not replace the HID interface's driver, because
  games need it.
- **DFU bootloader (0483:df11):** dfu-util also needs WinUSB. Install it with
  Zadig while the board is in DFU mode.

## macOS

This is untested. `cargo build --release -p ffwheel-app` should work.
`cargo-bundle` can produce an `.app`.

## Future work

- Native Rust DFU (no external `dfu-util`, so no extra driver step on Windows).
- CI release workflow that produces the AppImage and the Windows zip.
- Proper VID/PID (decision D5). Update `99-ffwheel.rules` when it changes.
