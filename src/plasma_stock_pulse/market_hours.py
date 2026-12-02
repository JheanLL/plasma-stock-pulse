"""US equity market hours classifier (Pre-market, Regular, After-hours, Closed)."""

from __future__ import annotations

from datetime import datetime, time
from typing import Any, Optional
from zoneinfo import ZoneInfo

from .models import AppConfig, MarketSession

NY_TZ = ZoneInfo("America/New_York")

PRE_START = time(4, 0)
REGULAR_START = time(9, 30)
REGULAR_END = time(16, 0)
POST_END = time(20, 0)


def classify_session_from_periods(
    now_ts: float,
    trading_periods: Optional[dict[str, Any]],
) -> Optional[MarketSession]:
    """Classify session using exchange-provided Unix timestamps from Yahoo meta.currentTradingPeriod.

    Handles holidays and early-close days automatically because exchange periods reflect actual
    trading windows. Returns None if metadata is missing or malformed.
    """
    if not isinstance(trading_periods, dict):
        return None

    def _in_window(name: str) -> bool:
        win = trading_periods.get(name)
        if not isinstance(win, dict):
            return False
        start = win.get("start")
        end = win.get("end")
        if start is None or end is None:
            return False
        return float(start) <= now_ts < float(end)

    if _in_window("regular"):
        return "REGULAR"
    if _in_window("pre"):
        return "PRE"
    if _in_window("post"):
        return "POST"

    # If valid windows existed and now_ts is outside all of them, market is CLOSED.
    if any(
        isinstance(trading_periods.get(k), dict)
        and trading_periods[k].get("start") is not None
        and trading_periods[k].get("end") is not None
        for k in ("pre", "regular", "post")
    ):
        return "CLOSED"
    return None


def classify_us_equity_session(
    now_utc: Optional[datetime] = None,
    trading_periods: Optional[dict[str, Any]] = None,
) -> MarketSession:
    """Return PRE, REGULAR, POST, or CLOSED for US equities (NYSE/Nasdaq)."""
    dt = now_utc or datetime.now(tz=NY_TZ)
    now_ts = dt.timestamp()

    from_meta = classify_session_from_periods(now_ts, trading_periods)
    if from_meta is not None:
        return from_meta

    ny_dt = dt.astimezone(NY_TZ)
    # Saturday (5) and Sunday (6) are always closed
    if ny_dt.weekday() >= 5:
        return "CLOSED"

    t = ny_dt.time()
    if PRE_START <= t < REGULAR_START:
        return "PRE"
    if REGULAR_START <= t < REGULAR_END:
        return "REGULAR"
    if REGULAR_END <= t < POST_END:
        return "POST"
    return "CLOSED"


def poll_interval_for_session(session: MarketSession, cfg: AppConfig) -> int:
    """Smart adaptive poll interval to stay real-time when active and hibernate when closed."""
    if session == "REGULAR":
        return cfg.poll_regular_sec
    if session in ("PRE", "POST"):
        return cfg.poll_extended_sec
    return cfg.poll_closed_sec


def news_poll_interval_for_session(session: MarketSession, cfg: AppConfig) -> int:
    if session == "CLOSED":
        return cfg.news_poll_closed_sec
    return cfg.news_poll_active_sec
