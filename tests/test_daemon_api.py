import tempfile
import unittest
from pathlib import Path

from aiohttp.test_utils import AioHTTPTestCase

from plasma_stock_pulse.alerts import DesktopNotifier
from plasma_stock_pulse.config_store import ConfigStore
from plasma_stock_pulse.daemon import StockPulseDaemon
from plasma_stock_pulse.models import NewsItem, Quote
from plasma_stock_pulse.providers import parse_yahoo_search_payload


class SilentNotifier(DesktopNotifier):
    def __init__(self) -> None:
        self.sent: list[dict] = []
        self.stopped_count: int = 0

    async def notify(self, title: str, body: str, **kwargs) -> None:  # type: ignore[override]
        self.sent.append({"title": title, "body": body, **kwargs})

    async def stop_sound(self) -> None:  # type: ignore[override]
        self.stopped_count += 1


class TestDaemonAPI(AioHTTPTestCase):
    async def get_application(self):
        self._tmpdir = tempfile.TemporaryDirectory()
        self.store = ConfigStore(path=Path(self._tmpdir.name) / "config.json")
        self.store.add_symbol("NVDA", pin=True)
        self.store.set_primary_symbol("NVDA")
        self.store.config.alarm_auto_pause_sec = 0  # deterministic manual pause in unit tests
        self.store.save()
        self.notifier = SilentNotifier()
        self.daemon = StockPulseDaemon(
            store=self.store,
            notifier=self.notifier,
            enable_background_loops=False,
        )
        self.daemon.quotes["NVDA"] = Quote(
            symbol="NVDA",
            price=150.0,
            previous_close=155.0,
            change=-5.0,
            change_pct=-3.226,
            session="REGULAR",
            timestamp=1700000000,
            short_name="NVIDIA Corporation",
        )
        return self.daemon.create_app()

    async def tearDownAsync(self) -> None:
        await super().tearDownAsync()
        self._tmpdir.cleanup()

    async def test_health_and_state(self) -> None:
        resp = await self.client.get("/health")
        self.assertEqual(resp.status, 200)
        body = await resp.json()
        self.assertTrue(body["ok"])

        st_resp = await self.client.get("/state")
        self.assertEqual(st_resp.status, 200)
        state = await st_resp.json()
        self.assertEqual(state["primary_symbol"], "NVDA")
        self.assertEqual(state["pinned_symbols"], ["NVDA"])
        self.assertAlmostEqual(state["primary_quote"]["price"], 150.0)

    async def test_add_alert_volume_and_pause_stops_sound(self) -> None:
        await self.client.post("/settings", json={"alarm_volume": 0.45, "alarm_auto_pause_sec": 0})
        resp = await self.client.post(
            "/alerts",
            json={"symbol": "NVDA", "direction": "below", "target_price": 152.0, "note": "Test"},
        )
        self.assertEqual(resp.status, 201)
        data = await resp.json()
        alert_id = data["alert"]["id"]
        self.assertEqual(len(self.notifier.sent), 1)
        self.assertAlmostEqual(self.notifier.sent[0]["volume"], 0.45)

        st = await (await self.client.get("/state")).json()
        self.assertEqual(len(st["active_alerts"]), 1)

        ack = await self.client.post("/ack", json={})
        self.assertEqual(ack.status, 200)
        self.assertGreaterEqual(self.notifier.stopped_count, 1)
        st2 = await (await self.client.get("/state")).json()
        self.assertEqual(len(st2["active_alerts"]), 0)

        rearm = await self.client.post(f"/alerts/{alert_id}/rearm", json={})
        self.assertEqual(rearm.status, 200)
        self.assertFalse((await rearm.json())["alert"]["triggered"])

        delete_resp = await self.client.delete(f"/alerts/{alert_id}")
        self.assertEqual(delete_resp.status, 200)

    async def test_multi_ticker_pin_and_delete(self) -> None:
        add_resp = await self.client.post("/symbols", json={"symbol": "AMD", "pin": True})
        self.assertEqual(add_resp.status, 201)
        data = await add_resp.json()
        self.assertEqual(data["symbols"], ["NVDA", "AMD"])
        self.assertEqual(data["pinned_symbols"], ["NVDA", "AMD"])

        unpin = await self.client.post("/symbols/AMD/pin", json={})
        self.assertEqual(unpin.status, 200)
        self.assertEqual((await unpin.json())["pinned_symbols"], ["NVDA"])

        rm = await self.client.delete("/symbols/AMD")
        self.assertEqual(rm.status, 200)
        self.assertEqual((await rm.json())["symbols"], ["NVDA"])

    async def test_breaking_news_is_visual_only_and_silent(self) -> None:
        item = NewsItem(
            id="n1",
            symbol="NVDA",
            title="Nvidia raises guidance on Blackwell demand",
            url="https://example.com/n1",
            source="Reuters",
            published_ts=int(__import__("time").time()) - 60,
            published_iso="2026-12-02T15:00:00+00:00",
            impact="HIGH",
            source_tier=1,
            score=88,
            scope="ticker",
            is_direct=True,
        )
        events = self.daemon.alerts.evaluate_breaking_news([item])
        self.assertEqual(len(events), 1)
        self.assertTrue(events[0].visual_only)
        await self.daemon.alerts.dispatch_notifications(events)
        # Never plays sound or fires desktop audio for news
        self.assertEqual(len(self.notifier.sent), 0)

        st = await (await self.client.get("/state")).json()
        self.assertEqual(st["unread_news"].get("NVDA"), 1)

        await self.client.post("/news/read", json={"symbol": "NVDA"})
        st2 = await (await self.client.get("/state")).json()
        self.assertEqual(st2["unread_news"].get("NVDA", 0), 0)

    def test_search_autocomplete_parser(self) -> None:
        sample = {
            "quotes": [
                {"symbol": "SNVDA=F", "shortname": "Future", "quoteType": "FUTURE", "exchDisp": "CME"},
                {"symbol": "NVDA", "shortname": "NVIDIA Corporation", "quoteType": "EQUITY", "exchDisp": "NASDAQ"},
                {"symbol": "NVDX", "shortname": "2X NVDA ETF", "quoteType": "ETF", "exchDisp": "BATS"},
            ]
        }
        parsed = parse_yahoo_search_payload(sample)
        self.assertEqual([r["symbol"] for r in parsed], ["NVDA", "NVDX"])


if __name__ == "__main__":
    unittest.main()
