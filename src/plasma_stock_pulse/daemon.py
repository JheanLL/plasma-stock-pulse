"""Lightweight asyncio + aiohttp daemon powering Plasma Stock Pulse."""

from __future__ import annotations

import argparse
import asyncio
import gc
import logging
import os
import signal
import time
from datetime import datetime, timezone
from pathlib import Path
from typing import Optional

from aiohttp import ClientSession, TCPConnector, web

from . import __version__
from .alerts import AlertEngine, DesktopNotifier
from .config_store import ConfigStore, default_data_dir
from .market_hours import (
    classify_us_equity_session,
    news_poll_interval_for_session,
    poll_interval_for_session,
)
from .models import MarketSession, NewsItem, Quote
from .news import fetch_market_news, fetch_symbol_news, select_important_news
from .providers import (
    FinnhubStreamClient,
    fetch_yahoo_chart_series,
    fetch_yahoo_quote,
    search_tickers,
)

logger = logging.getLogger("plasma_stock_pulse")


def load_optional_env_file(env_path: Path) -> None:
    """Load simple KEY=VALUE lines from an optional local .env file without overriding existing env."""
    if not env_path.is_file():
        return
    try:
        for raw_line in env_path.read_text(encoding="utf-8").splitlines():
            line = raw_line.strip()
            if not line or line.startswith("#") or "=" not in line:
                continue
            key, val = line.split("=", 1)
            key = key.strip()
            val = val.strip().strip('"').strip("'")
            if key and key not in os.environ:
                os.environ[key] = val
    except OSError:
        pass


class StockPulseDaemon:
    """Coordinates live quotes, ranked news, interruptible alarms, and loopback JSON API."""

    def __init__(
        self,
        store: Optional[ConfigStore] = None,
        notifier: Optional[DesktopNotifier] = None,
        finnhub_api_key: str = "",
        enable_background_loops: bool = True,
    ) -> None:
        self.store = store or ConfigStore()
        self.alerts = AlertEngine(self.store, notifier=notifier)
        self.finnhub_api_key = finnhub_api_key.strip()
        self.enable_background_loops = enable_background_loops

        self.quotes: dict[str, Quote] = {}
        self.news: dict[str, list[NewsItem]] = {}
        self.general_news: list[NewsItem] = []
        self._seen_news_ids: dict[str, set[str]] = {}
        self._news_hydrated: set[str] = set()
        self.last_quote_update_ts: int = 0
        self.last_news_update_ts: int = 0
        self.last_error: Optional[str] = None

        self._http: Optional[ClientSession] = None
        self._tasks: list[asyncio.Task] = []
        self._wake_quotes = asyncio.Event()
        self._wake_news = asyncio.Event()
        self._finnhub = FinnhubStreamClient(self.finnhub_api_key, self._on_finnhub_trade)

    def current_session(self) -> MarketSession:
        primary = self.store.config.primary_symbol
        q = self.quotes.get(primary)
        if q is not None:
            return q.session
        return classify_us_equity_session()

    async def _on_finnhub_trade(self, symbol: str, price: float, ts_s: int) -> None:
        existing = self.quotes.get(symbol)
        if existing is None or existing.session != "REGULAR":
            return
        prev = existing.previous_close
        change = round(price - prev, 4)
        change_pct = round((change / prev) * 100.0, 3) if prev > 0 else 0.0
        updated = Quote(
            symbol=symbol,
            price=round(price, 4),
            previous_close=prev,
            change=change,
            change_pct=change_pct,
            session="REGULAR",
            timestamp=ts_s,
            short_name=existing.short_name,
            regular_price=round(price, 4),
            extended_change_pct=None,
            day_high=max(existing.day_high or price, price),
            day_low=min(existing.day_low or price, price),
            volume=existing.volume,
            currency=existing.currency,
            source="finnhub-ws",
            sparkline=(existing.sparkline[-55:] + [round(price, 3)]) if existing.sparkline else [round(price, 3)],
        )
        self.quotes[symbol] = updated
        self.last_quote_update_ts = int(time.time())
        events = self.alerts.evaluate_quote(updated)
        if events:
            await self.alerts.dispatch_notifications(events)

    async def refresh_quotes_once(self) -> None:
        if self._http is None:
            return
        symbols = list(self.store.config.symbols)
        if not symbols:
            self.last_error = None
            return
        results = await asyncio.gather(
            *(fetch_yahoo_quote(self._http, sym) for sym in symbols),
            return_exceptions=True,
        )
        any_ok = False
        for sym, res in zip(symbols, results):
            if isinstance(res, Quote):
                any_ok = True
                self.quotes[sym] = res
                events = self.alerts.evaluate_quote(res)
                if events:
                    await self.alerts.dispatch_notifications(events)
        if any_ok:
            self.last_quote_update_ts = int(time.time())
            self.last_error = None
        else:
            self.last_error = "No se pudo actualizar cotización (reintentando)"

    async def refresh_news_once(self) -> None:
        if self._http is None:
            return
        # 1. Fetch shared official market wire feeds once (CNBC, MarketWatch, Benzinga, Investing)
        market_items = await fetch_market_news(self._http)
        if market_items:
            self.general_news = market_items

        # 2. Fetch per-ticker feeds + cross-match shared wires for each watched symbol
        symbols = list(self.store.config.symbols)
        sym_results = await asyncio.gather(
            *(
                fetch_symbol_news(
                    self._http,
                    sym,
                    company_name=(self.quotes[sym].short_name if sym in self.quotes else ""),
                    finnhub_api_key=self.finnhub_api_key,
                    shared_wire_items=self.general_news,
                )
                for sym in symbols
            ),
            return_exceptions=True,
        )

        for sym, items in zip(symbols, sym_results):
            if not isinstance(items, list):
                continue
            self.news[sym] = items
            seen = self._seen_news_ids.setdefault(sym, set())
            if sym not in self._news_hydrated:
                for it in items:
                    seen.add(it.id)
                self._news_hydrated.add(sym)
            else:
                fresh = [it for it in items if it.id not in seen]
                for it in fresh:
                    seen.add(it.id)
                if fresh:
                    events = self.alerts.evaluate_breaking_news(fresh)
                    if events:
                        await self.alerts.dispatch_notifications(events)
            # Keep seen-ID set bounded across long-running sessions
            if len(seen) > 200:
                keep = {it.id for it in items}
                seen.clear()
                seen.update(keep)
        # Prune removed symbols from in-memory maps
        active_set = set(symbols)
        for stale in list(self.news.keys()):
            if stale not in active_set:
                self.news.pop(stale, None)
                self._seen_news_ids.pop(stale, None)
                self._news_hydrated.discard(stale)
        self.last_news_update_ts = int(time.time())
        gc.collect()

    async def _quote_loop(self) -> None:
        while True:
            try:
                await self.refresh_quotes_once()
            except asyncio.CancelledError:
                raise
            except Exception as exc:
                logger.warning("Quote loop error: %s", exc)
                self.last_error = str(exc)

            interval = poll_interval_for_session(self.current_session(), self.store.config)
            self._wake_quotes.clear()
            try:
                await asyncio.wait_for(self._wake_quotes.wait(), timeout=interval)
            except asyncio.TimeoutError:
                pass

    async def _news_loop(self) -> None:
        # Small initial delay so quotes hydrate short_name before first news relevance pass
        await asyncio.sleep(1.0)
        while True:
            try:
                await self.refresh_news_once()
            except asyncio.CancelledError:
                raise
            except Exception as exc:
                logger.warning("News loop error: %s", exc)

            interval = news_poll_interval_for_session(self.current_session(), self.store.config)
            self._wake_news.clear()
            try:
                await asyncio.wait_for(self._wake_news.wait(), timeout=interval)
            except asyncio.TimeoutError:
                pass

    def build_state_payload(self) -> dict:
        cfg = self.store.config
        primary = cfg.primary_symbol
        ringing = self.alerts.ringing_price_alerts()
        session = self.current_session()

        ringing_by_symbol: dict[str, dict] = {}
        for ev in ringing:
            if ev.symbol not in ringing_by_symbol:
                ringing_by_symbol[ev.symbol] = ev.to_dict()

        return {
            "version": __version__,
            "primary_symbol": primary,
            "pinned_symbols": list(cfg.pinned_symbols),
            "session": session,
            "provider_mode": "finnhub-ws+yahoo" if self._finnhub.enabled else "yahoo-free",
            "poll_interval_sec": poll_interval_for_session(session, cfg),
            "updated_at": (
                datetime.fromtimestamp(self.last_quote_update_ts, tz=timezone.utc).isoformat()
                if self.last_quote_update_ts
                else None
            ),
            "news_updated_at": (
                datetime.fromtimestamp(self.last_news_update_ts, tz=timezone.utc).isoformat()
                if self.last_news_update_ts
                else None
            ),
            "last_error": self.last_error,
            "quotes": {sym: q.to_dict() for sym, q in self.quotes.items()},
            "primary_quote": self.quotes[primary].to_dict() if primary in self.quotes else None,
            "active_alerts": [e.to_dict() for e in ringing],
            "active_alerts_by_symbol": ringing_by_symbol,
            "top_alert": ringing[0].to_dict() if ringing else None,
            "unread_news": dict(self.alerts.unread_news_by_symbol),
            "recent_events": [e.to_dict() for e in list(self.alerts.active_events)[:15]],
            "news": {
                sym: [n.to_dict() for n in items[:20]]
                for sym, items in self.news.items()
            },
            "important_news": {
                sym: [n.to_dict() for n in select_important_news(items, limit=12)]
                for sym, items in self.news.items()
            },
            "general_news": [n.to_dict() for n in self.general_news[:18]],
            "config": cfg.to_dict(),
        }

    # --- HTTP Route Handlers ---

    async def handle_health(self, _request: web.Request) -> web.Response:
        return web.json_response({"ok": True, "version": __version__})

    async def handle_state(self, _request: web.Request) -> web.Response:
        return web.json_response(self.build_state_payload())

    async def handle_search(self, request: web.Request) -> web.Response:
        q = request.query.get("q", "").strip()
        if not q or self._http is None:
            return web.json_response({"ok": True, "results": []})
        results = await search_tickers(self._http, q, limit=7)
        return web.json_response({"ok": True, "results": results})

    async def handle_chart(self, request: web.Request) -> web.Response:
        sym = request.match_info["symbol"].upper().strip()
        rk = request.query.get("range", "1D").upper().strip()
        if rk == "1D" and sym in self.quotes:
            q = self.quotes[sym]
            return web.json_response(
                {
                    "ok": True,
                    "chart": {
                        "symbol": sym,
                        "range": "1D",
                        "points": q.sparkline,
                        "reference_price": q.previous_close,
                        "last_price": q.price,
                        "low": q.day_low if q.day_low is not None else min(q.sparkline or [q.price]),
                        "high": q.day_high if q.day_high is not None else max(q.sparkline or [q.price]),
                        "change": q.change,
                        "change_pct": q.change_pct,
                        "cached": True,
                    },
                }
            )
        if self._http is None:
            return web.json_response({"ok": False, "error": "HTTP client unavailable"}, status=503)
        series = await fetch_yahoo_chart_series(self._http, sym, rk)
        if series is None:
            return web.json_response({"ok": False, "error": "Chart data unavailable"}, status=502)
        return web.json_response({"ok": True, "chart": series})

    async def handle_add_alert(self, request: web.Request) -> web.Response:
        try:
            body = await request.json()
            alert = self.store.add_target_alert(
                symbol=str(body.get("symbol") or self.store.config.primary_symbol),
                direction=str(body.get("direction", "below")).lower(),  # type: ignore[arg-type]
                target_price=float(body["target_price"]),
                note=str(body.get("note", "")),
                one_shot=bool(body.get("one_shot", True)),
            )
        except (KeyError, TypeError, ValueError) as exc:
            return web.json_response({"ok": False, "error": str(exc)}, status=400)

        cached = self.quotes.get(alert.symbol)
        if cached is not None:
            events = self.alerts.evaluate_quote(cached)
            if events:
                await self.alerts.dispatch_notifications(events)
        else:
            self._wake_quotes.set()

        if self._finnhub.enabled:
            await self._finnhub.sync_symbols(self.store.config.symbols)

        return web.json_response({"ok": True, "alert": alert.to_dict()}, status=201)

    async def handle_delete_alert(self, request: web.Request) -> web.Response:
        alert_id = request.match_info["id"]
        removed = self.store.remove_target_alert(alert_id)
        if not removed:
            return web.json_response({"ok": False, "error": "Alert not found"}, status=404)
        return web.json_response({"ok": True})

    async def handle_toggle_alert(self, request: web.Request) -> web.Response:
        alert_id = request.match_info["id"]
        enabled = None
        try:
            if request.can_read_body:
                body = await request.json()
                if "enabled" in body:
                    enabled = bool(body["enabled"])
        except Exception:
            pass
        alert = self.store.toggle_target_alert(alert_id, enabled=enabled)
        if alert is None:
            return web.json_response({"ok": False, "error": "Alert not found"}, status=404)
        return web.json_response({"ok": True, "alert": alert.to_dict()})

    async def handle_rearm_alert(self, request: web.Request) -> web.Response:
        alert_id = request.match_info["id"]
        alert = self.store.rearm_target_alert(alert_id)
        if alert is None:
            return web.json_response({"ok": False, "error": "Alert not found"}, status=404)
        return web.json_response({"ok": True, "alert": alert.to_dict()})

    async def handle_ack(self, request: web.Request) -> web.Response:
        event_id = None
        try:
            if request.can_read_body:
                body = await request.json()
                event_id = body.get("id")
        except Exception:
            pass
        if event_id:
            ok = self.alerts.acknowledge_one(str(event_id))
            if not self.alerts.ringing_price_alerts():
                await self.alerts.notifier.stop_sound()
            return web.json_response({"ok": ok})
        count = await self.alerts.pause_all_alarms()
        return web.json_response({"ok": True, "acknowledged": count})

    async def handle_news_read(self, request: web.Request) -> web.Response:
        symbol = None
        try:
            if request.can_read_body:
                body = await request.json()
                symbol = body.get("symbol")
        except Exception:
            pass
        self.alerts.mark_news_read(symbol)
        return web.json_response({"ok": True, "unread_news": dict(self.alerts.unread_news_by_symbol)})

    async def handle_set_primary(self, request: web.Request) -> web.Response:
        try:
            body = await request.json()
            sym = self.store.set_primary_symbol(str(body["symbol"]))
        except (KeyError, ValueError, TypeError) as exc:
            return web.json_response({"ok": False, "error": str(exc)}, status=400)
        self._wake_quotes.set()
        self._wake_news.set()
        return web.json_response({"ok": True, "primary_symbol": sym})

    async def handle_add_symbol(self, request: web.Request) -> web.Response:
        try:
            body = await request.json()
            sym = str(body["symbol"]).upper().strip()
            pin = bool(body.get("pin", False))
            symbols = self.store.add_symbol(sym, pin=pin)
            if bool(body.get("select", True)):
                self.store.set_primary_symbol(sym)
        except (KeyError, ValueError, TypeError) as exc:
            return web.json_response({"ok": False, "error": str(exc)}, status=400)
        self._wake_quotes.set()
        self._wake_news.set()
        if self._finnhub.enabled:
            await self._finnhub.sync_symbols(symbols)
        return web.json_response(
            {
                "ok": True,
                "symbols": symbols,
                "pinned_symbols": list(self.store.config.pinned_symbols),
                "primary_symbol": self.store.config.primary_symbol,
            },
            status=201,
        )

    async def handle_delete_symbol(self, request: web.Request) -> web.Response:
        sym = request.match_info["symbol"].upper().strip()
        symbols = self.store.remove_symbol(sym)
        if sym not in symbols:
            self.quotes.pop(sym, None)
            self.news.pop(sym, None)
            self._seen_news_ids.pop(sym, None)
            self._news_hydrated.discard(sym)
            self.alerts.mark_news_read(sym)
        if self._finnhub.enabled:
            await self._finnhub.sync_symbols(symbols)
        return web.json_response(
            {
                "ok": True,
                "symbols": symbols,
                "pinned_symbols": list(self.store.config.pinned_symbols),
                "primary_symbol": self.store.config.primary_symbol,
            }
        )

    async def handle_pin_symbol(self, request: web.Request) -> web.Response:
        sym = request.match_info["symbol"].upper().strip()
        pinned = None
        try:
            if request.can_read_body:
                body = await request.json()
                if "pinned" in body:
                    pinned = bool(body["pinned"])
        except Exception:
            pass
        try:
            pins = self.store.toggle_pin_symbol(sym, pinned=pinned)
        except ValueError as exc:
            return web.json_response({"ok": False, "error": str(exc)}, status=404)
        return web.json_response({"ok": True, "pinned_symbols": pins})

    async def handle_settings(self, request: web.Request) -> web.Response:
        try:
            body = await request.json()
        except Exception as exc:
            return web.json_response({"ok": False, "error": str(exc)}, status=400)
        cfg = self.store.config
        if "sound_enabled" in body:
            cfg.sound_enabled = bool(body["sound_enabled"])
            if not cfg.sound_enabled:
                await self.alerts.notifier.stop_sound()
        if "alarm_sound" in body:
            val = str(body["alarm_sound"]).strip()
            if val:
                cfg.alarm_sound = val[:200]
        if "alarm_volume" in body:
            cfg.alarm_volume = max(0.0, min(1.0, round(float(body["alarm_volume"]), 2)))
        if "alarm_auto_pause_sec" in body:
            cfg.alarm_auto_pause_sec = max(0, min(120, int(body["alarm_auto_pause_sec"])))
        if "desktop_notifications" in body:
            cfg.desktop_notifications = bool(body["desktop_notifications"])
        if "news_alerts_enabled" in body:
            cfg.news_alerts_enabled = bool(body["news_alerts_enabled"])
        if "news_min_impact" in body:
            val = str(body["news_min_impact"]).upper()
            if val in ("HIGH", "MEDIUM", "INFO"):
                cfg.news_min_impact = val  # type: ignore[assignment]
        if "spike_enabled" in body:
            cfg.spike.enabled = bool(body["spike_enabled"])
        if "spike_window_pct" in body:
            cfg.spike.window_pct = max(0.2, float(body["spike_window_pct"]))
        if "spike_intraday_pct" in body:
            cfg.spike.intraday_pct = max(0.5, float(body["spike_intraday_pct"]))
        self.store.save()
        return web.json_response({"ok": True, "config": cfg.to_dict()})

    async def handle_refresh(self, _request: web.Request) -> web.Response:
        self._wake_quotes.set()
        self._wake_news.set()
        return web.json_response({"ok": True})

    async def handle_test_alert(self, request: web.Request) -> web.Response:
        sym = self.store.config.primary_symbol
        try:
            if request.can_read_body:
                body = await request.json()
                if body.get("symbol"):
                    sym = str(body["symbol"]).upper().strip()
        except Exception:
            pass
        ev = self.alerts.push_test_alert(sym)
        await self.alerts.dispatch_notifications([ev])
        return web.json_response({"ok": True, "event": ev.to_dict()})

    def create_app(self) -> web.Application:
        app = web.Application()
        app.router.add_get("/health", self.handle_health)
        app.router.add_get("/state", self.handle_state)
        app.router.add_get("/search", self.handle_search)
        app.router.add_get("/chart/{symbol}", self.handle_chart)
        app.router.add_post("/alerts", self.handle_add_alert)
        app.router.add_delete("/alerts/{id}", self.handle_delete_alert)
        app.router.add_post("/alerts/{id}/toggle", self.handle_toggle_alert)
        app.router.add_post("/alerts/{id}/rearm", self.handle_rearm_alert)
        app.router.add_post("/ack", self.handle_ack)
        app.router.add_post("/news/read", self.handle_news_read)
        app.router.add_post("/primary", self.handle_set_primary)
        app.router.add_post("/symbols", self.handle_add_symbol)
        app.router.add_delete("/symbols/{symbol}", self.handle_delete_symbol)
        app.router.add_post("/symbols/{symbol}/pin", self.handle_pin_symbol)
        app.router.add_post("/settings", self.handle_settings)
        app.router.add_post("/refresh", self.handle_refresh)
        app.router.add_post("/test-alert", self.handle_test_alert)

        app.on_startup.append(self._on_startup)
        app.on_cleanup.append(self._on_cleanup)
        return app

    async def _on_startup(self, _app: web.Application) -> None:
        connector = TCPConnector(
            limit=12,
            limit_per_host=4,
            ttl_dns_cache=300,
        )
        self._http = ClientSession(connector=connector)
        if self.enable_background_loops:
            self._tasks.append(asyncio.create_task(self._quote_loop(), name="quote-loop"))
            self._tasks.append(asyncio.create_task(self._news_loop(), name="news-loop"))
            if self._finnhub.enabled:
                self._tasks.append(
                    asyncio.create_task(
                        self._finnhub.run_forever(
                            self._http,
                            lambda: list(self.store.config.symbols),
                            lambda: self.current_session() == "REGULAR",
                        ),
                        name="finnhub-ws",
                    )
                )

    async def _on_cleanup(self, _app: web.Application) -> None:
        await self.alerts.pause_all_alarms()
        for task in self._tasks:
            task.cancel()
        if self._tasks:
            await asyncio.gather(*self._tasks, return_exceptions=True)
        self._tasks.clear()
        if self._http is not None:
            await self._http.close()
            self._http = None


async def _serve(host: str, port: int, config_path: Optional[Path]) -> None:
    data_dir = config_path.parent if config_path else default_data_dir()
    load_optional_env_file(data_dir / ".env")
    finnhub_key = os.environ.get("FINNHUB_API_KEY", "").strip()

    store = ConfigStore(path=config_path)
    daemon = StockPulseDaemon(store=store, finnhub_api_key=finnhub_key)
    app = daemon.create_app()

    runner = web.AppRunner(app, access_log=None)
    await runner.setup()
    site = web.TCPSite(runner, host=host, port=port)
    await site.start()
    logger.info(
        "Plasma Stock Pulse v%s listening on http://%s:%d (symbols=%s, pinned=%s, mode=%s)",
        __version__,
        host,
        port,
        ",".join(store.config.symbols),
        ",".join(store.config.pinned_symbols),
        "finnhub-ws+yahoo" if finnhub_key else "yahoo-free",
    )

    stop_event = asyncio.Event()
    loop = asyncio.get_running_loop()
    for sig in (signal.SIGINT, signal.SIGTERM):
        try:
            loop.add_signal_handler(sig, stop_event.set)
        except NotImplementedError:
            pass

    await stop_event.wait()
    await runner.cleanup()


def main() -> None:
    parser = argparse.ArgumentParser(description="Plasma Stock Pulse background daemon")
    parser.add_argument("--host", default="127.0.0.1", help="Bind address (loopback recommended)")
    parser.add_argument(
        "--port",
        type=int,
        default=int(os.environ.get("PLASMA_STOCK_PULSE_PORT", "17429")),
        help="Loopback HTTP API port",
    )
    parser.add_argument("--config", type=Path, default=None, help="Custom config.json path")
    parser.add_argument("--debug", action="store_true", help="Enable debug logging")
    args = parser.parse_args()

    logging.basicConfig(
        level=logging.DEBUG if args.debug else logging.INFO,
        format="%(asctime)s [%(levelname)s] %(name)s: %(message)s",
    )
    asyncio.run(_serve(args.host, args.port, args.config))


if __name__ == "__main__":
    main()
