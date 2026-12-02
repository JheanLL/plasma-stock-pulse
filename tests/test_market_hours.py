import unittest
from datetime import datetime, timezone

from plasma_stock_pulse.market_hours import (
    classify_us_equity_session,
    news_poll_interval_for_session,
    poll_interval_for_session,
)
from plasma_stock_pulse.models import AppConfig


class TestMarketHours(unittest.TestCase):
    def test_classify_fallback_weekday_sessions(self) -> None:
        # 2026-12-02 is a Wednesday (EST = UTC-5)
        self.assertEqual(
            classify_us_equity_session(datetime(2026, 12, 2, 10, 0, tzinfo=timezone.utc)),
            "PRE",  # 05:00 ET
        )
        self.assertEqual(
            classify_us_equity_session(datetime(2026, 12, 2, 15, 0, tzinfo=timezone.utc)),
            "REGULAR",  # 10:00 ET
        )
        self.assertEqual(
            classify_us_equity_session(datetime(2026, 12, 2, 22, 0, tzinfo=timezone.utc)),
            "POST",  # 17:00 ET
        )
        self.assertEqual(
            classify_us_equity_session(datetime(2026, 12, 3, 2, 0, tzinfo=timezone.utc)),
            "CLOSED",  # 21:00 ET
        )

    def test_classify_weekend_closed(self) -> None:
        # 2026-12-05 is Saturday
        self.assertEqual(
            classify_us_equity_session(datetime(2026, 12, 5, 15, 0, tzinfo=timezone.utc)),
            "CLOSED",
        )

    def test_classify_from_exchange_trading_periods(self) -> None:
        periods = {
            "pre": {"start": 1000, "end": 2000},
            "regular": {"start": 2000, "end": 3000},
            "post": {"start": 3000, "end": 4000},
        }
        self.assertEqual(
            classify_us_equity_session(datetime.fromtimestamp(1500, tz=timezone.utc), periods),
            "PRE",
        )
        self.assertEqual(
            classify_us_equity_session(datetime.fromtimestamp(2500, tz=timezone.utc), periods),
            "REGULAR",
        )
        self.assertEqual(
            classify_us_equity_session(datetime.fromtimestamp(3500, tz=timezone.utc), periods),
            "POST",
        )
        self.assertEqual(
            classify_us_equity_session(datetime.fromtimestamp(4500, tz=timezone.utc), periods),
            "CLOSED",
        )

    def test_adaptive_intervals(self) -> None:
        cfg = AppConfig()
        self.assertEqual(poll_interval_for_session("REGULAR", cfg), 5)
        self.assertEqual(poll_interval_for_session("PRE", cfg), 10)
        self.assertEqual(poll_interval_for_session("POST", cfg), 10)
        self.assertEqual(poll_interval_for_session("CLOSED", cfg), 300)
        self.assertEqual(news_poll_interval_for_session("REGULAR", cfg), 60)
        self.assertEqual(news_poll_interval_for_session("CLOSED", cfg), 300)


if __name__ == "__main__":
    unittest.main()
