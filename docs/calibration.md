# Motor setup and calibration

The firmware has to learn a few things about your motor before it can produce smooth, correct torque. The **Motor setup wizard** in the app runs everything in order. Each step can also be run on its own with `ffwheel calibrate <step>`.

> ⚠️ Calibration drives current through the motor and **turns the wheel by itself**. Keep hands off, make sure the wheel can turn freely, and keep the brake resistor connected. See [Safety](safety.md).

## Before you start

- Wheel disarmed, no faults (clear them first).
- Set **pole pairs** if you know them (hoverboard motors: usually 15). The encoder step detects them anyway and reports a mismatch.
- Set **`motor.current_limit_a`** to something sensible for your motor and supply. The calibration current is half of it, at most 5 A.

## The steps

### 1. Current sensor offsets (automatic)

Runs at every power-up with the power stage off. It measures the amplifier zero points so that "no current" reads as 0 A. Nothing to do; the wheel leaves the *Boot* state when it's finished.

### 2. Phase resistance (`ffwheel calibrate resistance`)

Drives a steady current through the motor and measures the voltage needed for it. The motor doesn't turn, but may twitch once. It takes about 1 s.

*Fails with "open circuit"* if a phase isn't connected or the current never reaches the target.

### 3. Phase inductance (`ffwheel calibrate inductance`)

Applies a fast alternating voltage and measures how quickly the current changes. You may hear a short whine. R and L together set the current loop gains automatically (`motor.current_bandwidth_rad_s`).

### 4. Encoder (`ffwheel calibrate encoder`)

Rotates the magnetic field slowly forward and back over several electrical turns, dragging the rotor along, and compares that with the encoder. It finds:

- **direction**: whether the encoder counts the same way as the motor turns;
- **pole pairs**: from how far the rotor moves per electrical turn;
- **offset**: where the rotor's magnetic axis is relative to the encoder zero, averaged over both directions so friction cancels out.

The wheel turns about one revolution each way. Takes about 10 s.

*Fails with "pole pair mismatch"* if the measured ratio isn't a clean integer, or differs from the configured pole pairs. That usually means the wheel was held or blocked, the magnet is slipping, or the drive current is too low for the load. *Fails with "no motion"* if the encoder didn't move at all.

### 5. Anticogging (optional, `ffwheel calibrate anticogging`)

Hoverboard motors "cog": they have preferred positions you can feel as a notchy texture when turning slowly. This step turns the wheel very slowly through one full revolution in each direction while holding it in place with a position controller. It records the torque needed at every 0.1° and later cancels it out. In simulation this reduces the cogging ripple about 20×.

- Takes **3–4 minutes**. Don't touch the wheel; the routine fails if it's held.
- Requires steps 2–4 first.
- ⚠️ The anticogging table is currently **not saved to flash**, so it has to be re-run after every power-up. Saving it is on the roadmap.

### 6. Recenter

Turn the wheel to straight-ahead and press **Recenter** (`ffwheel recenter`).

The encoder is single-turn, so after a power cycle the firmware assumes the wheel is **within ±180° of center**. Make sure it is before powering up; otherwise the wheel is off by whole turns, and the endstops are in the wrong place.

### 7. Save

**Save to flash** (`ffwheel save`) stores R, L, pole pairs, direction, offset and the center position.

## Re-calibrating

Re-run the encoder step whenever you remove or move the magnet, re-mount the motor, or swap phase wires. R and L only change with a different motor.

The firmware also contains a current-loop **step-response** test. A well-tuned loop reaches the target current in about `1 / motor.current_bandwidth_rad_s` seconds without overshoot. It isn't exposed in the app yet.
