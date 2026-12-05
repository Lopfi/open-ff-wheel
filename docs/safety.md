# Safety

A direct-drive wheel is a powerful motor attached to your hands. A hoverboard motor can produce well over 10 N·m, enough to break a thumb or a wrist if the wheel spins unexpectedly. Read this page before powering anything up.

> ⚠️ Open-FF-Wheel is pre-release software that has **not yet been run on real hardware**. Treat every first run as an experiment.

## Before you power up

- **Brake resistor connected, always.** When the wheel is turned by hand or decelerates, the motor acts as a generator and pumps energy back into the supply. Without the brake resistor the bus voltage rises until something breaks, usually the board.
- **Current-limited bench supply for the first runs.** 12–24 V, limited to 1–2 A. Only move to the full supply after calibration and a first test at low torque.
- **Small motor first** if you're developing or bringing up a new board.
- **A physical power switch within reach**, in the DC supply line, not just USB.
- **Wheel free to turn** during calibration, with nothing attached that can hit you or the desk.

## While using it

- **Hands off** while flashing firmware, calibrating, arming, or changing gains and limits.
- Start with **low max torque** (2–3 N·m) and raise it step by step.
- The **E-STOP** button in the app (or the Esc key) disarms the wheel immediately. Disarming removes all torque; the wheel then turns freely.
- Leaving the app or unplugging USB also fades the torque out (host timeout). Don't rely on that as an emergency stop.

## What the firmware does to protect you and the hardware

| Protection | Behaviour |
|---|---|
| Arming | No torque until you arm. Torque then ramps in over 0.5 s. |
| Endstops | A stiff spring + damper beyond the rotation range, active even when no game is running. It never pushes the wheel further out. |
| Current limit | `motor.current_limit_a` is enforced in the current loop, and NaN commands are rejected. |
| Software overcurrent | Trips and latches if the measured current is far above the limit. |
| Over/undervoltage | Trips and latches. The brake resistor starts at `brake.start_v` and is fully on at `brake.full_v`; above the overvoltage limit the gates are switched off. |
| Temperature | FET temperature (measured) and motor temperature (measured or estimated with a thermal model) derate torque linearly from the warning level and trip at the maximum. |
| Gate driver faults | The DRV8301 switches off on its own short-circuit / over-temperature detection; the firmware disables the PWM outputs and latches a fault. |
| Encoder errors | Repeated read errors latch a fault, so torque is never applied with a wrong angle. |
| Velocity runaway | Trips if the wheel spins faster than any steering wheel should. |
| Control loop overrun | Latches a fault if the current loop can't keep up. |
| Host timeout | No USB traffic for `safety.host_timeout_ms` → torque fades to zero. It recovers when traffic resumes and isn't latched. |
| Watchdog | If the firmware hangs, the watchdog resets the board. A reset always starts disarmed, and the watchdog reset is reported. |

Latched faults stay active until you **Clear faults**, and clearing only works once the condition is gone. Clearing never re-arms the wheel by itself.

## If something goes wrong

1. Hit **E-STOP** or cut the power.
2. Read the **fault log** in the app (or `ffwheel faults`).
3. See [Troubleshooting](troubleshooting.md).

This software is provided without any warranty. You are responsible for your hardware and your safety.
