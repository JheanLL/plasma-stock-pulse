"""Real-time stock price providers (Yahoo Finance v8 + intraday sparkline + search autocomplete + Finnhub WS)."""

from __future__ import annotations

import asyncio
import json
import logging
import time
from datetime import datetime, timezone
from typing import Any, Awaitable, Callable, Optional

import aiohttp

from .market_hours import classify_us_equity_session
from .models import MarketSession, Quote

logger = logging.getLogger(__name__)

YAHOO_HOSTS = (
    "https://query1.finance.yahoo.com",
    "https://query2.finance.yahoo.com",
)
USER_AGENT = "Mozilla/5.0 (X11; Linux x86_64) PlasmaStockPulse/0.3"

ALLOWED_SEARCH_TYPES = {"EQUITY", "ETF", "INDEX", "CRYPTOCURRENCY"}

CHART_RANGE_SPECS: dict[str, tuple[str, str, int]] = {
    # key: (yahoo_range, yahoo_interval, cache_ttl_seconds)
    "1D": ("1d", "1m", 30),
    "1W": ("5d", "30m", 900),       # 15 min cache
    "1M": ("1mo", "1d", 3600),      # 1 hour cache
    "1Y": ("1y", "1wk", 21600),     # 6 hour cache
    "5Y": ("5y", "1mo", 86400),     # 24 hour cache
}

_chart_cache: dict[tuple[str, str], tuple[float, dict[str, Any]]] = {}
_chart_429_until: float = 0.0


def parse_yahoo_history_payload(
    symbol: str,
    range_key: str,
    payload: dict[str, Any],
) -> Optional[dict[str, Any]]:
    """Parse Yahoo v8 chart JSON for 1W/1M/1Y/5Y into a compact cached chart series."""
    chart = payload.get("chart")
    if not isinstance(chart, dict):
        return None
    results = chart.get("result")
    if not isinstance(results, list) or not results:
        return None

    result = results[0]
    meta = result.get("meta") or {}
    quote_blocks = (result.get("indicators") or {}).get("quote") or []
    closes = quote_blocks[0].get("close") if quote_blocks and isinstance(quote_blocks[0], dict) else []
    valid = [float(c) for c in closes if c is not None]
    if len(valid) < 2:
        return None

    points = downsample_series(valid, max_points=64)
    ref_price = float(meta.get("chartPreviousClose") or points[0])
    last_price = points[-1]
    change = round(last_price - ref_price, 4)
    change_pct = round((change / ref_price) * 100.0, 2) if ref_price > 0 else 0.0

    return {
        "symbol": symbol.upper(),
        "range": range_key,
        "points": points,
        "reference_price": round(ref_price, 4),
        "last_price": round(last_price, 4),
        "low": round(min(valid), 4),
        "high": round(max(valid), 4),
        "change": change,
        "change_pct": change_pct,
        "cached": False,
    }


async def fetch_yahoo_chart_series(
    http: aiohttp.ClientSession,
    symbol: str,
    range_key: str,
    timeout_sec: float = 8.0,
) -> Optional[dict[str, Any]]:
    """Fetch 1W/1M/1Y/5Y chart series with aggressive TTL caching and 429 protection."""
    global _chart_429_until

    clean = symbol.upper().strip()
    rk = range_key.upper().strip()
    if rk not in CHART_RANGE_SPECS:
        rk = "1D"

    yf_range, yf_interval, ttl_sec = CHART_RANGE_SPECS[rk]
    cache_key = (clean, rk)
    now = time.time()

    cached_entry = _chart_cache.get(cache_key)
    if cached_entry is not None and now < cached_entry[0]:
        out = dict(cached_entry[1])
        out["cached"] = True
        return out

    if now < _chart_429_until:
        if cached_entry is not None:
            out = dict(cached_entry[1])
            out["cached"] = True
            return out
        return None

    headers = {"User-Agent": USER_AGENT, "Accept": "application/json"}
    params = {"interval": yf_interval, "range": yf_range}
    if rk == "1D":
        params["includePrePost"] = "true"
    timeout = aiohttp.ClientTimeout(total=timeout_sec)

    for host in YAHOO_HOSTS:
        url = f"{host}/v8/finance/chart/{clean}"
        try:
            async with http.get(url, params=params, headers=headers, timeout=timeout) as resp:
                if resp.status == 429:
                    _chart_429_until = time.time() + 180.0
                    break
                if resp.status != 200:
                    continue
                payload = await resp.json(content_type=None)
                parsed = parse_yahoo_history_payload(clean, rk, payload)
                if parsed is not None:
                    now_ts = time.time()
                    # Prune expired entries and cap cache size to keep RAM footprint bounded
                    for k in [k for k, (exp, _) in _chart_cache.items() if exp <= now_ts]:
                        _chart_cache.pop(k, None)
                    if len(_chart_cache) >= 32:
                        oldest_key = min(_chart_cache.items(), key=lambda item: item[1][0])[0]
                        _chart_cache.pop(oldest_key, None)
                    _chart_cache[cache_key] = (now_ts + ttl_sec, parsed)
                    return parsed
        except (aiohttp.ClientError, asyncio.TimeoutError, ValueError):
            continue

    if cached_entry is not None:
        out = dict(cached_entry[1])
        out["cached"] = True
        return out
    return None


def downsample_series(values: list[float], max_points: int = 56) -> list[float]:
    """Downsample intraday closes cleanly while preserving endpoints and local shape."""
    n = len(values)
    if n <= max_points:
        return [round(v, 3) for v in values]
    step = (n - 1) / (max_points - 1)
    out = [round(values[int(round(i * step))], 3) for i in range(max_points - 1)]
    out.append(round(values[-1], 3))
    return out


def parse_yahoo_chart_payload(
    symbol: str,
    payload: dict[str, Any],
    now_ts: Optional[float] = None,
) -> Optional[Quote]:
    """Parse Yahoo Finance v8 chart JSON into a Quote with intraday sparkline and extended hours."""
    chart = payload.get("chart")
    if not isinstance(chart, dict):
        return None
    results = chart.get("result")
    if not isinstance(results, list) or not results:
        return None

    result = results[0]
    meta = result.get("meta") or {}
    if not isinstance(meta, dict):
        return None

    now = float(now_ts if now_ts is not None else time.time())
    dt_utc = datetime.fromtimestamp(now, tz=timezone.utc)
    periods = meta.get("currentTradingPeriod")
    session: MarketSession = classify_us_equity_session(dt_utc, periods)

    timestamps = result.get("timestamp") or []
    quote_blocks = (result.get("indicators") or {}).get("quote") or []
    closes = quote_blocks[0].get("close") if quote_blocks and isinstance(quote_blocks[0], dict) else []

    valid_closes: list[float] = []
    latest_bar_price: Optional[float] = None
    latest_bar_ts: Optional[int] = None
    if isinstance(timestamps, list) and isinstance(closes, list):
        for ts, close in zip(timestamps, closes):
            if close is not None and ts is not None:
                c_val = float(close)
                valid_closes.append(c_val)
                latest_bar_price = c_val
                latest_bar_ts = int(ts)

    regular_price_raw = meta.get("regularMarketPrice")
    regular_price = float(regular_price_raw) if regular_price_raw is not None else latest_bar_price

    prev_close_raw = meta.get("chartPreviousClose")
    if prev_close_raw is None:
        prev_close_raw = meta.get("previousClose")
    if prev_close_raw is None:
        prev_close_raw = regular_price
    if prev_close_raw is None:
        return None
    previous_close = float(prev_close_raw)

    price: Optional[float] = None
    quote_ts: int = int(meta.get("regularMarketTime") or latest_bar_ts or now)
    extended_change_pct: Optional[float] = None

    if session == "PRE":
        pre_meta = meta.get("preMarketPrice")
        if pre_meta is not None:
            price = float(pre_meta)
            quote_ts = int(meta.get("preMarketTime") or latest_bar_ts or now)
        elif latest_bar_price is not None:
            price = latest_bar_price
            quote_ts = int(latest_bar_ts or now)
        else:
            price = regular_price
    elif session == "POST":
        post_meta = meta.get("postMarketPrice")
        if post_meta is not None:
            price = float(post_meta)
            quote_ts = int(meta.get("postMarketTime") or latest_bar_ts or now)
        elif latest_bar_price is not None:
            price = latest_bar_price
            quote_ts = int(latest_bar_ts or now)
        else:
            price = regular_price
        if price is not None and regular_price and regular_price > 0:
            extended_change_pct = round(((price - regular_price) / regular_price) * 100.0, 3)
    elif session == "REGULAR":
        price = regular_price if regular_price is not None else latest_bar_price
        quote_ts = int(meta.get("regularMarketTime") or latest_bar_ts or now)
    else:
        fullday = meta.get("fulldayPrice")
        if latest_bar_price is not None:
            price = latest_bar_price
            quote_ts = int(latest_bar_ts or quote_ts)
        elif fullday is not None:
            price = float(fullday)
        else:
            price = regular_price
        if price is not None and regular_price and regular_price > 0 and abs(price - regular_price) > 1e-6:
            extended_change_pct = round(((price - regular_price) / regular_price) * 100.0, 3)

    if price is None:
        return None

    # Ensure live tick is reflected as the rightmost point of the intraday curve
    if valid_closes:
        if abs(valid_closes[-1] - price) > 1e-4:
            valid_closes.append(price)
        sparkline = downsample_series(valid_closes, max_points=56)
    else:
        sparkline = [round(previous_close, 3), round(price, 3)]

    change = round(price - previous_close, 4)
    change_pct = round((change / previous_close) * 100.0, 3) if previous_close > 0 else 0.0

    day_high = float(meta["regularMarketDayHigh"]) if meta.get("regularMarketDayHigh") is not None else None
    day_low = float(meta["regularMarketDayLow"]) if meta.get("regularMarketDayLow") is not None else None
    volume = int(meta["regularMarketVolume"]) if meta.get("regularMarketVolume") is not None else None
    short_name = str(meta.get("shortName") or meta.get("longName") or "").strip()

    return Quote(
        symbol=str(meta.get("symbol") or symbol).upper(),
        price=round(price, 4),
        previous_close=round(previous_close, 4),
        change=change,
        change_pct=change_pct,
        session=session,
        timestamp=quote_ts,
        short_name=short_name,
        regular_price=round(regular_price, 4) if regular_price is not None else None,
        extended_change_pct=extended_change_pct,
        day_high=round(day_high, 4) if day_high is not None else None,
        day_low=round(day_low, 4) if day_low is not None else None,
        volume=volume,
        currency=str(meta.get("currency") or "USD"),
        source="yahoo",
        sparkline=sparkline,
    )


async def fetch_yahoo_quote(
    http: aiohttp.ClientSession,
    symbol: str,
    timeout_sec: float = 8.0,
) -> Optional[Quote]:
    """Fetch live quote (including pre/post market and intraday series) from Yahoo Finance v8."""
    clean = symbol.upper().strip()
    headers = {"User-Agent": USER_AGENT, "Accept": "application/json"}
    params = {
        "interval": "1m",
        "range": "1d",
        "includePrePost": "true",
    }
    timeout = aiohttp.ClientTimeout(total=timeout_sec)

    for host in YAHOO_HOSTS:
        url = f"{host}/v8/finance/chart/{clean}"
        try:
            async with http.get(url, params=params, headers=headers, timeout=timeout) as resp:
                if resp.status != 200:
                    logger.debug("Yahoo %s HTTP %s for %s", host, resp.status, clean)
                    continue
                payload = await resp.json(content_type=None)
                quote = parse_yahoo_chart_payload(clean, payload)
                if quote is not None:
                    return quote
        except (aiohttp.ClientError, asyncio.TimeoutError, ValueError) as exc:
            logger.debug("Yahoo fetch error (%s) for %s: %s", host, clean, exc)
            continue
    return None


def parse_yahoo_search_payload(payload: dict[str, Any], limit: int = 7) -> list[dict[str, str]]:
    """Filter and rank Yahoo Finance autocomplete suggestions (equities & ETFs first)."""
    quotes = payload.get("quotes") or []
    if not isinstance(quotes, list):
        return []

    ranked: list[tuple[int, dict[str, str]]] = []
    seen: set[str] = set()
    for row in quotes:
        if not isinstance(row, dict):
            continue
        sym = str(row.get("symbol") or "").upper().strip()
        qtype = str(row.get("quoteType") or "").upper().strip()
        if not sym or sym in seen or qtype not in ALLOWED_SEARCH_TYPES:
            continue
        if "=" in sym or ("^" in sym and qtype != "INDEX"):
            continue
        seen.add(sym)
        exch = str(row.get("exchDisp") or row.get("exchange") or "").strip()
        name = str(row.get("shortname") or row.get("longname") or sym).strip()

        priority = 2
        if qtype == "EQUITY" and exch in ("NASDAQ", "NYSE", "NYSEArca", "AMEX"):
            priority = 0
        elif qtype in ("EQUITY", "ETF"):
            priority = 1

        ranked.append(
            (
                priority,
                {
                    "symbol": sym,
                    "name": name,
                    "type": qtype,
                    "exchange": exch,
                },
            )
        )

    ranked.sort(key=lambda item: item[0])
    return [item[1] for item in ranked[:limit]]


async def search_tickers(
    http: aiohttp.ClientSession,
    query: str,
    limit: int = 7,
    timeout_sec: float = 5.0,
) -> list[dict[str, str]]:
    """Query Yahoo Finance autocomplete for ticker symbols & company names."""
    clean = query.strip()
    if not clean:
        return []
    headers = {"User-Agent": USER_AGENT, "Accept": "application/json"}
    params = {"q": clean, "quotesCount": "12", "newsCount": "0"}
    timeout = aiohttp.ClientTimeout(total=timeout_sec)

    for host in YAHOO_HOSTS:
        url = f"{host}/v1/finance/search"
        try:
            async with http.get(url, params=params, headers=headers, timeout=timeout) as resp:
                if resp.status != 200:
                    continue
                payload = await resp.json(content_type=None)
                return parse_yahoo_search_payload(payload, limit=limit)
        except (aiohttp.ClientError, asyncio.TimeoutError, ValueError):
            continue
    return []


class FinnhubStreamClient:
    """Optional sub-second WebSocket trade streamer using Finnhub's free tier."""

    def __init__(
        self,
        api_key: str,
        on_trade: Callable[[str, float, int], Awaitable[None]],
    ) -> None:
        self.api_key = api_key.strip()
        self.on_trade = on_trade
        self._subscribed: set[str] = set()
        self._ws: Optional[aiohttp.ClientWebSocketResponse] = None

    @property
    def enabled(self) -> bool:
        return bool(self.api_key)

    async def sync_symbols(self, symbols: list[str]) -> None:
        desired = {s.upper().strip() for s in symbols if s.strip()}
        if self._ws is None or self._ws.closed:
            self._subscribed = desired
            return
        for sym in desired - self._subscribed:
            await self._ws.send_json({"type": "subscribe", "symbol": sym})
        for sym in self._subscribed - desired:
            await self._ws.send_json({"type": "unsubscribe", "symbol": sym})
        self._subscribed = desired

    async def run_forever(
        self,
        http: aiohttp.ClientSession,
        get_symbols: Callable[[], list[str]],
        should_stream: Callable[[], bool],
    ) -> None:
        if not self.enabled:
            return
        backoff = 2.0
        while True:
            if not should_stream():
                await asyncio.sleep(15.0)
                continue

            url = f"wss://ws.finnhub.io?token={self.api_key}"
            try:
                async with http.ws_connect(url, heartbeat=25.0) as ws:
                    self._ws = ws
                    backoff = 2.0
                    self._subscribed = set()
                    await self.sync_symbols(get_symbols())
                    logger.info("Finnhub WebSocket connected for %s", sorted(self._subscribed))

                    async for msg in ws:
                        if not should_stream():
                            break
                        if msg.type == aiohttp.WSMsgType.TEXT:
                            try:
                                data = json.loads(msg.data)
                            except json.JSONDecodeError:
                                continue
                            if data.get("type") == "trade":
                                trades = data.get("data") or []
                                latest: dict[str, tuple[float, int]] = {}
                                for item in trades:
                                    sym = item.get("s")
                                    price = item.get("p")
                                    ts_ms = item.get("t")
                                    if sym and price is not None and ts_ms is not None:
                                        latest[str(sym).upper()] = (float(price), int(ts_ms // 1000))
                                for sym, (price, ts_s) in latest.items():
                                    await self.on_trade(sym, price, ts_s)
                        elif msg.type in (aiohttp.WSMsgType.CLOSED, aiohttp.WSMsgType.ERROR):
                            break
            except asyncio.CancelledError:
                raise
            except Exception as exc:
                logger.warning("Finnhub WS disconnected (%s); reconnecting in %.0fs", exc, backoff)
            finally:
                self._ws = None

            await asyncio.sleep(backoff)
            backoff = min(backoff * 2.0, 60.0)
