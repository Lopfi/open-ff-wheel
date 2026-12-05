# Settings reference

Every setting the wheel stores, as shown in the app's **Wheel settings** screen and accepted by `ffwheel set <name> <value>`.

- Changes take effect immediately, but are only kept across power cycles after **Save to flash** (`ffwheel save`).
- Settings can't be changed while the wheel is armed. Disarm first.
- The firmware rejects values outside the ranges below, and also inconsistent combinations, for example a brake start voltage above the overvoltage limit.
- Settings marked *(calibration)* are written by the motor setup wizard. You normally don't edit them by hand.

## How the most important settings interact

- **`wheel.max_torque_nm`** is the torque at 100 % force. Every force the game sends, and every local effect, is scaled to it. Start low (2–3 N·m) and raise it once everything behaves.
- **`motor.current_limit_a`** is a hard limit on the motor current, enforced in the current loop. With `motor.kt_nm_per_a` it caps the torque at `current_limit × Kt`, even when `max_torque_nm` is higher.
- **`wheel.overall_gain`** scales game effects and the idle/user effects, but **not** the endstops.
- The **per-effect gains** (`ffb.gain_*`) scale one effect type from the game. Typical uses: lower `gain_periodic` if road vibrations are too harsh, or `gain_spring` for games that add a strong centring spring.
- The **endstop** settings define the wall at the end of the rotation range. It's always active, even with no game running.
- The **idle** settings (`ffb.idle_*`) are firmware-side effects that are active all the time. The idle spring only acts when no game effect is playing.
- **Filters:** `ffb.lowpass_hz` smooths the force signal (lower = smoother but less detailed). `ffb.notch_*` can suppress one mechanical resonance. `ffb.slew_rate_nm_per_s` limits how fast the torque may change.

See [FFB tuning](ffb-tuning.md) for a step-by-step approach.

## All parameters

<!-- BEGIN GENERATED: ffwheel params --markdown -->

### `motor`

| Parameter | Type | Range | Default | Description |
|---|---|---|---|---|
| `motor.pole_pairs` | integer | 1 … 64 | 15 | Motor pole pairs. |
| `motor.resistance_ohm` | number | 0.001 … 10 | 0.1 | Phase resistance (Ω). |
| `motor.inductance_h` | number | 0.000001 … 0.1 | 0.0003 | Phase inductance (H). |
| `motor.kt_nm_per_a` | number | 0.001 … 10 | 0.5 | Torque constant (N·m/A). |
| `motor.encoder_offset_rad` | number | -6.2831855 … 6.2831855 | 0 | Electrical angle at encoder zero (rad). |
| `motor.direction_inverted` | bool | – | false | Encoder direction inverted. |
| `motor.calibrated` | bool | – | false | Motor calibration valid. |
| `motor.current_limit_a` | number | 0.1 … 60 | 10 | Phase current limit (A). |
| `motor.current_bandwidth_rad_s` | number | 100 … 20000 | 2000 | Current-loop bandwidth (rad/s). |

### `wheel`

| Parameter | Type | Range | Default | Description |
|---|---|---|---|---|
| `wheel.rotation_range_deg` | number | 90 … 3600 | 900 | Lock-to-lock rotation (°). |
| `wheel.center_offset_deg` | number | -1800 … 1800 | 0 | Center offset (°). |
| `wheel.max_torque_nm` | number | 0 … 40 | 5 | Torque at 100 % FFB (N·m). |
| `wheel.overall_gain` | number | 0 … 1 | 1 | Overall FFB gain (0–1). |

### `ffb`

| Parameter | Type | Range | Default | Description |
|---|---|---|---|---|
| `ffb.gain_constant` | number | 0 … 2 | 1 | Constant-force gain. |
| `ffb.gain_ramp` | number | 0 … 2 | 1 | Ramp gain. |
| `ffb.gain_periodic` | number | 0 … 2 | 1 | Periodic gain. |
| `ffb.gain_spring` | number | 0 … 2 | 1 | Spring gain. |
| `ffb.gain_damper` | number | 0 … 2 | 1 | Damper gain. |
| `ffb.gain_inertia` | number | 0 … 2 | 1 | Inertia gain. |
| `ffb.gain_friction` | number | 0 … 2 | 1 | Friction gain. |
| `ffb.endstop_stiffness_nm_per_deg` | number | 0 … 10 | 0.5 | Endstop stiffness (N·m/°). |
| `ffb.endstop_damping_nm_s_per_deg` | number | 0 … 1 | 0.01 | Endstop damping (N·m·s/°). |
| `ffb.idle_spring` | number | 0 … 1 | 0 | Idle spring strength (0–1). |
| `ffb.idle_damper` | number | 0 … 1 | 0.05 | Idle damper strength (0–1). |
| `ffb.idle_friction` | number | 0 … 1 | 0.02 | Idle friction strength (0–1). |
| `ffb.idle_inertia` | number | 0 … 1 | 0 | Idle inertia strength (0–1). |
| `ffb.lowpass_hz` | number | 0 … 2000 | 400 | Output low-pass cutoff (Hz, 0 = off). |
| `ffb.notch_hz` | number | 0 … 1000 | 0 | Output notch frequency (Hz, 0 = off). |
| `ffb.notch_q` | number | 0.1 … 20 | 0.7 | Output notch Q. |
| `ffb.slew_rate_nm_per_s` | number | 0 … 10000 | 0 | Torque slew limit (N·m/s, 0 = off). |

### `safety`

| Parameter | Type | Range | Default | Description |
|---|---|---|---|---|
| `safety.vbus_min_v` | number | 6 … 60 | 10 | Undervoltage trip (V). |
| `safety.vbus_max_v` | number | 10 … 62 | 56 | Overvoltage trip (V). |
| `safety.fet_temp_derate_c` | number | 20 … 125 | 80 | FET derating start (°C). |
| `safety.fet_temp_max_c` | number | 20 … 125 | 100 | FET overtemperature trip (°C). |
| `safety.motor_temp_max_c` | number | 20 … 150 | 100 | Motor overtemperature trip (°C). |
| `safety.host_timeout_ms` | integer | 0 … 60000 | 100 | Host timeout (ms, 0 = off). |

### `brake`

| Parameter | Type | Range | Default | Description |
|---|---|---|---|---|
| `brake.start_v` | number | 6 … 62 | 50 | Brake chopper start voltage (V). |
| `brake.full_v` | number | 6 … 62 | 54 | Brake chopper full-on voltage (V). |
<!-- END GENERATED -->

_The tables above are generated from the firmware's parameter metadata (`crates/protocol/src/params.rs`). To update them, run `cargo run -p ffwheel-tools -- params --markdown` and paste the output between the markers. A test fails when they are out of date._
