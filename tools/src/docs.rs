//! Documentation generated from the protocol metadata, so the docs can't
//! drift from what the firmware actually accepts.

use protocol::{ParamId, ParamKind, ParamValue, Settings};
use std::fmt::Write;

/// Start/end markers of the generated table in `docs/settings-reference.md`.
pub const BEGIN: &str = "<!-- BEGIN GENERATED: ffwheel params --markdown -->";
/// End marker.
pub const END: &str = "<!-- END GENERATED -->";

fn fmt_value(v: ParamValue) -> String {
    match v {
        ParamValue::F32(x) => {
            let s = format!("{x}");
            if s.len() > 10 {
                format!("{x:.3e}")
            } else {
                s
            }
        }
        ParamValue::U32(x) => x.to_string(),
        ParamValue::Bool(b) => b.to_string(),
    }
}

/// Markdown tables of every parameter, grouped by section, with type,
/// range, default and description.
pub fn settings_reference_markdown() -> String {
    let defaults = Settings::default();
    let mut out = String::new();
    let mut section = "";
    for &id in ParamId::ALL {
        let info = id.info();
        let (sec, _) = info.name.split_once('.').unwrap_or(("", info.name));
        if sec != section {
            section = sec;
            let _ = writeln!(out, "\n### `{sec}`\n");
            let _ = writeln!(out, "| Parameter | Type | Range | Default | Description |");
            let _ = writeln!(out, "|---|---|---|---|---|");
        }
        let (ty, range) = match info.kind {
            ParamKind::Bool => ("bool", "–".to_string()),
            ParamKind::U32 => ("integer", format!("{} … {}", info.min, info.max)),
            ParamKind::F32 => ("number", format!("{} … {}", info.min, info.max)),
        };
        let _ = writeln!(
            out,
            "| `{}` | {ty} | {range} | {} | {} |",
            info.name,
            fmt_value(defaults.get(id)),
            info.description.replace('|', "\\|")
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fails when `docs/settings-reference.md` is out of date. Regenerate the
    /// block between the markers with `ffwheel params --markdown`.
    #[test]
    fn settings_reference_doc_is_up_to_date() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../docs/settings-reference.md");
        let doc = std::fs::read_to_string(path).expect("docs/settings-reference.md");
        let start = doc.find(BEGIN).expect("begin marker") + BEGIN.len();
        let end = doc.find(END).expect("end marker");
        assert_eq!(
            doc[start..end].trim(),
            settings_reference_markdown().trim(),
            "docs/settings-reference.md is stale: run `cargo run -p ffwheel-tools -- params --markdown`"
        );
    }
}
