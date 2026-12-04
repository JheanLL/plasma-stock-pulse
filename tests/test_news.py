import unittest

from plasma_stock_pulse.models import NewsItem
from plasma_stock_pulse.news import (
    extract_company_terms,
    match_symbol_in_title,
    merge_news_batches,
    normalize_feed_symbol,
    normalize_title_key,
    parse_rss_xml,
    parse_yahoo_search_news,
    publisher_tier,
    score_and_classify_items,
    select_important_news,
)


SAMPLE_RSS = """<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0">
  <channel>
    <title>Ticker News</title>
    <item>
      <title>Acme Corp Announces Record Quarterly Revenue - Reuters</title>
      <link>https://example.com/reuters</link>
      <description>&lt;p&gt;Acme Corp reported revenue well above consensus estimates.&lt;/p&gt;</description>
      <pubDate>Wed, 02 Dec 2026 14:30:00 GMT</pubDate>
      <source url="https://reuters.com">Reuters</source>
    </item>
    <item>
      <title>Other Company Sinks on Weak Guidance</title>
      <link>https://example.com/unrelated</link>
      <pubDate>Wed, 02 Dec 2026 14:25:00 GMT</pubDate>
      <source>Yahoo Finance</source>
    </item>
    <item>
      <title>Top 5 Acme stocks to buy if you invested $1000</title>
      <link>https://example.com/clickbait</link>
      <pubDate>Wed, 02 Dec 2026 14:40:00 GMT</pubDate>
      <source>Motley Fool</source>
    </item>
  </channel>
</rss>
"""


class TestNews(unittest.TestCase):
    def test_universal_publisher_tiers(self) -> None:
        self.assertEqual(publisher_tier("Reuters"), 1)
        self.assertEqual(publisher_tier("Bloomberg"), 1)
        self.assertEqual(publisher_tier("Yahoo Finance"), 2)
        self.assertEqual(publisher_tier("Motley Fool"), 3)

    def test_dynamic_company_matching_works_for_any_ticker(self) -> None:
        ok, prominent = match_symbol_in_title("Costco Wholesale reports strong traffic", "COST", "Costco Wholesale Corporation")
        self.assertTrue(ok)
        self.assertTrue(prominent)

        unrelated, _ = match_symbol_in_title("Walmart launches delivery service", "COST", "Costco Wholesale Corporation")
        self.assertFalse(unrelated)

    def test_multi_source_corroboration_boosts_any_story(self) -> None:
        now = 1796225000
        a = NewsItem(
            id="a",
            symbol="COST",
            title="Costco opens five new warehouses across Europe",
            url="https://example.com/a",
            source="Yahoo Finance",
            published_ts=now - 600,
            published_iso="2026-12-02T15:00:00+00:00",
        )
        b = NewsItem(
            id="b",
            symbol="COST",
            title="Costco opens five new warehouses across Europe today",
            url="https://example.com/b",
            source="CNBC",
            published_ts=now - 500,
            published_iso="2026-12-02T15:01:00+00:00",
        )
        c = NewsItem(
            id="c",
            symbol="COST",
            title="Top 5 Costco stocks to buy for retirement",
            url="https://example.com/c",
            source="Motley Fool",
            published_ts=now - 300,
            published_iso="2026-12-02T15:05:00+00:00",
        )
        ranked = score_and_classify_items([a, b, c], now_ts=now)
        self.assertEqual(ranked[0].source, "CNBC")
        self.assertGreaterEqual(ranked[0].corroborated_by, 2)
        self.assertEqual(ranked[0].impact, "HIGH")
        self.assertEqual(ranked[-1].impact, "INFO")

    def test_yahoo_search_news_extracts_thumbnails_and_filters_side_mentions(self) -> None:
        payload = {
            "news": [
                {
                    "title": "Nvidia Falls After Lawmaker Hearing",
                    "link": "https://example.com/1",
                    "publisher": "Investor's Business Daily",
                    "providerPublishTime": 1796224000,
                    "relatedTickers": ["NVDA"],
                    "thumbnail": {"resolutions": [{"url": "https://img/thumb.jpg", "width": 170}]},
                },
                {
                    "title": "Tesla discusses Intel deal",
                    "link": "https://example.com/2",
                    "publisher": "Yahoo Finance",
                    "providerPublishTime": 1796224100,
                    "relatedTickers": ["TSLA", "INTC", "SPCX", "NVDA"],
                },
            ]
        }
        items = parse_yahoo_search_news(payload, "NVDA", company_name="NVIDIA Corporation", scope="ticker", strict_filter=True)
        self.assertEqual(len(items), 1)
        self.assertEqual(items[0].thumbnail_url, "https://img/thumb.jpg")

    def test_merge_combines_thumbnail_and_summary_and_ranks(self) -> None:
        now = 1796225000
        rss_items = parse_rss_xml(SAMPLE_RSS, "ACME", "Yahoo Finance", company_name="Acme Corporation", scope="ticker", strict_filter=True)
        search_items = [
            NewsItem(
                id=normalize_title_key("Acme Corp Announces Record Quarterly Revenue"),
                symbol="ACME",
                title="Acme Corp Announces Record Quarterly Revenue",
                url="https://example.com/reuters",
                source="Reuters",
                published_ts=now - 400,
                published_iso="2026-12-02T15:00:00+00:00",
                thumbnail_url="https://img/acme.jpg",
            )
        ]
        merged = merge_news_batches([rss_items, search_items], now_ts=now)
        self.assertEqual(len(merged), 2)
        self.assertEqual(merged[0].source, "Reuters")
        self.assertEqual(merged[0].thumbnail_url, "https://img/acme.jpg")
        self.assertIn("consensus estimates", merged[0].summary)

        featured = select_important_news(merged)
        self.assertEqual(len(featured), 1)
        self.assertEqual(featured[0].source, "Reuters")

    def test_universal_symbol_normalization_and_matching(self) -> None:
        self.assertEqual(normalize_feed_symbol("BRK-B"), "BRK.B")
        self.assertEqual(normalize_feed_symbol("BF-B"), "BF.B")
        self.assertEqual(normalize_feed_symbol("SAP.DE"), "SAP")
        self.assertEqual(normalize_feed_symbol("SHOP.TO"), "SHOP")
        self.assertEqual(normalize_feed_symbol("BTC-USD"), "BTC-USD")
        self.assertEqual(normalize_feed_symbol("^GSPC"), "GSPC")
        self.assertEqual(normalize_feed_symbol("AAPL"), "AAPL")

        brk_terms = extract_company_terms("BRK-B", "Berkshire Hathaway Inc. New")
        self.assertIn("brk.b", brk_terms)
        self.assertIn("brk/b", brk_terms)
        self.assertIn("berkshire", brk_terms)
        self.assertTrue(match_symbol_in_title("BRK.B rallies on earnings beat", "BRK-B")[0])
        self.assertTrue(match_symbol_in_title("Berkshire Hathaway lifts cash pile", "BRK-B", "Berkshire Hathaway Inc.")[0])

        btc_terms = extract_company_terms("BTC-USD", "Bitcoin USD")
        self.assertIn("btc", btc_terms)
        self.assertIn("bitcoin", btc_terms)

        sap_terms = extract_company_terms("SAP.DE", "SAP SE")
        self.assertIn("sap", sap_terms)


if __name__ == "__main__":
    unittest.main()
