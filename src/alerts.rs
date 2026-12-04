//! Target price alerts, sudden-move spike detector, interruptible audio, and silent visual news.

use std::collections::{HashMap, VecDeque};
use std::env;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use tokio::process::{Child, Command};
use tokio::sync::Mutex;
use tokio::task::JoinHandle;
use tracing::debug;

use crate::config_store::expand_tilde;
use crate::models::{
    random_hex8, ActiveAlertEvent, AlertDirection, AlertKind, AlertSeverity, AppConfig,
    MarketSession, NewsItem, Quote,
};

const SYSTEM_SOUND_DIRS: [&str; 2] = [
    "/usr/share/sounds/ocean/stereo",
    "/usr/share/sounds/freedesktop/stereo",
];
const DEFAULT_SYSTEM_SOUNDS: [&str; 4] = [
    "alarm-clock-elapsed",
    "bell",
    "complete",
    "dialog-warning",
];

fn find_in_path(bin: &str) -> Option<PathBuf> {
    let paths = env::var_os("PATH")?;
    for dir in env::split_paths(&paths) {
        let cand = dir.join(bin);
        if cand.is_file() {
            return Some(cand);
        }
    }
    None
}

pub fn resolve_alert_sound(sound_pref: &str) -> Option<String> {
    if let Ok(override_path) = env::var("PLASMA_STOCK_PULSE_SOUND") {
        let trimmed = override_path.trim();
        if !trimmed.is_empty() {
            let p = expand_tilde(trimmed);
            if p.is_file() {
                return Some(p.to_string_lossy().to_string());
            }
        }
    }

    let pref = if sound_pref.trim().is_empty() {
        "alarm-clock-elapsed"
    } else {
        sound_pref.trim()
    };

    let custom = expand_tilde(pref);
    if custom.is_file() {
        return Some(custom.to_string_lossy().to_string());
    }

    for dir in SYSTEM_SOUND_DIRS {
        for ext in [".oga", ".ogg", ".wav"] {
            let cand = Path::new(dir).join(format!("{pref}{ext}"));
            if cand.is_file() {
                return Some(cand.to_string_lossy().to_string());
            }
        }
    }

    for name in DEFAULT_SYSTEM_SOUNDS {
        for dir in SYSTEM_SOUND_DIRS {
            let cand = Path::new(dir).join(format!("{name}.oga"));
            if cand.is_file() {
                return Some(cand.to_string_lossy().to_string());
            }
        }
    }
    None
}

pub async fn is_do_not_disturb_active() -> bool {
    let cmd_args: Option<(PathBuf, Vec<&str>)> = if let Some(qdbus) = find_in_path("qdbus6").or_else(|| find_in_path("qdbus")) {
        Some((
            qdbus,
            vec![
                "org.freedesktop.Notifications",
                "/org/freedesktop/Notifications",
                "org.freedesktop.Notifications.Inhibited",
            ],
        ))
    } else if let Some(busctl) = find_in_path("busctl") {
        Some((
            busctl,
            vec![
                "--user",
                "get-property",
                "org.freedesktop.Notifications",
                "/org/freedesktop/Notifications",
                "org.freedesktop.Notifications",
                "Inhibited",
            ],
        ))
    } else {
        None
    };

    let Some((bin, args)) = cmd_args else {
        return false;
    };

    let fut = Command::new(bin)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output();

    if let Ok(Ok(out)) = tokio::time::timeout(Duration::from_millis(1500), fut).await {
        let text = String::from_utf8_lossy(&out.stdout).trim().to_ascii_lowercase();
        return text == "true" || text.ends_with(" true");
    }
    false
}

#[derive(Default)]
struct AudioState {
    active_child: Option<Child>,
    loop_task: Option<JoinHandle<()>>,
}

#[derive(Clone)]
pub struct DesktopNotifier {
    notify_bin: Option<PathBuf>,
    pw_play_bin: Option<PathBuf>,
    paplay_bin: Option<PathBuf>,
    default_sound: Option<String>,
    audio: Arc<Mutex<AudioState>>,
    pub dry_run: bool,
}

impl DesktopNotifier {
    pub fn new(dry_run: bool) -> Self {
        Self {
            notify_bin: find_in_path("notify-send"),
            pw_play_bin: find_in_path("pw-play"),
            paplay_bin: find_in_path("paplay"),
            default_sound: resolve_alert_sound("alarm-clock-elapsed"),
            audio: Arc::new(Mutex::new(AudioState::default())),
            dry_run,
        }
    }

    pub async fn stop_sound(&self) {
        let mut st = self.audio.lock().await;
        if let Some(handle) = st.loop_task.take() {
            handle.abort();
        }
        if let Some(mut child) = st.active_child.take() {
            let _ = child.kill().await;
        }
    }

    async fn play_sound(&self, volume: f64, duration_sec: u32, sound_pref: &str) {
        if self.dry_run {
            return;
        }
        let Some(sound_path) = resolve_alert_sound(sound_pref).or_else(|| self.default_sound.clone()) else {
            return;
        };
        let vol = volume.clamp(0.0, 1.0);
        if vol <= 0.0 {
            return;
        }

        self.stop_sound().await;

        let (bin, args): (PathBuf, Vec<String>) = if let Some(ref pw) = self.pw_play_bin {
            (pw.clone(), vec!["--volume".to_string(), format!("{vol:.2}"), sound_path])
        } else if let Some(ref pa) = self.paplay_bin {
            let pa_vol = (vol * 65536.0).round() as u32;
            (pa.clone(), vec![format!("--volume={pa_vol}"), sound_path])
        } else {
            return;
        };

        let audio = self.audio.clone();
        let handle = tokio::spawn(async move {
            let deadline = if duration_sec > 0 {
                Some(Instant::now() + Duration::from_secs(duration_sec as u64))
            } else {
                None
            };

            loop {
                let remaining = deadline.map(|d| d.saturating_duration_since(Instant::now()));
                if let Some(rem) = remaining {
                    if rem <= Duration::from_millis(50) {
                        break;
                    }
                }

                let child = Command::new(&bin)
                    .args(&args)
                    .env("LC_NUMERIC", "C")
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn();

                let Ok(mut child) = child else {
                    debug!("Failed to spawn audio player");
                    break;
                };

                let wait_res = if let Some(rem) = remaining {
                    tokio::time::timeout(rem, child.wait()).await
                } else {
                    Ok(child.wait().await)
                };

                if wait_res.is_err() {
                    let _ = child.kill().await;
                    break;
                }
            }

            let mut st = audio.lock().await;
            st.active_child = None;
        });

        let mut st = self.audio.lock().await;
        st.loop_task = Some(handle);
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn notify(
        &self,
        title: &str,
        body: &str,
        urgency: &str,
        play_sound: bool,
        desktop_enabled: bool,
        volume: f64,
        duration_sec: u32,
        sound_pref: &str,
    ) {
        if self.dry_run {
            return;
        }
        let dnd = is_do_not_disturb_active().await;

        if desktop_enabled {
            if let Some(ref notify_bin) = self.notify_bin {
                let icon = if urgency == "critical" {
                    "dialog-warning"
                } else {
                    "office-chart-line"
                };
                let eff_urgency = if dnd { "normal" } else { urgency };
                let bin = notify_bin.clone();
                let t = title.to_string();
                let b = body.to_string();
                let u = eff_urgency.to_string();
                let i = icon.to_string();
                tokio::spawn(async move {
                    let _ = tokio::time::timeout(
                        Duration::from_secs(5),
                        Command::new(bin)
                            .args(["-u", &u, "-a", "Plasma Stock Pulse", "-i", &i, &t, &b])
                            .stdout(Stdio::null())
                            .stderr(Stdio::null())
                            .status(),
                    )
                    .await;
                });
            }
        }

        if play_sound && !dnd {
            self.play_sound(volume, duration_sec, sound_pref).await;
        }
    }
}

pub struct AlertEngine {
    pub active_events: VecDeque<ActiveAlertEvent>,
    pub unread_news_by_symbol: HashMap<String, u32>,
    price_history: HashMap<String, VecDeque<(f64, f64)>>,
    spike_cooldown_until: HashMap<String, f64>,
    intraday_alerted_dir: HashMap<String, &'static str>,
}

impl AlertEngine {
    pub fn new() -> Self {
        Self {
            active_events: VecDeque::with_capacity(40),
            unread_news_by_symbol: HashMap::new(),
            price_history: HashMap::new(),
            spike_cooldown_until: HashMap::new(),
            intraday_alerted_dir: HashMap::new(),
        }
    }

    fn push_event(&mut self, ev: ActiveAlertEvent) {
        if self.active_events.len() >= 40 {
            self.active_events.pop_back();
        }
        self.active_events.push_front(ev);
    }

    /// Evaluate target alerts & spikes. Returns `(triggered_events, config_dirty)`.
    pub fn evaluate_quote(
        &mut self,
        cfg: &mut AppConfig,
        quote: &Quote,
        now_ts: Option<f64>,
    ) -> (Vec<ActiveAlertEvent>, bool) {
        let now = now_ts.unwrap_or_else(|| Utc::now().timestamp() as f64);
        let iso_now = DateTime::<Utc>::from_timestamp(now as i64, 0)
            .unwrap_or_else(Utc::now)
            .to_rfc3339();
        let mut triggered = Vec::new();
        let mut config_dirty = false;

        // 1. Target price alerts
        for alert in &mut cfg.target_alerts {
            if !alert.enabled || alert.symbol != quote.symbol {
                continue;
            }
            if alert.one_shot && alert.triggered {
                continue;
            }
            let hit = match alert.direction {
                AlertDirection::Above => quote.price >= alert.target_price,
                AlertDirection::Below => quote.price <= alert.target_price,
            };
            if !hit {
                continue;
            }

            alert.triggered = true;
            alert.triggered_at = Some(iso_now.clone());
            alert.triggered_price = Some(quote.price);
            config_dirty = true;

            let (op, arrow, kind) = match alert.direction {
                AlertDirection::Above => ("≥", "▲", AlertKind::TargetAbove),
                AlertDirection::Below => ("≤", "▼", AlertKind::TargetBelow),
            };
            let note_suffix = if alert.note.is_empty() {
                String::new()
            } else {
                format!(" · {}", alert.note)
            };

            let ev = ActiveAlertEvent {
                id: format!("ev-{}", random_hex8()),
                kind,
                symbol: quote.symbol.clone(),
                title: format!(
                    "{arrow} {} alcanzó objetivo ({op} ${:.2})",
                    quote.symbol, alert.target_price
                ),
                message: format!(
                    "Precio actual: ${:.2} ({:+.2}% · {}){note_suffix}",
                    quote.price,
                    quote.change_pct,
                    quote.session.as_str()
                ),
                badge_text: format!("{arrow} {op}${:.2}", alert.target_price),
                severity: AlertSeverity::Critical,
                created_at: iso_now.clone(),
                created_ts: now as i64,
                acknowledged: false,
                visual_only: false,
                url: None,
            };
            self.push_event(ev.clone());
            triggered.push(ev);
        }

        // 2. Rolling-window & Intraday Spike Guard
        let spike_cfg = &cfg.spike;
        if spike_cfg.enabled && quote.session != MarketSession::Closed {
            let hist = self
                .price_history
                .entry(quote.symbol.clone())
                .or_insert_with(|| VecDeque::with_capacity(600));
            if hist.len() >= 600 {
                hist.pop_front();
            }
            hist.push_back((now, quote.price));
            let window_sec = (spike_cfg.window_minutes as f64) * 60.0;
            while let Some(&(ts, _)) = hist.front() {
                if (now - ts) > window_sec {
                    hist.pop_front();
                } else {
                    break;
                }
            }

            let cooldown_key = format!("{}:window", quote.symbol);
            let cd_until = self.spike_cooldown_until.get(&cooldown_key).copied().unwrap_or(0.0);
            if let Some(&(_, base_price)) = hist.front() {
                if now >= cd_until && base_price > 0.0 {
                    let delta_pct = ((quote.price - base_price) / base_price) * 100.0;
                    if delta_pct.abs() >= spike_cfg.window_pct {
                        let up = delta_pct > 0.0;
                        let (kind, arrow) = if up {
                            (AlertKind::SpikeUp, "▲")
                        } else {
                            (AlertKind::SpikeDown, "▼")
                        };
                        let ev = ActiveAlertEvent {
                            id: format!("ev-{}", random_hex8()),
                            kind,
                            symbol: quote.symbol.clone(),
                            title: format!(
                                "{arrow} {} movimiento brusco ({delta_pct:+.2}% en {}m)",
                                quote.symbol, spike_cfg.window_minutes
                            ),
                            message: format!(
                                "${base_price:.2} → ${:.2} ({:+.2}% hoy · {})",
                                quote.price,
                                quote.change_pct,
                                quote.session.as_str()
                            ),
                            badge_text: format!("{delta_pct:+.1}%/{}m", spike_cfg.window_minutes),
                            severity: AlertSeverity::Critical,
                            created_at: iso_now.clone(),
                            created_ts: now as i64,
                            acknowledged: false,
                            visual_only: false,
                            url: None,
                        };
                        self.push_event(ev.clone());
                        triggered.push(ev);
                        self.spike_cooldown_until.insert(
                            cooldown_key,
                            now + (spike_cfg.cooldown_minutes as f64) * 60.0,
                        );
                    }
                }
            }

            let intraday_key = format!("{}:intraday", quote.symbol);
            if quote.change_pct.abs() >= spike_cfg.intraday_pct {
                let dir_tag = if quote.change_pct > 0.0 { "up" } else { "down" };
                let cd_until = self.spike_cooldown_until.get(&intraday_key).copied().unwrap_or(0.0);
                if self.intraday_alerted_dir.get(&quote.symbol).copied() != Some(dir_tag)
                    && now >= cd_until
                {
                    self.intraday_alerted_dir.insert(quote.symbol.clone(), dir_tag);
                    self.spike_cooldown_until.insert(
                        intraday_key,
                        now + (spike_cfg.cooldown_minutes as f64) * 60.0,
                    );
                    let (kind, arrow) = if dir_tag == "up" {
                        (AlertKind::SpikeUp, "▲")
                    } else {
                        (AlertKind::SpikeDown, "▼")
                    };
                    let ev = ActiveAlertEvent {
                        id: format!("ev-{}", random_hex8()),
                        kind,
                        symbol: quote.symbol.clone(),
                        title: format!("{arrow} {} supera {:+.2}% hoy", quote.symbol, quote.change_pct),
                        message: format!(
                            "Precio actual: ${:.2} (cierre previo: ${:.2})",
                            quote.price, quote.previous_close
                        ),
                        badge_text: format!("{:+.1}% DÍA", quote.change_pct),
                        severity: AlertSeverity::Critical,
                        created_at: iso_now,
                        created_ts: now as i64,
                        acknowledged: false,
                        visual_only: false,
                        url: None,
                    };
                    self.push_event(ev.clone());
                    triggered.push(ev);
                }
            }
        }

        (triggered, config_dirty)
    }

    pub fn evaluate_breaking_news(
        &mut self,
        cfg: &AppConfig,
        new_items: &[NewsItem],
        now_ts: Option<i64>,
        max_age_sec: i64,
    ) -> Vec<ActiveAlertEvent> {
        if !cfg.news_alerts_enabled {
            return Vec::new();
        }
        let now = now_ts.unwrap_or_else(|| Utc::now().timestamp());
        let iso_now = DateTime::<Utc>::from_timestamp(now, 0)
            .unwrap_or_else(Utc::now)
            .to_rfc3339();
        let min_rank = cfg.news_min_impact.rank();
        let mut events = Vec::new();

        for item in new_items {
            if !item.is_direct || item.impact.rank() < min_rank || (now - item.published_ts) > max_age_sec {
                continue;
            }
            *self.unread_news_by_symbol.entry(item.symbol.clone()).or_insert(0) += 1;
            let ev = ActiveAlertEvent {
                id: format!("news-{}", random_hex8()),
                kind: AlertKind::BreakingNews,
                symbol: item.symbol.clone(),
                title: format!("{} · {}", item.symbol, item.source),
                message: item.title.clone(),
                badge_text: "NEWS".to_string(),
                severity: AlertSeverity::Normal,
                created_at: iso_now.clone(),
                created_ts: now,
                acknowledged: false,
                visual_only: true,
                url: Some(item.url.clone()),
            };
            self.push_event(ev.clone());
            events.push(ev);
        }
        events
    }

    pub fn push_test_alert(&mut self, cfg: &AppConfig, symbol: &str) -> ActiveAlertEvent {
        let now = Utc::now();
        let sym = symbol.trim().to_ascii_uppercase();
        let pause_txt = if cfg.alarm_auto_pause_sec > 0 {
            format!("Se pausará sola en {}s", cfg.alarm_auto_pause_sec)
        } else {
            "Pausa manual".to_string()
        };
        let ev = ActiveAlertEvent {
            id: format!("test-{}", random_hex8()),
            kind: AlertKind::TargetBelow,
            symbol: sym.clone(),
            title: format!("⚠ Prueba de alarma · {sym}"),
            message: format!(
                "Volumen {}% · {pause_txt}.",
                (cfg.alarm_volume * 100.0).round() as i32
            ),
            badge_text: "⚠ TEST".to_string(),
            severity: AlertSeverity::Critical,
            created_at: now.to_rfc3339(),
            created_ts: now.timestamp(),
            acknowledged: false,
            visual_only: false,
            url: None,
        };
        self.push_event(ev.clone());
        ev
    }

    pub fn ringing_price_alerts(&self) -> Vec<ActiveAlertEvent> {
        self.active_events
            .iter()
            .filter(|e| !e.acknowledged && !e.visual_only)
            .cloned()
            .collect()
    }

    pub fn mark_news_read(&mut self, symbol: Option<&str>) {
        if let Some(sym) = symbol {
            let clean = sym.trim().to_ascii_uppercase();
            self.unread_news_by_symbol.remove(&clean);
            for ev in &mut self.active_events {
                if ev.visual_only && ev.symbol == clean {
                    ev.acknowledged = true;
                }
            }
        } else {
            self.unread_news_by_symbol.clear();
            for ev in &mut self.active_events {
                if ev.visual_only {
                    ev.acknowledged = true;
                }
            }
        }
    }

    pub fn acknowledge_all(&mut self) -> usize {
        let mut count = 0;
        for ev in &mut self.active_events {
            if !ev.acknowledged && !ev.visual_only {
                ev.acknowledged = true;
                count += 1;
            }
        }
        count
    }

    pub fn acknowledge_one(&mut self, event_id: &str) -> bool {
        for ev in &mut self.active_events {
            if ev.id == event_id {
                ev.acknowledged = true;
                return true;
            }
        }
        false
    }
}

impl Default for AlertEngine {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::TargetAlert;

    #[test]
    fn triggers_target_below_one_shot() {
        let mut engine = AlertEngine::new();
        let mut cfg = AppConfig::default();
        cfg.target_alerts.push(TargetAlert {
            id: "a1".into(),
            symbol: "NVDA".into(),
            direction: AlertDirection::Below,
            target_price: 140.0,
            note: "Compra".into(),
            enabled: true,
            one_shot: true,
            triggered: false,
            triggered_at: None,
            triggered_price: None,
        });
        let q = Quote {
            symbol: "NVDA".into(),
            price: 139.5,
            previous_close: 145.0,
            change: -5.5,
            change_pct: -3.79,
            session: MarketSession::Regular,
            timestamp: 1700000000,
            short_name: "NVIDIA".into(),
            regular_price: Some(139.5),
            extended_change_pct: None,
            day_high: Some(146.0),
            day_low: Some(139.0),
            volume: Some(1000),
            currency: "USD".into(),
            source: "yahoo-ws".into(),
            sparkline: vec![145.0, 139.5],
        };

        let (evs, dirty) = engine.evaluate_quote(&mut cfg, &q, Some(1700000000.0));
        assert!(dirty);
        assert_eq!(evs.len(), 1);
        assert_eq!(evs[0].kind, AlertKind::TargetBelow);
        assert!(cfg.target_alerts[0].triggered);

        // One-shot should not fire again
        let (evs2, dirty2) = engine.evaluate_quote(&mut cfg, &q, Some(1700000005.0));
        assert!(!dirty2);
        assert!(evs2.is_empty());
    }
}
