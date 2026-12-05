# Getting started

> ⚠️ **Pre-release.** The firmware is complete and tested end to end in simulation, but it has **not been run on real hardware yet**. Until the bring-up in PLAN.md is done, only developers with a current-limited bench supply should try it. Read [Safety](safety.md) first.

## What you need

- **Board:** MKS XDrive Mini (STM32F405 with onboard AS5047P encoder and DRV8301 gate driver)
- **Motor:** a BLDC/PMSM motor, e.g. a hoverboard hub motor, with a diametrically magnetised magnet centred on the shaft, 1–3 mm from the encoder chip
- **Power supply:** 12–48 V (56 V absolute maximum). For first runs, a current-limited bench supply.
- **Brake resistor:** the one that comes with the board. Always connect it.
- **USB-C cable**
- **The companion app:**
  - Windows `.exe` or installer, or the Linux AppImage, from the [releases page](https://github.com/Lopfi/open-ff-wheel/releases)
  - or from source: `cargo run --release -p ffwheel-app`

## Wiring

1. The motor phases go to the three motor terminals. The order doesn't matter: calibration detects the direction.
2. The brake resistor goes to the brake/AUX terminals.
3. The power supply goes to the DC input, through a switch you can reach.
4. USB-C goes to the PC.

## Five steps to a working wheel

1. **Flash the firmware.** See [Flashing](flashing.md).
2. **Connect.** Open the app and go to **Connection** → *Scan* → *Connect*. The dashboard should show *Idle* and your supply voltage.
3. **Motor setup.** Run the **Motor setup wizard**: resistance, inductance, encoder, optionally anticogging, then recenter and save. See [Calibration](calibration.md).
4. **Basic settings.** In **Wheel settings**, set the rotation range (e.g. 900°) and a low max torque (2–3 N·m). Then **Apply** and **Save to flash**. See [Settings reference](settings-reference.md).
5. **Arm and drive.** Press **Arm** and start a game. The wheel is a standard DirectInput force-feedback controller and needs no driver. Tune the feel with [FFB tuning](ffb-tuning.md).

The big **E-STOP** button (or the Esc key) disarms the wheel immediately.

At power-up the wheel must be **within ±180° of center**. The encoder only knows the angle within one turn.

## Without the app

Every function is also available in the `ffwheel` command-line tool:

```sh
ffwheel info                    # firmware/protocol version, board, serial
ffwheel status                  # live status stream
ffwheel calibrate all           # motor setup (the wheel turns!)
ffwheel recenter
ffwheel set wheel.rotation_range_deg 900
ffwheel save
ffwheel arm
ffwheel faults                  # fault log
ffwheel params                  # list of all settings
```

## Trying the app without hardware

`ffwheel-app --demo` runs the app against a simulated wheel. It's a good way to explore every screen first.

## More

- [Safety](safety.md)
- [Troubleshooting](troubleshooting.md)
- [MKS XDrive Mini pin map](hardware/xdrive-mini-pinmap.md)
