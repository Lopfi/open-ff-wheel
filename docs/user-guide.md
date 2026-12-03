# Open-FF-Wheel user guide

> ⚠️ **Status: pre-release.** The firmware builds and is tested in simulation, but has **not yet been run on real hardware**. Until the bring-up phases in PLAN.md are complete, this guide describes the intended procedure, and only developers with a current-limited bench supply should try it.

## What you need

- MKS XDrive Mini (STM32F405, onboard AS5047P encoder and DRV8301)
- A BLDC/PMSM motor, e.g. a hoverboard hub motor, with the encoder magnet centred on the shaft (diametrically magnetised, 1–3 mm air gap to the AS5047P)
- Power supply 12–48 V (≤ 56 V absolute maximum)
- **The brake resistor that comes with the board — always connected**
- USB-C cable
- For flashing without a debug probe: `dfu-util`

## Wiring

1. Motor phases to the three motor terminals (order doesn't matter: calibration detects the direction).
2. Brake resistor to the AUX / brake terminals.
3. Power supply to the DC input. **Use a current-limited bench supply for the first power-up.**
4. USB-C to the PC.

Keep hands off the wheel while flashing, calibrating or changing settings. Have a power switch within reach.

## Flashing

**Over USB (no probe):**

1. Hold the BOOT button, tap RESET, release BOOT. The board enumerates as "STM32 BOOTLOADER".
2. `dfu-util -a 0 -s 0x08000000:leave -D ffwheel-mks-xdrive-mini.bin`

Later updates: use *Firmware → Reboot to DFU* in the app (or `ffwheel dfu`), then flash as above.

**With an SWD probe:** `cd boards/mks-xdrive-mini && cargo run --release`.

On Linux, install `packaging/linux/99-ffwheel.rules` into `/etc/udev/rules.d/` so the app can access the device without root.

## First setup

In the companion app (`ffwheel-app`), or with the CLI (`ffwheel`):

1. **Connect.** The status should show *Idle* and the bus voltage.
2. **Motor setup wizard** / `ffwheel calibrate all`:
   - measures phase resistance and inductance,
   - **turns the motor slowly back and forth** to find the encoder offset, direction and pole pairs.

   The wheel must be free to turn. Check that the detected pole pairs match your motor (hoverboard motors: usually 15).
3. **Center the wheel** physically and press *Recenter* / `ffwheel recenter`.
4. Set the **rotation range** (e.g. 900°) and **max torque** (start low, e.g. 2 N·m).
5. **Save to flash** / `ffwheel save`.
6. **Arm** / `ffwheel arm`. Torque ramps in over 0.5 s.

At power-on the wheel must be within ±180° of center. The encoder is single-turn, so the firmware can't tell which revolution it is in after a reboot.

## Using it in games

The wheel appears as a standard DirectInput force-feedback game controller ("Open-FF-Wheel direct drive"). No driver is needed. Check it in `joy.cpl` (Windows) or with `evtest` / `fftest` (Linux).

## Troubleshooting

| Symptom | Likely cause / fix |
|---|---|
| Status stays *Boot* | Current-sense offset measurement didn't finish. Check the 12–48 V supply and the defmt log. |
| `not_calibrated` | Run the motor setup wizard. |
| Calibration fails with "open circuit" | A phase is not connected, or the current scaling is wrong. |
| Calibration fails with "pole pair mismatch" | Magnet off-centre or slipping, wheel blocked during the sweep, or a load too heavy for the calibration current. |
| `encoder` fault | Magnet missing or misaligned, or air gap wrong. |
| `undervoltage` / `overvoltage` | Supply outside the configured limits. On overvoltage while back-driving, check the brake resistor. |
| `fet_overtemp` | Torque is derated from 80 °C and trips at 100 °C. Improve cooling or lower max torque. |
| `host_timeout` | The PC stopped talking to the wheel. Torque fades out and comes back when traffic resumes. |
| `watchdog` | The firmware hung and was reset. Please report it with the fault log (`ffwheel faults`). |
| FFB direction reversed in a game | Check the game's invert option first, then report it with the game compatibility template. |

Please report problems using the GitHub issue templates.
