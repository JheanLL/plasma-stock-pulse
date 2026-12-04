//! Atomic JSON configuration storage for Plasma Stock Pulse.

use std::env;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::models::{random_hex8, round_n, AlertDirection, AppConfig, TargetAlert};

pub fn default_data_dir() -> PathBuf {
    if let Ok(custom) = env::var("PLASMA_STOCK_PULSE_DATA_DIR") {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            return expand_tilde(trimmed);
        }
    }
    if let Ok(xdg) = env::var("XDG_DATA_HOME") {
        let trimmed = xdg.trim();
        if !trimmed.is_empty() {
            return expand_tilde(trimmed).join("plasma-stock-pulse");
        }
    }
    let home = env::var("HOME").unwrap_or_else(|_| ".".to_string());
    PathBuf::from(home)
        .join(".local")
        .join("share")
        .join("plasma-stock-pulse")
}

pub fn expand_tilde(raw: &str) -> PathBuf {
    if let Some(rest) = raw.strip_prefix("~/") {
        if let Ok(home) = env::var("HOME") {
            return PathBuf::from(home).join(rest);
        }
    }
    PathBuf::from(raw)
}

#[derive(Debug)]
pub struct ConfigStore {
    pub path: PathBuf,
    pub config: AppConfig,
}

impl ConfigStore {
    pub fn load_or_init(path: Option<PathBuf>) -> Self {
        let path = path.unwrap_or_else(|| default_data_dir().join("config.json"));
        let mut store = Self {
            path,
            config: AppConfig::default(),
        };
        if store.path.exists() {
            if let Ok(text) = fs::read_to_string(&store.path) {
                if let Ok(mut cfg) = serde_json::from_str::<AppConfig>(&text) {
                    cfg.sanitize();
                    store.config = cfg;
                    return store;
                }
            }
        }
        store.save();
        store
    }

    pub fn save(&self) {
        if let Some(parent) = self.path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let Ok(mut payload) = serde_json::to_string_pretty(&self.config) else {
            return;
        };
        payload.push('\n');

        let parent = self.path.parent().unwrap_or_else(|| Path::new("."));
        let tmp_path = parent.join(format!(".config-{}.tmp", random_hex8()));
        if let Ok(mut f) = fs::File::create(&tmp_path) {
            if f.write_all(payload.as_bytes()).is_ok() {
                let _ = f.sync_all();
                let _ = fs::rename(&tmp_path, &self.path);
                return;
            }
        }
        let _ = fs::remove_file(&tmp_path);
    }

    pub fn add_target_alert(
        &mut self,
        symbol: &str,
        direction: AlertDirection,
        target_price: f64,
        note: &str,
        one_shot: bool,
    ) -> Result<TargetAlert, String> {
        let clean = symbol.trim().to_ascii_uppercase();
        if clean.is_empty() {
            return Err("Symbol cannot be empty".to_string());
        }
        if target_price <= 0.0 || !target_price.is_finite() {
            return Err("Target price must be greater than 0".to_string());
        }

        if !self.config.symbols.contains(&clean) {
            self.config.symbols.push(clean.clone());
        }

        let trimmed_note: String = note.trim().chars().take(120).collect();
        let alert = TargetAlert {
            id: random_hex8(),
            symbol: clean,
            direction,
            target_price: round_n(target_price, 4),
            note: trimmed_note,
            enabled: true,
            one_shot,
            triggered: false,
            triggered_at: None,
            triggered_price: None,
        };
        self.config.target_alerts.push(alert.clone());
        self.save();
        Ok(alert)
    }

    pub fn remove_target_alert(&mut self, alert_id: &str) -> bool {
        let before = self.config.target_alerts.len();
        self.config.target_alerts.retain(|a| a.id != alert_id);
        let changed = self.config.target_alerts.len() != before;
        if changed {
            self.save();
        }
        changed
    }

    pub fn toggle_target_alert(&mut self, alert_id: &str, enabled: Option<bool>) -> Option<TargetAlert> {
        let mut out = None;
        for alert in &mut self.config.target_alerts {
            if alert.id == alert_id {
                alert.enabled = enabled.unwrap_or(!alert.enabled);
                if alert.enabled {
                    alert.triggered = false;
                }
                out = Some(alert.clone());
                break;
            }
        }
        if out.is_some() {
            self.save();
        }
        out
    }

    pub fn rearm_target_alert(&mut self, alert_id: &str) -> Option<TargetAlert> {
        let mut out = None;
        for alert in &mut self.config.target_alerts {
            if alert.id == alert_id {
                alert.triggered = false;
                alert.triggered_at = None;
                alert.triggered_price = None;
                alert.enabled = true;
                out = Some(alert.clone());
                break;
            }
        }
        if out.is_some() {
            self.save();
        }
        out
    }

    pub fn set_primary_symbol(&mut self, symbol: &str) -> Result<String, String> {
        let clean = symbol.trim().to_ascii_uppercase();
        if clean.is_empty() {
            return Err("Symbol cannot be empty".to_string());
        }
        if !self.config.symbols.contains(&clean) {
            self.config.symbols.push(clean.clone());
        }
        self.config.primary_symbol = clean.clone();
        self.save();
        Ok(clean)
    }

    pub fn add_symbol(&mut self, symbol: &str, pin: bool) -> Result<Vec<String>, String> {
        let clean = symbol.trim().to_ascii_uppercase();
        if clean.is_empty() || clean.len() > 12 {
            return Err("Invalid ticker symbol".to_string());
        }
        let mut changed = false;
        if !self.config.symbols.contains(&clean) {
            self.config.symbols.push(clean.clone());
            changed = true;
        }
        if pin && !self.config.pinned_symbols.contains(&clean) {
            self.config.pinned_symbols.push(clean);
            changed = true;
        }
        if changed {
            self.save();
        }
        Ok(self.config.symbols.clone())
    }

    pub fn remove_symbol(&mut self, symbol: &str) -> Vec<String> {
        let clean = symbol.trim().to_ascii_uppercase();
        if self.config.symbols.contains(&clean) {
            self.config.symbols.retain(|s| s != &clean);
            self.config.pinned_symbols.retain(|s| s != &clean);
            if self.config.symbols.is_empty() {
                self.config.primary_symbol.clear();
            } else {
                if self.config.primary_symbol == clean {
                    self.config.primary_symbol = self.config.symbols[0].clone();
                }
                if self.config.pinned_symbols.is_empty() {
                    self.config.pinned_symbols.push(self.config.primary_symbol.clone());
                }
            }
            self.save();
        }
        self.config.symbols.clone()
    }

    pub fn toggle_pin_symbol(&mut self, symbol: &str, pinned: Option<bool>) -> Result<Vec<String>, String> {
        let clean = symbol.trim().to_ascii_uppercase();
        if !self.config.symbols.contains(&clean) {
            return Err(format!("Unknown symbol: {clean}"));
        }
        let is_pinned = self.config.pinned_symbols.contains(&clean);
        let target = pinned.unwrap_or(!is_pinned);
        if target && !is_pinned {
            self.config.pinned_symbols.push(clean);
            self.save();
        } else if !target && is_pinned && self.config.pinned_symbols.len() > 1 {
            self.config.pinned_symbols.retain(|s| s != &clean);
            self.save();
        }
        Ok(self.config.pinned_symbols.clone())
    }
}
