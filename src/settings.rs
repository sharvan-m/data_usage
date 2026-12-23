//! A small key=value file kept next to the exe.
use std::{collections::BTreeMap, fs, io, path::PathBuf};

pub struct Settings {
    path: Option<PathBuf>,
    values: BTreeMap<String, String>,
}

impl Settings {
    pub fn load(path: Option<PathBuf>) -> Self {
        let text = path.as_ref().and_then(|p| fs::read_to_string(p).ok()).unwrap_or_default();
        // The key may hold a network name with "=" in it, so split at the last one.
        let values = text.trim_start_matches('\u{feff}').lines().filter_map(|l| l.rsplit_once('=')).map(|(k, v)| (k.into(), v.into())).collect();
        Self { path, values }
    }

    pub fn set(&mut self, key: &str, value: Option<String>) -> io::Result<()> {
        match value { Some(v) => self.values.insert(key.into(), v), None => self.values.remove(key) };
        match &self.path {
            Some(p) => fs::write(p, self.values.iter().map(|(k, v)| format!("{k}={v}\r\n")).collect::<String>()),
            None => Ok(()),
        }
    }

    pub fn networks(&self) -> Vec<String> {
        self.values.keys().filter_map(|k| k.strip_prefix("net:")).map(String::from).collect()
    }

    /// Day of the month on which the data cycle starts, 1 to 28.
    pub fn cycle_day(&self) -> u32 {
        self.values.get("cycleDay").and_then(|v| v.parse().ok()).filter(|d| (1..=28).contains(d)).unwrap_or(1)
    }

    pub fn get(&self, key: &str) -> Option<&str> { self.values.get(key).map(String::as_str) }
    pub fn number(&self, key: &str, default: u64) -> u64 { self.get(key).and_then(|v| v.parse().ok()).filter(|n| *n <= 1 << 20).unwrap_or(default) }

    /// An on/off choice.
    pub fn on(&self, key: &str, default: bool) -> bool { self.values.get(key).map_or(default, |v| v == "1") }

    /// Seconds between automatic refreshes; 0 means never.
    pub fn refresh(&self) -> u32 {
        self.values.get("refresh").and_then(|v| v.parse().ok()).filter(|s| *s == 0 || (10..=3600).contains(s)).unwrap_or(30)
    }

    /// Some(true) for dark, Some(false) for light, None to follow Windows.
    pub fn theme(&self) -> Option<bool> {
        match self.values.get("theme").map(String::as_str) { Some("dark") => Some(true), Some("light") => Some(false), _ => None }
    }

    /// Networks that have a limit; an empty name means all networks together.
    pub fn limits(&self) -> Vec<String> {
        self.values.keys().filter_map(|k| k.strip_prefix("limit:")).map(String::from).collect()
    }

    /// The last alert shown for a network: start day of its cycle, and percent.
    pub fn alerted(&self, net: &str) -> Option<(i64, u32)> {
        let (c, l) = self.values.get(&format!("alert:{net}"))?.split_once(':')?;
        Some((c.parse().ok()?, l.parse().ok()?))
    }

    /// Limit in GB for a network; an empty name means all networks together.
    pub fn limit(&self, net: &str) -> f64 {
        self.values.get(&format!("limit:{net}")).and_then(|v| v.parse().ok()).unwrap_or(0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_odd_names_and_rejects_bad_days() {
        let p = std::env::temp_dir().join(format!("data_usage_test_{}.txt", std::process::id()));
        let mut s = Settings::load(Some(p.clone()));
        s.set("limit:a=b", Some("2.5".into())).unwrap();
        s.set("net:a=b", Some("1".into())).unwrap();
        s.set("cycleDay", Some("31".into())).unwrap();
        let r = Settings::load(Some(p.clone()));
        fs::remove_file(p).unwrap();
        assert_eq!((r.refresh(), r.on("alerts", true), r.theme(), r.limits()), (30, true, None, vec!["a=b".to_string()]));
        assert_eq!((r.limit("a=b"), r.networks(), r.cycle_day()), (2.5, vec!["a=b".to_string()], 1));
    }
}
