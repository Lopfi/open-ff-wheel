# Ferrowheel — Implementation Plan

Work top to bottom. Every phase ends with a **✅ Done when** criterion — don't move on until it's met.
Tick boxes as you go (`- [x]`). 🧪 = code written and building, but not yet run on hardware. Items marked **⚠️** are safety-relevant; items marked **🔍** need verification against the schematic or datasheet before you rely on them.

---

## Decision log

Record decisions here as you make them, so contributors know *why*.

| # | Decision | Options | Chosen | Date |
|---|---|---|---|---|
| D1 | Project licence | MIT/Apache-2.0 · GPL-3.0 | MIT (see `LICENSE`) | 2026-12-03 |
| D2 | Concurrency model | Embassy + raw ISRs · RTIC 2 · mixed | Embassy + raw ISRs (proposed) | |
| D3 | PWM frequency / current loop rate | 16 / 20 / 24 kHz | 20 kHz (proposed, `power_stage::PWM_HZ`) | |
| D4 | FFB loop rate | 1 / 2 / 4 kHz | 2 kHz (proposed, `control::RATE_HZ`) | |
| D5 | USB VID/PID | pid.codes · own | open — placeholder 1209:0001 (pid.codes test PID) in `protocol::usb` | |
| D6 | App ⇄ device transport | vendor bulk + postcard-rpc · vendor HID | vendor bulk + postcard-rpc wire format, own no_std dispatcher | 2026-12-03 |
| D7 | GUI toolkit | egui · Slint · Tauri | egui (proposed) | |
| D8 | CAN extension protocol | own · OpenFFBoard-compatible · CANopen-lite | | |
| D9 | embassy-time driver timer | TIM2 · TIM3 · TIM4 · TIM5 | TIM4 (proposed). TIM2 drives the brake resistor, TIM3 the ABZ header, TIM1 the motor | |
| D10 | Board crates vs. host workspace | one workspace · separate | Separate: `boards/*` are excluded from the root workspace and have their own, so `cargo test` at the root stays host-only | 2026-12-03 |

---

## Phase 0 — Groundwork

**Hardware & documentation**
- [ ] Buy: XDrive Mini (ideally 2 — one to brick), SWD probe, current-limited bench PSU (≥ 24 V, adjustable current limit), small gimbal/BLDC test motor, the included brake resistor, a few GH1.25 cables
- [ ] ⚠️ Dump and back up the stock firmware (`probe-rs read` or `dfu-util -U`) before writing anything
- [x] Find the MKS XDrive Mini schematic (Makerbase GitHub) and save it to `docs/hardware/` → saved in `docs/schematics/`
- [ ] 🔍 Create `docs/hardware/xdrive-mini-pinmap.md` and cross-check every pin against: the schematic, ODrive v3.6 `board.h`, and SimpleFOC `mks_xdrive_mini_firmware` → document created from the schematic. Cross-check against `board.h` / SimpleFOC still to do.
  - [x] PWM timer + 6 gate pins (high/low side per phase), dead-time requirement of DRV8301 (DTC = 18 kΩ, exact dead time 🔍)
  - [x] DRV8301: SPI bus, chip select, EN_GATE, nFAULT, nOCTW (nOCTW and PWRGD are **not connected**)
  - [x] AS5047P: SPI bus (shared with DRV8301?), chip select (yes, shared SPI3; CS = PA15 through an RC filter)
  - [x] Current sense ADC channels (phase B and C), shunt value, amplifier gain options
  - [x] Vbus divider ratio + ADC channel, FET thermistor + ADC channel
  - [x] Brake resistor output pin + timer
  - [x] CAN RX/TX (expected PB8/PB9), USB D+/D−, LEDs, BOOT/RESET, free GPIOs (**no MCU-controlled LED** on the board)
- [ ] Read: DRV8301 datasheet (SPI registers, gain, OC protection), AS5047P datasheet (SPI frame, ANGLECOM, DAEC, error flags), STM32F405 reference manual chapters on TIM1/TIM8 (advanced timers), ADC injected conversions, bxCAN, flash sectors
- [ ] Read: USB HID PID 1.0 spec + OpenFFBoard's PID descriptor and `HidFFB` implementation

**Repository & tooling**
- [x] Create Cargo workspace with the layout from README (empty crates are fine)
- [x] `rust-toolchain.toml` pinning a stable toolchain + `thumbv7em-none-eabihf` target
- [x] `boards/mks-xdrive-mini`: `memory.x` (1 MB flash, 128 KB SRAM + 64 KB CCM), `.cargo/config.toml` with `probe-rs run --chip STM32F405RGTx` runner, `flip-link`
- [ ] 🧪 `defmt` + `defmt-rtt` + `panic-probe` working
- [x] CI (GitHub Actions): `cargo fmt --check`, `cargo clippy`, host tests, cross-build every board crate (`.github/workflows/ci.yml`, all steps pass locally)
- [x] Pick a licence (D1), add `LICENSE`, `CONTRIBUTING.md`

**✅ Done when:** LED blinks (no user LED, so use the heartbeat on GPIO_3 / PA2), clocks are at 168 MHz (verify with a timer + defmt timestamp), CI is green, pin map document is complete.

---

## Phase 1 — Board bring-up (no motor current yet)

**Clocks & basics**
- [ ] 🧪 HSE 8 MHz → PLL → 168 MHz SYSCLK, 48 MHz USB clock 🔍 (check crystal frequency). Crystal X1 is 8 MHz per the schematic. Firmware logs SYSCLK measured via DWT at boot.
- [ ] 🧪 Independent watchdog (IWDG) running, fed from main loop ⚠️
- [ ] 🧪 defmt timestamps from a free-running timer (embassy-time on TIM4, `defmt-timestamp-uptime`)

**ADC — slow channels**
- [ ] 🧪 Read Vbus and convert to volts; compare with multimeter (conversion in `sensors::analog`, host-tested; sampled with ADC1 injected in the FOC ISR)
- [ ] 🧪 Read FET thermistor and convert to °C (thermistor curve in `docs/`) (β-equation in `sensors::analog::NtcDivider`; β is a 🔍 guess)

**DRV8301**
- [x] SPI driver in `boards/…/drv8301.rs` implementing `drive_hal::GateDriver` → `crates/sensors/src/drv8301.rs`, host-tested against a behavioural model
- [ ] 🧪 Toggle EN_GATE, read status registers, write control registers (current-sense gain, OC mode/threshold) (gain 40, latched OC shutdown at code 14; wired in `main.rs`)
- [x] Read back and verify written config (`Drv8301::verify_config`)
- [ ] 🧪 Handle nFAULT pin as EXTI interrupt → log fault ⚠️ (`gate.rs`: disables TIM1 outputs immediately, classifies via SPI, feeds the supervisor)

**AS5047P**
- [x] SPI driver implementing `drive_hal::AngleSensor` (in a reusable crate `crates/sensors/as5047`?) → `crates/sensors/src/as5047.rs`
- [x] Read ANGLECOM, check parity bit and error flag, read DIAAGC for magnet field strength (host-tested)
- [ ] Rotate the shaft by hand → angle changes smoothly over 0..16383
- [ ] Measure SPI transaction time (target: < 2 µs with DMA)
- [ ] 🔍 Confirm SPI mode/clock works for both DRV8301 and AS5047P on the shared bus (both mode 1 per datasheets; shared bus with CS settle delays in `spi_bus.rs`, 5.25 MHz)

**USB smoke test**
- [ ] 🧪 `embassy-usb` CDC-ACM echo device enumerates on PC (will be replaced later) → skipped; the real composite device (HID + vendor) is implemented instead

**✅ Done when:** a defmt log shows Vbus, temperature, encoder angle and DRV8301 status at 10 Hz, and the device enumerates on USB.

---

## Phase 2 — `drive-hal` traits and host-side foundations

Do this *before* writing control code, so the board crate stays thin.

- [x] Define traits in `crates/drive-hal`:
  - [x] `PwmStage` — set three duties (0..1), enable/disable (all low-side off / high-Z), max duty
  - [x] `CurrentSensor` — latest phase currents (A), offset calibration hook
  - [x] `AngleSensor` — raw mechanical angle + validity/error
  - [x] `GateDriver` — init, enable, fault status
  - [x] `BusMonitor` — Vbus, temperatures
  - [x] `BrakeChopper` — set duty
  - [x] `ConfigStore` — load/save blob
  - [x] `Clock` / timestamps
- [x] `sim/`: motor model (R, L, λ/Kt, pole pairs, cogging) + rigid wheel (inertia, viscous + Coulomb friction) + implementations of the drive-hal traits against it
- [x] Unit test harness running `foc-core` against `sim` (`sim/tests/foc_against_sim.rs`: open-loop pole-pair/direction detection, closed-loop torque in both directions, inverted sensor with offset, no windup at the voltage limit)

**✅ Done when:** a dummy controller can be run against the simulated motor on the host in `cargo test`. ✅ **Met.**

---

## Phase 3 — Open-loop spin ⚠️

Bench PSU at 12–24 V, current limit ~1 A, **small motor**, brake resistor connected.

- [ ] 🧪 Configure advanced timer: center-aligned PWM, complementary outputs, dead time per DRV8301, break input / safe state on fault (`power_stage.rs`; no break input available: BKIN pins are used for EN_GATE/VBUS, so faults disable MOE in software)
- [ ] 🧪 Implement `PwmStage` for the board
- [x] `foc-core`: inverse Park + SVPWM (host-tested first)
- [x] Open-loop voltage-mode rotation: ramp electrical angle at fixed small Vq (`foc_core::OpenLoop`, sim-tested)
- [x] Compare commanded electrical angle with encoder angle → determine **pole pairs** and **direction** (part of the encoder calibration, sim-tested)
- [ ] 🧪 Emergency stop: any fault/timeout → `PwmStage::disable()` ⚠️ (supervisor → `foc::set_output_allowed(false)`; brake hard-OV and nFAULT disable MOE directly)

**✅ Done when:** the motor spins smoothly open-loop in both directions and the measured pole-pair count matches the motor spec.

---

## Phase 4 — Closed-loop FOC (torque mode)

**Current sensing**
- [ ] 🧪 Trigger ADC injected conversion from the PWM timer at the counter peak (low-side shunts → sample when low FETs are on)
- [ ] 🧪 ADC injected end-of-conversion interrupt as **highest-priority** ISR (`foc.rs`)
- [x] Current offset calibration at startup with gates disabled (`Command::CalibrateCurrentOffsets`, sim-tested)
- [x] Convert ADC counts → amps using shunt value + amplifier gain; reconstruct phase A = −(B + C) (`sensors::analog::ShuntAmp`)
- [ ] 🧪 Trigger encoder SPI read (DMA) so the angle is fresh at ISR time; extrapolate angle to PWM update instant (pipelined blocking read in the ISR instead of DMA; one-period age compensated with velocity, sim-tested)

**Control loop (`foc-core`, host-tested first)**
- [x] Clarke + Park transforms
- [x] d/q PI current controllers with anti-windup and voltage-circle limiting (`foc_core::CurrentLoop`, host-tested)
- [ ] Decoupling feed-forward (optional, later)
- [ ] Measure ISR execution time with a GPIO toggle on the scope (target < 30 % of PWM period) (DWT cycle count is reported as `isr_cycles` in the FOC telemetry)

**Calibration routines**
- [x] Phase resistance measurement (DC voltage, measure current) (sim-tested, ±3 %)
- [x] Phase inductance measurement (voltage steps, measure di/dt) (sim-tested, ±5 %; 🔍 sample timing on hardware)
- [x] Auto-tune PI gains from R, L and desired bandwidth (ODrive approach) (`pi::current_loop_gains`, `CurrentLoop::tuned`)
- [x] Encoder electrical offset calibration (lock rotor to known electrical angle, sweep both directions, average) (also detects direction + pole pairs; sim-tested)
- [x] Store calibration results (RAM for now) (`MotorController` keeps them)

**Brake chopper ⚠️**
- [x] Vbus overvoltage threshold → brake resistor PWM proportional to overshoot (`safety::BrakeController`, runs in the FOC ISR; TIM2 driver 🧪)
- [x] Hard overvoltage → disable gates
- [ ] Test: spin motor by hand quickly with torque = 0 → bus voltage stays bounded

**Velocity / position estimation**
- [x] Multi-turn position tracking (unwrap single-turn angle) (`PositionTracker`, integer turns + fraction, no precision loss)
- [ ] PLL velocity estimator (ODrive-style) — tune for low noise at low speed (implemented and host-tested as `PllEstimator`; tuning on hardware still open)

**✅ Done when:** commanded Iq produces proportional, quiet, ripple-free torque in both directions; Id ≈ 0; spinning the motor by hand does not trip faults; ISR budget is measured and documented.

---

## Phase 5 — Safety core (`crates/safety`) ⚠️

- [x] State machine: `Boot → Idle → Calibrating → Armed → Running → Fault`
- [x] No torque unless `Armed`; arming ramps torque limit from 0 over ~0.5 s
- [x] Fault sources (logic, host-tested; board wiring 🧪): DRV8301 nFAULT/nOCTW, overcurrent (software), over/under-voltage, overtemperature (with derating before tripping), encoder error/parity/magnet strength, ISR overrun, watchdog, velocity runaway
- [x] Host timeout: no USB traffic for N ms → fade torque to 0
- [x] Fault latching + fault log (ring buffer, persisted later)
- [x] Unit tests for every transition in the state machine (42 tests)

**✅ Done when:** every fault source has been triggered deliberately on the bench and reaches a safe state.

---

## Phase 6 — USB HID wheel (input only)

- [ ] Obtain VID/PID (D5)
- [x] `crates/hid-pid`: gamepad descriptor — steering axis (16-bit), spare axes for future extensions, buttons
- [x] Steering axis from multi-turn position, scaled to configurable rotation range (e.g. 900°)
- [x] Center offset (set via command), clamp outside range (boot assumes the wheel is within ±180° of center; single-turn encoder)
- [ ] 🧪 1 kHz input reports (bInterval = 1)
- [ ] Verify in Windows `joy.cpl`, Linux `evtest`

**✅ Done when:** the wheel shows up as a game controller and the axis tracks the motor shaft accurately at 1 kHz.

---

## Phase 7 — Force feedback (HID PID) ⭐ core feature

**Descriptor & reports (`crates/hid-pid`)**
- [x] Full PID descriptor (use OpenFFBoard's as reference); host tests that parse the descriptor (byte-identical to OpenFFBoard's 16-bit variant minus vendor reports)
- [x] Output reports: Set Effect, Set Envelope, Set Condition, Set Periodic, Set Constant Force, Set Ramp Force, Effect Operation, Block Free, Device Control, Device Gain
- [x] Feature reports: Create New Effect → **PID Block Load** (GET_FEATURE), **PID Pool** (GET_FEATURE)
- [x] Input report: PID State (device paused, actuators enabled, effect playing)
- [ ] Bump PID during development when the descriptor changes (Windows caches descriptors)

**Effect engine (`crates/ffb-core`, fully host-tested)**
- [x] Fixed effect pool (e.g. 32–40 slots), allocation/free
- [x] Timing: start delay, duration, infinite duration, loop count, sample period
- [x] Device gain + per-effect gain
- [x] Constant force (do first — most sims use it)
- [x] Ramp
- [x] Periodic: sine, square, triangle, sawtooth up/down — with magnitude, offset, phase, period
- [x] Envelope (attack/fade level and time)
- [x] Conditions: spring, damper, inertia, friction — center, dead band, ± coefficient, ± saturation
- [x] Device control: enable/disable actuators, stop all, reset, pause/continue
- [x] Direction handling for a single-axis device

**Local (firmware-side) effects**
- [x] Software endstops beyond rotation range (stiff spring + damping) ⚠️ (end-to-end sim test found and fixed an undamped rebound when the spring saturates)
- [x] Idle spring (when no game is running), user damper, friction, inertia
- [x] Per-effect-type gain sliders (constant, periodic, spring, damper, …)
- [x] Output filtering: low-pass / notch biquads, slew rate limit on torque
- [x] Torque → Iq conversion using Kt; global max torque limit ⚠️

**Testing**
- [ ] Windows: DirectX `fedit` / FFB test tools — exercise every effect type
- [ ] Linux: `fftest`; check current state of `hid-pidff` / universal-pidff quirks
- [ ] Games: at least one DirectInput sim (e.g. Assetto Corsa), one with heavy condition effects, one under Proton
- [x] Record per-effect contribution in telemetry for debugging

**✅ Done when:** you can drive a full race in at least two sims with correct FFB direction, no oscillation, and endstops working.

---

## Phase 8 — Configuration protocol & persistent settings

**Protocol (`crates/protocol`)**
- [ ] 🧪 Composite USB device: HID interface + vendor bulk interface with MS OS 2.0 descriptors (WinUSB auto-binding) (`usb.rs`; own dispatcher `protocol::server` instead of postcard-rpc's embassy server, which targets older embassy versions)
- [x] `postcard-rpc` endpoints: device info/version, get/set parameter, save, load defaults, arm/disarm, start calibration, recenter, reboot to DFU, fault log read
- [x] Telemetry topics: low-rate status (10–50 Hz) and high-rate scope stream (selectable channels, decimation)
- [x] Protocol version field + compatibility check

**Storage**
- [ ] 🧪 `ConfigStore` on a dedicated flash sector using `sequential-storage` (`storage.rs`, sectors 10–11)
- [x] Versioned settings struct with migrations (`protocol::storage`, CRC-32)
- [x] ⚠️ Only allow erase/write while disarmed (flash erase stalls the CPU), *or* relocate FOC ISR + vector table to SRAM — pick one and document it → **only while disarmed** (`storage.rs` refuses otherwise)
- [x] Persist motor calibration (pole pairs, R, L, encoder offset, direction) (written into `Settings`; saved with *Save*)

**Firmware update**
- [ ] 🧪 "Reboot to DFU" command (jump to STM32 system memory bootloader) (`dfu.rs`)

**✅ Done when:** settings survive power cycles, and a host CLI in `tools/` can read/write every parameter and stream telemetry.

---

## Phase 9 — Companion app MVP (`app/`)

- [x] egui/eframe skeleton; device discovery + connect via `nusb`; version check (`--demo` runs against a simulated device; real USB 🧪)
- [x] **Dashboard:** status, faults, Vbus, temps, position, torque, armed state, big E-STOP button
- [x] **Wheel settings:** rotation range, max torque, overall gain, per-effect gains, endstop stiffness, idle spring/damper/friction/inertia, filters
- [x] **Motor setup wizard:** pole pairs, R/L measurement, encoder calibration, direction check, recenter
- [x] **Live scope:** select channels (Id, Iq, Vbus, temp, position, velocity, per-effect contributions), pause, zoom, CSV export
- [ ] **Effect inspector:** live list of PID effects the game has created/playing with parameters (stand-in: live per-effect contribution bars; a full list needs a new endpoint)
- [x] **Fault log** viewer
- [x] **Profiles:** save/load to file, per-game profiles
- [ ] **Firmware update:** reboot to DFU + flash `.bin` (Rust DFU crate) (works via `dfu-util` if installed; native Rust DFU still open)
- [ ] Packaging: Windows installer/zip, Linux AppImage, udev rules file (udev rules + `packaging/README.md`; release workflow zips binaries; no installer/AppImage yet)

**✅ Done when:** a new user can flash, calibrate and configure a wheel without touching a terminal.

---

## Phase 10 — Feel & quality

- [x] Anticogging calibration (sweep, build torque lookup table, feed-forward) — big improvement for hoverboard motors (sim: 22× less torque ripple; table not yet persisted to flash)
- [ ] Torque ripple / encoder nonlinearity compensation
- [ ] Field weakening (optional, for fast spins)
- [ ] Current-loop step-response tool in the app (firmware routine + sim test done: τ ≈ 1/bandwidth; protocol endpoint + app UI open)
- [ ] FFB latency measurement (e.g. Wheel Check-style test)
- [x] Thermal model for sustained high torque (I²R first-order model feeds motor-temperature derating when no sensor is fitted)
- [ ] Direct telemetry/API FFB path (optional, later)

---

## Phase 11 — CAN extensions

Run CAN at a low priority — it must never delay FOC or FFB.

**Firmware (main board)**
- [ ] 🔍 Verify onboard CAN transceiver + termination on XDrive Mini
- [ ] bxCAN driver via embassy at 1 Mbit/s, hardware filters for extension IDs only
- [ ] Decide protocol (D8) — study OpenFFBoard's "CAN Remote Analog/Digital" format first

**Protocol (`crates/can-ext`)**
- [ ] ID scheme: node ID + message type
- [ ] Heartbeat + discovery (node announces device class, version, axis/button count)
- [ ] Device classes: pedals (3× 16-bit axes), handbrake (1 axis), H-pattern shifter (gear or X/Y), sequential shifter, button box
- [ ] Node timeout → axes return to safe defaults
- [ ] Map extension axes/buttons into the HID gamepad report (descriptor already has spare axes from Phase 6)
- [ ] Configuration of extensions through the app (calibration min/max, curves, dead zones)

**Reference extension node**
- [ ] Rust firmware for a cheap MCU + CAN transceiver (e.g. ESP32 with TWAI via `esp-hal`, or an STM32 with built-in CAN)
- [ ] Example: load-cell pedal set using HX711 → CAN

**Tooling**
- [ ] CAN monitor tab in the app
- [ ] Measure CPU load impact on FOC ISR jitter with CAN saturated

**✅ Done when:** a pedal node plugged into the CAN port appears as extra axes in `joy.cpl`, with no measurable change to FOC timing.

---

## Phase 12 — Portability

- [ ] `boards/odrive-v36`: same MCU; external SPI encoder (AS5047/AS5048) and ABZ incremental encoder support; select one axis (or both later)
- [ ] ODESC / MKS XDrive (full-size) variants
- [ ] One board on a **different MCU family** (e.g. STM32G4-based ESC) — this is the real test of `drive-hal`
- [ ] Board-specific code < ~1000 lines per board (rule of thumb) (XDrive Mini: ~1300 code lines, about half generic STM32 glue that should move to a shared crate with the second board)
- [x] Docs: "How to port Ferrowheel to a new board" → `docs/porting.md`

**✅ Done when:** at least two MCU families build in CI and run the same `foc-core` / `ffb-core` unchanged.

---

## Phase 13 — Release & community

- [x] User documentation: wiring, flashing, first setup, troubleshooting → `docs/user-guide.md` (to be verified during bring-up)
- [x] Tagged releases with prebuilt firmware binaries + app builds (CI) (`.github/workflows/release.yml`, not run yet)
- [ ] Hardware compatibility list maintained by the community
- [x] Issue templates: bug report (firmware version, board, motor, logs), game compatibility report
- [ ] Discord/Matrix or GitHub Discussions

---

## Ongoing checklist (every phase)

- [x] New logic lands in a `no_std` crate with host tests, not in the board crate (`wheel` + `foc_core::MotorController` hold all control logic; whole stack runs end to end on `sim`)
- [ ] Measure ISR timing after any change to the hot path
- [ ] Update `docs/` when hardware facts are confirmed
- [ ] Keep `protocol` changes versioned
- [ ] Re-run the fault injection tests from Phase 5 before every release ⚠️