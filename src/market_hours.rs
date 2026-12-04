//! US equity market hours classifier (Pre-market, Regular, After-hours, Closed).

use chrono::{DateTime, Datelike, NaiveTime, Timelike, Utc, Weekday};
use chrono_tz::America::New_York;
use serde_json::Value;

use crate::models::{AppConfig, MarketSession};

pub fn classify_session_from_periods(
    now_ts: f64,
    trading_periods: Option<&Value>,
) -> Option<MarketSession> {
    let obj = trading_periods?.as_object()?;

    let in_window = |name: &str| -> bool {
        let Some(win) = obj.get(name).and_then(|v| v.as_object()) else {
            return false;
        };
        let Some(start) = win.get("start").and_then(|v| v.as_f64()) else {
            return false;
        };
        let Some(end) = win.get("end").and_then(|v| v.as_f64()) else {
            return false;
        };
        now_ts >= start && now_ts < end
    };

    if in_window("regular") {
        return Some(MarketSession::Regular);
    }
    if in_window("pre") {
        return Some(MarketSession::Pre);
    }
    if in_window("post") {
        return Some(MarketSession::Post);
    }

    let has_any_valid = ["pre", "regular", "post"].iter().any(|k| {
        obj.get(*k)
            .and_then(|v| v.as_object())
            .map(|w| w.get("start").and_then(|v| v.as_f64()).is_some()
                && w.get("end").and_then(|v| v.as_f64()).is_some())
            .unwrap_or(false)
    });

    if has_any_valid {
        Some(MarketSession::Closed)
    } else {
        None
    }
}

pub fn classify_us_equity_session(
    now_utc: Option<DateTime<Utc>>,
    trading_periods: Option<&Value>,
) -> MarketSession {
    let dt = now_utc.unwrap_or_else(Utc::now);
    let now_ts = dt.timestamp() as f64 + (dt.timestamp_subsec_nanos() as f64 / 1e9);

    if let Some(sess) = classify_session_from_periods(now_ts, trading_periods) {
        return sess;
    }

    let ny = dt.with_timezone(&New_York);
    if matches!(ny.weekday(), Weekday::Sat | Weekday::Sun) {
        return MarketSession::Closed;
    }

    let t = NaiveTime::from_hms_opt(ny.hour(), ny.minute(), ny.second())
        .unwrap_or(NaiveTime::MIN);
    let pre_start = NaiveTime::from_hms_opt(4, 0, 0).unwrap();
    let reg_start = NaiveTime::from_hms_opt(9, 30, 0).unwrap();
    let reg_end = NaiveTime::from_hms_opt(16, 0, 0).unwrap();
    let post_end = NaiveTime::from_hms_opt(20, 0, 0).unwrap();

    if t >= pre_start && t < reg_start {
        MarketSession::Pre
    } else if t >= reg_start && t < reg_end {
        MarketSession::Regular
    } else if t >= reg_end && t < post_end {
        MarketSession::Post
    } else {
        MarketSession::Closed
    }
}

pub fn poll_interval_for_session(session: MarketSession, cfg: &AppConfig) -> u64 {
    match session {
        MarketSession::Regular => cfg.poll_regular_sec,
        MarketSession::Pre | MarketSession::Post => cfg.poll_extended_sec,
        MarketSession::Closed => cfg.poll_closed_sec,
    }
}

pub fn news_poll_interval_for_session(session: MarketSession, cfg: &AppConfig) -> u64 {
    match session {
        MarketSession::Closed => cfg.news_poll_closed_sec,
        _ => cfg.news_poll_active_sec,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use serde_json::json;

    #[test]
    fn classifies_weekday_sessions() {
        // 2026-01-15 (Thursday, EST = UTC-5)
        let pre = Utc.with_ymd_and_hms(2026, 1, 15, 13, 0, 0).unwrap(); // 08:00 NY
        let reg = Utc.with_ymd_and_hms(2026, 1, 15, 15, 0, 0).unwrap(); // 10:00 NY
        let post = Utc.with_ymd_and_hms(2026, 1, 15, 22, 0, 0).unwrap(); // 17:00 NY
        let closed = Utc.with_ymd_and_hms(2026, 1, 15, 2, 0, 0).unwrap(); // 21:00 NY prev day
        assert_eq!(classify_us_equity_session(Some(pre), None), MarketSession::Pre);
        assert_eq!(classify_us_equity_session(Some(reg), None), MarketSession::Regular);
        assert_eq!(classify_us_equity_session(Some(post), None), MarketSession::Post);
        assert_eq!(classify_us_equity_session(Some(closed), None), MarketSession::Closed);
    }

    #[test]
    fn classifies_weekend_closed() {
        let sat = Utc.with_ymd_and_hms(2026, 1, 17, 16, 0, 0).unwrap();
        assert_eq!(classify_us_equity_session(Some(sat), None), MarketSession::Closed);
    }

    #[test]
    fn classifies_from_exchange_periods() {
        let periods = json!({
            "pre": { "start": 1000, "end": 2000 },
            "regular": { "start": 2000, "end": 3000 },
            "post": { "start": 3000, "end": 4000 }
        });
        assert_eq!(classify_session_from_periods(1500.0, Some(&periods)), Some(MarketSession::Pre));
        assert_eq!(classify_session_from_periods(2500.0, Some(&periods)), Some(MarketSession::Regular));
        assert_eq!(classify_session_from_periods(3500.0, Some(&periods)), Some(MarketSession::Post));
        assert_eq!(classify_session_from_periods(4500.0, Some(&periods)), Some(MarketSession::Closed));
    }
}
