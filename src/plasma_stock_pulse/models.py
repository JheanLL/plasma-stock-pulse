"""Core data models for Plasma Stock Pulse."""

from __future__ import annotations

from dataclasses import asdict, dataclass, field
from typing import Literal, Optional

MarketSession = Literal["PRE", "REGULAR", "POST", "CLOSED"]
AlertDirection = Literal["above", "below"]
AlertSeverity = Literal["critical", "high", "normal"]
AlertKind = Literal["target_above", "target_below", "spike_up", "spike_down", "breaking_news"]
NewsImpact = Literal["HIGH", "MEDIUM", "INFO"]
NewsScope = Literal["ticker", "general"]


@dataclass
class Quote:
    symbol: str
    price: float
    previous_close: float
    change: float
    change_pct: float
    session: MarketSession
    timestamp: int
    short_name: str = ""
    regular_price: Optional[float] = None
    extended_change_pct: Optional[float] = None
    day_high: Optional[float] = None
    day_low: Optional[float] = None
    volume: Optional[int] = None
    currency: str = "USD"
    source: str = "yahoo"
    sparkline: list[float] = field(default_factory=list)

    def to_dict(self) -> dict:
        return asdict(self)


@dataclass
class TargetAlert:
    id: str
    symbol: str
    direction: AlertDirection
    target_price: float
    note: str = ""
    enabled: bool = True
    one_shot: bool = True
    triggered: bool = False
    triggered_at: Optional[str] = None
    triggered_price: Optional[float] = None

    def to_dict(self) -> dict:
        return asdict(self)

    @classmethod
    def from_dict(cls, data: dict) -> TargetAlert:
        direction = str(data.get("direction", "below")).lower()
        if direction not in ("above", "below"):
            direction = "below"
        return cls(
            id=str(data["id"]),
            symbol=str(data["symbol"]).upper().strip(),
            direction=direction,  # type: ignore[arg-type]
            target_price=float(data["target_price"]),
            note=str(data.get("note", "")).strip(),
            enabled=bool(data.get("enabled", True)),
            one_shot=bool(data.get("one_shot", True)),
            triggered=bool(data.get("triggered", False)),
            triggered_at=data.get("triggered_at"),
            triggered_price=(
                float(data["triggered_price"])
                if data.get("triggered_price") is not None
                else None
            ),
        )


@dataclass
class SpikeConfig:
    enabled: bool = False
    window_minutes: int = 15
    window_pct: float = 2.5
    intraday_pct: float = 4.5
    cooldown_minutes: int = 15

    def to_dict(self) -> dict:
        return asdict(self)

    @classmethod
    def from_dict(cls, data: dict) -> SpikeConfig:
        return cls(
            enabled=bool(data.get("enabled", False)),
            window_minutes=max(1, int(data.get("window_minutes", 15))),
            window_pct=max(0.2, float(data.get("window_pct", 2.5))),
            intraday_pct=max(0.5, float(data.get("intraday_pct", 4.5))),
            cooldown_minutes=max(1, int(data.get("cooldown_minutes", 15))),
        )


@dataclass
class NewsItem:
    id: str
    symbol: str
    title: str
    url: str
    source: str
    published_ts: int
    published_iso: str
    summary: str = ""
    thumbnail_url: str = ""
    impact: NewsImpact = "INFO"
    source_tier: int = 2
    corroborated_by: int = 1
    score: int = 0
    scope: NewsScope = "ticker"
    is_direct: bool = True

    def to_dict(self) -> dict:
        return asdict(self)


@dataclass
class ActiveAlertEvent:
    id: str
    kind: AlertKind
    symbol: str
    title: str
    message: str
    badge_text: str
    severity: AlertSeverity
    created_at: str
    created_ts: int
    acknowledged: bool = False
    visual_only: bool = False
    url: Optional[str] = None

    def to_dict(self) -> dict:
        return asdict(self)


@dataclass
class AppConfig:
    symbols: list[str] = field(default_factory=list)
    pinned_symbols: list[str] = field(default_factory=list)
    primary_symbol: str = ""
    target_alerts: list[TargetAlert] = field(default_factory=list)
    spike: SpikeConfig = field(default_factory=SpikeConfig)
    sound_enabled: bool = True
    alarm_sound: str = "alarm-clock-elapsed"
    alarm_volume: float = 0.7
    alarm_auto_pause_sec: int = 3
    desktop_notifications: bool = True
    news_alerts_enabled: bool = True
    news_min_impact: NewsImpact = "HIGH"
    poll_regular_sec: int = 5
    poll_extended_sec: int = 10
    poll_closed_sec: int = 300
    news_poll_active_sec: int = 60
    news_poll_closed_sec: int = 300

    def to_dict(self) -> dict:
        return {
            "symbols": self.symbols,
            "pinned_symbols": self.pinned_symbols,
            "primary_symbol": self.primary_symbol,
            "target_alerts": [a.to_dict() for a in self.target_alerts],
            "spike": self.spike.to_dict(),
            "sound_enabled": self.sound_enabled,
            "alarm_sound": self.alarm_sound,
            "alarm_volume": self.alarm_volume,
            "alarm_auto_pause_sec": self.alarm_auto_pause_sec,
            "desktop_notifications": self.desktop_notifications,
            "news_alerts_enabled": self.news_alerts_enabled,
            "news_min_impact": self.news_min_impact,
            "poll_regular_sec": self.poll_regular_sec,
            "poll_extended_sec": self.poll_extended_sec,
            "poll_closed_sec": self.poll_closed_sec,
            "news_poll_active_sec": self.news_poll_active_sec,
            "news_poll_closed_sec": self.news_poll_closed_sec,
        }

    @classmethod
    def from_dict(cls, data: dict) -> AppConfig:
        raw_symbols = data.get("symbols")
        symbols: list[str] = []
        if isinstance(raw_symbols, list):
            for s in raw_symbols:
                clean = str(s).upper().strip()
                if clean and clean not in symbols:
                    symbols.append(clean)

        primary = str(data.get("primary_symbol", "")).upper().strip()
        if symbols:
            if primary not in symbols:
                primary = symbols[0]
        else:
            primary = ""

        raw_pinned = data.get("pinned_symbols")
        pinned: list[str] = []
        if isinstance(raw_pinned, list):
            for s in raw_pinned:
                clean = str(s).upper().strip()
                if clean in symbols and clean not in pinned:
                    pinned.append(clean)
        if symbols and not pinned:
            pinned = [primary]

        alerts = []
        for raw_alert in data.get("target_alerts", []):
            try:
                alerts.append(TargetAlert.from_dict(raw_alert))
            except (KeyError, TypeError, ValueError):
                continue

        min_impact = str(data.get("news_min_impact", "HIGH")).upper()
        if min_impact not in ("HIGH", "MEDIUM", "INFO"):
            min_impact = "HIGH"

        vol_raw = data.get("alarm_volume", 0.7)
        try:
            alarm_volume = max(0.0, min(1.0, round(float(vol_raw), 2)))
        except (TypeError, ValueError):
            alarm_volume = 0.7

        pause_raw = data.get("alarm_auto_pause_sec", 3)
        try:
            alarm_auto_pause_sec = max(0, min(120, int(pause_raw)))
        except (TypeError, ValueError):
            alarm_auto_pause_sec = 3

        return cls(
            symbols=symbols,
            pinned_symbols=pinned,
            primary_symbol=primary,
            target_alerts=alerts,
            spike=SpikeConfig.from_dict(data.get("spike", {})),
            sound_enabled=bool(data.get("sound_enabled", True)),
            alarm_sound=str(data.get("alarm_sound") or "alarm-clock-elapsed").strip(),
            alarm_volume=alarm_volume,
            alarm_auto_pause_sec=alarm_auto_pause_sec,
            desktop_notifications=bool(data.get("desktop_notifications", True)),
            news_alerts_enabled=bool(data.get("news_alerts_enabled", True)),
            news_min_impact=min_impact,  # type: ignore[arg-type]
            poll_regular_sec=max(2, int(data.get("poll_regular_sec", 5))),
            poll_extended_sec=max(5, int(data.get("poll_extended_sec", 10))),
            poll_closed_sec=max(30, int(data.get("poll_closed_sec", 300))),
            news_poll_active_sec=max(30, int(data.get("news_poll_active_sec", 60))),
            news_poll_closed_sec=max(60, int(data.get("news_poll_closed_sec", 300))),
        )
