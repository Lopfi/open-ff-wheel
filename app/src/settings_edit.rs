//! Helpers for editing [`Settings`] field by field in the UI.

use protocol::{ParamId, ParamValue, Settings};

/// Settings groups in display order: (prefix, title).
pub const GROUPS: &[(&str, &str)] = &[
    ("wheel", "Wheel"),
    ("ffb", "Force feedback"),
    ("safety", "Safety"),
    ("brake", "Brake chopper"),
    ("motor", "Motor"),
];

/// Parameters whose dotted name starts with `group.`, in wire order.
pub fn params_in(group: &str) -> impl Iterator<Item = ParamId> + '_ {
    ParamId::ALL
        .iter()
        .copied()
        .filter(move |p| p.name().split_once('.').is_some_and(|(g, _)| g == group))
}

/// Field part of the dotted name (`wheel.max_torque_nm` → `max_torque_nm`).
pub fn short_name(id: ParamId) -> &'static str {
    id.name().split_once('.').map_or(id.name(), |(_, f)| f)
}

/// Write one field without range or cross-field checks, so the editor can
/// pass through temporarily inconsistent states. Use
/// [`Settings::validate`] before sending.
///
/// [`Settings::set`] would refuse e.g. raising `brake.start_v` above the old
/// `brake.full_v`; going through the serde representation (field names
/// match the dotted parameter names) avoids that.
pub fn set_unchecked(s: &mut Settings, id: ParamId, v: ParamValue) -> Result<(), String> {
    let (group, field) = id
        .name()
        .split_once('.')
        .ok_or_else(|| format!("bad parameter name {}", id.name()))?;
    if v.kind() != id.info().kind {
        return Err(format!("{}: wrong value type", id.name()));
    }
    let mut json = serde_json::to_value(*s).map_err(|e| e.to_string())?;
    let slot = json
        .get_mut(group)
        .and_then(|g| g.get_mut(field))
        .ok_or_else(|| format!("{} not found in settings", id.name()))?;
    *slot = match v {
        ParamValue::F32(x) => serde_json::json!(x),
        ParamValue::U32(x) => serde_json::json!(x),
        ParamValue::Bool(x) => serde_json::json!(x),
    };
    *s = serde_json::from_value(json).map_err(|e| e.to_string())?;
    Ok(())
}

/// Parameters whose values differ between `a` and `b`.
pub fn changed(a: &Settings, b: &Settings) -> Vec<ParamId> {
    ParamId::ALL
        .iter()
        .copied()
        .filter(|&p| a.get(p) != b.get(p))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use protocol::ParamKind;

    #[test]
    fn every_param_in_exactly_one_group() {
        let n: usize = GROUPS.iter().map(|(g, _)| params_in(g).count()).sum();
        assert_eq!(n, ParamId::ALL.len());
        assert_eq!(short_name(ParamId::MaxTorque), "max_torque_nm");
    }

    #[test]
    fn set_unchecked_reaches_every_field() {
        for &id in ParamId::ALL {
            let mut s = Settings::default();
            let info = id.info();
            // A value in range that differs from the default.
            let x = if s.get(id) == ParamValue::F32(info.max) {
                info.min
            } else {
                info.max
            };
            let v = match info.kind {
                ParamKind::F32 => ParamValue::F32(x),
                ParamKind::U32 => ParamValue::U32(x as u32),
                ParamKind::Bool => match s.get(id) {
                    ParamValue::Bool(b) => ParamValue::Bool(!b),
                    _ => unreachable!(),
                },
            };
            set_unchecked(&mut s, id, v).unwrap();
            assert_eq!(s.get(id), v, "{}", id.name());
            assert_eq!(changed(&Settings::default(), &s), [id]);
        }
    }

    #[test]
    fn allows_inconsistent_intermediate_state() {
        let mut s = Settings::default();
        set_unchecked(&mut s, ParamId::BrakeStartV, ParamValue::F32(55.0)).unwrap();
        assert_eq!(s.brake.start_v, 55.0);
        assert!(s.validate().is_err());
        set_unchecked(&mut s, ParamId::BrakeFullV, ParamValue::F32(56.0)).unwrap();
        assert!(s.validate().is_ok());
        assert!(set_unchecked(&mut s, ParamId::BrakeFullV, ParamValue::U32(5)).is_err());
    }
}
