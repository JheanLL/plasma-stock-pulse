"""Atomic JSON configuration storage for Plasma Stock Pulse."""

from __future__ import annotations

import json
import os
import secrets
import tempfile
from pathlib import Path
from typing import Optional

from .models import AlertDirection, AppConfig, TargetAlert


def default_data_dir() -> Path:
    custom = os.environ.get("PLASMA_STOCK_PULSE_DATA_DIR", "").strip()
    if custom:
        return Path(custom).expanduser()
    xdg_data = os.environ.get("XDG_DATA_HOME", "").strip()
    base = Path(xdg_data).expanduser() if xdg_data else (Path.home() / ".local" / "share")
    return base / "plasma-stock-pulse"


class ConfigStore:
    """Loads and atomically persists AppConfig as JSON."""

    def __init__(self, path: Optional[Path] = None) -> None:
        self.path = path or (default_data_dir() / "config.json")
        self.config: AppConfig = self._load_or_init()

    def _load_or_init(self) -> AppConfig:
        if self.path.exists():
            try:
                raw = json.loads(self.path.read_text(encoding="utf-8"))
                return AppConfig.from_dict(raw)
            except (OSError, json.JSONDecodeError, ValueError):
                pass
        cfg = AppConfig()
        self.save(cfg)
        return cfg

    def save(self, cfg: Optional[AppConfig] = None) -> None:
        if cfg is not None:
            self.config = cfg
        self.path.parent.mkdir(parents=True, exist_ok=True)
        payload = json.dumps(self.config.to_dict(), indent=2, ensure_ascii=False) + "\n"
        fd, tmp_name = tempfile.mkstemp(prefix=".config-", suffix=".tmp", dir=str(self.path.parent))
        try:
            with os.fdopen(fd, "w", encoding="utf-8") as fh:
                fh.write(payload)
            os.replace(tmp_name, self.path)
        finally:
            if os.path.exists(tmp_name):
                try:
                    os.unlink(tmp_name)
                except OSError:
                    pass

    def add_target_alert(
        self,
        symbol: str,
        direction: AlertDirection,
        target_price: float,
        note: str = "",
        one_shot: bool = True,
    ) -> TargetAlert:
        clean_symbol = symbol.upper().strip()
        if not clean_symbol:
            raise ValueError("Symbol cannot be empty")
        if target_price <= 0:
            raise ValueError("Target price must be greater than 0")
        if direction not in ("above", "below"):
            raise ValueError("Direction must be 'above' or 'below'")

        if clean_symbol not in self.config.symbols:
            self.config.symbols.append(clean_symbol)

        alert = TargetAlert(
            id=secrets.token_hex(4),
            symbol=clean_symbol,
            direction=direction,
            target_price=round(float(target_price), 4),
            note=note.strip()[:120],
            enabled=True,
            one_shot=bool(one_shot),
            triggered=False,
        )
        self.config.target_alerts.append(alert)
        self.save()
        return alert

    def remove_target_alert(self, alert_id: str) -> bool:
        before = len(self.config.target_alerts)
        self.config.target_alerts = [a for a in self.config.target_alerts if a.id != alert_id]
        changed = len(self.config.target_alerts) != before
        if changed:
            self.save()
        return changed

    def toggle_target_alert(self, alert_id: str, enabled: Optional[bool] = None) -> Optional[TargetAlert]:
        for alert in self.config.target_alerts:
            if alert.id == alert_id:
                alert.enabled = (not alert.enabled) if enabled is None else bool(enabled)
                if alert.enabled:
                    alert.triggered = False
                self.save()
                return alert
        return None

    def rearm_target_alert(self, alert_id: str) -> Optional[TargetAlert]:
        for alert in self.config.target_alerts:
            if alert.id == alert_id:
                alert.triggered = False
                alert.triggered_at = None
                alert.triggered_price = None
                alert.enabled = True
                self.save()
                return alert
        return None

    def set_primary_symbol(self, symbol: str) -> str:
        clean = symbol.upper().strip()
        if not clean:
            raise ValueError("Symbol cannot be empty")
        if clean not in self.config.symbols:
            self.config.symbols.append(clean)
        self.config.primary_symbol = clean
        self.save()
        return clean

    def add_symbol(self, symbol: str, pin: bool = False) -> list[str]:
        clean = symbol.upper().strip()
        if not clean or len(clean) > 12:
            raise ValueError("Invalid ticker symbol")
        changed = False
        if clean not in self.config.symbols:
            self.config.symbols.append(clean)
            changed = True
        if pin and clean not in self.config.pinned_symbols:
            self.config.pinned_symbols.append(clean)
            changed = True
        if changed:
            self.save()
        return list(self.config.symbols)

    def remove_symbol(self, symbol: str) -> list[str]:
        clean = symbol.upper().strip()
        if clean in self.config.symbols:
            self.config.symbols = [s for s in self.config.symbols if s != clean]
            self.config.pinned_symbols = [s for s in self.config.pinned_symbols if s != clean]
            if not self.config.symbols:
                self.config.primary_symbol = ""
            else:
                if self.config.primary_symbol == clean:
                    self.config.primary_symbol = self.config.symbols[0]
                if not self.config.pinned_symbols:
                    self.config.pinned_symbols = [self.config.primary_symbol]
            self.save()
        return list(self.config.symbols)

    def toggle_pin_symbol(self, symbol: str, pinned: Optional[bool] = None) -> list[str]:
        clean = symbol.upper().strip()
        if clean not in self.config.symbols:
            raise ValueError(f"Unknown symbol: {clean}")
        is_pinned = clean in self.config.pinned_symbols
        target = (not is_pinned) if pinned is None else bool(pinned)
        if target and not is_pinned:
            self.config.pinned_symbols.append(clean)
            self.save()
        elif not target and is_pinned:
            # Always keep at least one ticker visible in the bar
            if len(self.config.pinned_symbols) > 1:
                self.config.pinned_symbols = [s for s in self.config.pinned_symbols if s != clean]
                self.save()
        return list(self.config.pinned_symbols)
