# Porting Open-FF-Wheel to a new board

Everything that decides *how the wheel behaves* is hardware-independent and host-tested. A board port only moves data between those crates and the peripherals. This guide uses `boards/mks-xdrive-mini` as the reference.

## What is shared and what is board code

```
                 ┌───────────────────── host-tested, no_std ─────────────────────┐
USB / app ⇄ protocol ⇄ wheel::App ⇄ safety · ffb-core · hid-pid                  │
                         │  Command / Feedback                                    │
                 foc_core::MotorController  (calibration, current loop, PLL)     │
                 └──────────────────────────┬─────────────────────────────────────┘
                                            │ drive-hal traits
                 ┌──────────────────────────▼─────────────────────────────────────┐
board crate:     PWM timer · ADC triggering · encoder SPI · gate driver · flash · │
                 USB device · interrupt priorities · pin map                     │
                 └──────────────────────────────────────────────────────────────────┘
```

| Crate | Role | Board must… |
|---|---|---|
| `drive-hal` | traits | implement `PwmStage`, `BrakeChopper`, `ConfigStore`; use or implement `AngleSensor`, `GateDriver` |
| `sensors` | DRV8301, AS5047P drivers, analog conversions | provide an `embedded-hal` `SpiDevice` + pins |
| `foc-core` | `MotorController::tick` (once per PWM period) | call it from the current-loop interrupt |
| `wheel` | `App::tick` (control loop, e.g. 2 kHz), HID PID, status, scope | call it, forward `Actions` to the motor controller |
| `protocol` | settings format, RPC dispatcher `server::dispatch` | implement `server::Handler`, move frames over USB |
| `hid-pid` | HID report descriptor | expose it on a HID interface |

## Checklist

1. **Pin map.** Write `docs/hardware/<board>-pinmap.md` from the schematic first (see the XDrive Mini one). Find: PWM timer + 6 pins, shunt amplifier outputs + ADC channels, Vbus divider, thermistors, encoder bus + CS, gate driver SPI/enable/fault, brake resistor output, USB, CAN.
2. **Crate.** Copy `boards/mks-xdrive-mini` (it has its own workspace so the root `cargo test` stays host-only). Adjust `memory.x`, the chip in `.cargo/config.toml` and the embassy chip feature.
3. **Clocks** (`board.rs`). Check the crystal frequency on the schematic.
4. **Power stage** (`power_stage.rs`):
   - centre-aligned complementary PWM with dead time, outputs off (high-Z or all low) when disabled;
   - an ADC trigger near the PWM peak if the board has low-side shunts (sample while the low FETs conduct); in-line shunts can sample anywhere;
   - the end-of-conversion interrupt at the **highest** priority runs `foc.rs`;
   - `MAX_DUTY` leaves the low side on long enough for the shunt amplifier to settle.
5. **Current scaling.** Configure `sensors::analog::ShuntAmp` (shunt Ω, gain, reference, sign). Check the sign: positive = current into the motor. The motor calibration fails with an "open circuit" error if it's wrong.
6. **Encoder.** Any `AngleSensor`. If the read is pipelined (value one period old), set `MotorConfig::angle_delay_periods = 1.0` (done by `wheel::config::motor_config`).
7. **Gate driver.** Implement `GateDriver` or reuse `sensors::drv8301`. Make sure a fault disables the PWM outputs without software involvement if the hardware allows it (timer break input). The XDrive Mini can't, see its pin map.
8. **Priorities.** Current loop > control loop > USB. Code shared between the control loop and USB must not mask the current loop (see `lock.rs`, a BASEPRI mutex).
9. **Storage.** `ConfigStore` on two flash pages/sectors. Only write while disarmed if erasing stalls the CPU, and stretch the watchdog around it (`watchdog.rs`).
10. **USB.** Vendor bulk interface **first** (interface 0, WinUSB/MS OS 2.0 descriptors, frames end with a short packet), HID interface second. Count every completed transfer as host activity (safety host timeout).
11. **CI.** Add the board to the `boards` matrix in `.github/workflows/ci.yml`.

## Bring-up order

Follow PLAN.md phases 0–4 on the new board: logging and clocks → analog readings → gate driver → encoder → open-loop spin → current loop. Before connecting a motor, check the ISR time (`isr_cycles` in the FOC telemetry; budget < 30 % of the PWM period) and scope PWM and ADC trigger.

## Keeping board crates small

The XDrive Mini crate is about 1300 lines of code. Roughly half of it (`usb.rs`, `rpc.rs`, `control.rs`, `lock.rs`, `dfu.rs`, `storage.rs`, `watchdog.rs`) is generic STM32/embassy code rather than board-specific. When a second STM32 board is added, move those into a shared `boards/common-stm32` crate. That gets each board well under the ~1000-line target in PLAN.md Phase 12.
