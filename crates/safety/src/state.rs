//! The safety state machine as a pure transition function.
//!
//! ```text
//!            BootComplete          StartCalibration
//!   Boot ───────────────▶ Idle ◀──────────────────▶ Calibrating
//!                        │  ▲    CalibrationDone /
//!                    Arm │  │    CalibrationAborted
//!                        ▼  │ Disarm
//!                      Armed ──RampComplete──▶ Running
//!                                                │ Disarm → Idle
//!   any state ──Fault──▶ Fault ──ClearFaults──▶ Idle
//! ```
//!
//! | State         | Power stage | FFB torque                         |
//! |---------------|-------------|------------------------------------|
//! | `Boot`        | off         | 0                                  |
//! | `Idle`        | off         | 0                                  |
//! | `Calibrating` | on          | 0 (calibration drives voltages)    |
//! | `Armed`       | on          | ramping 0 → 1 (arming soft-start)  |
//! | `Running`     | on          | allowed (× derating × host fade)   |
//! | `Fault`       | **off**     | 0, latched until cleared           |

/// Safety state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum State {
    /// Firmware is initialising (gate driver config, ADC offsets). Power stage off.
    Boot,
    /// Ready, power stage off.
    Idle,
    /// Encoder/motor calibration in progress. Power stage on, FFB torque 0.
    Calibrating,
    /// Power stage on, torque limit ramping from 0 to 1.
    Armed,
    /// Power stage on, full torque allowed.
    Running,
    /// A fault is latched. Power stage off until the fault is cleared.
    Fault,
}

/// Events that drive the state machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Event {
    /// Initialisation finished (`Boot → Idle`).
    BootComplete,
    /// Start calibration (`Idle → Calibrating`).
    StartCalibration,
    /// Calibration succeeded (`Calibrating → Idle`).
    CalibrationDone,
    /// Calibration aborted or failed (`Calibrating → Idle`).
    CalibrationAborted,
    /// Enable the power stage (`Idle → Armed`).
    Arm,
    /// Arming ramp reached 1 (`Armed → Running`, issued by the supervisor).
    RampComplete,
    /// Disable the power stage (`Armed | Running → Idle`).
    Disarm,
    /// A fault was detected (any state → `Fault`).
    Fault,
    /// Clear latched faults (`Fault → Idle`).
    ClearFaults,
}

/// Why a transition was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransitionError {
    /// The event is not valid in the current state.
    Illegal {
        /// State the machine was in.
        from: State,
        /// Rejected event.
        event: Event,
    },
    /// Arming requires a valid calibration.
    NotCalibrated,
    /// A fault condition is still present (clearing, arming or calibrating refused).
    ConditionsActive(crate::FaultSet),
    /// The operation is not allowed while the power stage is enabled.
    PowerStageEnabled,
}

impl State {
    /// Pure transition function. Guards (calibration, active conditions) are
    /// applied by [`crate::Supervisor`]; this only encodes legal edges.
    pub fn next(self, event: Event) -> Result<State, TransitionError> {
        use Event as E;
        use State as S;
        let to = match (self, event) {
            (_, E::Fault) => S::Fault,
            (S::Boot, E::BootComplete) => S::Idle,
            (S::Idle, E::StartCalibration) => S::Calibrating,
            (S::Idle, E::Arm) => S::Armed,
            (S::Calibrating, E::CalibrationDone | E::CalibrationAborted) => S::Idle,
            (S::Armed, E::RampComplete) => S::Running,
            (S::Armed | S::Running, E::Disarm) => S::Idle,
            (S::Fault, E::ClearFaults) => S::Idle,
            (from, event) => return Err(TransitionError::Illegal { from, event }),
        };
        Ok(to)
    }

    /// True if the power stage may be enabled in this state.
    pub const fn power_stage_enabled(self) -> bool {
        matches!(self, State::Calibrating | State::Armed | State::Running)
    }

    /// True if FFB torque may be non-zero in this state.
    pub const fn torque_allowed(self) -> bool {
        matches!(self, State::Armed | State::Running)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STATES: [State; 6] = [
        State::Boot,
        State::Idle,
        State::Calibrating,
        State::Armed,
        State::Running,
        State::Fault,
    ];
    const EVENTS: [Event; 9] = [
        Event::BootComplete,
        Event::StartCalibration,
        Event::CalibrationDone,
        Event::CalibrationAborted,
        Event::Arm,
        Event::RampComplete,
        Event::Disarm,
        Event::Fault,
        Event::ClearFaults,
    ];

    fn expected(s: State, e: Event) -> Option<State> {
        use Event as E;
        use State as S;
        Some(match (s, e) {
            (_, E::Fault) => S::Fault,
            (S::Boot, E::BootComplete) => S::Idle,
            (S::Idle, E::StartCalibration) => S::Calibrating,
            (S::Idle, E::Arm) => S::Armed,
            (S::Calibrating, E::CalibrationDone) => S::Idle,
            (S::Calibrating, E::CalibrationAborted) => S::Idle,
            (S::Armed, E::RampComplete) => S::Running,
            (S::Armed, E::Disarm) => S::Idle,
            (S::Running, E::Disarm) => S::Idle,
            (S::Fault, E::ClearFaults) => S::Idle,
            _ => return None,
        })
    }

    /// Exhaustive: every (state, event) pair, legal and illegal.
    #[test]
    fn every_transition() {
        let mut legal = 0;
        for s in STATES {
            for e in EVENTS {
                match (s.next(e), expected(s, e)) {
                    (Ok(to), Some(exp)) => {
                        assert_eq!(to, exp, "{s:?} --{e:?}-->");
                        legal += 1;
                    }
                    (Err(err), None) => {
                        assert_eq!(err, TransitionError::Illegal { from: s, event: e })
                    }
                    (got, exp) => panic!("{s:?} --{e:?}--> got {got:?}, expected {exp:?}"),
                }
            }
        }
        // 6 fault edges + 10 others (Fault→Fault counted once in the fault edges).
        assert_eq!(legal, 6 + 9);
    }

    #[test]
    fn never_directly_to_running_except_from_armed() {
        for s in STATES {
            for e in EVENTS {
                if s.next(e) == Ok(State::Running) {
                    assert_eq!((s, e), (State::Armed, Event::RampComplete));
                }
            }
        }
        assert_eq!(State::Fault.next(Event::ClearFaults), Ok(State::Idle));
    }

    #[test]
    fn power_and_torque_flags() {
        for s in STATES {
            assert_eq!(
                s.torque_allowed(),
                matches!(s, State::Armed | State::Running)
            );
            assert_eq!(
                s.power_stage_enabled(),
                matches!(s, State::Armed | State::Running | State::Calibrating)
            );
        }
    }
}
