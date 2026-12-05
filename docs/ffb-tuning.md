# Force feedback tuning

Good force feedback is mostly about **not adding things**: let the game's forces through cleanly, and add only as much smoothing and damping as you need. Change one thing at a time. The **Live scope** and **Effect inspector** show what each part contributes.

All settings are described in the [settings reference](settings-reference.md).

## 1. Set the basics

| Setting | Start with | Notes |
|---|---|---|
| `wheel.rotation_range_deg` | 900 | Match the car in the game (many games set it per car; then use the game's soft lock or the maximum) |
| `wheel.max_torque_nm` | 2–3 N·m | Torque at 100 % force. Raise slowly. |
| `wheel.overall_gain` | 1.0 | Prefer adjusting the game's FFB strength first |
| `motor.current_limit_a` | per motor | Hard ceiling, independent of the FFB settings |

## 2. Get the game's signal clean

- In the game, turn **off** any "minimum force", "damper/friction added by the game" and "steering wheel stabilisation" first. Add them back later if you miss them.
- Avoid clipping: watch **FFB total** in the scope. If it sits at ±max torque during normal driving, lower the game's strength. Don't raise `max_torque_nm`.
- If one effect type dominates (e.g. a game's built-in centring spring, or harsh road vibration), lower its **per-effect gain** (`ffb.gain_spring`, `ffb.gain_periodic`, …).

## 3. Smoothness vs. detail

| Symptom | Try |
|---|---|
| Grainy, "sandy" feel | Lower `ffb.lowpass_hz` (400 → 200 Hz). Lower values feel smoother but less detailed. |
| Notchy at low speed | Run the anticogging calibration ([calibration](calibration.md)) |
| A buzz at one specific pitch | `ffb.notch_hz` at that frequency, `ffb.notch_q` 1–3 |
| Harsh kicks, e.g. kerbs | Lower `ffb.slew_rate_nm_per_s` |
| Wheel oscillates on straights with hands off | Add a little `ffb.idle_damper`, or lower the game's strength. Damping is what stops oscillation. |
| Feels light and floaty | A little `ffb.idle_inertia` or `ffb.idle_friction` |

## 4. Endstops

The endstop is the wall at the end of the rotation range.

- `ffb.endstop_stiffness_nm_per_deg`: how hard the wall is. Too soft and you roll deep into it; too stiff and it can chatter.
- `ffb.endstop_damping_nm_s_per_deg`: absorbs energy when you hit the wall, so the wheel doesn't bounce back. Raise it if the wheel rebounds off the stop.

A heavy wheel spinning fast into the stop carries a lot of energy, and the motor can only brake with its maximum torque, so it will overshoot somewhat. This is physics, not a bug.

## 5. Idle effects (no game running)

`ffb.idle_spring`, `ffb.idle_damper`, `ffb.idle_friction` and `ffb.idle_inertia` (0–1) are always-on firmware effects. The idle spring only acts while no game effect plays: it keeps the wheel centred in menus.

## 6. Save per game

Use **Profiles** in the app to save a settings set per game. Loading a profile keeps your motor calibration.
