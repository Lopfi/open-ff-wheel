# Flashing the firmware

Firmware images for every supported board are attached to each [GitHub release](https://github.com/Lopfi/open-ff-wheel/releases):

| File | Use it for |
|---|---|
| `ffwheel-<board>-<version>.bin` | USB flashing with `dfu-util` or the app |
| `ffwheel-<board>-<version>.hex` | other flashing tools (STM32CubeProgrammer, …) |
| `ffwheel-<board>-<version>.elf` | SWD probes (`probe-rs`) and debugging |
| `SHA256SUMS.txt` | checksums of all files |

Pick the file for your board. For the MKS XDrive Mini that's `ffwheel-mks-xdrive-mini-…`.

> ⚠️ Disconnect the motor power supply, or at least keep your hands off the wheel, while flashing.

## Option 1: from the app (recommended)

1. Open the **Firmware** screen.
2. If the wheel is already running Open-FF-Wheel, press **Reboot to DFU**. Otherwise put it into DFU mode by hand (below).
3. Choose the `.bin` file and press **Flash**. The app runs `dfu-util` and shows its output.
4. The board restarts with the new firmware.

The app needs `dfu-util` installed:
- Linux: from your package manager.
- Windows: from <https://dfu-util.sourceforge.net/>, placed on `PATH` or next to the app.

## Option 2: dfu-util on the command line

1. Enter DFU mode: **hold BOOT, tap RESET, release BOOT**. Or, if Open-FF-Wheel is already installed, use `ffwheel dfu`. The board shows up as *STM32 BOOTLOADER* (USB ID `0483:df11`).
2. Flash and start:

   ```sh
   dfu-util -a 0 -s 0x08000000:leave -D ffwheel-mks-xdrive-mini-<version>.bin
   ```

The STM32 ROM bootloader can't be overwritten, so a failed or interrupted flash can always be repeated. You can't brick the board this way.

## Option 3: SWD probe (developers)

With an ST-Link or a Raspberry Pi Pico running `debugprobe`:

```sh
probe-rs download --chip STM32F405RGTx ffwheel-mks-xdrive-mini-<version>.elf
# or from source, with live logs:
cd boards/mks-xdrive-mini && cargo run --release
```

Before writing anything for the first time, back up the stock firmware (`probe-rs read` or `dfu-util -U backup.bin`).

## Linux permissions

Install the udev rule so the app and `dfu-util` work without root:

```sh
sudo cp packaging/linux/99-ffwheel.rules /etc/udev/rules.d/
sudo udevadm control --reload-rules && sudo udevadm trigger
```

## Windows drivers

None needed for the wheel itself. The configuration interface uses WinUSB and is installed automatically through Microsoft OS 2.0 descriptors. If `dfu-util` can't see the bootloader, install the WinUSB driver for *STM32 BOOTLOADER* with [Zadig](https://zadig.akeo.ie/).

## After flashing

Settings are kept across firmware updates unless the settings format changes; the release notes say when it does. If the stored settings can't be read, the firmware starts with defaults and reports `settings_reset`. Run the motor setup again in that case.
