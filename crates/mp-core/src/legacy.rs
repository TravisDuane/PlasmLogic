//! Readers for the original MyPlasm `store\` files so existing presets and
//! settings carry over.

use crate::config::{ConfigError, CutParams};
use std::collections::BTreeMap;
use std::path::Path;

/// `store\par_<name>`: seven numbers, one per line.
/// Order (inferred from the main window, unverified on hardware):
/// speed, speed2, cut height, THC voltage, pierce height, pierce time ms, floating height.
pub fn read_par_file(path: &Path) -> Result<CutParams, ConfigError> {
    let text = std::fs::read_to_string(path)?;
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .map(|n| n.trim_start_matches("par_").to_string())
        .unwrap_or_default();
    parse_par(&text, name)
}

pub fn parse_par(text: &str, name: String) -> Result<CutParams, ConfigError> {
    let v: Vec<f64> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(|l| l.parse::<f64>().map_err(|e| ConfigError::Format(format!("{l:?}: {e}"))))
        .collect::<Result<_, _>>()?;
    if v.len() < 7 {
        return Err(ConfigError::Format(format!("expected 7 values, got {}", v.len())));
    }
    Ok(CutParams {
        name,
        cut_speed: v[0],
        cut_speed2: v[1],
        cut_height: v[2],
        old_thc_voltage: Some(v[3]),
        pierce_height: v[4],
        pierce_time_ms: v[5] as u32,
        floating_height: v[6],
        ..CutParams::default()
    })
}

/// `store\advanced.txt`: `key=value`, `//` comments, `[...]` help lines.
pub fn parse_advanced(text: &str) -> BTreeMap<String, String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.starts_with("//") && !l.starts_with('['))
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_shipped_preset() {
        let p = parse_par("6096\n2997.2\n3.81\n123\n3.81\n200\n12.7\n", "Mild steel 3mm 65A".into()).unwrap();
        assert_eq!(p.cut_speed, 6096.0);
        assert_eq!(p.old_thc_voltage, Some(123.0));
        assert_eq!(p.pierce_time_ms, 200);
        assert_eq!(p.floating_height, 12.7);
    }

    #[test]
    fn parses_advanced() {
        let m = parse_advanced("MCodeOn=M09\n//title=x\nAntyDive=8\n[ Functions : 1:Out1 ]\n");
        assert_eq!(m.get("MCodeOn").map(String::as_str), Some("M09"));
        assert_eq!(m.get("AntyDive").map(String::as_str), Some("8"));
        assert!(!m.contains_key("title"));
    }
}
