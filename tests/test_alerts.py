import tempfile
import unittest
from pathlib import Path

from plasma_stock_pulse.alerts import AlertEngine
from plasma_stock_pulse.config_store import ConfigStore
from plasma_stock_pulse.models import NewsItem, Quote


class TestAlerts(unittest.TestCase):
    def setUp(self) -> None:
        self.tmpdir = tempfile.TemporaryDirectory()
        self.store = ConfigStore(path=Path(self.tmpdir.name) / "config.json")
        self.engine = AlertEngine(self.store)

    def tearDown(self) -> None:
        self.tmpdir.cleanup()

    def _quote(self, price: float, prev: float = 150.0, session: str = "REGULAR") -> Quote:
        ch = round(price - prev, 4)
        pct = round((ch / prev) * 100.0, 3)
        return Quote(
            symbol="NVDA",
            price=price,
            previous_close=prev,
            change=ch,
            change_pct=pct,
            session=session,  # type: ignore[arg-type]
            timestamp=1700000000,
        )

    def test_target_below_triggers_once_and_can_rearm(self) -> None:
        self.store.config.spike.enabled = False
        alert = self.store.add_target_alert("NVDA", "below", 145.0, note="Compra")
        self.assertEqual(self.engine.evaluate_quote(self._quote(148.0), now_ts=1000), [])

        events = self.engine.evaluate_quote(self._quote(144.5), now_ts=1010)
        self.assertEqual(len(events), 1)
        self.assertEqual(events[0].kind, "target_below")
        self.assertIn("Compra", events[0].message)

        # One-shot: does not fire again automatically
        self.assertEqual(self.engine.evaluate_quote(self._quote(144.0), now_ts=1020), [])

        # Re-arming enables it again
        self.store.rearm_target_alert(alert.id)
        events2 = self.engine.evaluate_quote(self._quote(143.5), now_ts=1030)
        self.assertEqual(len(events2), 1)

    def test_target_above_triggers_in_extended_hours(self) -> None:
        self.store.add_target_alert("NVDA", "above", 160.0)
        events = self.engine.evaluate_quote(self._quote(161.2, prev=155.0, session="POST"), now_ts=2000)
        self.assertTrue(any(e.kind == "target_above" for e in events))

    def test_rolling_window_spike_respects_cooldown(self) -> None:
        self.store.config.spike.enabled = True
        self.store.config.spike.window_pct = 2.0
        self.store.config.spike.cooldown_minutes = 15
        self.engine.evaluate_quote(self._quote(150.0), now_ts=1000)
        events = self.engine.evaluate_quote(self._quote(146.5), now_ts=1200)
        self.assertEqual(len(events), 1)
        self.assertEqual(events[0].kind, "spike_down")

        # Within cooldown: no second spike event
        events_cd = self.engine.evaluate_quote(self._quote(145.0), now_ts=1300)
        self.assertEqual(events_cd, [])

    def test_breaking_news_filters_old_and_low_impact(self) -> None:
        now = 10000
        items = [
            NewsItem(
                id="1",
                symbol="NVDA",
                title="Nvidia beats Q4 earnings estimates and raises guidance",
                url="https://example.com/1",
                source="Reuters",
                published_ts=now - 300,
                published_iso="2026-12-02T15:00:00+00:00",
                impact="HIGH",
                source_tier=1,
            ),
            NewsItem(
                id="2",
                symbol="NVDA",
                title="Old earnings recap",
                url="https://example.com/2",
                source="Blog",
                published_ts=now - 7200,
                published_iso="2026-12-02T13:00:00+00:00",
                impact="HIGH",
                source_tier=2,
            ),
            NewsItem(
                id="3",
                symbol="NVDA",
                title="General market commentary",
                url="https://example.com/3",
                source="Blog",
                published_ts=now - 100,
                published_iso="2026-12-02T15:03:00+00:00",
                impact="INFO",
                source_tier=3,
            ),
        ]
        events = self.engine.evaluate_breaking_news(items, now_ts=now)
        self.assertEqual(len(events), 1)
        self.assertEqual(events[0].kind, "breaking_news")


if __name__ == "__main__":
    unittest.main()
