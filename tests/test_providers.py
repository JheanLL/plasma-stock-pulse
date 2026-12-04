import unittest

from plasma_stock_pulse.providers import parse_yahoo_chart_payload, parse_yahoo_history_payload


class TestProviders(unittest.TestCase):
    def _sample_payload(self, regular_price=150.0, prev_close=155.0, closes=None, timestamps=None):
        return {
            "chart": {
                "result": [
                    {
                        "meta": {
                            "symbol": "NVDA",
                            "currency": "USD",
                            "regularMarketPrice": regular_price,
                            "chartPreviousClose": prev_close,
                            "regularMarketTime": 2500,
                            "regularMarketDayHigh": 156.0,
                            "regularMarketDayLow": 149.5,
                            "regularMarketVolume": 12345678,
                            "currentTradingPeriod": {
                                "pre": {"start": 1000, "end": 2000},
                                "regular": {"start": 2000, "end": 3000},
                                "post": {"start": 3000, "end": 4000},
                            },
                        },
                        "timestamp": timestamps if timestamps is not None else [2400, 2500],
                        "indicators": {
                            "quote": [{"close": closes if closes is not None else [151.0, 150.0]}]
                        },
                    }
                ]
            }
        }

    def test_regular_session_uses_regular_market_price(self) -> None:
        q = parse_yahoo_chart_payload("NVDA", self._sample_payload(regular_price=150.25), now_ts=2500)
        self.assertIsNotNone(q)
        assert q is not None
        self.assertEqual(q.session, "REGULAR")
        self.assertAlmostEqual(q.price, 150.25)
        self.assertAlmostEqual(q.change, -4.75)

    def test_post_market_extracts_extended_price_and_delta(self) -> None:
        payload = self._sample_payload(
            regular_price=150.0,
            prev_close=155.0,
            timestamps=[2900, 3200, 3400],
            closes=[150.0, 152.0, 153.0],
        )
        q = parse_yahoo_chart_payload("NVDA", payload, now_ts=3500)
        self.assertIsNotNone(q)
        assert q is not None
        self.assertEqual(q.session, "POST")
        self.assertAlmostEqual(q.price, 153.0)
        self.assertAlmostEqual(q.regular_price or 0.0, 150.0)
        self.assertAlmostEqual(q.extended_change_pct or 0.0, 2.0)

    def test_pre_market_uses_latest_bar(self) -> None:
        payload = self._sample_payload(
            regular_price=155.0,
            prev_close=155.0,
            timestamps=[1100, 1200],
            closes=[156.5, None],
        )
        q = parse_yahoo_chart_payload("NVDA", payload, now_ts=1500)
        self.assertIsNotNone(q)
        assert q is not None
        self.assertEqual(q.session, "PRE")
        self.assertAlmostEqual(q.price, 156.5)

    def test_malformed_payload_returns_none(self) -> None:
        self.assertIsNone(parse_yahoo_chart_payload("NVDA", {"chart": {"result": []}}))

    def test_parse_history_series_for_multi_range_chart(self) -> None:
        payload = self._sample_payload(
            regular_price=160.0,
            prev_close=140.0,
            timestamps=[1, 2, 3, 4],
            closes=[142.0, 148.0, 155.0, 160.0],
        )
        hist = parse_yahoo_history_payload("NVDA", "1M", payload)
        self.assertIsNotNone(hist)
        assert hist is not None
        self.assertEqual(hist["range"], "1M")
        self.assertEqual(len(hist["points"]), 4)
        self.assertAlmostEqual(hist["low"], 142.0)
        self.assertAlmostEqual(hist["high"], 160.0)
        self.assertGreater(hist["change_pct"], 0.0)


if __name__ == "__main__":
    unittest.main()
