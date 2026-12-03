//! Configuration protocol endpoints, implemented on top of [`wheel::App`].

use drive_hal::ConfigStore;
use portable_atomic::Ordering;
use protocol::icd::*;
use protocol::server::Handler;
use protocol::settings::SETTINGS_VERSION;
use protocol::{
    encode_settings, ParamError, ParamId, ParamValue, ScopeConfig, Settings, PROTOCOL_VERSION,
};
use wheel::Request;

use crate::control::with_app;
use crate::storage::SettingsStore;
use crate::{usb, watchdog};

/// Protocol handler owning the settings store.
pub struct RpcHandler {
    store: SettingsStore,
}

impl RpcHandler {
    /// New handler.
    pub fn new(store: SettingsStore) -> Self {
        Self { store }
    }
}

fn req(r: Request) -> CommandResult {
    with_app(|c| c.app.request(r)).unwrap_or(Err(CommandError::Busy))
}

fn settings() -> Settings {
    with_app(|c| *c.app.settings()).unwrap_or_default()
}

impl Handler for RpcHandler {
    fn device_info(&mut self) -> DeviceInfo {
        let mut board = heapless::String::new();
        let _ = board.push_str("mks-xdrive-mini");
        let mut serial = heapless::String::new();
        let _ = serial.push_str(embassy_stm32::uid::uid_hex());
        DeviceInfo {
            firmware: FirmwareVersion {
                major: env!("CARGO_PKG_VERSION_MAJOR").parse().unwrap_or(0),
                minor: env!("CARGO_PKG_VERSION_MINOR").parse().unwrap_or(0),
                patch: env!("CARGO_PKG_VERSION_PATCH").parse().unwrap_or(0),
            },
            protocol: PROTOCOL_VERSION,
            settings_version: SETTINGS_VERSION,
            board,
            serial,
        }
    }

    fn status(&mut self) -> Status {
        with_app(|c| c.app.status()).expect("app initialised before USB")
    }

    fn get_param(&mut self, id: ParamId) -> ParamValue {
        settings().get(id)
    }

    fn set_param(&mut self, r: SetParamRequest) -> SetParamResult {
        let mut s = settings();
        s.set(r.id, r.value)?;
        with_app(|c| c.app.set_settings(s))
            .unwrap_or(Err(CommandError::Busy))
            .map_err(|_| ParamError::NotWhileArmed(r.id))
    }

    fn get_settings(&mut self) -> Settings {
        settings()
    }

    fn set_settings(&mut self, s: Settings) -> SetParamResult {
        s.validate()?;
        with_app(|c| c.app.set_settings(s))
            .unwrap_or(Err(CommandError::Busy))
            .map_err(|_| ParamError::NotWhileArmed(ParamId::ALL[0]))
    }

    fn save_settings(&mut self) -> CommandResult {
        let s = settings();
        // The store re-checks disarmed state right before erasing.
        if !with_app(|c| c.app.is_disarmed()).unwrap_or(false) {
            return Err(CommandError::NotWhileArmed);
        }
        let mut buf = [0u8; protocol::storage::MAX_ENCODED_LEN];
        let n = encode_settings(&s, &mut buf).map_err(|_| CommandError::Flash)?;
        watchdog::with_long_timeout(|| self.store.save(&buf[..n])).map_err(|e| match e {
            crate::storage::StorageError::Armed => CommandError::NotWhileArmed,
            _ => CommandError::Flash,
        })
    }

    fn load_defaults(&mut self) -> CommandResult {
        with_app(|c| c.app.set_settings(Settings::default())).unwrap_or(Err(CommandError::Busy))
    }

    fn arm(&mut self) -> CommandResult {
        req(Request::Arm)
    }

    fn disarm(&mut self) -> CommandResult {
        req(Request::Disarm)
    }

    fn clear_faults(&mut self) -> CommandResult {
        req(Request::ClearFaults)
    }

    fn start_calibration(&mut self, kind: CalibrationKind) -> CommandResult {
        req(Request::Calibrate(kind))
    }

    fn recenter(&mut self) -> CommandResult {
        req(Request::Recenter)
    }

    fn reboot_to_dfu(&mut self) -> CommandResult {
        if !with_app(|c| c.app.is_disarmed()).unwrap_or(false) {
            return Err(CommandError::NotWhileArmed);
        }
        usb::REBOOT_TO_DFU.store(true, Ordering::Relaxed);
        Ok(())
    }

    fn read_fault_log(&mut self, r: FaultLogRequest) -> FaultLogPage {
        with_app(|c| c.app.fault_log_page(r.start)).expect("app initialised before USB")
    }

    fn set_scope_config(&mut self, cfg: ScopeConfig) -> ScopeConfigResult {
        with_app(|c| c.scope.set_config(cfg)).expect("app initialised before USB")
    }

    fn get_scope_config(&mut self) -> ScopeConfig {
        with_app(|c| c.scope.config().clone()).unwrap_or_default()
    }
}
