# Open-FF-Wheel

> Open-source force feedback firmware for DIY direct-drive sim racing wheels, written entirely in Rust.

**Status:** 🚧 early development — not usable yet. See [PLAN.md](PLAN.md) for the roadmap.

> *"Ferrowheel" is a working title — rename freely.*

Ferrowheel turns a cheap ODrive-style motor controller into a USB force feedback steering wheel that games recognise as a standard DirectInput FFB device. It is an open alternative to closed firmwares such as FFBeast, with a strong focus on **portability across motor controller boards** and on **debuggability**.

---

## Goals

- **Pure Rust** firmware (`no_std`) and companion app (`std`).
- **First target: MKS XDrive Mini** with **no extra components** — uses the onboard AS5047P magnetic encoder, onboard DRV8301 gate driver, onboard current sensing and native USB.
- **Hardware-agnostic core.** Motor control (FOC) and the FFB effect engine are pure crates that know nothing about the MCU. Each board is a thin crate that implements a small set of HAL traits.
- **Standard USB HID PID** force feedback — works with any DirectInput game, no custom drivers.
- **Companion app** for setup, tuning, profiles, firmware updates and deep debugging (live scope, effect inspector, fault log).
- **Safety first.** Watchdog, torque limits, brake chopper, fault handling and soft-start are part of the core, not add-ons.
- **Future: CAN bus extensions** (pedals, shifters, handbrakes, button boxes) that appear as extra axes/buttons on the wheel's HID device.

## Non-goals (for now)

- Flight sticks / multi-axis joysticks (the architecture should allow it later).

---

## Supported hardware

| Board | MCU | Encoder | Status |
|---|---|---|---|
| MKS XDrive Mini | STM32F405RG | onboard AS5047P (SPI) | 🎯 first target |
| ODrive v3.6 / ODESC 3.x / MKS XDrive | STM32F405RG | external (SPI / ABZ) | planned |
| Other MCU families (e.g. STM32G4 ESC boards) | various | various | planned — proves portability |

**Motors:** 3-phase BLDC / PMSM. Hoverboard hub motors are the main DIY use case; any motor the board can drive should work.

**Required for end users:** board, motor, power supply (≤ 56 V), the **brake resistor** shipped with the board, USB-C cable.
**Additionally recommended for developers:** an SWD debug probe (ST-Link clone, or a Raspberry Pi Pico running `debugprobe`) and a current-limited bench supply.

---

## Architecture

```
            ┌──────────────── PC ────────────────┐
            │  Game (DirectInput)   Companion app │
            └───────┬──────────────────┬──────────┘
          HID gamepad + PID     vendor bulk (WinUSB, postcard-rpc)
                    │                  │
┌───────────────────▼──────────────────▼─────────────────────────┐
│ Board crate (e.g. boards/mks-xdrive-mini)                      │
│                                                                │
│  Prio 3  ADC-injected ISR @ 16–24 kHz ── foc-core              │
│          currents + encoder angle → d/q PI loops → SVPWM       │
│                     ▲ torque setpoint (lock-free)              │
│  Prio 2  FFB timer @ 2–4 kHz ─────────── ffb-core + safety     │
│          position/velocity → sum of effects → limits → torque  │
│                     ▲ effect pool / settings                   │
│  Prio 1  Embassy executor (thread mode)                        │
│          USB HID PID · config protocol · CAN · flash storage   │
└────────────────────────────────────────────────────────────────┘
```

Shared, hardware-independent crates are `no_std` **and** compile on the host, so control and effect logic is unit-tested and simulated on a PC (`sim/`) before it ever touches a motor.

## Repository layout

```
crates/
  foc-core/      Clarke/Park, SVPWM, current PI loops, observers, calibration
  ffb-core/      HID PID effect engine, local effects (endstops, damper, friction, inertia), filters
  hid-pid/       USB HID descriptors and PID report parsing
  drive-hal/     Traits: PwmStage, CurrentSensor, AngleSensor, GateDriver, BusMonitor, BrakeChopper, ConfigStore
  protocol/      Config + telemetry messages shared by firmware and app (postcard, versioned)
  safety/        Fault state machine, limits, arming, watchdog policy
  can-ext/       CAN extension protocol (shared with extension node firmware)
  sensors/       DRV8301 + AS5047P drivers, ADC conversions (embedded-hal)
  wheel/         Board-independent application: settings, safety, calibration sequencing, FFB → torque
boards/
  mks-xdrive-mini/   First board target (binary)
  odrive-v36/        Planned
sim/             Motor + wheel plant model for host-side testing
app/             Companion app (egui)
tools/           CLI helpers, scripted hardware tests
docs/            Hardware notes, pin maps, protocol specs
```

## Key technology choices

| Area | Choice | Why |
|---|---|---|
| Async runtime / HAL | [Embassy](https://embassy.dev) (`embassy-stm32`, `embassy-usb`) | Mature STM32F4 support incl. USB OTG FS and bxCAN |
| Hard real-time loops | raw interrupts with fixed priorities | Deterministic FOC timing, no async in the hot path |
| Math | `f32` (Cortex-M4F has an FPU) | Simpler and fast enough; no fixed-point needed |
| Logging / debug | `defmt` + RTT via `probe-rs` | Near-zero-cost logging |
| Settings storage | `sequential-storage` on a dedicated flash sector | Wear levelling, power-loss safe |
| Host ⇄ device protocol | `postcard-rpc` over vendor bulk interface, MS OS 2.0 descriptors | Typed, shared message types; driverless on Windows |
| Host USB | `nusb` | Pure Rust, cross-platform |
| Companion app GUI | `egui` / `eframe` + `egui_plot` | Fast live plotting, pure Rust, cross-platform |
| Firmware update | STM32 ROM DFU bootloader | No custom bootloader needed, unbrickable |

---

## Getting started (development)

> ⚠️ The firmware is complete enough to build and is tested end to end in simulation, but it has **not been run on hardware yet**. Follow PLAN.md for bring-up.
> Pin map: [docs/hardware/xdrive-mini-pinmap.md](docs/hardware/xdrive-mini-pinmap.md) · user guide: [docs/user-guide.md](docs/user-guide.md) · porting: [docs/porting.md](docs/porting.md).

### Toolchain

```sh
rustup target add thumbv7em-none-eabihf
cargo install probe-rs-tools --locked     # flashing + RTT logs via SWD probe
cargo install flip-link                   # stack overflow protection
# optional, for flashing over USB without a probe:
#   install dfu-util from your package manager
```

### Build & run (with SWD probe)

```sh
cd boards/mks-xdrive-mini
cargo run --release          # flashes via probe-rs and streams defmt logs
```

### Flash over USB (DFU)

1. Put the board in DFU mode (hold BOOT, tap RESET, release BOOT — check your board revision).
2. Build a binary and flash it:

```sh
cargo objcopy --release -- -O binary ferrowheel.bin
dfu-util -a 0 -s 0x08000000:leave -D ferrowheel.bin
```

### Host tests

```sh
cargo test        # host crates incl. the simulator end-to-end tests; board crates live in their own workspaces under boards/
```

---

## ⚠️ Safety

Direct-drive wheels produce enough torque to break thumbs and wrists. While developing:

- Use a **current-limited bench supply** and a **small motor** for bring-up — not a hoverboard motor at 48 V.
- **Always connect the brake resistor.** Back-driving the motor pumps energy into the DC bus and can destroy the board without it.
- Keep hands off the wheel when flashing new firmware or changing gains.
- Have a physical power cut-off within reach.

This software is provided without any warranty. You are responsible for your hardware and your safety.

---

## Prior art & references

Ferrowheel stands on the shoulders of these projects — please check them out:

- [OpenFFBoard](https://github.com/Ultrawipf/OpenFFBoard) — the reference open-source FFB firmware (C++). Best source for working HID PID descriptors and effect semantics.
- [ODrive (v3.x firmware)](https://github.com/odriverobotics/ODrive) — the board family Ferrowheel targets; reference for calibration, anticogging, brake resistor and timer/ADC sync.
- [SimpleFOC](https://github.com/simplefoc) — especially [`mks_xdrive_mini_firmware`](https://github.com/simplefoc/mks_xdrive_mini_firmware) for pin mapping and peripheral setup.
- [Fluxkit](https://gmmyung.github.io/posts/2026-03-31-fluxkit) — hardware-agnostic FOC in embedded Rust; design inspiration for `drive-hal`.
- [`foc`](https://docs.rs/foc) / [`foc-simple`](https://docs.rs/foc-simple) — Rust FOC crates.
- [OpenSourceSimWheelESP32](https://github.com/afpineda/OpenSourceSimWheelESP32) — button boxes, companion app and SimHub integration; inspiration for CAN extension nodes.
- [OpenSimwheel](https://github.com/OpenSimwheel) — early open direct-drive wheel project.
- [FFBeast docs](https://ffbeast.github.io/docs/en/) — feature reference for what users expect.
- USB HID *Physical Interface Device (PID) Class* specification v1.0 (usb.org).

## 🤖 AI disclaimer

Parts of this project were created with the help of AI tools, including this README, the implementation plan in [PLAN.md](PLAN.md), and possibly parts of the code and documentation.

- AI-generated content can contain errors. This includes wrong pin assignments, incorrect register values, wrong datasheet details and outdated information about libraries or other projects.
- **Verify all hardware-related information** (pin maps, voltages, currents, timings, register settings) against the official schematics and datasheets before relying on it. Items marked 🔍 in the plan are known to need checking.
- AI-assisted code is reviewed and tested by a human before it is merged, but treat safety-critical parts (motor control, current limits, brake chopper, fault handling) with extra care and test them yourself on the bench.
- Contributors are welcome to use AI tools, but they are responsible for understanding, testing and standing behind everything they submit. Please mention significant AI assistance in your pull request.

## Licence

Open-FF-Wheel is licensed under the [MIT License](LICENSE).

Unless you explicitly state otherwise, any contribution you submit for inclusion in this project is licensed under the MIT License as well, without any additional terms or conditions.

## Contributing

The project is in its earliest phase. Hardware reports, scope captures, pin map verifications and USB captures from games are especially welcome. Open an issue before large changes.