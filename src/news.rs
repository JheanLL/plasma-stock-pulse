//! Universal, unlimited, direct-URL financial news aggregator (zero Google News / zero CAPTCHA).

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::OnceLock;
use std::time::Duration;

use chrono::{DateTime, Utc};
use quick_xml::events::Event;
use quick_xml::Reader;
use regex::Regex;
use reqwest::Client;
use serde_json::Value;
use sha1::{Digest, Sha1};
use tracing::debug;

use crate::models::{NewsImpact, NewsItem, NewsScope};

const BROWSER_UA: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
const YAHOO_SEARCH_URL: &str = "https://query1.finance.yahoo.com/v1/finance/search";

pub const SHARED_WIRE_FEEDS: [(&str, &str); 8] = [
    ("CNBC", "https://search.cnbc.com/rs/search/combinedcms/view.xml?partnerId=wrss01&id=100003114"),
    ("CNBC", "https://search.cnbc.com/rs/search/combinedcms/view.xml?partnerId=wrss01&id=10000664"),
    ("CNBC", "https://search.cnbc.com/rs/search/combinedcms/view.xml?partnerId=wrss01&id=19854910"),
    ("MarketWatch", "https://feeds.content.dowjones.io/public/rss/mw_topstories"),
    ("MarketWatch", "https://feeds.content.dowjones.io/public/rss/mw_realtimeheadlines"),
    ("MarketWatch", "https://feeds.content.dowjones.io/public/rss/mw_marketpulse"),
    ("Benzinga", "https://www.benzinga.com/feed"),
    ("Investing.com", "https://www.investing.com/rss/news_25.rss"),
];

const COMPANY_STOPWORDS: &[&str] = &[
    "inc", "corp", "corporation", "co", "company", "ltd", "limited", "plc",
    "holdings", "holding", "group", "technologies", "technology", "platforms",
    "international", "global", "class", "common", "stock", "trust", "etf",
    "fund", "the", "and", "of", "for", "new", "adr", "nv", "sa", "ag",
];

const TITLE_STOPWORDS: &[&str] = &[
    "the", "and", "for", "with", "that", "from", "this", "will", "have",
    "after", "about", "into", "over", "says", "said", "amid", "as", "are",
    "its", "stock", "shares", "inc", "corp", "today", "report", "reports",
    "news", "market", "markets", "watch", "why", "what", "how",
];

static YAHOO_NEWS_COOLDOWN_UNTIL: AtomicI64 = AtomicI64::new(0);

fn tier1_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)\b(reuters|bloomberg|wall street journal|wsj|financial times|cnbc|barron'?s|marketwatch|associated press|ap news|dow jones|mt newswires|investor'?s business daily|ibd|economist|bbc|cbs news|abc news|nbc news|forbes|sec|pr newswire|business wire|globe ?newswire)\b",
        )
        .unwrap()
    })
}

fn tier2_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)\b(yahoo finance|nasdaq|techcrunch|the verge|business insider|seeking alpha|investing\.com|benzinga|tipranks|quartz|fortune|axios|thestreet|zacks|morningstar|kiplinger|investopedia)\b",
        )
        .unwrap()
    })
}

fn low_signal_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)\b(motley fool|24/7 wall st|simply wall st|insider monkey|gobankingrates|smartasset|fool\.com)\b",
        )
        .unwrap()
    })
}

fn clickbait_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)\b(top\s+\d+\s+|best\s+\d+\s+|\d+\s+stocks?\s+to\s+(buy|watch|hold|avoid|sell)|if you (had )?invested|here'?s (why|what|how)|should you buy|still a buy\??|is\s+.{2,30}\s+a\s+buy\b|worth this much|millionaire|better buy:|prediction:|retirement|can\s+\w+\s+make you rich|which recent laggard|my honest take)\b",
        )
        .unwrap()
    })
}

fn tag_strip_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"<[^>]+>").unwrap())
}

fn ws_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\s+").unwrap())
}

fn pub_suffix_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\s+[-|—]\s+[^-|—]{2,42}$").unwrap())
}

fn non_alnum_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"[^a-z0-9]+").unwrap())
}

fn token_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"[a-z0-9]{3,}").unwrap())
}

fn share_class_hyphen_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[A-Z0-9]{1,5}-[A-Z]$").unwrap())
}

fn share_class_dot_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[A-Z0-9]{1,5}\.[A-Z]$").unwrap())
}

fn intl_exchange_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^([A-Z0-9]{1,6})\.([A-Z]{2,3}|T|L|V)$").unwrap())
}

fn crypto_pair_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^([A-Z]{2,6})-(USD|EUR|GBP|USDT|USDC)$").unwrap())
}

pub fn clean_publisher_name(raw: &str) -> String {
    let mut name = raw.trim().to_string();
    if name.is_empty() {
        return "News".to_string();
    }
    if name.len() > 26 {
        if let Some((left, _)) = name.split_once(" - ") {
            name = left.trim().to_string();
        }
    }
    if name.to_ascii_lowercase().ends_with(".com") && name.len() > 6 {
        name.truncate(name.len() - 4);
    }
    name.chars().take(32).collect()
}

pub fn clean_html_text(raw: &str, max_len: usize) -> String {
    if raw.is_empty() {
        return String::new();
    }
    let stripped = tag_strip_re().replace_all(raw, " ");
    let unescaped = html_escape::decode_html_entities(&stripped);
    let collapsed = ws_re().replace_all(&unescaped, " ").trim().to_string();
    let char_count = collapsed.chars().count();
    if char_count > max_len && max_len > 1 {
        let cut: String = collapsed.chars().take(max_len - 1).collect();
        format!("{}…", cut.trim_end_matches([' ', ',', ';', ':', '-']))
    } else {
        collapsed
    }
}

pub fn strip_publisher_suffix(title: &str) -> String {
    pub_suffix_re().replace(title.trim(), "").to_string()
}

pub fn normalize_title_key(title: &str) -> String {
    let cleaned = strip_publisher_suffix(title).to_ascii_lowercase();
    let norm = non_alnum_re().replace_all(&cleaned, " ").trim().to_string();
    let mut hasher = Sha1::new();
    hasher.update(norm.as_bytes());
    let digest = hasher.finalize();
    digest[..8].iter().map(|b| format!("{b:02x}")).collect()
}

pub fn title_tokens(title: &str) -> HashSet<String> {
    let cleaned = strip_publisher_suffix(title).to_ascii_lowercase();
    token_re()
        .find_iter(&cleaned)
        .map(|m| m.as_str().to_string())
        .filter(|tok| !TITLE_STOPWORDS.contains(&tok.as_str()))
        .collect()
}

pub fn normalize_feed_symbol(symbol: &str) -> String {
    let clean = symbol.trim().to_ascii_uppercase();
    if let Some(rest) = clean.strip_prefix('^') {
        return rest.to_string();
    }
    if share_class_hyphen_re().is_match(&clean) {
        return clean.replace('-', ".");
    }
    if let Some(caps) = intl_exchange_re().captures(&clean) {
        if !share_class_dot_re().is_match(&clean) {
            return caps[1].to_string();
        }
    }
    clean
}

pub fn extract_company_terms(symbol: &str, company_name: &str) -> Vec<String> {
    let clean_sym = symbol.trim().to_ascii_uppercase();
    let mut terms: Vec<String> = Vec::new();

    let mut add = |term: &str| {
        let t = term.trim().to_ascii_lowercase();
        if !t.is_empty() && !terms.contains(&t) {
            terms.push(t);
        }
    };

    add(&clean_sym);

    if share_class_hyphen_re().is_match(&clean_sym) {
        add(&clean_sym.replace('-', "."));
        add(&clean_sym.replace('-', "/"));
    } else if share_class_dot_re().is_match(&clean_sym) {
        add(&clean_sym.replace('.', "-"));
        add(&clean_sym.replace('.', "/"));
    }

    if let Some(caps) = crypto_pair_re().captures(&clean_sym) {
        if caps[1].len() >= 3 {
            add(&caps[1]);
        }
    }

    if let Some(caps) = intl_exchange_re().captures(&clean_sym) {
        if !share_class_dot_re().is_match(&clean_sym) {
            let base = &caps[1];
            if base.len() >= 3 && base.chars().all(|c| c.is_ascii_alphabetic()) {
                add(base);
            }
        }
    }

    if !company_name.is_empty() {
        let lower = company_name.to_ascii_lowercase();
        let meaningful: Vec<&str> = lower
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|t| t.len() >= 3 && !COMPANY_STOPWORDS.contains(t))
            .collect();
        if let Some(first) = meaningful.first() {
            add(first);
            if meaningful.len() >= 2 {
                add(&format!("{} {}", meaningful[0], meaningful[1]));
            }
        }
    }

    terms
}

fn contains_term_bounded(haystack: &str, term: &str) -> bool {
    let bytes = haystack.as_bytes();
    let t_bytes = term.as_bytes();
    if t_bytes.is_empty() || t_bytes.len() > bytes.len() {
        return false;
    }
    let mut start = 0;
    while let Some(pos) = haystack[start..].find(term) {
        let idx = start + pos;
        let end = idx + t_bytes.len();
        let left_ok = idx == 0 || !bytes[idx - 1].is_ascii_alphanumeric();
        let right_ok = end == bytes.len() || !bytes[end].is_ascii_alphanumeric();
        if left_ok && right_ok {
            return true;
        }
        start = idx + 1;
    }
    false
}

pub fn match_symbol_in_title(title: &str, symbol: &str, company_name: &str) -> (bool, bool) {
    let terms = extract_company_terms(symbol, company_name);
    let lower = title.to_ascii_lowercase();
    let lead: String = lower.chars().take(60).collect();

    let mut matched = false;
    let mut prominent = false;
    for term in &terms {
        if contains_term_bounded(&lower, term) {
            matched = true;
            if contains_term_bounded(&lead, term) {
                prominent = true;
                break;
            }
        }
    }
    (matched, prominent)
}

pub fn publisher_tier(source: &str, title: &str) -> u8 {
    let combined = format!("{source} {title}");
    if low_signal_re().is_match(&combined) {
        return 3;
    }
    if tier1_re().is_match(&combined) {
        return 1;
    }
    if tier2_re().is_match(&combined) {
        return 2;
    }
    2
}

pub fn score_and_classify_items(mut items: Vec<NewsItem>, now_ts: Option<i64>) -> Vec<NewsItem> {
    let now = now_ts.unwrap_or_else(|| Utc::now().timestamp());
    if items.is_empty() {
        return Vec::new();
    }

    items.sort_by(|a, b| {
        let ta = publisher_tier(&a.source, &a.title);
        let tb = publisher_tier(&b.source, &b.title);
        ta.cmp(&tb).then_with(|| b.published_ts.cmp(&a.published_ts))
    });

    let mut clusters: Vec<(NewsItem, HashSet<String>, HashSet<String>)> = Vec::new();

    for item in items {
        let toks = title_tokens(&item.title);
        let mut matched_idx = None;
        if toks.len() >= 3 {
            for (idx, (_rep, rep_toks, _sources)) in clusters.iter().enumerate() {
                if rep_toks.len() < 3 {
                    continue;
                }
                let overlap = toks.intersection(rep_toks).count();
                let union = toks.union(rep_toks).count();
                if union > 0 && (overlap as f64 / union as f64) >= 0.36 {
                    matched_idx = Some(idx);
                    break;
                }
            }
        }

        if let Some(idx) = matched_idx {
            let (ref mut rep, ref mut rep_toks, ref mut sources) = clusters[idx];
            sources.insert(item.source.trim().to_ascii_lowercase());
            for t in toks {
                rep_toks.insert(t);
            }
            if rep.thumbnail_url.is_empty() && !item.thumbnail_url.is_empty() {
                rep.thumbnail_url = item.thumbnail_url;
            }
            if rep.summary.is_empty() && !item.summary.is_empty() {
                rep.summary = item.summary;
            }
            if item.published_ts > rep.published_ts {
                rep.published_ts = item.published_ts;
                rep.published_iso = item.published_iso;
            }
        } else {
            let mut src_set = HashSet::new();
            src_set.insert(item.source.trim().to_ascii_lowercase());
            clusters.push((item, toks, src_set));
        }
    }

    let mut deduped: Vec<NewsItem> = clusters
        .into_iter()
        .map(|(mut rep, _toks, sources)| {
            rep.corroborated_by = sources.len() as u32;
            rep
        })
        .collect();

    for item in &mut deduped {
        let tier = publisher_tier(&item.source, &item.title);
        item.source_tier = tier;
        let is_syndicated_opinion = item.source.eq_ignore_ascii_case("nasdaq")
            && item.summary.starts_with("Key Points")
            && (item.title.contains('?') || clickbait_re().is_match(&item.title));
        let is_clickbait = clickbait_re().is_match(&item.title) || is_syndicated_opinion;

        let mut score: i32 = match tier {
            1 => 42,
            2 => 26,
            _ => 6,
        };

        if item.corroborated_by >= 3 {
            score += 24;
        } else if item.corroborated_by == 2 {
            score += 16;
        }

        if !item.thumbnail_url.is_empty() {
            score += 4;
        }
        if !item.summary.is_empty() {
            score += 2;
        }

        let age = (now - item.published_ts).max(0);
        if age <= 1800 {
            score += 36;
        } else if age <= 3600 {
            score += 30;
        } else if age <= 3 * 3600 {
            score += 22;
        } else if age <= 6 * 3600 {
            score += 14;
        } else if age <= 12 * 3600 {
            score += 6;
        } else if age > 24 * 3600 {
            score -= 14;
        }

        if is_clickbait {
            score = (score - 42).max(0);
        }

        item.score = score.clamp(0, 100);

        if !is_clickbait
            && ((tier == 1 && age <= 6 * 3600)
                || (item.corroborated_by >= 2 && tier <= 2 && age <= 12 * 3600)
                || item.score >= 62)
        {
            item.impact = NewsImpact::High;
        } else if !is_clickbait && item.score >= 38 {
            item.impact = NewsImpact::Medium;
        } else {
            item.impact = NewsImpact::Info;
        }
    }

    deduped.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| b.published_ts.cmp(&a.published_ts))
    });
    deduped
}

pub fn select_important_news(items: &[NewsItem], limit: usize) -> Vec<NewsItem> {
    items
        .iter()
        .filter(|it| matches!(it.impact, NewsImpact::High | NewsImpact::Medium) && it.score >= 42)
        .take(limit)
        .cloned()
        .collect()
}

fn parse_rss_timestamp(raw: &str) -> i64 {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Utc::now().timestamp();
    }
    if let Ok(dt) = DateTime::parse_from_rfc2822(trimmed) {
        return dt.timestamp();
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
        return dt.timestamp();
    }
    Utc::now().timestamp()
}

fn ts_to_iso(ts: i64) -> String {
    DateTime::<Utc>::from_timestamp(ts, 0)
        .unwrap_or_else(Utc::now)
        .to_rfc3339()
}

pub fn parse_yahoo_search_news(
    payload: &Value,
    symbol: &str,
    company_name: &str,
    scope: NewsScope,
    strict_filter: bool,
) -> Vec<NewsItem> {
    let clean_sym = symbol.trim().to_ascii_uppercase();
    let Some(rows) = payload.get("news").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    let mut out = Vec::new();

    for row in rows {
        let Some(obj) = row.as_object() else { continue };
        let title = obj
            .get("title")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let link = obj
            .get("link")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        if title.is_empty() || link.is_empty() {
            continue;
        }

        let related: Vec<String> = obj
            .get("relatedTickers")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str())
                    .map(|s| s.trim().to_ascii_uppercase())
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default();

        let (title_match, _) = match_symbol_in_title(&title, &clean_sym, company_name);
        let mut is_direct = true;
        if scope == NewsScope::Ticker {
            let in_top2 = related.iter().take(2).any(|r| r == &clean_sym);
            is_direct = (related.len() == 1 && related[0] == clean_sym)
                || (in_top2 && title_match)
                || title_match;
            if strict_filter && !is_direct {
                continue;
            }
        }

        let mut thumb_url = String::new();
        if let Some(thumbs) = obj
            .get("thumbnail")
            .and_then(|v| v.get("resolutions"))
            .and_then(|v| v.as_array())
        {
            let preferred: Vec<&Value> = thumbs
                .iter()
                .filter(|t| {
                    t.get("url").and_then(|u| u.as_str()).is_some()
                        && t.get("width").and_then(|w| w.as_i64()).unwrap_or(0) >= 140
                })
                .collect();
            let chosen = preferred.last().copied().or_else(|| thumbs.last());
            if let Some(u) = chosen.and_then(|c| c.get("url")).and_then(|u| u.as_str()) {
                thumb_url = u.trim().to_string();
            }
        }

        let pub_ts = obj
            .get("providerPublishTime")
            .and_then(|v| v.as_i64())
            .unwrap_or_else(|| Utc::now().timestamp());
        let publisher = clean_publisher_name(
            obj.get("publisher")
                .and_then(|v| v.as_str())
                .unwrap_or("Yahoo Finance"),
        );

        out.push(NewsItem {
            id: normalize_title_key(&title),
            symbol: clean_sym.clone(),
            title,
            url: link,
            source: publisher,
            published_ts: pub_ts,
            published_iso: ts_to_iso(pub_ts),
            summary: String::new(),
            thumbnail_url: thumb_url,
            impact: NewsImpact::Info,
            source_tier: 2,
            corroborated_by: 1,
            score: 0,
            scope,
            is_direct,
        });
    }

    out
}

pub fn parse_rss_xml(
    xml_text: &str,
    symbol: &str,
    default_source: &str,
    company_name: &str,
    scope: NewsScope,
    strict_filter: bool,
) -> Vec<NewsItem> {
    let mut reader = Reader::from_str(xml_text);
    reader.config_mut().trim_text(false);

    let mut items = Vec::new();
    let mut in_item = false;
    let mut current_tag = String::new();

    let mut title = String::new();
    let mut link = String::new();
    let mut source_text = String::new();
    let mut desc = String::new();
    let mut pub_date = String::new();
    let mut thumb = String::new();

    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let name = String::from_utf8_lossy(e.local_name().as_ref()).to_ascii_lowercase();
                if name == "item" {
                    in_item = true;
                    title.clear();
                    link.clear();
                    source_text.clear();
                    desc.clear();
                    pub_date.clear();
                    thumb.clear();
                } else if in_item {
                    if matches!(name.as_str(), "content" | "thumbnail" | "enclosure") && thumb.is_empty() {
                        extract_media_thumb(&e, &name, &mut thumb);
                    }
                    current_tag = name;
                }
            }
            Ok(Event::Empty(e)) => {
                if in_item && thumb.is_empty() {
                    let name = String::from_utf8_lossy(e.local_name().as_ref()).to_ascii_lowercase();
                    if matches!(name.as_str(), "content" | "thumbnail" | "enclosure") {
                        extract_media_thumb(&e, &name, &mut thumb);
                    }
                }
            }
            Ok(Event::Text(e)) => {
                if in_item {
                    if let Ok(t) = e.unescape() {
                        match current_tag.as_str() {
                            "title" => title.push_str(&t),
                            "link" => link.push_str(&t),
                            "source" => source_text.push_str(&t),
                            "description" => desc.push_str(&t),
                            "pubdate" => pub_date.push_str(&t),
                            _ => {}
                        }
                    }
                }
            }
            Ok(Event::CData(e)) => {
                if in_item {
                    let t = String::from_utf8_lossy(e.as_ref());
                    match current_tag.as_str() {
                        "title" => title.push_str(&t),
                        "link" => link.push_str(&t),
                        "source" => source_text.push_str(&t),
                        "description" => desc.push_str(&t),
                        "pubdate" => pub_date.push_str(&t),
                        _ => {}
                    }
                }
            }
            Ok(Event::End(e)) => {
                let name = String::from_utf8_lossy(e.local_name().as_ref()).to_ascii_lowercase();
                if name == "item" && in_item {
                    in_item = false;
                    let raw_title = html_escape::decode_html_entities(title.trim()).trim().to_string();
                    let raw_link = link.trim().to_string();
                    if !raw_title.is_empty() && !raw_link.is_empty() {
                        let mut is_direct = true;
                        let mut keep = true;
                        if scope == NewsScope::Ticker {
                            let (m, _) = match_symbol_in_title(&raw_title, symbol, company_name);
                            is_direct = m;
                            if strict_filter && !is_direct {
                                keep = false;
                            }
                        }
                        if keep {
                            let src = clean_publisher_name(if source_text.trim().is_empty() {
                                default_source
                            } else {
                                source_text.trim()
                            });
                            let mut summary = clean_html_text(&desc, 190);
                            if !summary.is_empty()
                                && normalize_title_key(&summary) == normalize_title_key(&raw_title)
                            {
                                summary.clear();
                            }
                            let pub_ts = parse_rss_timestamp(&pub_date);
                            items.push(NewsItem {
                                id: normalize_title_key(&raw_title),
                                symbol: symbol.trim().to_ascii_uppercase(),
                                title: raw_title,
                                url: raw_link,
                                source: src,
                                published_ts: pub_ts,
                                published_iso: ts_to_iso(pub_ts),
                                summary,
                                thumbnail_url: thumb.clone(),
                                impact: NewsImpact::Info,
                                source_tier: 2,
                                corroborated_by: 1,
                                score: 0,
                                scope,
                                is_direct,
                            });
                        }
                    }
                }
                current_tag.clear();
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }

    items
}

fn extract_media_thumb(e: &quick_xml::events::BytesStart<'_>, tag: &str, out: &mut String) {
    let mut url = String::new();
    let mut mtype = String::new();
    for attr in e.attributes().flatten() {
        let key = String::from_utf8_lossy(attr.key.as_ref()).to_ascii_lowercase();
        let val = String::from_utf8_lossy(&attr.value).trim().to_string();
        if key == "url" {
            url = val;
        } else if key == "type" {
            mtype = val.to_ascii_lowercase();
        }
    }
    if url.starts_with("http") && (mtype.is_empty() || mtype.starts_with("image/") || tag == "thumbnail") {
        *out = url;
    }
}

pub fn merge_news_batches(batches: Vec<Vec<NewsItem>>, now_ts: Option<i64>) -> Vec<NewsItem> {
    let mut merged: HashMap<String, NewsItem> = HashMap::new();
    for batch in batches {
        for item in batch {
            if let Some(existing) = merged.get_mut(&item.id) {
                if existing.thumbnail_url.is_empty() && !item.thumbnail_url.is_empty() {
                    existing.thumbnail_url = item.thumbnail_url;
                }
                if existing.summary.is_empty() && !item.summary.is_empty() {
                    existing.summary = item.summary;
                }
                if publisher_tier(&item.source, "") < publisher_tier(&existing.source, "") {
                    existing.source = item.source;
                    existing.url = item.url;
                }
                if item.published_ts > existing.published_ts {
                    existing.published_ts = item.published_ts;
                    existing.published_iso = item.published_iso;
                }
            } else {
                merged.insert(item.id.clone(), item);
            }
        }
    }
    score_and_classify_items(merged.into_values().collect(), now_ts)
}

async fn fetch_rss_feed(
    http: &Client,
    url: &str,
    source_name: &str,
    symbol: &str,
    company_name: &str,
    scope: NewsScope,
    strict_filter: bool,
) -> Vec<NewsItem> {
    let resp = http
        .get(url)
        .header("User-Agent", BROWSER_UA)
        .header("Accept", "application/rss+xml, application/xml, text/xml;q=0.9, */*;q=0.8")
        .timeout(Duration::from_secs(8))
        .send()
        .await;

    let Ok(resp) = resp else {
        debug!("RSS error ({source_name})");
        return Vec::new();
    };
    if !resp.status().is_success() {
        debug!("RSS {source_name} HTTP {}", resp.status());
        return Vec::new();
    }
    let Ok(text) = resp.text().await else {
        return Vec::new();
    };
    parse_rss_xml(&text, symbol, source_name, company_name, scope, strict_filter)
}

pub async fn fetch_market_news(http: &Client, limit: usize) -> Vec<NewsItem> {
    let futs = SHARED_WIRE_FEEDS.iter().map(|(src, url)| {
        fetch_rss_feed(http, url, src, "MARKET", "", NewsScope::General, false)
    });
    let batches = futures_util::future::join_all(futs).await;
    let mut merged = merge_news_batches(batches, None);
    merged.truncate(limit);
    merged
}

pub async fn fetch_symbol_news(
    http: &Client,
    symbol: &str,
    company_name: &str,
    finnhub_api_key: &str,
    shared_wire_items: &[NewsItem],
    limit: usize,
) -> Vec<NewsItem> {
    let clean = symbol.trim().to_ascii_uppercase();
    let feed_sym = normalize_feed_symbol(&clean);

    let nasdaq_url = format!("https://www.nasdaq.com/feed/rssoutbound?symbol={feed_sym}");
    let sa_url = format!("https://seekingalpha.com/api/sa/combined/{feed_sym}.xml");
    let yf_rss_url = format!(
        "https://feeds.finance.yahoo.com/rss/2.0/headline?s={}&region=US&lang=en-US",
        urlencoding::encode(&clean)
    );

    let wire_matches: Vec<NewsItem> = shared_wire_items
        .iter()
        .filter_map(|w| {
            let combined = format!("{} {}", w.title, w.summary);
            let (matched, _) = match_symbol_in_title(&combined, &clean, company_name);
            if matched {
                let mut cloned = w.clone();
                cloned.symbol = clean.clone();
                cloned.scope = NewsScope::Ticker;
                cloned.is_direct = true;
                Some(cloned)
            } else {
                None
            }
        })
        .collect();

    let yahoo_search_fut = async {
        let now = Utc::now().timestamp();
        if now < YAHOO_NEWS_COOLDOWN_UNTIL.load(Ordering::Relaxed) {
            return Vec::new();
        }
        let resp = http
            .get(YAHOO_SEARCH_URL)
            .query(&[("q", clean.as_str()), ("quotesCount", "1"), ("newsCount", "20")])
            .header("User-Agent", BROWSER_UA)
            .header("Accept", "application/json")
            .timeout(Duration::from_secs(8))
            .send()
            .await;
        let Ok(resp) = resp else { return Vec::new() };
        if resp.status().as_u16() == 429 {
            YAHOO_NEWS_COOLDOWN_UNTIL.store(now + 300, Ordering::Relaxed);
            return Vec::new();
        }
        if !resp.status().is_success() {
            return Vec::new();
        }
        let Ok(payload) = resp.json::<Value>().await else {
            return Vec::new();
        };
        parse_yahoo_search_news(&payload, &clean, company_name, NewsScope::Ticker, true)
    };

    let yahoo_rss_fut = async {
        let now = Utc::now().timestamp();
        if now < YAHOO_NEWS_COOLDOWN_UNTIL.load(Ordering::Relaxed) {
            return Vec::new();
        }
        let resp = http
            .get(&yf_rss_url)
            .header("User-Agent", BROWSER_UA)
            .header("Accept", "application/rss+xml, text/xml")
            .timeout(Duration::from_secs(8))
            .send()
            .await;
        let Ok(resp) = resp else { return Vec::new() };
        if resp.status().as_u16() == 429 {
            YAHOO_NEWS_COOLDOWN_UNTIL.store(now + 300, Ordering::Relaxed);
            return Vec::new();
        }
        if !resp.status().is_success() {
            return Vec::new();
        }
        let Ok(text) = resp.text().await else {
            return Vec::new();
        };
        parse_rss_xml(&text, &clean, "Yahoo Finance", company_name, NewsScope::Ticker, true)
    };

    let finnhub_fut = async {
        if finnhub_api_key.trim().is_empty() {
            return Vec::new();
        }
        let now = Utc::now();
        let today = now.format("%Y-%m-%d").to_string();
        let yesterday = (now - chrono::Duration::days(1)).format("%Y-%m-%d").to_string();
        let url = format!(
            "https://finnhub.io/api/v1/company-news?symbol={}&from={yesterday}&to={today}&token={}",
            urlencoding::encode(&clean),
            finnhub_api_key.trim()
        );
        let resp = http
            .get(&url)
            .header("User-Agent", BROWSER_UA)
            .timeout(Duration::from_secs(8))
            .send()
            .await;
        let Ok(resp) = resp else { return Vec::new() };
        if !resp.status().is_success() {
            return Vec::new();
        }
        let Ok(Value::Array(rows)) = resp.json::<Value>().await else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for row in rows.into_iter().take(20) {
            let headline = row.get("headline").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
            let link = row.get("url").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
            if headline.is_empty() || link.is_empty() {
                continue;
            }
            let (is_direct, _) = match_symbol_in_title(&headline, &clean, company_name);
            if !is_direct {
                continue;
            }
            let pub_ts = row.get("datetime").and_then(|v| v.as_i64()).unwrap_or_else(|| Utc::now().timestamp());
            out.push(NewsItem {
                id: normalize_title_key(&headline),
                symbol: clean.clone(),
                title: headline,
                url: link,
                source: clean_publisher_name(row.get("source").and_then(|v| v.as_str()).unwrap_or("Finnhub")),
                published_ts: pub_ts,
                published_iso: ts_to_iso(pub_ts),
                summary: clean_html_text(row.get("summary").and_then(|v| v.as_str()).unwrap_or(""), 190),
                thumbnail_url: row.get("image").and_then(|v| v.as_str()).unwrap_or("").trim().to_string(),
                impact: NewsImpact::Info,
                source_tier: 2,
                corroborated_by: 1,
                score: 0,
                scope: NewsScope::Ticker,
                is_direct: true,
            });
        }
        out
    };

    let (nasdaq, sa, yf_search, yf_rss, fh) = tokio::join!(
        fetch_rss_feed(http, &nasdaq_url, "Nasdaq", &clean, company_name, NewsScope::Ticker, true),
        fetch_rss_feed(http, &sa_url, "Seeking Alpha", &clean, company_name, NewsScope::Ticker, false),
        yahoo_search_fut,
        yahoo_rss_fut,
        finnhub_fut,
    );

    let mut merged = merge_news_batches(vec![wire_matches, nasdaq, sa, yf_search, yf_rss, fh], None);
    merged.truncate(limit);
    merged
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_share_classes_and_intl_symbols() {
        assert_eq!(normalize_feed_symbol("BRK-B"), "BRK.B");
        assert_eq!(normalize_feed_symbol("SAP.DE"), "SAP");
        assert_eq!(normalize_feed_symbol("^GSPC"), "GSPC");
        assert_eq!(normalize_feed_symbol("BTC-USD"), "BTC-USD");
    }

    #[test]
    fn matches_company_terms_cleanly() {
        let (matched, prom) = match_symbol_in_title("NVIDIA beats Q4 earnings expectations", "NVDA", "NVIDIA Corporation");
        assert!(matched);
        assert!(prom);
        let (not_matched, _) = match_symbol_in_title("Apple launches new iPad", "NVDA", "NVIDIA Corporation");
        assert!(!not_matched);
    }
}
