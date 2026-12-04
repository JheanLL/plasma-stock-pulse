//! Lightweight Tokio + Axum daemon powering Plasma Stock Pulse with sub-second WebSocket streaming.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::{Message as WsMessage, WebSocket, WebSocketUpgrade};
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{header, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use reqwest::Client;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::{broadcast, mpsc, watch, Mutex, Notify};
use tokio::task::JoinHandle;
use tracing::{info, warn};

use crate::alerts::{AlertEngine, DesktopNotifier};
use crate::config_store::ConfigStore;
use crate::market_hours::{
    classify_us_equity_session, news_poll_interval_for_session, poll_interval_for_session,
};
use crate::models::{
    round_n, ActiveAlertEvent, AlertDirection, AlertKind, AlertSeverity, MarketSession,
    NewsImpact, NewsItem, Quote,
};
use crate::news::{fetch_market_news, fetch_symbol_news, select_important_news};
use crate::providers::{
    fetch_yahoo_chart_series, fetch_yahoo_quote, run_finnhub_ws_forever, run_yahoo_ws_forever,
    search_tickers, ChartCache, YahooLiveTick,
};
use crate::VERSION;

pub fn load_optional_env_file(env_path: &Path) {
    let Ok(content) = fs::read_to_string(env_path) else {
        return;
    };
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            let key = k.trim();
            let val = v.trim().trim_matches('"').trim_matches('\'');
            if !key.is_empty() && std::env::var_os(key).is_none() {
                // SAFETY: called once at startup before spawning worker threads
                unsafe { std::env::set_var(key, val) };
            }
        }
    }
}

pub struct DaemonInner {
    pub store: ConfigStore,
    pub alerts: AlertEngine,
    pub quotes: HashMap<String, Quote>,
    pub last_spark_append_ts: HashMap<String, i64>,
    pub news: HashMap<String, Vec<NewsItem>>,
    pub general_news: Vec<NewsItem>,
    pub seen_news_ids: HashMap<String, HashSet<String>>,
    pub news_hydrated: HashSet<String>,
    pub last_quote_update_ts: i64,
    pub last_news_update_ts: i64,
    pub last_error: Option<String>,
    pub auto_pause_tasks: HashMap<String, JoinHandle<()>>,
}

impl DaemonInner {
    pub fn current_session(&self) -> MarketSession {
        let primary = &self.store.config.primary_symbol;
        if let Some(q) = self.quotes.get(primary) {
            return q.session;
        }
        classify_us_equity_session(None, None)
    }

    pub fn build_state_payload(&self, finnhub_enabled: bool) -> Value {
        let cfg = &self.store.config;
        let primary = &cfg.primary_symbol;
        let ringing = self.alerts.ringing_price_alerts();
        let session = self.current_session();

        let mut ringing_by_symbol: HashMap<String, &ActiveAlertEvent> = HashMap::new();
        for ev in &ringing {
            ringing_by_symbol.entry(ev.symbol.clone()).or_insert(ev);
        }

        let updated_at = if self.last_quote_update_ts > 0 {
            DateTime::<Utc>::from_timestamp(self.last_quote_update_ts, 0).map(|d| d.to_rfc3339())
        } else {
            None
        };
        let news_updated_at = if self.last_news_update_ts > 0 {
            DateTime::<Utc>::from_timestamp(self.last_news_update_ts, 0).map(|d| d.to_rfc3339())
        } else {
            None
        };

        let news_map: HashMap<&String, Vec<&NewsItem>> = self
            .news
            .iter()
            .map(|(sym, items)| (sym, items.iter().take(20).collect()))
            .collect();

        let important_news: HashMap<&String, Vec<NewsItem>> = self
            .news
            .iter()
            .map(|(sym, items)| (sym, select_important_news(items, 12)))
            .collect();

        let recent_events: Vec<&ActiveAlertEvent> = self.alerts.active_events.iter().take(15).collect();

        json!({
            "version": VERSION,
            "primary_symbol": primary,
            "pinned_symbols": cfg.pinned_symbols,
            "session": session,
            "provider_mode": if finnhub_enabled { "yahoo-ws+finnhub-ws" } else { "yahoo-ws" },
            "poll_interval_sec": poll_interval_for_session(session, cfg),
            "updated_at": updated_at,
            "news_updated_at": news_updated_at,
            "last_error": self.last_error,
            "quotes": self.quotes,
            "primary_quote": self.quotes.get(primary),
            "active_alerts": ringing,
            "active_alerts_by_symbol": ringing_by_symbol,
            "top_alert": ringing.first(),
            "unread_news": self.alerts.unread_news_by_symbol,
            "recent_events": recent_events,
            "news": news_map,
            "important_news": important_news,
            "general_news": &self.general_news[..self.general_news.len().min(18)],
            "config": cfg,
        })
    }
}

type CachedImage = (i64, String, Vec<u8>);

pub struct AppState {
    pub inner: Mutex<DaemonInner>,
    pub http: Client,
    pub notifier: DesktopNotifier,
    pub chart_cache: ChartCache,
    pub img_cache: Mutex<HashMap<String, CachedImage>>,
    pub finnhub_api_key: String,
    pub wake_quotes: Notify,
    pub wake_news: Notify,
    pub symbols_tx: watch::Sender<Vec<String>>,
    pub ws_tx: broadcast::Sender<String>,
}

impl AppState {
    pub fn new(store: ConfigStore, finnhub_api_key: String, dry_run_notifier: bool) -> Arc<Self> {
        let initial_symbols = store.config.symbols.clone();
        let (symbols_tx, _) = watch::channel(initial_symbols);
        let (ws_tx, _) = broadcast::channel(128);
        let http = Client::builder()
            .pool_max_idle_per_host(4)
            .tcp_keepalive(Duration::from_secs(30))
            .build()
            .expect("HTTP client");

        Arc::new(Self {
            inner: Mutex::new(DaemonInner {
                store,
                alerts: AlertEngine::new(),
                quotes: HashMap::new(),
                last_spark_append_ts: HashMap::new(),
                news: HashMap::new(),
                general_news: Vec::new(),
                seen_news_ids: HashMap::new(),
                news_hydrated: HashSet::new(),
                last_quote_update_ts: 0,
                last_news_update_ts: 0,
                last_error: None,
                auto_pause_tasks: HashMap::new(),
            }),
            http,
            notifier: DesktopNotifier::new(dry_run_notifier),
            chart_cache: ChartCache::new(),
            img_cache: Mutex::new(HashMap::new()),
            finnhub_api_key: finnhub_api_key.trim().to_string(),
            wake_quotes: Notify::new(),
            wake_news: Notify::new(),
            symbols_tx,
            ws_tx,
        })
    }

    pub fn finnhub_enabled(&self) -> bool {
        !self.finnhub_api_key.is_empty()
    }

    pub fn broadcast_state_payload(&self, payload: &Value) {
        if self.ws_tx.receiver_count() > 0 {
            let msg = json!({ "type": "state", "data": payload }).to_string();
            let _ = self.ws_tx.send(msg);
        }
    }

    pub fn broadcast_tick(&self, symbol: &str, quote: &Quote, session: MarketSession, updated_at: &str) {
        if self.ws_tx.receiver_count() > 0 {
            let msg = json!({
                "type": "tick",
                "symbol": symbol,
                "quote": quote,
                "session": session,
                "updated_at": updated_at,
            })
            .to_string();
            let _ = self.ws_tx.send(msg);
        }
    }

    pub async fn dispatch_notifications(self: &Arc<Self>, events: Vec<ActiveAlertEvent>) {
        let cfg = {
            let guard = self.inner.lock().await;
            guard.store.config.clone()
        };

        for ev in events {
            if ev.visual_only || ev.kind == AlertKind::BreakingNews {
                continue;
            }
            let urgency = if ev.severity == AlertSeverity::Critical {
                "critical"
            } else {
                "normal"
            };
            self.notifier
                .notify(
                    &ev.title,
                    &ev.message,
                    urgency,
                    cfg.sound_enabled && cfg.alarm_volume > 0.0,
                    cfg.desktop_notifications,
                    cfg.alarm_volume,
                    cfg.alarm_auto_pause_sec,
                    &cfg.alarm_sound,
                )
                .await;

            if cfg.alarm_auto_pause_sec > 0 {
                let delay = cfg.alarm_auto_pause_sec;
                let ev_id = ev.id.clone();
                let st = Arc::clone(self);
                let handle = tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_secs(delay as u64)).await;
                    let (stop_audio, payload) = {
                        let mut guard = st.inner.lock().await;
                        guard.alerts.acknowledge_one(&ev_id);
                        guard.auto_pause_tasks.remove(&ev_id);
                        let empty = guard.alerts.ringing_price_alerts().is_empty();
                        let p = guard.build_state_payload(st.finnhub_enabled());
                        (empty, p)
                    };
                    if stop_audio {
                        st.notifier.stop_sound().await;
                    }
                    st.broadcast_state_payload(&payload);
                });
                let mut guard = self.inner.lock().await;
                guard.auto_pause_tasks.insert(ev.id, handle);
            }
        }
    }

    pub async fn apply_yahoo_tick(self: &Arc<Self>, tick: YahooLiveTick) {
        let now = Utc::now().timestamp();
        let mut events_to_dispatch = Vec::new();
        let mut broadcast_full: Option<Value> = None;
        let mut tick_broadcast: Option<(String, Quote, MarketSession, String)> = None;

        {
            let mut guard = self.inner.lock().await;
            if !guard.store.config.symbols.contains(&tick.symbol) {
                return;
            }

            let existing = guard.quotes.get(&tick.symbol).cloned();
            let Some(mut quote) = existing else {
                // Not hydrated yet via REST; wake REST loop to hydrate metadata & previous_close
                self.wake_quotes.notify_one();
                return;
            };

            let price = round_n(tick.price, 4);
            let prev_close = quote.previous_close;
            let session = tick.session_override().unwrap_or(quote.session);

            let (change, change_pct) = if prev_close > 0.0 {
                let c = round_n(price - prev_close, 4);
                let pct = round_n((c / prev_close) * 100.0, 3);
                (c, pct)
            } else {
                (
                    round_n(tick.change.unwrap_or(quote.change), 4),
                    round_n(tick.change_pct.unwrap_or(quote.change_pct), 3),
                )
            };

            let extended_change_pct = match session {
                MarketSession::Post => quote.regular_price.and_then(|reg| {
                    if reg > 0.0 {
                        Some(round_n(((price - reg) / reg) * 100.0, 3))
                    } else {
                        None
                    }
                }),
                MarketSession::Regular => None,
                _ => quote.extended_change_pct,
            };

            let regular_price = if session == MarketSession::Regular {
                Some(price)
            } else {
                quote.regular_price
            };

            let day_high = match (quote.day_high, tick.day_high) {
                (_, Some(h)) if h > 0.0 => Some(round_n(h.max(price), 4)),
                (Some(h), _) => Some(round_n(h.max(price), 4)),
                (None, _) => Some(price),
            };
            let day_low = match (quote.day_low, tick.day_low) {
                (_, Some(l)) if l > 0.0 => Some(round_n(l.min(price), 4)),
                (Some(l), _) => Some(round_n(l.min(price), 4)),
                (None, _) => Some(price),
            };

            // Update sparkline tail immediately so jumps appear in real time
            let p3 = round_n(price, 3);
            let last_append = guard.last_spark_append_ts.get(&tick.symbol).copied().unwrap_or(0);
            if quote.sparkline.is_empty() {
                quote.sparkline = vec![round_n(prev_close, 3), p3];
                guard.last_spark_append_ts.insert(tick.symbol.clone(), now);
            } else {
                let last_val = *quote.sparkline.last().unwrap_or(&p3);
                let pct_jump = if last_val > 0.0 {
                    ((p3 - last_val).abs() / last_val) * 100.0
                } else {
                    0.0
                };
                if (now - last_append) >= 10 || pct_jump >= 0.08 {
                    quote.sparkline.push(p3);
                    if quote.sparkline.len() > 60 {
                        let excess = quote.sparkline.len() - 60;
                        quote.sparkline.drain(0..excess);
                    }
                    guard.last_spark_append_ts.insert(tick.symbol.clone(), now);
                } else if let Some(last) = quote.sparkline.last_mut() {
                    *last = p3;
                }
            }

            quote.price = price;
            quote.change = change;
            quote.change_pct = change_pct;
            quote.session = session;
            quote.timestamp = tick.timestamp;
            quote.regular_price = regular_price;
            quote.extended_change_pct = extended_change_pct;
            quote.day_high = day_high;
            quote.day_low = day_low;
            if let Some(v) = tick.day_volume {
                quote.volume = Some(v);
            }
            quote.source = "yahoo-ws".to_string();

            guard.quotes.insert(tick.symbol.clone(), quote.clone());
            guard.last_quote_update_ts = now;
            guard.last_error = None;

            let inner = &mut *guard;
            let (evs, dirty) = inner
                .alerts
                .evaluate_quote(&mut inner.store.config, &quote, Some(now as f64));
            if dirty {
                inner.store.save();
            }

            if !evs.is_empty() {
                broadcast_full = Some(inner.build_state_payload(self.finnhub_enabled()));
                events_to_dispatch = evs;
            } else {
                let cur_session = inner.current_session();
                let updated_iso = DateTime::<Utc>::from_timestamp(now, 0)
                    .unwrap_or_else(Utc::now)
                    .to_rfc3339();
                tick_broadcast = Some((tick.symbol, quote, cur_session, updated_iso));
            }
        }

        if let Some(payload) = broadcast_full {
            self.broadcast_state_payload(&payload);
        } else if let Some((sym, quote, sess, updated_at)) = tick_broadcast {
            self.broadcast_tick(&sym, &quote, sess, &updated_at);
        }

        if !events_to_dispatch.is_empty() {
            self.dispatch_notifications(events_to_dispatch).await;
        }
    }

    pub async fn apply_finnhub_trade(self: &Arc<Self>, symbol: String, price: f64, ts_s: i64) {
        let tick = YahooLiveTick {
            symbol,
            price,
            timestamp: ts_s,
            market_hours: Some(1),
            change: None,
            change_pct: None,
            day_high: None,
            day_low: None,
            day_volume: None,
        };
        self.apply_yahoo_tick(tick).await;
    }

    pub async fn refresh_quotes_once(self: &Arc<Self>) {
        let symbols = {
            let guard = self.inner.lock().await;
            guard.store.config.symbols.clone()
        };
        if symbols.is_empty() {
            let mut guard = self.inner.lock().await;
            guard.last_error = None;
            return;
        }

        let futs = symbols.iter().map(|s| fetch_yahoo_quote(&self.http, s));
        let results = futures_util::future::join_all(futs).await;

        let mut all_events = Vec::new();
        let payload = {
            let mut guard = self.inner.lock().await;
            let mut any_ok = false;
            let mut dirty = false;
            let now = Utc::now().timestamp();

            for (sym, maybe_q) in symbols.into_iter().zip(results) {
                if let Some(mut q) = maybe_q {
                    any_ok = true;
                    // Preserve fresher WS tick price if it arrived within the last 15 seconds
                    if let Some(prev_q) = guard.quotes.get(&sym) {
                        if prev_q.source == "yahoo-ws" && prev_q.timestamp > q.timestamp {
                            q.price = prev_q.price;
                            q.timestamp = prev_q.timestamp;
                            q.change = round_n(q.price - q.previous_close, 4);
                            if q.previous_close > 0.0 {
                                q.change_pct = round_n((q.change / q.previous_close) * 100.0, 3);
                            }
                            if let Some(last) = q.sparkline.last_mut() {
                                *last = round_n(q.price, 3);
                            }
                            q.source = "yahoo-ws".to_string();
                        }
                    }

                    guard.quotes.insert(sym, q.clone());
                    let inner = &mut *guard;
                    let (evs, d) = inner
                        .alerts
                        .evaluate_quote(&mut inner.store.config, &q, Some(now as f64));
                    if d {
                        dirty = true;
                    }
                    all_events.extend(evs);
                }
            }
            if dirty {
                guard.store.save();
            }
            if any_ok {
                guard.last_quote_update_ts = now;
                guard.last_error = None;
            } else {
                guard.last_error = Some("No se pudo actualizar cotización (reintentando)".to_string());
            }
            guard.build_state_payload(self.finnhub_enabled())
        };

        self.broadcast_state_payload(&payload);
        if !all_events.is_empty() {
            self.dispatch_notifications(all_events).await;
        }
    }

    pub async fn refresh_news_once(self: &Arc<Self>) {
        let market_items = fetch_market_news(&self.http, 35).await;

        let (symbols, company_names, shared_wires) = {
            let mut guard = self.inner.lock().await;
            if !market_items.is_empty() {
                guard.general_news = market_items;
            }
            let syms = guard.store.config.symbols.clone();
            let names: Vec<String> = syms
                .iter()
                .map(|s| {
                    guard
                        .quotes
                        .get(s)
                        .map(|q| q.short_name.clone())
                        .unwrap_or_default()
                })
                .collect();
            (syms, names, guard.general_news.clone())
        };

        let futs = symbols.iter().zip(company_names.iter()).map(|(sym, name)| {
            fetch_symbol_news(&self.http, sym, name, &self.finnhub_api_key, &shared_wires, 24)
        });
        let sym_results = futures_util::future::join_all(futs).await;

        let payload = {
            let mut guard = self.inner.lock().await;
            let now = Utc::now().timestamp();
            let active_set: HashSet<String> = symbols.iter().cloned().collect();

            for (sym, items) in symbols.into_iter().zip(sym_results) {
                let hydrated = guard.news_hydrated.contains(&sym);
                if !hydrated {
                    let seen = guard.seen_news_ids.entry(sym.clone()).or_default();
                    for it in &items {
                        seen.insert(it.id.clone());
                    }
                    guard.news_hydrated.insert(sym.clone());
                } else {
                    let fresh: Vec<NewsItem> = {
                        let seen = guard.seen_news_ids.entry(sym.clone()).or_default();
                        let mut out = Vec::new();
                        for it in &items {
                            if seen.insert(it.id.clone()) {
                                out.push(it.clone());
                            }
                        }
                        if seen.len() > 200 {
                            let keep: HashSet<String> = items.iter().map(|i| i.id.clone()).collect();
                            *seen = keep;
                        }
                        out
                    };
                    if !fresh.is_empty() {
                        let inner = &mut *guard;
                        let _ = inner.alerts.evaluate_breaking_news(
                            &inner.store.config,
                            &fresh,
                            Some(now),
                            2700,
                        );
                    }
                }
                guard.news.insert(sym, items);
            }

            guard.news.retain(|k, _| active_set.contains(k));
            guard.seen_news_ids.retain(|k, _| active_set.contains(k));
            guard.news_hydrated.retain(|k| active_set.contains(k));
            guard.last_news_update_ts = now;
            guard.build_state_payload(self.finnhub_enabled())
        };

        self.broadcast_state_payload(&payload);
    }

    pub fn start_background_tasks(self: &Arc<Self>) -> Vec<JoinHandle<()>> {
        let mut handles = Vec::new();

        // 1. Yahoo Live WebSocket (free, sub-second, PRE/REGULAR/POST)
        let (ytick_tx, mut ytick_rx) = mpsc::channel::<YahooLiveTick>(256);
        let y_syms_rx = self.symbols_tx.subscribe();
        handles.push(tokio::spawn(run_yahoo_ws_forever(y_syms_rx, ytick_tx)));

        let st_ytick = Arc::clone(self);
        handles.push(tokio::spawn(async move {
            while let Some(tick) = ytick_rx.recv().await {
                st_ytick.apply_yahoo_tick(tick).await;
            }
        }));

        // 2. Optional Finnhub WebSocket
        if self.finnhub_enabled() {
            let (fh_tx, mut fh_rx) = mpsc::channel::<(String, f64, i64)>(256);
            let fh_syms_rx = self.symbols_tx.subscribe();
            let key = self.finnhub_api_key.clone();
            handles.push(tokio::spawn(run_finnhub_ws_forever(key, fh_syms_rx, fh_tx)));

            let st_fh = Arc::clone(self);
            handles.push(tokio::spawn(async move {
                while let Some((sym, price, ts)) = fh_rx.recv().await {
                    st_fh.apply_finnhub_trade(sym, price, ts).await;
                }
            }));
        }

        // 3. Yahoo v8 REST quote & intraday sparkline sync loop
        let st_q = Arc::clone(self);
        handles.push(tokio::spawn(async move {
            loop {
                st_q.refresh_quotes_once().await;
                let interval = {
                    let guard = st_q.inner.lock().await;
                    poll_interval_for_session(guard.current_session(), &guard.store.config)
                };
                let _ = tokio::time::timeout(
                    Duration::from_secs(interval),
                    st_q.wake_quotes.notified(),
                )
                .await;
            }
        }));

        // 4. News aggregator loop
        let st_n = Arc::clone(self);
        handles.push(tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(1)).await;
            loop {
                st_n.refresh_news_once().await;
                let interval = {
                    let guard = st_n.inner.lock().await;
                    news_poll_interval_for_session(guard.current_session(), &guard.store.config)
                };
                let _ = tokio::time::timeout(
                    Duration::from_secs(interval),
                    st_n.wake_news.notified(),
                )
                .await;
            }
        }));

        handles
    }
}

pub fn create_router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/health", get(handle_health))
        .route("/state", get(handle_state))
        .route("/ws", get(handle_ws))
        .route("/img", get(handle_img))
        .route("/search", get(handle_search))
        .route("/chart/{symbol}", get(handle_chart))
        .route("/alerts", post(handle_add_alert))
        .route("/alerts/{id}", delete(handle_delete_alert))
        .route("/alerts/{id}/toggle", post(handle_toggle_alert))
        .route("/alerts/{id}/rearm", post(handle_rearm_alert))
        .route("/ack", post(handle_ack))
        .route("/news/read", post(handle_news_read))
        .route("/primary", post(handle_set_primary))
        .route("/symbols", post(handle_add_symbol))
        .route("/symbols/{symbol}", delete(handle_delete_symbol))
        .route("/symbols/{symbol}/pin", post(handle_pin_symbol))
        .route("/settings", post(handle_settings))
        .route("/refresh", post(handle_refresh))
        .route("/test-alert", post(handle_test_alert))
        .with_state(state)
}

async fn handle_health() -> Json<Value> {
    Json(json!({ "ok": true, "version": VERSION }))
}

async fn handle_state(State(st): State<Arc<AppState>>) -> Json<Value> {
    let guard = st.inner.lock().await;
    Json(guard.build_state_payload(st.finnhub_enabled()))
}

async fn handle_ws(
    ws: WebSocketUpgrade,
    State(st): State<Arc<AppState>>,
) -> impl IntoResponse {
    ws.on_upgrade(move |socket| ws_session(socket, st))
}

async fn ws_session(mut socket: WebSocket, st: Arc<AppState>) {
    let mut rx = st.ws_tx.subscribe();

    // Immediately push current state upon connect
    let initial = {
        let guard = st.inner.lock().await;
        json!({ "type": "state", "data": guard.build_state_payload(st.finnhub_enabled()) }).to_string()
    };
    if socket.send(WsMessage::Text(initial.into())).await.is_err() {
        return;
    }

    let mut ping_interval = tokio::time::interval(Duration::from_secs(20));
    ping_interval.tick().await;

    loop {
        tokio::select! {
            msg = rx.recv() => {
                match msg {
                    Ok(txt) => {
                        if socket.send(WsMessage::Text(txt.into())).await.is_err() {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        let full = {
                            let guard = st.inner.lock().await;
                            json!({ "type": "state", "data": guard.build_state_payload(st.finnhub_enabled()) }).to_string()
                        };
                        if socket.send(WsMessage::Text(full.into())).await.is_err() {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
            _ = ping_interval.tick() => {
                if socket.send(WsMessage::Ping(Vec::new().into())).await.is_err() {
                    break;
                }
            }
            incoming = socket.recv() => {
                match incoming {
                    Some(Ok(WsMessage::Close(_))) | Some(Err(_)) | None => break,
                    _ => {}
                }
            }
        }
    }
}

#[derive(Deserialize)]
struct ImgQuery {
    #[serde(default)]
    url: String,
}

fn is_safe_public_img_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let rest = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))?;
    let host = rest.split('/').next()?.split(':').next()?.to_ascii_lowercase();
    if host.is_empty()
        || host == "localhost"
        || host.starts_with("127.")
        || host.starts_with("10.")
        || host.starts_with("192.168.")
        || host.starts_with("169.254.")
        || host.starts_with('[')
        || !host.contains('.')
    {
        return None;
    }
    Some(host)
}

async fn handle_img(
    State(st): State<Arc<AppState>>,
    Query(params): Query<ImgQuery>,
) -> impl IntoResponse {
    let url = params.url.trim().to_string();
    let Some(host) = is_safe_public_img_url(&url) else {
        return (StatusCode::BAD_REQUEST, [(header::CONTENT_TYPE, "text/plain".to_string())], Vec::new());
    };

    let now = Utc::now().timestamp();
    {
        let cache = st.img_cache.lock().await;
        if let Some((exp, ct, bytes)) = cache.get(&url) {
            if *exp > now {
                return (
                    StatusCode::OK,
                    [(header::CONTENT_TYPE, ct.clone())],
                    bytes.clone(),
                );
            }
        }
    }

    let referer = if host.ends_with("investing.com") {
        "https://www.investing.com/".to_string()
    } else {
        format!("https://{host}/")
    };

    let resp = st
        .http
        .get(&url)
        .header(
            "User-Agent",
            "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
        )
        .header("Referer", referer)
        .header("Accept", "image/webp,image/png,image/jpeg,image/*,*/*;q=0.8")
        .timeout(Duration::from_secs(6))
        .send()
        .await;

    let Ok(resp) = resp else {
        return (StatusCode::BAD_GATEWAY, [(header::CONTENT_TYPE, "text/plain".to_string())], Vec::new());
    };
    if !resp.status().is_success() {
        return (StatusCode::NOT_FOUND, [(header::CONTENT_TYPE, "text/plain".to_string())], Vec::new());
    }

    let ct = resp
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("image/jpeg")
        .to_string();
    if !ct.to_ascii_lowercase().starts_with("image/") {
        return (StatusCode::UNSUPPORTED_MEDIA_TYPE, [(header::CONTENT_TYPE, "text/plain".to_string())], Vec::new());
    }

    let Ok(bytes) = resp.bytes().await else {
        return (StatusCode::BAD_GATEWAY, [(header::CONTENT_TYPE, "text/plain".to_string())], Vec::new());
    };
    if bytes.is_empty() || bytes.len() > 768 * 1024 {
        return (StatusCode::PAYLOAD_TOO_LARGE, [(header::CONTENT_TYPE, "text/plain".to_string())], Vec::new());
    }

    let data = bytes.to_vec();
    {
        let mut cache = st.img_cache.lock().await;
        cache.retain(|_, (exp, _, _)| *exp > now);
        if cache.len() >= 64 {
            if let Some(oldest) = cache
                .iter()
                .min_by_key(|(_, (exp, _, _))| *exp)
                .map(|(k, _)| k.clone())
            {
                cache.remove(&oldest);
            }
        }
        cache.insert(url, (now + 1800, ct.clone(), data.clone()));
    }

    (StatusCode::OK, [(header::CONTENT_TYPE, ct)], data)
}

#[derive(Deserialize)]
struct SearchQuery {
    #[serde(default)]
    q: String,
}

async fn handle_search(
    State(st): State<Arc<AppState>>,
    Query(params): Query<SearchQuery>,
) -> Json<Value> {
    let q = params.q.trim();
    if q.is_empty() {
        return Json(json!({ "ok": true, "results": [] }));
    }
    let results = search_tickers(&st.http, q, 7).await;
    Json(json!({ "ok": true, "results": results }))
}

#[derive(Deserialize)]
struct ChartQuery {
    #[serde(default = "default_range")]
    range: String,
}

fn default_range() -> String {
    "1D".to_string()
}

async fn handle_chart(
    State(st): State<Arc<AppState>>,
    AxumPath(symbol): AxumPath<String>,
    Query(params): Query<ChartQuery>,
) -> impl IntoResponse {
    let sym = symbol.trim().to_ascii_uppercase();
    let rk = params.range.trim().to_ascii_uppercase();

    if rk == "1D" {
        let guard = st.inner.lock().await;
        if let Some(q) = guard.quotes.get(&sym) {
            let low = q.day_low.unwrap_or_else(|| {
                q.sparkline.iter().copied().fold(q.price, f64::min)
            });
            let high = q.day_high.unwrap_or_else(|| {
                q.sparkline.iter().copied().fold(q.price, f64::max)
            });
            return (
                StatusCode::OK,
                Json(json!({
                    "ok": true,
                    "chart": {
                        "symbol": sym,
                        "range": "1D",
                        "points": q.sparkline,
                        "reference_price": q.previous_close,
                        "last_price": q.price,
                        "low": low,
                        "high": high,
                        "change": q.change,
                        "change_pct": q.change_pct,
                        "cached": true,
                    }
                })),
            );
        }
    }

    match fetch_yahoo_chart_series(&st.http, &st.chart_cache, &sym, &rk).await {
        Some(series) => (StatusCode::OK, Json(json!({ "ok": true, "chart": series }))),
        None => (
            StatusCode::BAD_GATEWAY,
            Json(json!({ "ok": false, "error": "Chart data unavailable" })),
        ),
    }
}

async fn handle_add_alert(
    State(st): State<Arc<AppState>>,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    let Some(target_price) = body.get("target_price").and_then(|v| v.as_f64()) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": "Missing or invalid target_price" })),
        );
    };
    let dir_str = body
        .get("direction")
        .and_then(|v| v.as_str())
        .unwrap_or("below");
    let direction = match AlertDirection::parse_strict(dir_str) {
        Ok(d) => d,
        Err(e) => return (StatusCode::BAD_REQUEST, Json(json!({ "ok": false, "error": e }))),
    };
    let note = body.get("note").and_then(|v| v.as_str()).unwrap_or("");
    let one_shot = body.get("one_shot").and_then(|v| v.as_bool()).unwrap_or(true);

    let (alert, events, need_wake, syms, payload) = {
        let mut guard = st.inner.lock().await;
        let sym = body
            .get("symbol")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .map(|s| s.to_string())
            .unwrap_or_else(|| guard.store.config.primary_symbol.clone());

        let alert = match guard
            .store
            .add_target_alert(&sym, direction, target_price, note, one_shot)
        {
            Ok(a) => a,
            Err(e) => return (StatusCode::BAD_REQUEST, Json(json!({ "ok": false, "error": e }))),
        };

        let cached = guard.quotes.get(&alert.symbol).cloned();
        let mut evs = Vec::new();
        let mut wake = false;
        if let Some(q) = cached {
            let inner = &mut *guard;
            let (e, dirty) = inner
                .alerts
                .evaluate_quote(&mut inner.store.config, &q, None);
            if dirty {
                inner.store.save();
            }
            evs = e;
        } else {
            wake = true;
        }

        let syms = guard.store.config.symbols.clone();
        let payload = guard.build_state_payload(st.finnhub_enabled());
        (alert, evs, wake, syms, payload)
    };

    let _ = st.symbols_tx.send(syms);
    if need_wake {
        st.wake_quotes.notify_one();
    }
    st.broadcast_state_payload(&payload);
    if !events.is_empty() {
        st.dispatch_notifications(events).await;
    }

    (StatusCode::CREATED, Json(json!({ "ok": true, "alert": alert })))
}

async fn handle_delete_alert(
    State(st): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> impl IntoResponse {
    let (removed, payload) = {
        let mut guard = st.inner.lock().await;
        let r = guard.store.remove_target_alert(&id);
        let p = guard.build_state_payload(st.finnhub_enabled());
        (r, p)
    };
    if !removed {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "ok": false, "error": "Alert not found" })),
        );
    }
    st.broadcast_state_payload(&payload);
    (StatusCode::OK, Json(json!({ "ok": true })))
}

async fn handle_toggle_alert(
    State(st): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
    body: Option<Json<Value>>,
) -> impl IntoResponse {
    let enabled = body.and_then(|Json(v)| v.get("enabled").and_then(|b| b.as_bool()));
    let (alert, payload) = {
        let mut guard = st.inner.lock().await;
        let a = guard.store.toggle_target_alert(&id, enabled);
        let p = guard.build_state_payload(st.finnhub_enabled());
        (a, p)
    };
    match alert {
        Some(a) => {
            st.broadcast_state_payload(&payload);
            (StatusCode::OK, Json(json!({ "ok": true, "alert": a })))
        }
        None => (
            StatusCode::NOT_FOUND,
            Json(json!({ "ok": false, "error": "Alert not found" })),
        ),
    }
}

async fn handle_rearm_alert(
    State(st): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> impl IntoResponse {
    let (alert, payload) = {
        let mut guard = st.inner.lock().await;
        let a = guard.store.rearm_target_alert(&id);
        let p = guard.build_state_payload(st.finnhub_enabled());
        (a, p)
    };
    match alert {
        Some(a) => {
            st.broadcast_state_payload(&payload);
            (StatusCode::OK, Json(json!({ "ok": true, "alert": a })))
        }
        None => (
            StatusCode::NOT_FOUND,
            Json(json!({ "ok": false, "error": "Alert not found" })),
        ),
    }
}

async fn handle_ack(
    State(st): State<Arc<AppState>>,
    body: Option<Json<Value>>,
) -> Json<Value> {
    let event_id = body
        .and_then(|Json(v)| v.get("id").and_then(|s| s.as_str()).map(|s| s.to_string()));

    if let Some(ev_id) = event_id {
        let (ok, stop_audio, payload) = {
            let mut guard = st.inner.lock().await;
            if let Some(h) = guard.auto_pause_tasks.remove(&ev_id) {
                h.abort();
            }
            let ok = guard.alerts.acknowledge_one(&ev_id);
            let empty = guard.alerts.ringing_price_alerts().is_empty();
            let p = guard.build_state_payload(st.finnhub_enabled());
            (ok, empty, p)
        };
        if stop_audio {
            st.notifier.stop_sound().await;
        }
        st.broadcast_state_payload(&payload);
        return Json(json!({ "ok": ok }));
    }

    let (count, payload) = {
        let mut guard = st.inner.lock().await;
        for (_, h) in guard.auto_pause_tasks.drain() {
            h.abort();
        }
        let c = guard.alerts.acknowledge_all();
        let p = guard.build_state_payload(st.finnhub_enabled());
        (c, p)
    };
    st.notifier.stop_sound().await;
    st.broadcast_state_payload(&payload);
    Json(json!({ "ok": true, "acknowledged": count }))
}

async fn handle_news_read(
    State(st): State<Arc<AppState>>,
    body: Option<Json<Value>>,
) -> Json<Value> {
    let sym = body
        .and_then(|Json(v)| v.get("symbol").and_then(|s| s.as_str()).map(|s| s.to_string()));
    let (unread, payload) = {
        let mut guard = st.inner.lock().await;
        guard.alerts.mark_news_read(sym.as_deref());
        let u = guard.alerts.unread_news_by_symbol.clone();
        let p = guard.build_state_payload(st.finnhub_enabled());
        (u, p)
    };
    st.broadcast_state_payload(&payload);
    Json(json!({ "ok": true, "unread_news": unread }))
}

async fn handle_set_primary(
    State(st): State<Arc<AppState>>,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    let Some(sym_raw) = body.get("symbol").and_then(|v| v.as_str()) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": "Missing symbol" })),
        );
    };
    let (sym, syms, payload) = {
        let mut guard = st.inner.lock().await;
        let s = match guard.store.set_primary_symbol(sym_raw) {
            Ok(s) => s,
            Err(e) => return (StatusCode::BAD_REQUEST, Json(json!({ "ok": false, "error": e }))),
        };
        let syms = guard.store.config.symbols.clone();
        let p = guard.build_state_payload(st.finnhub_enabled());
        (s, syms, p)
    };
    let _ = st.symbols_tx.send(syms);
    st.wake_quotes.notify_one();
    st.wake_news.notify_one();
    st.broadcast_state_payload(&payload);
    (StatusCode::OK, Json(json!({ "ok": true, "primary_symbol": sym })))
}

async fn handle_add_symbol(
    State(st): State<Arc<AppState>>,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    let Some(sym_raw) = body.get("symbol").and_then(|v| v.as_str()) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": "Missing symbol" })),
        );
    };
    let pin = body.get("pin").and_then(|v| v.as_bool()).unwrap_or(false);
    let select = body.get("select").and_then(|v| v.as_bool()).unwrap_or(true);

    let (symbols, pinned, primary, payload) = {
        let mut guard = st.inner.lock().await;
        let symbols = match guard.store.add_symbol(sym_raw, pin) {
            Ok(s) => s,
            Err(e) => return (StatusCode::BAD_REQUEST, Json(json!({ "ok": false, "error": e }))),
        };
        if select {
            let _ = guard.store.set_primary_symbol(sym_raw);
        }
        let pinned = guard.store.config.pinned_symbols.clone();
        let primary = guard.store.config.primary_symbol.clone();
        let p = guard.build_state_payload(st.finnhub_enabled());
        (symbols, pinned, primary, p)
    };

    let _ = st.symbols_tx.send(symbols.clone());
    st.wake_quotes.notify_one();
    st.wake_news.notify_one();
    st.broadcast_state_payload(&payload);
    (
        StatusCode::CREATED,
        Json(json!({
            "ok": true,
            "symbols": symbols,
            "pinned_symbols": pinned,
            "primary_symbol": primary,
        })),
    )
}

async fn handle_delete_symbol(
    State(st): State<Arc<AppState>>,
    AxumPath(symbol): AxumPath<String>,
) -> Json<Value> {
    let clean = symbol.trim().to_ascii_uppercase();
    let (symbols, pinned, primary, payload) = {
        let mut guard = st.inner.lock().await;
        let symbols = guard.store.remove_symbol(&clean);
        if !symbols.contains(&clean) {
            guard.quotes.remove(&clean);
            guard.last_spark_append_ts.remove(&clean);
            guard.news.remove(&clean);
            guard.seen_news_ids.remove(&clean);
            guard.news_hydrated.remove(&clean);
            guard.alerts.mark_news_read(Some(&clean));
        }
        let pinned = guard.store.config.pinned_symbols.clone();
        let primary = guard.store.config.primary_symbol.clone();
        let p = guard.build_state_payload(st.finnhub_enabled());
        (symbols, pinned, primary, p)
    };

    let _ = st.symbols_tx.send(symbols.clone());
    st.broadcast_state_payload(&payload);
    Json(json!({
        "ok": true,
        "symbols": symbols,
        "pinned_symbols": pinned,
        "primary_symbol": primary,
    }))
}

async fn handle_pin_symbol(
    State(st): State<Arc<AppState>>,
    AxumPath(symbol): AxumPath<String>,
    body: Option<Json<Value>>,
) -> impl IntoResponse {
    let pinned_opt = body.and_then(|Json(v)| v.get("pinned").and_then(|b| b.as_bool()));
    let (pins, payload) = {
        let mut guard = st.inner.lock().await;
        match guard.store.toggle_pin_symbol(&symbol, pinned_opt) {
            Ok(pins) => {
                let p = guard.build_state_payload(st.finnhub_enabled());
                (Ok(pins), Some(p))
            }
            Err(e) => (Err(e), None),
        }
    };
    match pins {
        Ok(pins) => {
            if let Some(p) = payload {
                st.broadcast_state_payload(&p);
            }
            (StatusCode::OK, Json(json!({ "ok": true, "pinned_symbols": pins })))
        }
        Err(e) => (StatusCode::NOT_FOUND, Json(json!({ "ok": false, "error": e }))),
    }
}

async fn handle_settings(
    State(st): State<Arc<AppState>>,
    Json(body): Json<Value>,
) -> Json<Value> {
    let mut stop_sound = false;
    let (cfg_val, payload) = {
        let mut guard = st.inner.lock().await;
        let cfg = &mut guard.store.config;
        if let Some(v) = body.get("sound_enabled").and_then(|v| v.as_bool()) {
            cfg.sound_enabled = v;
            if !v {
                stop_sound = true;
            }
        }
        if let Some(v) = body.get("alarm_sound").and_then(|v| v.as_str()) {
            let trimmed: String = v.trim().chars().take(200).collect();
            if !trimmed.is_empty() {
                cfg.alarm_sound = trimmed;
            }
        }
        if let Some(v) = body.get("alarm_volume").and_then(|v| v.as_f64()) {
            cfg.alarm_volume = round_n(v.clamp(0.0, 1.0), 2);
        }
        if let Some(v) = body.get("alarm_auto_pause_sec").and_then(|v| v.as_u64()) {
            cfg.alarm_auto_pause_sec = (v as u32).min(120);
        }
        if let Some(v) = body.get("desktop_notifications").and_then(|v| v.as_bool()) {
            cfg.desktop_notifications = v;
        }
        if let Some(v) = body.get("news_alerts_enabled").and_then(|v| v.as_bool()) {
            cfg.news_alerts_enabled = v;
        }
        if let Some(v) = body.get("news_min_impact").and_then(|v| v.as_str()) {
            cfg.news_min_impact = NewsImpact::parse_lossy(v);
        }
        if let Some(v) = body.get("spike_enabled").and_then(|v| v.as_bool()) {
            cfg.spike.enabled = v;
        }
        if let Some(v) = body.get("spike_window_pct").and_then(|v| v.as_f64()) {
            cfg.spike.window_pct = v.max(0.2);
        }
        if let Some(v) = body.get("spike_intraday_pct").and_then(|v| v.as_f64()) {
            cfg.spike.intraday_pct = v.max(0.5);
        }
        guard.store.save();
        let cfg_clone = guard.store.config.clone();
        let p = guard.build_state_payload(st.finnhub_enabled());
        (cfg_clone, p)
    };

    if stop_sound {
        st.notifier.stop_sound().await;
    }
    st.broadcast_state_payload(&payload);
    Json(json!({ "ok": true, "config": cfg_val }))
}

async fn handle_refresh(State(st): State<Arc<AppState>>) -> Json<Value> {
    st.wake_quotes.notify_one();
    st.wake_news.notify_one();
    Json(json!({ "ok": true }))
}

async fn handle_test_alert(
    State(st): State<Arc<AppState>>,
    body: Option<Json<Value>>,
) -> Json<Value> {
    let custom_sym = body
        .and_then(|Json(v)| v.get("symbol").and_then(|s| s.as_str()).map(|s| s.to_string()));
    let (ev, payload) = {
        let mut guard = st.inner.lock().await;
        let sym = custom_sym
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| guard.store.config.primary_symbol.clone());
        let cfg_clone = guard.store.config.clone();
        let ev = guard.alerts.push_test_alert(&cfg_clone, &sym);
        let p = guard.build_state_payload(st.finnhub_enabled());
        (ev, p)
    };
    st.broadcast_state_payload(&payload);
    st.dispatch_notifications(vec![ev.clone()]).await;
    Json(json!({ "ok": true, "event": ev }))
}

pub async fn serve(host: String, port: u16, config_path: Option<std::path::PathBuf>) {
    let data_dir = config_path
        .as_ref()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(crate::config_store::default_data_dir);
    load_optional_env_file(&data_dir.join(".env"));
    let finnhub_key = std::env::var("FINNHUB_API_KEY").unwrap_or_default();

    let store = ConfigStore::load_or_init(config_path);
    let syms_str = store.config.symbols.join(",");
    let pins_str = store.config.pinned_symbols.join(",");
    let mode = if finnhub_key.trim().is_empty() {
        "yahoo-ws"
    } else {
        "yahoo-ws+finnhub-ws"
    };

    let state = AppState::new(store, finnhub_key, false);
    let bg_handles = state.start_background_tasks();
    let app = create_router(Arc::clone(&state));

    let addr = format!("{host}:{port}");
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .expect("Failed to bind loopback port");

    info!(
        "Plasma Stock Pulse v{VERSION} (Rust) listening on http://{addr} (symbols={syms_str}, pinned={pins_str}, mode={mode})"
    );

    let shutdown = async {
        let ctrl_c = async {
            let _ = tokio::signal::ctrl_c().await;
        };
        #[cfg(unix)]
        let terminate = async {
            if let Ok(mut sig) =
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            {
                sig.recv().await;
            }
        };
        #[cfg(not(unix))]
        let terminate = std::future::pending::<()>();

        tokio::select! {
            _ = ctrl_c => {},
            _ = terminate => {},
        }
    };

    if let Err(e) = axum::serve(listener, app)
        .with_graceful_shutdown(shutdown)
        .await
    {
        warn!("Server error: {e}");
    }

    state.notifier.stop_sound().await;
    for h in bg_handles {
        h.abort();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    #[tokio::test]
    async fn api_health_and_symbols_roundtrip() {
        let tmp = std::env::temp_dir().join(format!("psp-test-{}.json", crate::models::random_hex8()));
        let store = ConfigStore::load_or_init(Some(tmp.clone()));
        let state = AppState::new(store, String::new(), true);
        let app = create_router(state);

        let resp = app
            .clone()
            .oneshot(Request::builder().uri("/health").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);

        let resp2 = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/symbols")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"symbol":"NVDA","pin":true}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp2.status(), StatusCode::CREATED);

        let _ = fs::remove_file(&tmp);
    }
}
