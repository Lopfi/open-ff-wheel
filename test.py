import time
import odrivetool
odrv0.axis0.controller.input_vel = 3
odrv0.axis0.requested_state = AXIS_STATE_SENSORLESS_CONTROL
for _ in range(50):
    v = odrv0.axis0.sensorless_estimator.vel_estimate / (2 * 3.1416 * 15)
    iq = odrv0.axis0.motor.current_control.Iq_measured
    print(f"{v:6.2f} turns/s   {iq:6.2f} A")
    time.sleep(0.1)
odrv0.axis0.requested_state = AXIS_STATE_IDLE