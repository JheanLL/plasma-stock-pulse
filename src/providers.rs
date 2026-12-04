//! Real-time stock price providers:
//! - Yahoo Finance Live WebSocket (`wss://streamer.finance.yahoo.com/?version=2`, free, sub-second, PRE/REGULAR/POST)
//! - Yahoo Finance v8 REST (initial hydration, intraday 1D sparkline, historical 1W/1M/1Y/5Y charts, search autocomplete)
//! - Optional Finnhub WebSocket (`wss://ws.finnhub.io`)

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use chrono::{DateTime, Utc};
use futures_util::{SinkExt, StreamExt};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;
use tracing::{debug, info, warn};

use crate::market_hours::classify_us_equity_session;
use crate::models::{round_n, MarketSession, Quote};

pub const YAHOO_HOSTS: [&str; 2] = [
    "https://query1.finance.yahoo.com",
    "https://query2.finance.yahoo.com",
];
pub const USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64) PlasmaStockPulse/0.2";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChartSeries {
    pub symbol: String,
    pub range: String,
    pub points: Vec<f64>,
    pub reference_price: f64,
    pub last_price: f64,
    pub low: f64,
    pub high: f64,
    pub change: f64,
    pub change_pct: f64,
    pub cached: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchResult {
    pub symbol: String,
    pub name: String,
    #[serde(rename = "type")]
    pub quote_type: String,
    pub exchange: String,
}

/// A real-time tick decoded from Yahoo Finance's protobuf WebSocket stream.
#[derive(Debug, Clone)]
pub struct YahooLiveTick {
    pub symbol: String,
    pub price: f64,
    pub timestamp: i64,
    pub market_hours: Option<i32>,
    pub change: Option<f64>,
    pub change_pct: Option<f64>,
    pub day_high: Option<f64>,
    pub day_low: Option<f64>,
    pub day_volume: Option<u64>,
}

impl YahooLiveTick {
    pub fn session_override(&self) -> Option<MarketSession> {
        match self.market_hours {
            Some(0) => Some(MarketSession::Pre),
            Some(1) => Some(MarketSession::Regular),
            Some(2) | Some(3) => Some(MarketSession::Post),
            _ => None,
        }
    }
}

pub struct ChartCache {
    inner: Mutex<ChartCacheInner>,
}

struct ChartCacheInner {
    entries: HashMap<(String, String), (f64, ChartSeries)>,
    rate_limited_until: f64,
}

impl ChartCache {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(ChartCacheInner {
                entries: HashMap::new(),
                rate_limited_until: 0.0,
            }),
        }
    }
}

impl Default for ChartCache {
    fn default() -> Self {
        Self::new()
    }
}

fn now_unix_f64() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

fn chart_range_spec(range_key: &str) -> (&'static str, &'static str, &'static str, f64) {
    match range_key.trim().to_ascii_uppercase().as_str() {
        "1W" => ("1W", "5d", "30m", 900.0),
        "1M" => ("1M", "1mo", "1d", 3600.0),
        "1Y" => ("1Y", "1y", "1wk", 21600.0),
        "5Y" => ("5Y", "5y", "1mo", 86400.0),
        _ => ("1D", "1d", "1m", 30.0),
    }
}

pub fn downsample_series(values: &[f64], max_points: usize) -> Vec<f64> {
    let n = values.len();
    if n <= max_points || max_points < 2 {
        return values.iter().map(|&v| round_n(v, 3)).collect();
    }
    let step = (n - 1) as f64 / (max_points - 1) as f64;
    let mut out = Vec::with_capacity(max_points);
    for i in 0..(max_points - 1) {
        let idx = ((i as f64) * step).round() as usize;
        out.push(round_n(values[idx.min(n - 1)], 3));
    }
    out.push(round_n(values[n - 1], 3));
    out
}

pub fn parse_yahoo_history_payload(
    symbol: &str,
    range_key: &str,
    payload: &Value,
) -> Option<ChartSeries> {
    let result = payload
        .get("chart")?
        .get("result")?
        .as_array()?
        .first()?;
    let meta = result.get("meta").and_then(|v| v.as_object());
    let closes = result
        .get("indicators")?
        .get("quote")?
        .as_array()?
        .first()?
        .get("close")?
        .as_array()?;

    let valid: Vec<f64> = closes.iter().filter_map(|v| v.as_f64()).collect();
    if valid.len() < 2 {
        return None;
    }

    let points = downsample_series(&valid, 64);
    let ref_price = meta
        .and_then(|m| m.get("chartPreviousClose").and_then(|v| v.as_f64()))
        .unwrap_or(points[0]);
    let last_price = *points.last()?;
    let change = round_n(last_price - ref_price, 4);
    let change_pct = if ref_price > 0.0 {
        round_n((change / ref_price) * 100.0, 2)
    } else {
        0.0
    };
    let low = valid.iter().copied().fold(f64::INFINITY, f64::min);
    let high = valid.iter().copied().fold(f64::NEG_INFINITY, f64::max);

    Some(ChartSeries {
        symbol: symbol.to_ascii_uppercase(),
        range: range_key.to_string(),
        points,
        reference_price: round_n(ref_price, 4),
        last_price: round_n(last_price, 4),
        low: round_n(low, 4),
        high: round_n(high, 4),
        change,
        change_pct,
        cached: false,
    })
}

pub async fn fetch_yahoo_chart_series(
    http: &Client,
    cache: &ChartCache,
    symbol: &str,
    range_key: &str,
) -> Option<ChartSeries> {
    let clean = symbol.trim().to_ascii_uppercase();
    let (rk, yf_range, yf_interval, ttl_sec) = chart_range_spec(range_key);
    let key = (clean.clone(), rk.to_string());
    let now = now_unix_f64();

    let fallback_cached = {
        let guard = cache.inner.lock().ok()?;
        if let Some((exp, series)) = guard.entries.get(&key) {
            if now < *exp {
                let mut out = series.clone();
                out.cached = true;
                return Some(out);
            }
            if now < guard.rate_limited_until {
                let mut out = series.clone();
                out.cached = true;
                return Some(out);
            }
            Some(series.clone())
        } else {
            if now < guard.rate_limited_until {
                return None;
            }
            None
        }
    };

    let mut params = vec![("interval", yf_interval), ("range", yf_range)];
    if rk == "1D" {
        params.push(("includePrePost", "true"));
    }

    for host in YAHOO_HOSTS {
        let url = format!("{host}/v8/finance/chart/{}", urlencoding::encode(&clean));
        let resp = http
            .get(&url)
            .query(&params)
            .header("User-Agent", USER_AGENT)
            .header("Accept", "application/json")
            .timeout(Duration::from_secs(8))
            .send()
            .await;

        let Ok(resp) = resp else { continue };
        if resp.status().as_u16() == 429 {
            if let Ok(mut guard) = cache.inner.lock() {
                guard.rate_limited_until = now_unix_f64() + 180.0;
            }
            break;
        }
        if !resp.status().is_success() {
            continue;
        }
        let Ok(payload) = resp.json::<Value>().await else {
            continue;
        };
        if let Some(parsed) = parse_yahoo_history_payload(&clean, rk, &payload) {
            if let Ok(mut guard) = cache.inner.lock() {
                let now_ts = now_unix_f64();
                guard.entries.retain(|_, (exp, _)| *exp > now_ts);
                if guard.entries.len() >= 32 {
                    if let Some(oldest) = guard
                        .entries
                        .iter()
                        .min_by(|a, b| a.1 .0.partial_cmp(&b.1 .0).unwrap_or(std::cmp::Ordering::Equal))
                        .map(|(k, _)| k.clone())
                    {
                        guard.entries.remove(&oldest);
                    }
                }
                guard.entries.insert(key, (now_ts + ttl_sec, parsed.clone()));
            }
            return Some(parsed);
        }
    }

    fallback_cached.map(|mut s| {
        s.cached = true;
        s
    })
}

pub fn parse_yahoo_chart_payload(
    symbol: &str,
    payload: &Value,
    now_ts: Option<f64>,
) -> Option<Quote> {
    let result = payload
        .get("chart")?
        .get("result")?
        .as_array()?
        .first()?;
    let meta = result.get("meta")?.as_object()?;

    let now = now_ts.unwrap_or_else(now_unix_f64);
    let dt_utc = DateTime::<Utc>::from_timestamp(now as i64, 0).unwrap_or_else(Utc::now);
    let periods = meta.get("currentTradingPeriod");
    let session = classify_us_equity_session(Some(dt_utc), periods);

    let timestamps = result
        .get("timestamp")
        .and_then(|v| v.as_array())
        .map(|a| a.as_slice())
        .unwrap_or(&[]);
    let closes = result
        .get("indicators")
        .and_then(|v| v.get("quote"))
        .and_then(|v| v.as_array())
        .and_then(|a| a.first())
        .and_then(|v| v.get("close"))
        .and_then(|v| v.as_array())
        .map(|a| a.as_slice())
        .unwrap_or(&[]);

    let mut valid_closes: Vec<f64> = Vec::new();
    let mut latest_bar_price: Option<f64> = None;
    let mut latest_bar_ts: Option<i64> = None;

    for (ts_v, cl_v) in timestamps.iter().zip(closes.iter()) {
        if let (Some(ts), Some(c)) = (ts_v.as_i64(), cl_v.as_f64()) {
            valid_closes.push(c);
            latest_bar_price = Some(c);
            latest_bar_ts = Some(ts);
        }
    }

    let regular_price = meta
        .get("regularMarketPrice")
        .and_then(|v| v.as_f64())
        .or(latest_bar_price);

    let previous_close = meta
        .get("chartPreviousClose")
        .and_then(|v| v.as_f64())
        .or_else(|| meta.get("previousClose").and_then(|v| v.as_f64()))
        .or(regular_price)?;

    let mut quote_ts = meta
        .get("regularMarketTime")
        .and_then(|v| v.as_i64())
        .or(latest_bar_ts)
        .unwrap_or(now as i64);
    let mut extended_change_pct: Option<f64> = None;

    let price = match session {
        MarketSession::Pre => {
            if let Some(pre) = meta.get("preMarketPrice").and_then(|v| v.as_f64()) {
                quote_ts = meta
                    .get("preMarketTime")
                    .and_then(|v| v.as_i64())
                    .or(latest_bar_ts)
                    .unwrap_or(now as i64);
                Some(pre)
            } else if let Some(lp) = latest_bar_price {
                quote_ts = latest_bar_ts.unwrap_or(now as i64);
                Some(lp)
            } else {
                regular_price
            }
        }
        MarketSession::Post => {
            let p = if let Some(post) = meta.get("postMarketPrice").and_then(|v| v.as_f64()) {
                quote_ts = meta
                    .get("postMarketTime")
                    .and_then(|v| v.as_i64())
                    .or(latest_bar_ts)
                    .unwrap_or(now as i64);
                Some(post)
            } else if let Some(lp) = latest_bar_price {
                quote_ts = latest_bar_ts.unwrap_or(now as i64);
                Some(lp)
            } else {
                regular_price
            };
            if let (Some(pv), Some(reg)) = (p, regular_price) {
                if reg > 0.0 {
                    extended_change_pct = Some(round_n(((pv - reg) / reg) * 100.0, 3));
                }
            }
            p
        }
        MarketSession::Regular => {
            quote_ts = meta
                .get("regularMarketTime")
                .and_then(|v| v.as_i64())
                .or(latest_bar_ts)
                .unwrap_or(now as i64);
            regular_price.or(latest_bar_price)
        }
        MarketSession::Closed => {
            let p = if let Some(lp) = latest_bar_price {
                quote_ts = latest_bar_ts.unwrap_or(quote_ts);
                Some(lp)
            } else if let Some(fd) = meta.get("fulldayPrice").and_then(|v| v.as_f64()) {
                Some(fd)
            } else {
                regular_price
            };
            if let (Some(pv), Some(reg)) = (p, regular_price) {
                if reg > 0.0 && (pv - reg).abs() > 1e-6 {
                    extended_change_pct = Some(round_n(((pv - reg) / reg) * 100.0, 3));
                }
            }
            p
        }
    }?;

    let sparkline = if !valid_closes.is_empty() {
        if (valid_closes[valid_closes.len() - 1] - price).abs() > 1e-4 {
            valid_closes.push(price);
        }
        downsample_series(&valid_closes, 56)
    } else {
        vec![round_n(previous_close, 3), round_n(price, 3)]
    };

    let change = round_n(price - previous_close, 4);
    let change_pct = if previous_close > 0.0 {
        round_n((change / previous_close) * 100.0, 3)
    } else {
        0.0
    };

    let day_high = meta
        .get("regularMarketDayHigh")
        .and_then(|v| v.as_f64())
        .map(|v| round_n(v, 4));
    let day_low = meta
        .get("regularMarketDayLow")
        .and_then(|v| v.as_f64())
        .map(|v| round_n(v, 4));
    let volume = meta
        .get("regularMarketVolume")
        .and_then(|v| v.as_u64());
    let short_name = meta
        .get("shortName")
        .or_else(|| meta.get("longName"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let sym = meta
        .get("symbol")
        .and_then(|v| v.as_str())
        .unwrap_or(symbol)
        .to_ascii_uppercase();
    let currency = meta
        .get("currency")
        .and_then(|v| v.as_str())
        .unwrap_or("USD")
        .to_string();

    Some(Quote {
        symbol: sym,
        price: round_n(price, 4),
        previous_close: round_n(previous_close, 4),
        change,
        change_pct,
        session,
        timestamp: quote_ts,
        short_name,
        regular_price: regular_price.map(|v| round_n(v, 4)),
        extended_change_pct,
        day_high,
        day_low,
        volume,
        currency,
        source: "yahoo".to_string(),
        sparkline,
    })
}

pub async fn fetch_yahoo_quote(http: &Client, symbol: &str) -> Option<Quote> {
    let clean = symbol.trim().to_ascii_uppercase();
    for host in YAHOO_HOSTS {
        let url = format!("{host}/v8/finance/chart/{}", urlencoding::encode(&clean));
        let resp = http
            .get(&url)
            .query(&[
                ("interval", "1m"),
                ("range", "1d"),
                ("includePrePost", "true"),
            ])
            .header("User-Agent", USER_AGENT)
            .header("Accept", "application/json")
            .timeout(Duration::from_secs(8))
            .send()
            .await;

        let Ok(resp) = resp else {
            debug!("Yahoo fetch error ({host}) for {clean}");
            continue;
        };
        if !resp.status().is_success() {
            debug!("Yahoo {host} HTTP {} for {clean}", resp.status());
            continue;
        }
        let Ok(payload) = resp.json::<Value>().await else {
            continue;
        };
        if let Some(q) = parse_yahoo_chart_payload(&clean, &payload, None) {
            return Some(q);
        }
    }
    None
}

pub fn parse_yahoo_search_payload(payload: &Value, limit: usize) -> Vec<SearchResult> {
    let Some(quotes) = payload.get("quotes").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    let mut ranked: Vec<(u8, SearchResult)> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    for row in quotes {
        let Some(obj) = row.as_object() else { continue };
        let sym = obj
            .get("symbol")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_ascii_uppercase();
        let qtype = obj
            .get("quoteType")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_ascii_uppercase();
        if sym.is_empty()
            || seen.contains(&sym)
            || !matches!(qtype.as_str(), "EQUITY" | "ETF" | "INDEX" | "CRYPTOCURRENCY")
        {
            continue;
        }
        if sym.contains('=') || (sym.contains('^') && qtype != "INDEX") {
            continue;
        }
        seen.insert(sym.clone());

        let exch = obj
            .get("exchDisp")
            .or_else(|| obj.get("exchange"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let name = obj
            .get("shortname")
            .or_else(|| obj.get("longname"))
            .and_then(|v| v.as_str())
            .unwrap_or(&sym)
            .trim()
            .to_string();

        let priority = if qtype == "EQUITY"
            && matches!(exch.as_str(), "NASDAQ" | "NYSE" | "NYSEArca" | "AMEX")
        {
            0
        } else if matches!(qtype.as_str(), "EQUITY" | "ETF") {
            1
        } else {
            2
        };

        ranked.push((
            priority,
            SearchResult {
                symbol: sym,
                name,
                quote_type: qtype,
                exchange: exch,
            },
        ));
    }

    ranked.sort_by_key(|(p, _)| *p);
    ranked.into_iter().take(limit).map(|(_, r)| r).collect()
}

pub async fn search_tickers(http: &Client, query: &str, limit: usize) -> Vec<SearchResult> {
    let clean = query.trim();
    if clean.is_empty() {
        return Vec::new();
    }
    for host in YAHOO_HOSTS {
        let url = format!("{host}/v1/finance/search");
        let resp = http
            .get(&url)
            .query(&[("q", clean), ("quotesCount", "12"), ("newsCount", "0")])
            .header("User-Agent", USER_AGENT)
            .header("Accept", "application/json")
            .timeout(Duration::from_secs(5))
            .send()
            .await;

        let Ok(resp) = resp else { continue };
        if !resp.status().is_success() {
            continue;
        }
        if let Ok(payload) = resp.json::<Value>().await {
            return parse_yahoo_search_payload(&payload, limit);
        }
    }
    Vec::new()
}

// ---------------------------------------------------------------------------
// Yahoo Finance Live WebSocket (Protobuf PricingData decoder + streamer)
// ---------------------------------------------------------------------------

fn read_varint(buf: &[u8], pos: &mut usize) -> Option<u64> {
    let mut val: u64 = 0;
    let mut shift: u32 = 0;
    while *pos < buf.len() {
        let b = buf[*pos];
        *pos += 1;
        val |= ((b & 0x7f) as u64) << shift;
        if b & 0x80 == 0 {
            return Some(val);
        }
        shift += 7;
        if shift >= 64 {
            return None;
        }
    }
    None
}

fn zigzag_decode(n: u64) -> i64 {
    ((n >> 1) as i64) ^ (-((n & 1) as i64))
}

/// Decode a base64-encoded Yahoo Finance `PricingData` protobuf message.
pub fn decode_yahoo_pricing_base64(b64: &str) -> Option<YahooLiveTick> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b64.trim())
        .ok()?;
    decode_yahoo_pricing_bytes(&bytes)
}

pub fn decode_yahoo_pricing_bytes(buf: &[u8]) -> Option<YahooLiveTick> {
    let mut pos = 0usize;
    let mut symbol = String::new();
    let mut price: Option<f64> = None;
    let mut ts_ms: Option<i64> = None;
    let mut market_hours: Option<i32> = None;
    let mut change_pct: Option<f64> = None;
    let mut change: Option<f64> = None;
    let mut day_volume: Option<u64> = None;
    let mut day_high: Option<f64> = None;
    let mut day_low: Option<f64> = None;

    while pos < buf.len() {
        let tag = read_varint(buf, &mut pos)?;
        let field_num = tag >> 3;
        let wire_type = tag & 7;

        match wire_type {
            0 => {
                let raw = read_varint(buf, &mut pos)?;
                match field_num {
                    3 => ts_ms = Some(zigzag_decode(raw)),
                    7 => market_hours = Some(raw as i32),
                    9 => {
                        let v = zigzag_decode(raw);
                        if v >= 0 {
                            day_volume = Some(v as u64);
                        }
                    }
                    _ => {}
                }
            }
            1 => {
                if pos + 8 > buf.len() {
                    break;
                }
                pos += 8;
            }
            2 => {
                let len = read_varint(buf, &mut pos)? as usize;
                if pos + len > buf.len() {
                    break;
                }
                let slice = &buf[pos..pos + len];
                pos += len;
                if field_num == 1 {
                    if let Ok(s) = std::str::from_utf8(slice) {
                        symbol = s.trim().to_ascii_uppercase();
                    }
                }
            }
            5 => {
                if pos + 4 > buf.len() {
                    break;
                }
                let arr: [u8; 4] = buf[pos..pos + 4].try_into().ok()?;
                pos += 4;
                let v = f32::from_le_bytes(arr) as f64;
                if v.is_finite() {
                    match field_num {
                        2 => price = Some(v),
                        8 => change_pct = Some(v),
                        10 => day_high = Some(v),
                        11 => day_low = Some(v),
                        12 => change = Some(v),
                        _ => {}
                    }
                }
            }
            _ => break,
        }
    }

    let price = price?;
    if symbol.is_empty() || price <= 0.0 {
        return None;
    }

    let timestamp = ts_ms
        .map(|ms| if ms > 10_000_000_000 { ms / 1000 } else { ms })
        .unwrap_or_else(|| Utc::now().timestamp());

    Some(YahooLiveTick {
        symbol,
        price,
        timestamp,
        market_hours,
        change,
        change_pct,
        day_high,
        day_low,
        day_volume,
    })
}

/// Persistent real-time WebSocket client for Yahoo Finance (`wss://streamer.finance.yahoo.com/?version=2`).
pub async fn run_yahoo_ws_forever(
    mut symbols_rx: tokio::sync::watch::Receiver<Vec<String>>,
    tick_tx: mpsc::Sender<YahooLiveTick>,
) {
    let mut backoff_secs: u64 = 2;

    loop {
        let initial_syms = symbols_rx.borrow().clone();
        if initial_syms.is_empty() {
            if symbols_rx.changed().await.is_err() {
                return;
            }
            continue;
        }

        let mut req = match "wss://streamer.finance.yahoo.com/?version=2".into_client_request() {
            Ok(r) => r,
            Err(_) => {
                tokio::time::sleep(Duration::from_secs(5)).await;
                continue;
            }
        };
        req.headers_mut().insert(
            "User-Agent",
            USER_AGENT.parse().expect("valid UA header"),
        );

        match tokio_tungstenite::connect_async(req).await {
            Ok((ws_stream, _)) => {
                backoff_secs = 2;
                let (mut write, mut read) = ws_stream.split();
                let mut subscribed: HashSet<String> = HashSet::new();

                let syms = symbols_rx.borrow().clone();
                if !syms.is_empty() {
                    let sub_msg = json!({ "subscribe": syms }).to_string();
                    if write.send(Message::Text(sub_msg.into())).await.is_ok() {
                        subscribed.extend(syms.iter().cloned());
                        info!("Yahoo live WebSocket connected for {:?}", syms);
                    }
                }

                let mut ping_interval = tokio::time::interval(Duration::from_secs(25));
                ping_interval.tick().await;

                loop {
                    tokio::select! {
                        changed = symbols_rx.changed() => {
                            if changed.is_err() {
                                return;
                            }
                            let desired: HashSet<String> = symbols_rx.borrow().iter().cloned().collect();
                            let to_sub: Vec<String> = desired.difference(&subscribed).cloned().collect();
                            let to_unsub: Vec<String> = subscribed.difference(&desired).cloned().collect();
                            if !to_sub.is_empty() {
                                let msg = json!({ "subscribe": to_sub }).to_string();
                                if write.send(Message::Text(msg.into())).await.is_err() {
                                    break;
                                }
                            }
                            if !to_unsub.is_empty() {
                                let msg = json!({ "unsubscribe": to_unsub }).to_string();
                                if write.send(Message::Text(msg.into())).await.is_err() {
                                    break;
                                }
                            }
                            subscribed = desired;
                        }
                        _ = ping_interval.tick() => {
                            if write.send(Message::Ping(Vec::new().into())).await.is_err() {
                                break;
                            }
                        }
                        maybe_msg = read.next() => {
                            match maybe_msg {
                                Some(Ok(Message::Text(txt))) => {
                                    let s = txt.as_str();
                                    let b64_payload = if s.starts_with('{') {
                                        serde_json::from_str::<Value>(s)
                                            .ok()
                                            .and_then(|v| v.get("message").and_then(|m| m.as_str()).map(|m| m.to_string()))
                                    } else {
                                        Some(s.to_string())
                                    };
                                    if let Some(b64) = b64_payload {
                                        if let Some(tick) = decode_yahoo_pricing_base64(&b64) {
                                            let _ = tick_tx.try_send(tick);
                                        }
                                    }
                                }
                                Some(Ok(Message::Ping(p))) => {
                                    let _ = write.send(Message::Pong(p)).await;
                                }
                                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => {
                                    break;
                                }
                                _ => {}
                            }
                        }
                    }
                }
            }
            Err(err) => {
                warn!("Yahoo live WS disconnected ({err}); reconnecting in {backoff_secs}s");
            }
        }

        tokio::time::sleep(Duration::from_secs(backoff_secs)).await;
        backoff_secs = (backoff_secs * 2).min(60);
    }
}

/// Optional Finnhub WebSocket streamer (if `FINNHUB_API_KEY` is provided).
pub async fn run_finnhub_ws_forever(
    api_key: String,
    mut symbols_rx: tokio::sync::watch::Receiver<Vec<String>>,
    trade_tx: mpsc::Sender<(String, f64, i64)>,
) {
    if api_key.trim().is_empty() {
        return;
    }
    let mut backoff_secs: u64 = 2;
    let url = format!("wss://ws.finnhub.io?token={}", api_key.trim());

    loop {
        let initial_syms = symbols_rx.borrow().clone();
        if initial_syms.is_empty() {
            if symbols_rx.changed().await.is_err() {
                return;
            }
            continue;
        }

        match tokio_tungstenite::connect_async(&url).await {
            Ok((ws_stream, _)) => {
                backoff_secs = 2;
                let (mut write, mut read) = ws_stream.split();
                let mut subscribed: HashSet<String> = HashSet::new();

                let syms = symbols_rx.borrow().clone();
                for sym in syms {
                    let msg = json!({ "type": "subscribe", "symbol": sym }).to_string();
                    if write.send(Message::Text(msg.into())).await.is_ok() {
                        subscribed.insert(sym);
                    }
                }
                info!("Finnhub WebSocket connected for {:?}", subscribed);

                let mut ping_interval = tokio::time::interval(Duration::from_secs(25));
                ping_interval.tick().await;

                loop {
                    tokio::select! {
                        changed = symbols_rx.changed() => {
                            if changed.is_err() {
                                return;
                            }
                            let desired: HashSet<String> = symbols_rx.borrow().iter().cloned().collect();
                            for sym in desired.difference(&subscribed) {
                                let msg = json!({ "type": "subscribe", "symbol": sym }).to_string();
                                if write.send(Message::Text(msg.into())).await.is_err() {
                                    break;
                                }
                            }
                            for sym in subscribed.difference(&desired) {
                                let msg = json!({ "type": "unsubscribe", "symbol": sym }).to_string();
                                if write.send(Message::Text(msg.into())).await.is_err() {
                                    break;
                                }
                            }
                            subscribed = desired;
                        }
                        _ = ping_interval.tick() => {
                            if write.send(Message::Ping(Vec::new().into())).await.is_err() {
                                break;
                            }
                        }
                        maybe_msg = read.next() => {
                            match maybe_msg {
                                Some(Ok(Message::Text(txt))) => {
                                    if let Ok(val) = serde_json::from_str::<Value>(txt.as_str()) {
                                        if val.get("type").and_then(|v| v.as_str()) == Some("trade") {
                                            if let Some(arr) = val.get("data").and_then(|v| v.as_array()) {
                                                let mut latest: HashMap<String, (f64, i64)> = HashMap::new();
                                                for item in arr {
                                                    if let (Some(sym), Some(p), Some(t)) = (
                                                        item.get("s").and_then(|v| v.as_str()),
                                                        item.get("p").and_then(|v| v.as_f64()),
                                                        item.get("t").and_then(|v| v.as_i64()),
                                                    ) {
                                                        latest.insert(sym.to_ascii_uppercase(), (p, t / 1000));
                                                    }
                                                }
                                                for (sym, (price, ts_s)) in latest {
                                                    let _ = trade_tx.try_send((sym, price, ts_s));
                                                }
                                            }
                                        }
                                    }
                                }
                                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                                _ => {}
                            }
                        }
                    }
                }
            }
            Err(err) => {
                warn!("Finnhub WS disconnected ({err}); reconnecting in {backoff_secs}s");
            }
        }

        tokio::time::sleep(Duration::from_secs(backoff_secs)).await;
        backoff_secs = (backoff_secs * 2).min(60);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_real_yahoo_protobuf_ticks() {
        let tick = decode_yahoo_pricing_base64(
            "CgROVkRBFec9DEMY0NKnlshoKgNOTVMwCDgARTeA28BlUEAlwdgBBPUCUEAlwf0CN4DbwA==",
        )
        .expect("should decode NVDA tick");
        assert_eq!(tick.symbol, "NVDA");
        assert!((tick.price - 140.2418).abs() < 0.01);
        assert_eq!(tick.market_hours, Some(0));
        assert_eq!(tick.session_override(), Some(MarketSession::Pre));
        assert!(tick.timestamp > 1_700_000_000);
    }

    #[test]
    fn downsamples_preserving_endpoints() {
        let vals: Vec<f64> = (0..200).map(|i| 100.0 + i as f64).collect();
        let ds = downsample_series(&vals, 56);
        assert_eq!(ds.len(), 56);
        assert_eq!(ds[0], 100.0);
        assert_eq!(*ds.last().unwrap(), 299.0);
    }
}
