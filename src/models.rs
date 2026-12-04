//! Core data models for Plasma Stock Pulse.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum MarketSession {
    Pre,
    Regular,
    Post,
    Closed,
}

impl MarketSession {
    pub fn as_str(&self) -> &'static str {
        match self {
            MarketSession::Pre => "PRE",
            MarketSession::Regular => "REGULAR",
            MarketSession::Post => "POST",
            MarketSession::Closed => "CLOSED",
        }
    }
}

impl Default for MarketSession {
    fn default() -> Self {
        MarketSession::Closed
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AlertDirection {
    Above,
    Below,
}

impl AlertDirection {
    pub fn parse_lossy(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "above" => AlertDirection::Above,
            _ => AlertDirection::Below,
        }
    }

    pub fn parse_strict(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "above" => Ok(AlertDirection::Above),
            "below" => Ok(AlertDirection::Below),
            _ => Err("Direction must be 'above' or 'below'".to_string()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AlertSeverity {
    Critical,
    High,
    Normal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AlertKind {
    TargetAbove,
    TargetBelow,
    SpikeUp,
    SpikeDown,
    BreakingNews,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum NewsImpact {
    Info,
    Medium,
    High,
}

impl NewsImpact {
    pub fn rank(&self) -> u8 {
        match self {
            NewsImpact::Info => 0,
            NewsImpact::Medium => 1,
            NewsImpact::High => 2,
        }
    }

    pub fn parse_lossy(s: &str) -> Self {
        match s.trim().to_ascii_uppercase().as_str() {
            "HIGH" => NewsImpact::High,
            "MEDIUM" => NewsImpact::Medium,
            "INFO" => NewsImpact::Info,
            _ => NewsImpact::High,
        }
    }
}

impl Default for NewsImpact {
    fn default() -> Self {
        NewsImpact::Info
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NewsScope {
    Ticker,
    General,
}

impl Default for NewsScope {
    fn default() -> Self {
        NewsScope::Ticker
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Quote {
    pub symbol: String,
    pub price: f64,
    pub previous_close: f64,
    pub change: f64,
    pub change_pct: f64,
    pub session: MarketSession,
    pub timestamp: i64,
    #[serde(default)]
    pub short_name: String,
    #[serde(default)]
    pub regular_price: Option<f64>,
    #[serde(default)]
    pub extended_change_pct: Option<f64>,
    #[serde(default)]
    pub day_high: Option<f64>,
    #[serde(default)]
    pub day_low: Option<f64>,
    #[serde(default)]
    pub volume: Option<u64>,
    #[serde(default = "default_currency")]
    pub currency: String,
    #[serde(default = "default_source")]
    pub source: String,
    #[serde(default)]
    pub sparkline: Vec<f64>,
}

fn default_currency() -> String {
    "USD".to_string()
}

fn default_source() -> String {
    "yahoo".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TargetAlert {
    pub id: String,
    pub symbol: String,
    pub direction: AlertDirection,
    pub target_price: f64,
    #[serde(default)]
    pub note: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_true")]
    pub one_shot: bool,
    #[serde(default)]
    pub triggered: bool,
    #[serde(default)]
    pub triggered_at: Option<String>,
    #[serde(default)]
    pub triggered_price: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpikeConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_window_minutes")]
    pub window_minutes: u32,
    #[serde(default = "default_window_pct")]
    pub window_pct: f64,
    #[serde(default = "default_intraday_pct")]
    pub intraday_pct: f64,
    #[serde(default = "default_cooldown_minutes")]
    pub cooldown_minutes: u32,
}

fn default_window_minutes() -> u32 {
    15
}
fn default_window_pct() -> f64 {
    2.5
}
fn default_intraday_pct() -> f64 {
    4.5
}
fn default_cooldown_minutes() -> u32 {
    15
}

impl Default for SpikeConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            window_minutes: 15,
            window_pct: 2.5,
            intraday_pct: 4.5,
            cooldown_minutes: 15,
        }
    }
}

impl SpikeConfig {
    pub fn sanitize(&mut self) {
        self.window_minutes = self.window_minutes.max(1);
        self.window_pct = self.window_pct.max(0.2);
        self.intraday_pct = self.intraday_pct.max(0.5);
        self.cooldown_minutes = self.cooldown_minutes.max(1);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NewsItem {
    pub id: String,
    pub symbol: String,
    pub title: String,
    pub url: String,
    pub source: String,
    pub published_ts: i64,
    pub published_iso: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub thumbnail_url: String,
    #[serde(default)]
    pub impact: NewsImpact,
    #[serde(default = "default_tier")]
    pub source_tier: u8,
    #[serde(default = "default_one_u32")]
    pub corroborated_by: u32,
    #[serde(default)]
    pub score: i32,
    #[serde(default)]
    pub scope: NewsScope,
    #[serde(default = "default_true")]
    pub is_direct: bool,
}

fn default_tier() -> u8 {
    2
}
fn default_one_u32() -> u32 {
    1
}
fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActiveAlertEvent {
    pub id: String,
    pub kind: AlertKind,
    pub symbol: String,
    pub title: String,
    pub message: String,
    pub badge_text: String,
    pub severity: AlertSeverity,
    pub created_at: String,
    pub created_ts: i64,
    #[serde(default)]
    pub acknowledged: bool,
    #[serde(default)]
    pub visual_only: bool,
    #[serde(default)]
    pub url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default)]
    pub symbols: Vec<String>,
    #[serde(default)]
    pub pinned_symbols: Vec<String>,
    #[serde(default)]
    pub primary_symbol: String,
    #[serde(default)]
    pub target_alerts: Vec<TargetAlert>,
    #[serde(default)]
    pub spike: SpikeConfig,
    #[serde(default = "default_true")]
    pub sound_enabled: bool,
    #[serde(default = "default_alarm_sound")]
    pub alarm_sound: String,
    #[serde(default = "default_alarm_volume")]
    pub alarm_volume: f64,
    #[serde(default = "default_alarm_auto_pause")]
    pub alarm_auto_pause_sec: u32,
    #[serde(default = "default_true")]
    pub desktop_notifications: bool,
    #[serde(default = "default_true")]
    pub news_alerts_enabled: bool,
    #[serde(default = "default_news_min_impact")]
    pub news_min_impact: NewsImpact,
    #[serde(default = "default_poll_regular")]
    pub poll_regular_sec: u64,
    #[serde(default = "default_poll_extended")]
    pub poll_extended_sec: u64,
    #[serde(default = "default_poll_closed")]
    pub poll_closed_sec: u64,
    #[serde(default = "default_news_active")]
    pub news_poll_active_sec: u64,
    #[serde(default = "default_news_closed")]
    pub news_poll_closed_sec: u64,
}

fn default_alarm_sound() -> String {
    "alarm-clock-elapsed".to_string()
}
fn default_alarm_volume() -> f64 {
    0.7
}
fn default_alarm_auto_pause() -> u32 {
    3
}
fn default_news_min_impact() -> NewsImpact {
    NewsImpact::High
}
fn default_poll_regular() -> u64 {
    15
}
fn default_poll_extended() -> u64 {
    20
}
fn default_poll_closed() -> u64 {
    300
}
fn default_news_active() -> u64 {
    60
}
fn default_news_closed() -> u64 {
    300
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            symbols: Vec::new(),
            pinned_symbols: Vec::new(),
            primary_symbol: String::new(),
            target_alerts: Vec::new(),
            spike: SpikeConfig::default(),
            sound_enabled: true,
            alarm_sound: default_alarm_sound(),
            alarm_volume: default_alarm_volume(),
            alarm_auto_pause_sec: default_alarm_auto_pause(),
            desktop_notifications: true,
            news_alerts_enabled: true,
            news_min_impact: NewsImpact::High,
            poll_regular_sec: default_poll_regular(),
            poll_extended_sec: default_poll_extended(),
            poll_closed_sec: default_poll_closed(),
            news_poll_active_sec: default_news_active(),
            news_poll_closed_sec: default_news_closed(),
        }
    }
}

impl AppConfig {
    pub fn sanitize(&mut self) {
        let mut clean_syms = Vec::new();
        for s in &self.symbols {
            let c = s.trim().to_ascii_uppercase();
            if !c.is_empty() && !clean_syms.contains(&c) {
                clean_syms.push(c);
            }
        }
        self.symbols = clean_syms;

        let prim = self.primary_symbol.trim().to_ascii_uppercase();
        if self.symbols.is_empty() {
            self.primary_symbol.clear();
        } else if self.symbols.contains(&prim) {
            self.primary_symbol = prim;
        } else {
            self.primary_symbol = self.symbols[0].clone();
        }

        let mut clean_pinned = Vec::new();
        for s in &self.pinned_symbols {
            let c = s.trim().to_ascii_uppercase();
            if self.symbols.contains(&c) && !clean_pinned.contains(&c) {
                clean_pinned.push(c);
            }
        }
        if !self.symbols.is_empty() && clean_pinned.is_empty() {
            clean_pinned.push(self.primary_symbol.clone());
        }
        self.pinned_symbols = clean_pinned;

        for a in &mut self.target_alerts {
            a.symbol = a.symbol.trim().to_ascii_uppercase();
            a.note = a.note.trim().to_string();
        }

        self.spike.sanitize();
        if self.alarm_sound.trim().is_empty() {
            self.alarm_sound = default_alarm_sound();
        } else {
            self.alarm_sound = self.alarm_sound.trim().to_string();
        }
        self.alarm_volume = (self.alarm_volume.clamp(0.0, 1.0) * 100.0).round() / 100.0;
        self.alarm_auto_pause_sec = self.alarm_auto_pause_sec.min(120);
        self.poll_regular_sec = self.poll_regular_sec.max(2);
        self.poll_extended_sec = self.poll_extended_sec.max(5);
        self.poll_closed_sec = self.poll_closed_sec.max(30);
        self.news_poll_active_sec = self.news_poll_active_sec.max(30);
        self.news_poll_closed_sec = self.news_poll_closed_sec.max(60);
    }
}

pub fn round_n(val: f64, decimals: i32) -> f64 {
    let factor = 10_f64.powi(decimals);
    (val * factor).round() / factor
}

pub fn random_hex8() -> String {
    format!("{:08x}", fastrand::u32(..))
}
