# Architecture (for contributors)

## Layers

```
 PC ── game (DirectInput HID PID) ─────┐      ┌── companion app / ffwheel CLI (postcard-rpc over vendor bulk)
                                       ▼      ▼
 board crate ── usb.rs ──► hid-pid reports  protocol::server::dispatch ──► rpc.rs
      │                         │                    │
      │                         ▼                    ▼
      │               wheel::App  (2 kHz control loop, priority P1)
      │                 ├─ safety::Supervisor   state machine, faults, derating, host timeout
      │                 ├─ ffb-core::Ffb        effects, endstops, filters → normalised force
      │                 ├─ calibration sequencing, settings, status, scope
      │                 └─ force → Iq  ──────────────┐ Command
      │                                              ▼
      └── foc.rs ──► foc_core::MotorController  (PWM-rate interrupt, priority P0)
                        ├─ current loop (Clarke/Park, PI, SVPWM), PLL position/velocity
                        ├─ calibration routines (offsets, R, L, encoder, anticogging, step response)
                        └─ duties ──► power stage (drive-hal traits) ──► motor
```

- **Everything above the board crate is `no_std`, allocation-free and host-tested.** The simulator (`sim/`) implements the `drive-hal` traits with a PMSM + wheel model. `crates/wheel/tests/end_to_end.rs` runs the whole stack on it, from power-on through calibration, arming and HID PID force feedback to faults.
- **Board crates** (`boards/*`) only move data: peripherals ⇄ `MotorController`, `App` ⇄ USB. See [Porting](porting.md).

## Crates

| Crate | Purpose |
|---|---|
| `drive-hal` | Hardware traits: `PwmStage`, `CurrentSensor`, `AngleSensor`, `GateDriver`, `BusMonitor`, `BrakeChopper`, `ConfigStore`, `Clock` |
| `foc-core` | Transforms, SVPWM, PI, current loop, estimators, calibration routines, anticogging, `MotorController` |
| `ffb-core` | HID PID effect engine and local effects (endstops, idle spring/damper/friction/inertia), filters |
| `hid-pid` | HID report descriptor (from OpenFFBoard) and typed report parsing/serialisation |
| `safety` | Supervisor state machine `Boot → Idle → Calibrating → Armed → Running → Fault`, fault log, brake chopper curve, thermal model |
| `sensors` | DRV8301 and AS5047P drivers (`embedded-hal` 1.0), ADC conversions |
| `protocol` | Settings (versioned, CRC-protected storage format), parameters with ranges, postcard-rpc endpoints/topics, a `no_std` request dispatcher |
| `wheel` | The board-independent application tying it all together |
| `sim` | Plant model for tests |
| `tools` | `ffwheel` CLI + shared host-side device code |
| `app` | egui companion app (with `--demo` mode) |

## Timing and priorities (MKS XDrive Mini)

| Context | Rate | Work |
|---|---|---|
| ADC interrupt (P0) | 20 kHz | currents, Vbus, encoder (pipelined SPI read), `MotorController::tick`, brake chopper |
| Control executor (P1) | 2 kHz | `App::tick`: supervisor, FFB, torque command, scope sampling; feeds the watchdog |
| Gate monitor (P1) | 20 Hz + nFAULT edge | DRV8301 status |
| USB (P2 IRQ + thread-mode tasks) | 1 kHz HID | HID reports, RPC, status/scope topics |

`App` is shared between the control loop and USB with a BASEPRI mutex that never masks the current loop (`boards/…/lock.rs`). The FOC interrupt communicates through short critical-section mailboxes.

## Conventions

- **Units:** SI (V, A, Ω, H, N·m, rad, s) inside the control code; degrees only at the user/FFB boundary.
- **Force:** normalised, 1.0 = `wheel.max_torque_nm`. Positive force pushes towards positive wheel position.
- **Positive q current** turns the wheel in the positive direction by definition; the encoder direction is handled by calibration.
- **Wire compatibility:** enums in `protocol` are append-only; bump `PROTOCOL_VERSION` / `SETTINGS_VERSION` and add a migration when layouts change.

## Testing

```sh
cargo test                                   # all host tests incl. simulator end-to-end
cargo clippy --all-targets -- -D warnings
(cd boards/mks-xdrive-mini && cargo build --release)
```
