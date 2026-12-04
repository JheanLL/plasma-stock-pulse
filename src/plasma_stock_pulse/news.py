"""Universal, unlimited, direct-URL financial news aggregator (zero Google News / zero CAPTCHA)."""

from __future__ import annotations

import asyncio
import email.utils
import hashlib
import html
import logging
import re
import time
import xml.etree.ElementTree as ET
from datetime import datetime, timezone
from typing import Any, Optional

import aiohttp

from .models import NewsImpact, NewsItem, NewsScope

logger = logging.getLogger(__name__)

BROWSER_UA = (
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 "
    "(KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36"
)
YAHOO_SEARCH_URL = "https://query1.finance.yahoo.com/v1/finance/search"

# Official, free, unlimited, direct-URL real-time market & wire RSS feeds
SHARED_WIRE_FEEDS: tuple[tuple[str, str], ...] = (
    ("CNBC", "https://search.cnbc.com/rs/search/combinedcms/view.xml?partnerId=wrss01&id=100003114"),
    ("CNBC", "https://search.cnbc.com/rs/search/combinedcms/view.xml?partnerId=wrss01&id=10000664"),
    ("CNBC", "https://search.cnbc.com/rs/search/combinedcms/view.xml?partnerId=wrss01&id=19854910"),
    ("MarketWatch", "https://feeds.content.dowjones.io/public/rss/mw_topstories"),
    ("MarketWatch", "https://feeds.content.dowjones.io/public/rss/mw_realtimeheadlines"),
    ("MarketWatch", "https://feeds.content.dowjones.io/public/rss/mw_marketpulse"),
    ("Benzinga", "https://www.benzinga.com/feed"),
    ("Investing.com", "https://www.investing.com/rss/news_25.rss"),
)

COMPANY_STOPWORDS = {
    "inc", "corp", "corporation", "co", "company", "ltd", "limited", "plc",
    "holdings", "holding", "group", "technologies", "technology", "platforms",
    "international", "global", "class", "common", "stock", "trust", "etf",
    "fund", "the", "and", "of", "for", "new", "adr", "nv", "sa", "ag",
}

TITLE_STOPWORDS = {
    "the", "and", "for", "with", "that", "from", "this", "will", "have",
    "after", "about", "into", "over", "says", "said", "amid", "as", "are",
    "its", "stock", "shares", "inc", "corp", "today", "report", "reports",
    "news", "market", "markets", "watch", "why", "what", "how",
}

TIER1_PUBLISHERS_RE = re.compile(
    r"\b(reuters|bloomberg|wall street journal|wsj|financial times|cnbc|"
    r"barron'?s|marketwatch|associated press|ap news|dow jones|mt newswires|"
    r"investor'?s business daily|ibd|economist|bbc|cbs news|abc news|nbc news|"
    r"forbes|sec|pr newswire|business wire|globe ?newswire)\b",
    re.I,
)

TIER2_PUBLISHERS_RE = re.compile(
    r"\b(yahoo finance|nasdaq|techcrunch|the verge|business insider|seeking alpha|"
    r"investing\.com|benzinga|tipranks|quartz|fortune|axios|thestreet|zacks|"
    r"morningstar|kiplinger|investopedia)\b",
    re.I,
)

LOW_SIGNAL_PUBLISHERS_RE = re.compile(
    r"\b(motley fool|24/7 wall st|simply wall st|insider monkey|gobankingrates|"
    r"smartasset|fool\.com)\b",
    re.I,
)

CLICKBAIT_RE = re.compile(
    r"\b(top\s+\d+\s+|best\s+\d+\s+|\d+\s+stocks?\s+to\s+(buy|watch|hold|avoid|sell)|"
    r"if you (had )?invested|here'?s (why|what|how)|should you buy|still a buy\??|"
    r"is\s+.{2,30}\s+a\s+buy\b|worth this much|millionaire|better buy:|"
    r"prediction:|retirement|can\s+\w+\s+make you rich|which recent laggard|"
    r"my honest take)\b",
    re.I,
)

TAG_STRIP_RE = re.compile(r"<[^>]+>")

IMPACT_RANK: dict[NewsImpact, int] = {"INFO": 0, "MEDIUM": 1, "HIGH": 2}

# Polite backoff if Yahoo temporarily returns HTTP 429
_yahoo_news_cooldown_until: float = 0.0


def clean_publisher_name(raw: str) -> str:
    name = (raw or "").strip()
    if not name:
        return "News"
    if " - " in name and len(name) > 26:
        name = name.split(" - ", 1)[0].strip()
    if name.lower().endswith(".com") and len(name) > 6:
        name = name[:-4]
    return name[:32]


def clean_html_text(raw: str, max_len: int = 190) -> str:
    if not raw:
        return ""
    text = html.unescape(TAG_STRIP_RE.sub(" ", raw))
    text = re.sub(r"\s+", " ", text).strip()
    if len(text) > max_len:
        text = text[: max_len - 1].rstrip(" ,;:-") + "…"
    return text


def strip_publisher_suffix(title: str) -> str:
    return re.sub(r"\s+[-|—]\s+[^-|—]{2,42}$", "", title.strip())


def normalize_title_key(title: str) -> str:
    cleaned = strip_publisher_suffix(title)
    cleaned = re.sub(r"[^a-z0-9]+", " ", cleaned.lower()).strip()
    return hashlib.sha1(cleaned.encode("utf-8")).hexdigest()[:16]


def title_tokens(title: str) -> set[str]:
    cleaned = strip_publisher_suffix(title).lower()
    return {
        tok
        for tok in re.findall(r"[a-z0-9]{3,}", cleaned)
        if tok not in TITLE_STOPWORDS
    }


SHARE_CLASS_HYPHEN_RE = re.compile(r"^[A-Z0-9]{1,5}-[A-Z]$")
SHARE_CLASS_DOT_RE = re.compile(r"^[A-Z0-9]{1,5}\.[A-Z]$")
INTL_EXCHANGE_RE = re.compile(r"^([A-Z0-9]{1,6})\.([A-Z]{2,3}|T|L|V)$")
CRYPTO_PAIR_RE = re.compile(r"^([A-Z]{2,6})-(USD|EUR|GBP|USDT|USDC)$")


def normalize_feed_symbol(symbol: str) -> str:
    """Normalize Yahoo-style tickers to Seeking Alpha / Nasdaq RSS symbol format.

    - US share classes: BRK-B -> BRK.B, BF-B -> BF.B
    - International exchange suffixes: SAP.DE -> SAP, SHOP.TO -> SHOP
    - Indices: ^GSPC -> GSPC
    - Crypto pairs (BTC-USD) and regular tickers (AAPL, SPY): unchanged
    """
    clean = symbol.upper().strip()
    if clean.startswith("^"):
        return clean[1:]
    if SHARE_CLASS_HYPHEN_RE.match(clean):
        return clean.replace("-", ".")
    intl = INTL_EXCHANGE_RE.match(clean)
    if intl and not SHARE_CLASS_DOT_RE.match(clean):
        return intl.group(1)
    return clean


def extract_company_terms(symbol: str, company_name: str = "") -> list[str]:
    """Derive match terms dynamically from symbol variants + company short_name (zero hardcoded ticker rules)."""
    clean_sym = symbol.upper().strip()
    terms: list[str] = []

    def _add(term: str) -> None:
        t = term.strip().lower()
        if t and t not in terms:
            terms.append(t)

    _add(clean_sym)

    # Share class variants: BRK-B <-> BRK.B <-> BRK/B
    if SHARE_CLASS_HYPHEN_RE.match(clean_sym):
        _add(clean_sym.replace("-", "."))
        _add(clean_sym.replace("-", "/"))
    elif SHARE_CLASS_DOT_RE.match(clean_sym):
        _add(clean_sym.replace(".", "-"))
        _add(clean_sym.replace(".", "/"))

    # Crypto pair base: BTC-USD -> btc
    crypto = CRYPTO_PAIR_RE.match(clean_sym)
    if crypto and len(crypto.group(1)) >= 3:
        _add(crypto.group(1))

    # International exchange base: SAP.DE -> sap
    intl = INTL_EXCHANGE_RE.match(clean_sym)
    if intl and not SHARE_CLASS_DOT_RE.match(clean_sym):
        base = intl.group(1)
        if len(base) >= 3 and base.isalpha():
            _add(base)

    if company_name:
        tokens = re.findall(r"[A-Za-z0-9]+", company_name.lower())
        meaningful = [t for t in tokens if len(t) >= 3 and t not in COMPANY_STOPWORDS]
        if meaningful:
            _add(meaningful[0])
            if len(meaningful) >= 2:
                _add(f"{meaningful[0]} {meaningful[1]}")
    return terms


def match_symbol_in_title(title: str, symbol: str, company_name: str = "") -> tuple[bool, bool]:
    """Check whether headline directly mentions the symbol or its company name."""
    terms = extract_company_terms(symbol, company_name)
    lower = title.lower()
    lead = lower[:60]

    matched = False
    prominent = False
    for term in terms:
        pat = re.compile(rf"(?<![a-z0-9]){re.escape(term)}(?![a-z0-9])")
        if pat.search(lower):
            matched = True
            if pat.search(lead):
                prominent = True
                break
    return matched, prominent


def publisher_tier(source: str, title: str = "") -> int:
    combined = f"{source} {title}"
    if LOW_SIGNAL_PUBLISHERS_RE.search(combined):
        return 3
    if TIER1_PUBLISHERS_RE.search(combined):
        return 1
    if TIER2_PUBLISHERS_RE.search(combined):
        return 2
    return 2


def score_and_classify_items(items: list[NewsItem], now_ts: Optional[float] = None) -> list[NewsItem]:
    """Cluster near-duplicate stories across sources and rank universally by authority, consensus, and recency."""
    now = float(now_ts if now_ts is not None else time.time())
    if not items:
        return []

    ordered_in = sorted(items, key=lambda x: (publisher_tier(x.source, x.title), -x.published_ts))
    clusters: list[tuple[NewsItem, set[str], set[str]]] = []

    for item in ordered_in:
        toks = title_tokens(item.title)
        matched_cluster = None
        if len(toks) >= 3:
            for rep, rep_toks, sources in clusters:
                if len(rep_toks) < 3:
                    continue
                overlap = len(toks & rep_toks)
                union = len(toks | rep_toks)
                if union > 0 and (overlap / union) >= 0.36:
                    matched_cluster = (rep, rep_toks, sources)
                    break

        if matched_cluster is None:
            clusters.append((item, toks, {item.source.lower().strip()}))
        else:
            rep, rep_toks, sources = matched_cluster
            sources.add(item.source.lower().strip())
            rep_toks |= toks
            if not rep.thumbnail_url and item.thumbnail_url:
                rep.thumbnail_url = item.thumbnail_url
            if not rep.summary and item.summary:
                rep.summary = item.summary
            if item.published_ts > rep.published_ts:
                rep.published_ts = item.published_ts
                rep.published_iso = item.published_iso

    deduped: list[NewsItem] = []
    for rep, _toks, sources in clusters:
        rep.corroborated_by = len(sources)
        deduped.append(rep)

    for item in deduped:
        tier = publisher_tier(item.source, item.title)
        item.source_tier = tier
        # Detect syndicated opinion/clickbait (including Motley Fool "Key Points" syndicated on Nasdaq)
        is_syndicated_opinion = (
            item.source.lower() == "nasdaq"
            and item.summary.startswith("Key Points")
            and ("?" in item.title or bool(CLICKBAIT_RE.search(item.title)))
        )
        is_clickbait = bool(CLICKBAIT_RE.search(item.title)) or is_syndicated_opinion

        score = {1: 42, 2: 26, 3: 6}[tier]

        if item.corroborated_by >= 3:
            score += 24
        elif item.corroborated_by == 2:
            score += 16

        if item.thumbnail_url:
            score += 4
        if item.summary:
            score += 2

        # Strong recency decay so fresh breaking news always leads over 12h+ old articles
        age = max(0.0, now - item.published_ts)
        if age <= 1800:
            score += 36
        elif age <= 3600:
            score += 30
        elif age <= 3 * 3600:
            score += 22
        elif age <= 6 * 3600:
            score += 14
        elif age <= 12 * 3600:
            score += 6
        elif age > 24 * 3600:
            score -= 14

        if is_clickbait:
            score = max(0, score - 42)

        item.score = max(0, min(100, score))

        if not is_clickbait and (
            (tier == 1 and age <= 6 * 3600)
            or (item.corroborated_by >= 2 and tier <= 2 and age <= 12 * 3600)
            or item.score >= 62
        ):
            item.impact = "HIGH"
        elif not is_clickbait and item.score >= 38:
            item.impact = "MEDIUM"
        else:
            item.impact = "INFO"

    return sorted(
        deduped,
        key=lambda x: (x.score, x.published_ts),
        reverse=True,
    )


def select_important_news(items: list[NewsItem], limit: int = 12) -> list[NewsItem]:
    """Select top authoritative / multi-source breaking stories without clickbait."""
    featured = [it for it in items if it.impact in ("HIGH", "MEDIUM") and it.score >= 42]
    return featured[:limit]


def _parse_rss_timestamp(raw: Optional[str]) -> int:
    if not raw:
        return int(time.time())
    try:
        dt = email.utils.parsedate_to_datetime(raw.strip())
        if dt.tzinfo is None:
            dt = dt.replace(tzinfo=timezone.utc)
        return int(dt.timestamp())
    except (TypeError, ValueError, OverflowError):
        return int(time.time())


def _extract_rss_thumbnail(node: ET.Element) -> str:
    """Extract thumbnail URL from media:content, media:thumbnail, or enclosure elements."""
    for child in node.iter():
        tag = child.tag.split("}")[-1].lower()
        if tag in ("content", "thumbnail", "enclosure"):
            url = (child.attrib.get("url") or "").strip()
            if url.startswith("http"):
                mtype = (child.attrib.get("type") or "").lower()
                if not mtype or mtype.startswith("image/") or tag == "thumbnail":
                    return url
    return ""


def parse_yahoo_search_news(
    payload: dict[str, Any],
    symbol: str,
    company_name: str = "",
    scope: NewsScope = "ticker",
    strict_filter: bool = True,
) -> list[NewsItem]:
    """Parse Yahoo Finance structured search news (direct URLs, thumbnails, relatedTickers)."""
    clean_sym = symbol.upper().strip()
    out: list[NewsItem] = []
    rows = payload.get("news") or []
    if not isinstance(rows, list):
        return out

    for row in rows:
        if not isinstance(row, dict):
            continue
        title = str(row.get("title") or "").strip()
        link = str(row.get("link") or "").strip()
        if not title or not link:
            continue

        related = [str(t).upper().strip() for t in (row.get("relatedTickers") or []) if t]
        title_match, _ = match_symbol_in_title(title, clean_sym, company_name)

        is_direct = True
        if scope == "ticker":
            is_primary_related = (
                (len(related) == 1 and related[0] == clean_sym)
                or (clean_sym in related[:2] and title_match)
                or title_match
            )
            is_direct = is_primary_related
            if strict_filter and not is_direct:
                continue

        thumbs = (row.get("thumbnail") or {}).get("resolutions") or []
        thumb_url = ""
        if isinstance(thumbs, list) and thumbs:
            preferred = [t for t in thumbs if isinstance(t, dict) and t.get("url") and int(t.get("width") or 0) >= 140]
            chosen = preferred[-1] if preferred else thumbs[-1]
            if isinstance(chosen, dict):
                thumb_url = str(chosen.get("url") or "").strip()

        pub_ts = int(row.get("providerPublishTime") or time.time())
        publisher = clean_publisher_name(str(row.get("publisher") or "Yahoo Finance"))

        out.append(
            NewsItem(
                id=normalize_title_key(title),
                symbol=clean_sym,
                title=title,
                url=link,
                source=publisher,
                published_ts=pub_ts,
                published_iso=datetime.fromtimestamp(pub_ts, tz=timezone.utc).isoformat(),
                summary="",
                thumbnail_url=thumb_url,
                scope=scope,
                is_direct=is_direct,
            )
        )
    return out


def parse_rss_xml(
    xml_text: str,
    symbol: str,
    default_source: str,
    company_name: str = "",
    scope: NewsScope = "ticker",
    strict_filter: bool = True,
) -> list[NewsItem]:
    """Parse RSS 2.0 XML into NewsItem objects with thumbnails and cleaned summaries."""
    items: list[NewsItem] = []
    try:
        root = ET.fromstring(xml_text)
    except ET.ParseError:
        return items

    for node in root.findall(".//item"):
        raw_title = html.unescape((node.findtext("title") or "").strip())
        link = (node.findtext("link") or "").strip()
        if not raw_title or not link:
            continue

        is_direct = True
        if scope == "ticker":
            is_direct, _ = match_symbol_in_title(raw_title, symbol, company_name)
            if strict_filter and not is_direct:
                continue

        source_el = node.find("source")
        source = clean_publisher_name(
            source_el.text.strip() if source_el is not None and source_el.text else default_source
        )
        raw_desc = node.findtext("description") or ""
        summary = clean_html_text(raw_desc)
        if summary and normalize_title_key(summary) == normalize_title_key(raw_title):
            summary = ""

        thumb_url = _extract_rss_thumbnail(node)
        pub_ts = _parse_rss_timestamp(node.findtext("pubDate"))

        items.append(
            NewsItem(
                id=normalize_title_key(raw_title),
                symbol=symbol.upper(),
                title=raw_title,
                url=link,
                source=source,
                published_ts=pub_ts,
                published_iso=datetime.fromtimestamp(pub_ts, tz=timezone.utc).isoformat(),
                summary=summary,
                thumbnail_url=thumb_url,
                scope=scope,
                is_direct=is_direct,
            )
        )
    return items


def merge_news_batches(batches: list[list[NewsItem]], now_ts: Optional[float] = None) -> list[NewsItem]:
    """Deduplicate across feeds while preserving thumbnails, summaries, and highest-tier publisher."""
    merged: dict[str, NewsItem] = {}
    for batch in batches:
        for item in batch:
            existing = merged.get(item.id)
            if existing is None:
                merged[item.id] = item
            else:
                if not existing.thumbnail_url and item.thumbnail_url:
                    existing.thumbnail_url = item.thumbnail_url
                if not existing.summary and item.summary:
                    existing.summary = item.summary
                if publisher_tier(item.source) < publisher_tier(existing.source):
                    existing.source = item.source
                    existing.url = item.url
                if item.published_ts > existing.published_ts:
                    existing.published_ts = item.published_ts
                    existing.published_iso = item.published_iso
    return score_and_classify_items(list(merged.values()), now_ts=now_ts)


async def _fetch_rss_feed(
    http: aiohttp.ClientSession,
    url: str,
    source_name: str,
    symbol: str,
    company_name: str = "",
    scope: NewsScope = "ticker",
    strict_filter: bool = True,
    timeout_sec: float = 8.0,
) -> list[NewsItem]:
    headers = {
        "User-Agent": BROWSER_UA,
        "Accept": "application/rss+xml, application/xml, text/xml;q=0.9, */*;q=0.8",
    }
    timeout = aiohttp.ClientTimeout(total=timeout_sec)
    try:
        async with http.get(url, headers=headers, timeout=timeout) as resp:
            if resp.status != 200:
                logger.debug("RSS %s HTTP %s", source_name, resp.status)
                return []
            text = await resp.text(errors="replace")
            return parse_rss_xml(
                text,
                symbol,
                source_name,
                company_name=company_name,
                scope=scope,
                strict_filter=strict_filter,
            )
    except (aiohttp.ClientError, asyncio.TimeoutError) as exc:
        logger.debug("RSS error (%s): %s", source_name, exc)
        return []


async def fetch_market_news(
    http: aiohttp.ClientSession,
    limit: int = 35,
    timeout_sec: float = 8.0,
) -> list[NewsItem]:
    """Fetch official, unlimited, direct-URL real-time market wire feeds (CNBC, MarketWatch, Benzinga, Investing)."""
    batches = await asyncio.gather(
        *(
            _fetch_rss_feed(
                http,
                url,
                src,
                symbol="MARKET",
                scope="general",
                strict_filter=False,
                timeout_sec=timeout_sec,
            )
            for src, url in SHARED_WIRE_FEEDS
        )
    )
    return merge_news_batches(list(batches))[:limit]


async def fetch_symbol_news(
    http: aiohttp.ClientSession,
    symbol: str,
    company_name: str = "",
    finnhub_api_key: str = "",
    shared_wire_items: Optional[list[NewsItem]] = None,
    limit: int = 24,
    timeout_sec: float = 8.0,
) -> list[NewsItem]:
    """Fetch unlimited direct-URL ticker news from Nasdaq, Seeking Alpha, shared wires, and polite Yahoo bonus."""
    global _yahoo_news_cooldown_until

    clean = symbol.upper().strip()
    feed_sym = normalize_feed_symbol(clean)
    timeout = aiohttp.ClientTimeout(total=timeout_sec)

    nasdaq_url = f"https://www.nasdaq.com/feed/rssoutbound?symbol={feed_sym}"
    sa_url = f"https://seekingalpha.com/api/sa/combined/{feed_sym}.xml"
    yf_rss_url = f"https://feeds.finance.yahoo.com/rss/2.0/headline?s={clean}&region=US&lang=en-US"

    async def _fetch_yahoo_bonus() -> list[NewsItem]:
        global _yahoo_news_cooldown_until
        if time.time() < _yahoo_news_cooldown_until:
            return []
        try:
            async with http.get(
                YAHOO_SEARCH_URL,
                params={"q": clean, "quotesCount": "1", "newsCount": "20"},
                headers={"User-Agent": BROWSER_UA, "Accept": "application/json"},
                timeout=timeout,
            ) as resp:
                if resp.status == 429:
                    _yahoo_news_cooldown_until = time.time() + 300.0
                    logger.debug("Yahoo search rate-limited; backing off 5m")
                    return []
                if resp.status != 200:
                    return []
                payload = await resp.json(content_type=None)
                return parse_yahoo_search_news(
                    payload, clean, company_name=company_name, scope="ticker", strict_filter=True
                )
        except (aiohttp.ClientError, asyncio.TimeoutError, ValueError):
            return []

    async def _fetch_yahoo_rss_bonus() -> list[NewsItem]:
        global _yahoo_news_cooldown_until
        if time.time() < _yahoo_news_cooldown_until:
            return []
        try:
            async with http.get(
                yf_rss_url,
                headers={"User-Agent": BROWSER_UA, "Accept": "application/rss+xml, text/xml"},
                timeout=timeout,
            ) as resp:
                if resp.status == 429:
                    _yahoo_news_cooldown_until = time.time() + 300.0
                    return []
                if resp.status != 200:
                    return []
                text = await resp.text(errors="replace")
                return parse_rss_xml(
                    text, clean, "Yahoo Finance", company_name=company_name, scope="ticker", strict_filter=True
                )
        except (aiohttp.ClientError, asyncio.TimeoutError):
            return []

    async def _fetch_finnhub() -> list[NewsItem]:
        if not finnhub_api_key:
            return []
        today = datetime.now(tz=timezone.utc).date()
        yesterday = datetime.fromtimestamp(time.time() - 86400, tz=timezone.utc).date()
        url = (
            f"https://finnhub.io/api/v1/company-news"
            f"?symbol={clean}&from={yesterday.isoformat()}&to={today.isoformat()}&token={finnhub_api_key}"
        )
        try:
            async with http.get(url, headers={"User-Agent": BROWSER_UA}, timeout=timeout) as resp:
                if resp.status != 200:
                    return []
                rows = await resp.json(content_type=None)
                out: list[NewsItem] = []
                if isinstance(rows, list):
                    for row in rows[:20]:
                        headline = str(row.get("headline") or "").strip()
                        link = str(row.get("url") or "").strip()
                        if not headline or not link:
                            continue
                        is_direct, _ = match_symbol_in_title(headline, clean, company_name)
                        if not is_direct:
                            continue
                        pub_ts = int(row.get("datetime") or time.time())
                        out.append(
                            NewsItem(
                                id=normalize_title_key(headline),
                                symbol=clean,
                                title=headline,
                                url=link,
                                source=clean_publisher_name(str(row.get("source") or "Finnhub")),
                                published_ts=pub_ts,
                                published_iso=datetime.fromtimestamp(pub_ts, tz=timezone.utc).isoformat(),
                                summary=clean_html_text(str(row.get("summary") or "")),
                                thumbnail_url=str(row.get("image") or "").strip(),
                                scope="ticker",
                                is_direct=True,
                            )
                        )
                return out
        except (aiohttp.ClientError, asyncio.TimeoutError, ValueError):
            return []

    # Cross-match already-fetched real-time wire items (CNBC, MarketWatch, Benzinga, Investing)
    wire_matches: list[NewsItem] = []
    if shared_wire_items:
        for w in shared_wire_items:
            matched, _ = match_symbol_in_title(f"{w.title} {w.summary}", clean, company_name)
            if matched:
                wire_matches.append(
                    NewsItem(
                        id=w.id,
                        symbol=clean,
                        title=w.title,
                        url=w.url,
                        source=w.source,
                        published_ts=w.published_ts,
                        published_iso=w.published_iso,
                        summary=w.summary,
                        thumbnail_url=w.thumbnail_url,
                        scope="ticker",
                        is_direct=True,
                    )
                )

    batches = await asyncio.gather(
        _fetch_rss_feed(http, nasdaq_url, "Nasdaq", clean, company_name=company_name, scope="ticker", strict_filter=True, timeout_sec=timeout_sec),
        _fetch_rss_feed(http, sa_url, "Seeking Alpha", clean, company_name=company_name, scope="ticker", strict_filter=False, timeout_sec=timeout_sec),
        _fetch_yahoo_bonus(),
        _fetch_yahoo_rss_bonus(),
        _fetch_finnhub(),
    )
    all_batches = [wire_matches, *batches]
    return merge_news_batches(all_batches)[:limit]
