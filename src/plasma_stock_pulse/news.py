"""Universal, ticker-agnostic news aggregator ranked by source authority, multi-source consensus, and recency."""

from __future__ import annotations

import asyncio
import email.utils
import hashlib
import html
import logging
import re
import time
import urllib.parse
import xml.etree.ElementTree as ET
from datetime import datetime, timezone
from typing import Any, Optional

import aiohttp

from .models import NewsImpact, NewsItem, NewsScope

logger = logging.getLogger(__name__)

USER_AGENT = "Mozilla/5.0 (X11; Linux x86_64) PlasmaStockPulse/0.3"
YAHOO_SEARCH_URL = "https://query1.finance.yahoo.com/v1/finance/search"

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

# Universal publisher authority tiers (ticker-agnostic journalism & financial wire ranking)
TIER1_PUBLISHERS_RE = re.compile(
    r"\b(reuters|bloomberg|wall street journal|wsj|financial times|cnbc|"
    r"barron'?s|marketwatch|associated press|ap news|dow jones|mt newswires|"
    r"investor'?s business daily|ibd|economist|bbc|cbs news|abc news|nbc news|"
    r"forbes|sec|pr newswire|business wire|globe ?newswire)\b",
    re.I,
)

TIER2_PUBLISHERS_RE = re.compile(
    r"\b(yahoo finance|techcrunch|the verge|business insider|seeking alpha|"
    r"investing\.com|benzinga|tipranks|quartz|fortune|axios|thestreet|zacks|"
    r"morningstar|kiplinger|investopedia)\b",
    re.I,
)

LOW_SIGNAL_PUBLISHERS_RE = re.compile(
    r"\b(motley fool|24/7 wall st|simply wall st|insider monkey|gobankingrates|"
    r"smartasset|fool\.com)\b",
    re.I,
)

# Universal low-signal listicle / evergreen opinion filter (independent of any ticker)
CLICKBAIT_RE = re.compile(
    r"\b(top\s+\d+\s+|best\s+\d+\s+|\d+\s+stocks?\s+to\s+(buy|watch|hold|avoid|sell)|"
    r"if you (had )?invested|here'?s (why|what|how)|should you buy|millionaire|"
    r"better buy:|prediction:|retirement|can\s+\w+\s+make you rich)\b",
    re.I,
)

TAG_STRIP_RE = re.compile(r"<[^>]+>")

IMPACT_RANK: dict[NewsImpact, int] = {"INFO": 0, "MEDIUM": 1, "HIGH": 2}


def clean_publisher_name(raw: str) -> str:
    name = (raw or "").strip()
    if not name:
        return "News"
    # Strip verbose RSS taglines like "ABC News - Breaking News, Latest News and Videos"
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


def extract_company_terms(symbol: str, company_name: str = "") -> list[str]:
    """Derive match terms dynamically from symbol + company short_name (zero hardcoded ticker rules)."""
    clean_sym = symbol.upper().strip()
    terms: list[str] = [clean_sym.lower()]
    if company_name:
        tokens = re.findall(r"[A-Za-z0-9]+", company_name.lower())
        meaningful = [t for t in tokens if len(t) >= 3 and t not in COMPANY_STOPWORDS]
        if meaningful:
            if meaningful[0] not in terms:
                terms.append(meaningful[0])
            if len(meaningful) >= 2:
                pair = f"{meaningful[0]} {meaningful[1]}"
                if pair not in terms:
                    terms.append(pair)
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
    """Universal publisher authority tier: 1 (wire/major press), 2 (finance/tech), 3 (low-signal/other)."""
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

    # 1. Cluster near-duplicate headlines across independent outlets (e.g. Reuters + Bloomberg + CNBC on same event)
    #    Keep the highest-authority / richest representative and inherit thumbnail + summary from siblings.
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

    # 2. Compute universal score (0-100) and impact tier
    for item in deduped:
        tier = publisher_tier(item.source, item.title)
        item.source_tier = tier
        is_clickbait = bool(CLICKBAIT_RE.search(item.title))

        score = {1: 48, 2: 28, 3: 8}[tier]

        if item.corroborated_by >= 3:
            score += 26
        elif item.corroborated_by == 2:
            score += 18

        if item.thumbnail_url:
            score += 6
        if item.summary:
            score += 4

        age = max(0.0, now - item.published_ts)
        if age <= 3600:
            score += 22
        elif age <= 3 * 3600:
            score += 16
        elif age <= 8 * 3600:
            score += 10
        elif age <= 24 * 3600:
            score += 4

        if is_clickbait:
            score = max(0, score - 34)

        item.score = max(0, min(100, score))

        if not is_clickbait and (
            (tier == 1 and age <= 8 * 3600)
            or (item.corroborated_by >= 2 and tier <= 2)
            or item.score >= 66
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


def parse_yahoo_search_news(
    payload: dict[str, Any],
    symbol: str,
    company_name: str = "",
    scope: NewsScope = "ticker",
    strict_filter: bool = True,
) -> list[NewsItem]:
    """Parse Yahoo Finance structured search news (includes thumbnails and relatedTickers)."""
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

        # Universal directness rule using exchange ticker tagging + title mention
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
            # Prefer crisp medium thumbnail (~140-400px) so it loads fast and looks sharp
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
    """Parse RSS 2.0 XML into NewsItem objects with cleaned summaries."""
    items: list[NewsItem] = []
    try:
        root = ET.fromstring(xml_text)
    except ET.ParseError:
        return items

    for node in root.findall(".//item"):
        raw_title = (node.findtext("title") or "").strip()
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
        clean_title = strip_publisher_suffix(raw_title) if default_source == "Google News" else raw_title
        raw_desc = node.findtext("description") or ""
        summary = clean_html_text(raw_desc)
        # Skip Google News descriptions that merely repeat the headline
        if summary and normalize_title_key(summary) == normalize_title_key(clean_title):
            summary = ""
        if default_source == "Google News" and summary.lower().startswith(clean_title[:35].lower()):
            summary = ""

        pub_ts = _parse_rss_timestamp(node.findtext("pubDate"))
        items.append(
            NewsItem(
                id=normalize_title_key(clean_title),
                symbol=symbol.upper(),
                title=clean_title,
                url=link,
                source=source,
                published_ts=pub_ts,
                published_iso=datetime.fromtimestamp(pub_ts, tz=timezone.utc).isoformat(),
                summary=summary,
                thumbnail_url="",
                scope=scope,
                is_direct=is_direct,
            )
        )
    return items


def merge_news_batches(batches: list[list[NewsItem]], now_ts: Optional[float] = None) -> list[NewsItem]:
    """Deduplicate across Yahoo JSON, Yahoo RSS, and Google News while preserving thumbnails & summaries."""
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


async def fetch_symbol_news(
    http: aiohttp.ClientSession,
    symbol: str,
    company_name: str = "",
    finnhub_api_key: str = "",
    limit: int = 24,
    timeout_sec: float = 10.0,
) -> list[NewsItem]:
    """Fetch universal, relevance-filtered, thumbnail-enriched news for ANY stock symbol."""
    clean = symbol.upper().strip()
    timeout = aiohttp.ClientTimeout(total=timeout_sec)

    terms = extract_company_terms(clean, company_name)
    query_expr = f"{clean} OR {terms[1]}" if len(terms) > 1 else f"{clean} stock"
    encoded_q = urllib.parse.quote_plus(f"{query_expr} when:2d")

    yf_rss_url = f"https://feeds.finance.yahoo.com/rss/2.0/headline?s={clean}&region=US&lang=en-US"
    gnews_url = f"https://news.google.com/rss/search?q={encoded_q}&hl=en-US&gl=US&ceid=US:en"

    async def _fetch_yahoo_search() -> list[NewsItem]:
        try:
            async with http.get(
                YAHOO_SEARCH_URL,
                params={"q": clean, "quotesCount": "1", "newsCount": "25"},
                headers={"User-Agent": USER_AGENT, "Accept": "application/json"},
                timeout=timeout,
            ) as resp:
                if resp.status != 200:
                    return []
                payload = await resp.json(content_type=None)
                return parse_yahoo_search_news(payload, clean, company_name=company_name, scope="ticker", strict_filter=True)
        except (aiohttp.ClientError, asyncio.TimeoutError, ValueError):
            return []

    async def _fetch_rss(url: str, source_name: str) -> list[NewsItem]:
        try:
            async with http.get(
                url,
                headers={"User-Agent": USER_AGENT, "Accept": "application/rss+xml, application/xml, text/xml"},
                timeout=timeout,
            ) as resp:
                if resp.status != 200:
                    return []
                text = await resp.text(errors="replace")
                return parse_rss_xml(text, clean, source_name, company_name=company_name, scope="ticker", strict_filter=True)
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
            async with http.get(url, headers={"User-Agent": USER_AGENT}, timeout=timeout) as resp:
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
                                source=str(row.get("source") or "Finnhub"),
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

    batches = await asyncio.gather(
        _fetch_yahoo_search(),
        _fetch_rss(yf_rss_url, "Yahoo Finance"),
        _fetch_rss(gnews_url, "Google News"),
        _fetch_finnhub(),
    )
    return merge_news_batches(list(batches))[:limit]


async def fetch_market_news(
    http: aiohttp.ClientSession,
    limit: int = 20,
    timeout_sec: float = 10.0,
) -> list[NewsItem]:
    """Fetch broad US market / macro news with thumbnails and universal source ranking."""
    timeout = aiohttp.ClientTimeout(total=timeout_sec)
    q_macro = urllib.parse.quote_plus('(Wall Street OR Nasdaq OR "S&P 500" OR "Federal Reserve") when:1d')

    async def _fetch_yahoo_market() -> list[NewsItem]:
        try:
            async with http.get(
                YAHOO_SEARCH_URL,
                params={"q": "stock market", "quotesCount": "0", "newsCount": "24"},
                headers={"User-Agent": USER_AGENT, "Accept": "application/json"},
                timeout=timeout,
            ) as resp:
                if resp.status != 200:
                    return []
                payload = await resp.json(content_type=None)
                return parse_yahoo_search_news(payload, "MARKET", scope="general", strict_filter=False)
        except (aiohttp.ClientError, asyncio.TimeoutError, ValueError):
            return []

    async def _fetch_rss(src: str, url: str) -> list[NewsItem]:
        try:
            async with http.get(
                url,
                headers={"User-Agent": USER_AGENT, "Accept": "application/rss+xml, application/xml, text/xml"},
                timeout=timeout,
            ) as resp:
                if resp.status != 200:
                    return []
                text = await resp.text(errors="replace")
                return parse_rss_xml(text, "MARKET", src, scope="general", strict_filter=False)
        except (aiohttp.ClientError, asyncio.TimeoutError):
            return []

    batches = await asyncio.gather(
        _fetch_yahoo_market(),
        _fetch_rss("Yahoo Finance", "https://feeds.finance.yahoo.com/rss/2.0/headline?s=^GSPC,^IXIC&region=US&lang=en-US"),
        _fetch_rss("Google News", f"https://news.google.com/rss/search?q={q_macro}&hl=en-US&gl=US&ceid=US:en"),
    )
    return merge_news_batches(list(batches))[:limit]
