# Troubleshooting

Start with the **Dashboard**: it shows the state and the active fault flags. The **Fault log** (`ffwheel faults`) lists past faults with the time and the measured value.

To clear faults, fix the cause and press **Clear faults**. Clearing only works once the condition is gone, and it never re-arms the wheel.

## The wheel / device

| Symptom | Likely cause | What to do |
|---|---|---|
| App finds no device | USB cable is power-only, or Linux permissions | Try another cable; install the udev rule ([Flashing](flashing.md#linux-permissions)) |
| App says protocol incompatible | App and firmware versions don't match | Update the firmware from the **Firmware** screen |
| State stays *Boot* | Current-sensor offset measurement didn't finish | Check the DC supply is on (12–48 V). With a probe, check the log. |
| `not_calibrated` | Motor setup not done | Run the **Motor setup wizard** ([Calibration](calibration.md)) |
| Arm is refused | Not calibrated, a fault is active, or the supply is out of range | Read the message and the fault flags |
| `settings_reset` | Stored settings unreadable (e.g. after a format change) | Re-run motor setup and save |
| `watchdog` | The firmware hung and was reset | Please report it with the fault log and firmware version |

## Fault flags

| Flag | Meaning | What to do |
|---|---|---|
| `overvoltage` | Bus above `safety.vbus_max_v` | Check the brake resistor is connected (back-driving pumps the voltage up). Check the supply voltage. |
| `undervoltage` | Bus below `safety.vbus_min_v` while running | Supply too weak or current-limited too low; cable losses |
| `overcurrent` | Phase current far above the limit | Lower gains / current bandwidth; check for a shorted phase |
| `fet_overtemp` | Board too hot (derating starts at the warning level) | Cooling, lower `max_torque_nm` |
| `motor_overtemp` | Motor too hot (measured or estimated) | Lower torque, let it cool |
| `encoder` | Repeated encoder read errors | Magnet missing, off-centre or at the wrong distance (1–3 mm) |
| `driver` | Gate driver (DRV8301) reported a fault | Short circuit, supply dip or overheating; check wiring |
| `loop_overrun` | Current loop too slow (firmware issue) | Please report it |
| `velocity_runaway` | Wheel spun far too fast | Check calibration (wrong encoder offset can make the motor run away) |
| `host_timeout` | The PC stopped talking to the wheel | Not latched: torque fades and returns when traffic resumes |
| `calibration_failed` | The last calibration step failed | See the step's notes in [Calibration](calibration.md) |

## Feel

| Symptom | What to do |
|---|---|
| FFB direction reversed in a game | Check the game's "invert FFB" option first. If several games are reversed, please open a game compatibility report. |
| Oscillation on straights | Add `ffb.idle_damper`; lower game strength ([FFB tuning](ffb-tuning.md)) |
| Notchy / cogging at low speed | Run anticogging ([Calibration](calibration.md)) |
| Buzzing | Lower `ffb.lowpass_hz`, or use the notch filter |
| Wheel off-center after power-up | It was more than 180° from center at power-up; turn it to center before switching on, or recenter |
| Endstop in the wrong place | Same as above, then recenter and save |

## Getting help

Open an issue using the **Bug report** or **Game compatibility report** template. Include the firmware version (`ffwheel info`), the board and motor, the fault log, and what you did.
