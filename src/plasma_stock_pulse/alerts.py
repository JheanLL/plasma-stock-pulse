"""Target price alerts, sudden-move spike detector, interruptible audio, and silent visual news."""

from __future__ import annotations

import asyncio
import logging
import os
import secrets
import shutil
import time
from collections import deque
from datetime import datetime, timezone
from pathlib import Path
from typing import Optional

from .config_store import ConfigStore
from .models import ActiveAlertEvent, NewsItem, Quote
from .news import IMPACT_RANK

logger = logging.getLogger(__name__)

SYSTEM_SOUND_DIRS = (
    Path("/usr/share/sounds/ocean/stereo"),
    Path("/usr/share/sounds/freedesktop/stereo"),
)
DEFAULT_SYSTEM_SOUNDS = (
    "alarm-clock-elapsed",
    "bell",
    "complete",
    "dialog-warning",
)


def resolve_alert_sound(sound_pref: str = "alarm-clock-elapsed") -> Optional[str]:
    """Resolve user's system XDG alarm sound (Ocean / Freedesktop) or custom file path."""
    override = os.environ.get("PLASMA_STOCK_PULSE_SOUND", "").strip()
    if override and Path(override).expanduser().is_file():
        return str(Path(override).expanduser())

    pref = (sound_pref or "alarm-clock-elapsed").strip()
    if pref:
        custom_path = Path(pref).expanduser()
        if custom_path.is_file():
            return str(custom_path)
        for sdir in SYSTEM_SOUND_DIRS:
            for ext in (".oga", ".ogg", ".wav"):
                cand = sdir / f"{pref}{ext}"
                if cand.is_file():
                    return str(cand)

    for name in DEFAULT_SYSTEM_SOUNDS:
        for sdir in SYSTEM_SOUND_DIRS:
            cand = sdir / f"{name}.oga"
            if cand.is_file():
                return str(cand)
    return None


async def is_do_not_disturb_active() -> bool:
    """Check KDE Plasma / XDG Do Not Disturb (`Inhibited`) state via D-Bus."""
    qdbus = shutil.which("qdbus6") or shutil.which("qdbus")
    busctl = shutil.which("busctl")
    if qdbus:
        cmd = [
            qdbus,
            "org.freedesktop.Notifications",
            "/org/freedesktop/Notifications",
            "org.freedesktop.Notifications.Inhibited",
        ]
    elif busctl:
        cmd = [
            busctl,
            "--user",
            "get-property",
            "org.freedesktop.Notifications",
            "/org/freedesktop/Notifications",
            "org.freedesktop.Notifications",
            "Inhibited",
        ]
    else:
        return False

    try:
        proc = await asyncio.create_subprocess_exec(
            *cmd,
            stdout=asyncio.subprocess.PIPE,
            stderr=asyncio.subprocess.DEVNULL,
        )
        out, _ = await asyncio.wait_for(proc.communicate(), timeout=1.5)
        text = out.decode("utf-8", errors="ignore").strip().lower()
        return text == "true" or text.endswith(" true")
    except Exception:
        return False


class DesktopNotifier:
    """Sends native Linux notifications and interruptible volume-controlled alarm audio."""

    def __init__(self) -> None:
        self.notify_bin = shutil.which("notify-send")
        self.pw_play_bin = shutil.which("pw-play")
        self.paplay_bin = shutil.which("paplay")
        self.sound_file = resolve_alert_sound()
        self._active_audio_proc: Optional[asyncio.subprocess.Process] = None
        self._audio_stop_task: Optional[asyncio.Task] = None

    async def stop_sound(self) -> None:
        """Immediately terminate any currently playing alarm sound."""
        if self._audio_stop_task is not None and not self._audio_stop_task.done():
            self._audio_stop_task.cancel()
        self._audio_stop_task = None

        proc = self._active_audio_proc
        self._active_audio_proc = None
        if proc is not None and proc.returncode is None:
            try:
                proc.terminate()
                await asyncio.wait_for(proc.wait(), timeout=1.0)
            except Exception:
                try:
                    proc.kill()
                except Exception:
                    pass

    async def _play_sound(self, volume: float, duration_sec: int, sound_pref: str = "pulse") -> None:
        sound_path = resolve_alert_sound(sound_pref) or self.sound_file
        if not sound_path:
            return
        vol = max(0.0, min(1.0, float(volume)))
        if vol <= 0.0:
            return

        await self.stop_sound()

        env = os.environ.copy()
        env["LC_NUMERIC"] = "C"

        if self.pw_play_bin:
            cmd = [self.pw_play_bin, "--volume", f"{vol:.2f}", sound_path]
        elif self.paplay_bin:
            pa_vol = int(round(vol * 65536))
            cmd = [self.paplay_bin, f"--volume={pa_vol}", sound_path]
        else:
            return

        async def _loop_playback() -> None:
            deadline = (time.monotonic() + float(duration_sec)) if duration_sec > 0 else None
            try:
                while True:
                    remaining = (deadline - time.monotonic()) if deadline is not None else None
                    if remaining is not None and remaining <= 0.05:
                        break
                    proc = await asyncio.create_subprocess_exec(
                        *cmd,
                        stdout=asyncio.subprocess.DEVNULL,
                        stderr=asyncio.subprocess.DEVNULL,
                        env=env,
                    )
                    self._active_audio_proc = proc
                    try:
                        if remaining is not None:
                            await asyncio.wait_for(proc.wait(), timeout=remaining)
                        else:
                            await proc.wait()
                    except asyncio.TimeoutError:
                        if proc.returncode is None:
                            try:
                                proc.terminate()
                                await asyncio.wait_for(proc.wait(), timeout=0.5)
                            except Exception:
                                try:
                                    proc.kill()
                                except Exception:
                                    pass
                        break
                    finally:
                        if self._active_audio_proc is proc:
                            self._active_audio_proc = None
            except asyncio.CancelledError:
                proc = self._active_audio_proc
                self._active_audio_proc = None
                if proc is not None and proc.returncode is None:
                    try:
                        proc.terminate()
                    except Exception:
                        pass
                raise
            except Exception as exc:
                logger.debug("Audio loop playback failed: %s", exc)

        self._audio_stop_task = asyncio.create_task(_loop_playback())

    async def notify(
        self,
        title: str,
        body: str,
        urgency: str = "critical",
        play_sound: bool = True,
        desktop_enabled: bool = True,
        volume: float = 0.7,
        duration_sec: int = 3,
        sound_pref: str = "alarm-clock-elapsed",
    ) -> None:
        dnd = await is_do_not_disturb_active()

        if desktop_enabled and self.notify_bin:
            icon = "dialog-warning" if urgency == "critical" else "office-chart-line"
            # Respect Do Not Disturb: avoid forcing critical popup urgency when DND is active
            eff_urgency = "normal" if dnd else urgency
            cmd = [
                self.notify_bin,
                "-u",
                eff_urgency,
                "-a",
                "Plasma Stock Pulse",
                "-i",
                icon,
                title,
                body,
            ]
            asyncio.create_task(self._run_notify_cmd(cmd))

        if play_sound and not dnd:
            await self._play_sound(volume=volume, duration_sec=duration_sec, sound_pref=sound_pref)

    @staticmethod
    async def _run_notify_cmd(cmd: list[str]) -> None:
        try:
            proc = await asyncio.create_subprocess_exec(
                *cmd,
                stdout=asyncio.subprocess.DEVNULL,
                stderr=asyncio.subprocess.DEVNULL,
            )
            await asyncio.wait_for(proc.wait(), timeout=5.0)
        except Exception as exc:
            logger.debug("notify-send failed: %s", exc)


class AlertEngine:
    """Evaluates target price alarms, volatility spikes, and visual-only breaking news."""

    def __init__(self, store: ConfigStore, notifier: Optional[DesktopNotifier] = None) -> None:
        self.store = store
        self.notifier = notifier or DesktopNotifier()
        self.active_events: deque[ActiveAlertEvent] = deque(maxlen=40)
        self.unread_news_by_symbol: dict[str, int] = {}
        self._price_history: dict[str, deque[tuple[float, float]]] = {}
        self._spike_cooldown_until: dict[str, float] = {}
        self._intraday_alerted_dir: dict[str, str] = {}
        self._auto_pause_tasks: dict[str, asyncio.Task] = {}

    def evaluate_quote(self, quote: Quote, now_ts: Optional[float] = None) -> list[ActiveAlertEvent]:
        """Evaluate all target price alerts and sudden-move spikes for a new quote."""
        now = float(now_ts if now_ts is not None else time.time())
        iso_now = datetime.fromtimestamp(now, tz=timezone.utc).isoformat()
        triggered_events: list[ActiveAlertEvent] = []
        config_dirty = False

        # 1. User-defined Target Price Alerts
        for alert in self.store.config.target_alerts:
            if not alert.enabled or alert.symbol != quote.symbol:
                continue
            if alert.one_shot and alert.triggered:
                continue

            hit = (
                (alert.direction == "above" and quote.price >= alert.target_price)
                or (alert.direction == "below" and quote.price <= alert.target_price)
            )
            if not hit:
                continue

            alert.triggered = True
            alert.triggered_at = iso_now
            alert.triggered_price = quote.price
            config_dirty = True

            op = "≥" if alert.direction == "above" else "≤"
            arrow = "▲" if alert.direction == "above" else "▼"
            kind = "target_above" if alert.direction == "above" else "target_below"
            note_suffix = f" · {alert.note}" if alert.note else ""

            event = ActiveAlertEvent(
                id=f"ev-{secrets.token_hex(4)}",
                kind=kind,
                symbol=quote.symbol,
                title=f"{arrow} {quote.symbol} alcanzó objetivo ({op} ${alert.target_price:.2f})",
                message=(
                    f"Precio actual: ${quote.price:.2f} ({quote.change_pct:+.2f}% · {quote.session})"
                    f"{note_suffix}"
                ),
                badge_text=f"{arrow} {op}${alert.target_price:.2f}",
                severity="critical",
                created_at=iso_now,
                created_ts=int(now),
                visual_only=False,
            )
            self.active_events.appendleft(event)
            triggered_events.append(event)

        if config_dirty:
            self.store.save()

        # 2. Rolling-window & Intraday Spike Guard
        spike_cfg = self.store.config.spike
        if spike_cfg.enabled and quote.session != "CLOSED":
            hist = self._price_history.setdefault(quote.symbol, deque(maxlen=600))
            hist.append((now, quote.price))
            window_sec = spike_cfg.window_minutes * 60
            while hist and (now - hist[0][0]) > window_sec:
                hist.popleft()

            cooldown_key = f"{quote.symbol}:window"
            if hist and now >= self._spike_cooldown_until.get(cooldown_key, 0.0):
                base_price = hist[0][1]
                if base_price > 0:
                    delta_pct = ((quote.price - base_price) / base_price) * 100.0
                    if abs(delta_pct) >= spike_cfg.window_pct:
                        direction_up = delta_pct > 0
                        kind = "spike_up" if direction_up else "spike_down"
                        arrow = "▲" if direction_up else "▼"
                        event = ActiveAlertEvent(
                            id=f"ev-{secrets.token_hex(4)}",
                            kind=kind,
                            symbol=quote.symbol,
                            title=f"{arrow} {quote.symbol} movimiento brusco ({delta_pct:+.2f}% en {spike_cfg.window_minutes}m)",
                            message=f"${base_price:.2f} → ${quote.price:.2f} ({quote.change_pct:+.2f}% hoy · {quote.session})",
                            badge_text=f"{delta_pct:+.1f}%/{spike_cfg.window_minutes}m",
                            severity="critical",
                            created_at=iso_now,
                            created_ts=int(now),
                            visual_only=False,
                        )
                        self.active_events.appendleft(event)
                        triggered_events.append(event)
                        self._spike_cooldown_until[cooldown_key] = now + (spike_cfg.cooldown_minutes * 60)

            intraday_key = f"{quote.symbol}:intraday"
            if abs(quote.change_pct) >= spike_cfg.intraday_pct:
                dir_tag = "up" if quote.change_pct > 0 else "down"
                if (
                    self._intraday_alerted_dir.get(quote.symbol) != dir_tag
                    and now >= self._spike_cooldown_until.get(intraday_key, 0.0)
                ):
                    self._intraday_alerted_dir[quote.symbol] = dir_tag
                    self._spike_cooldown_until[intraday_key] = now + (spike_cfg.cooldown_minutes * 60)
                    arrow = "▲" if dir_tag == "up" else "▼"
                    event = ActiveAlertEvent(
                        id=f"ev-{secrets.token_hex(4)}",
                        kind="spike_up" if dir_tag == "up" else "spike_down",
                        symbol=quote.symbol,
                        title=f"{arrow} {quote.symbol} supera {quote.change_pct:+.2f}% hoy",
                        message=f"Precio actual: ${quote.price:.2f} (cierre previo: ${quote.previous_close:.2f})",
                        badge_text=f"{quote.change_pct:+.1f}% DÍA",
                        severity="critical",
                        created_at=iso_now,
                        created_ts=int(now),
                        visual_only=False,
                    )
                    self.active_events.appendleft(event)
                    triggered_events.append(event)

        return triggered_events

    def evaluate_breaking_news(
        self,
        new_items: list[NewsItem],
        now_ts: Optional[float] = None,
        max_age_sec: int = 2700,
    ) -> list[ActiveAlertEvent]:
        """Record visual-only alert indicators for fresh, directly relevant high-impact news (never plays audio)."""
        cfg = self.store.config
        if not cfg.news_alerts_enabled:
            return []

        now = float(now_ts if now_ts is not None else time.time())
        iso_now = datetime.fromtimestamp(now, tz=timezone.utc).isoformat()
        min_rank = IMPACT_RANK.get(cfg.news_min_impact, 2)
        events: list[ActiveAlertEvent] = []

        for item in new_items:
            if not item.is_direct:
                continue
            if IMPACT_RANK.get(item.impact, 0) < min_rank:
                continue
            if (now - item.published_ts) > max_age_sec:
                continue

            self.unread_news_by_symbol[item.symbol] = self.unread_news_by_symbol.get(item.symbol, 0) + 1
            event = ActiveAlertEvent(
                id=f"news-{secrets.token_hex(4)}",
                kind="breaking_news",
                symbol=item.symbol,
                title=f"{item.symbol} · {item.source}",
                message=item.title,
                badge_text="NEWS",
                severity="normal",
                created_at=iso_now,
                created_ts=int(now),
                visual_only=True,
                url=item.url,
            )
            self.active_events.appendleft(event)
            events.append(event)

        return events

    def push_test_alert(self, symbol: str) -> ActiveAlertEvent:
        now = time.time()
        iso_now = datetime.fromtimestamp(now, tz=timezone.utc).isoformat()
        pause_sec = self.store.config.alarm_auto_pause_sec
        pause_txt = f"Se pausará sola en {pause_sec}s" if pause_sec > 0 else "Pausa manual"
        event = ActiveAlertEvent(
            id=f"test-{secrets.token_hex(4)}",
            kind="target_below",
            symbol=symbol.upper(),
            title=f"⚠ Prueba de alarma · {symbol.upper()}",
            message=f"Volumen {int(round(self.store.config.alarm_volume * 100))}% · {pause_txt}.",
            badge_text="⚠ TEST",
            severity="critical",
            created_at=iso_now,
            created_ts=int(now),
            visual_only=False,
        )
        self.active_events.appendleft(event)
        return event

    def _schedule_auto_pause(self, event_id: str, delay_sec: int) -> None:
        if delay_sec <= 0:
            return

        async def _auto_pause() -> None:
            try:
                await asyncio.sleep(float(delay_sec))
                self.acknowledge_one(event_id)
                if not self.ringing_price_alerts():
                    await self.notifier.stop_sound()
            except asyncio.CancelledError:
                raise
            finally:
                self._auto_pause_tasks.pop(event_id, None)

        task = asyncio.create_task(_auto_pause())
        self._auto_pause_tasks[event_id] = task

    async def dispatch_notifications(self, events: list[ActiveAlertEvent]) -> None:
        cfg = self.store.config
        for ev in events:
            if ev.visual_only or ev.kind == "breaking_news":
                # News alerts are strictly visual (never play sound)
                continue

            await self.notifier.notify(
                title=ev.title,
                body=ev.message,
                urgency="critical" if ev.severity == "critical" else "normal",
                play_sound=cfg.sound_enabled and cfg.alarm_volume > 0.0,
                desktop_enabled=cfg.desktop_notifications,
                volume=cfg.alarm_volume,
                duration_sec=cfg.alarm_auto_pause_sec,
                sound_pref=cfg.alarm_sound,
            )
            if cfg.alarm_auto_pause_sec > 0:
                self._schedule_auto_pause(ev.id, cfg.alarm_auto_pause_sec)

    def ringing_price_alerts(self) -> list[ActiveAlertEvent]:
        return [e for e in self.active_events if not e.acknowledged and not e.visual_only]

    def unacknowledged_events(self) -> list[ActiveAlertEvent]:
        return [e for e in self.active_events if not e.acknowledged and not e.visual_only]

    def mark_news_read(self, symbol: Optional[str] = None) -> None:
        if symbol:
            sym = symbol.upper().strip()
            self.unread_news_by_symbol.pop(sym, None)
            for ev in self.active_events:
                if ev.visual_only and ev.symbol == sym:
                    ev.acknowledged = True
        else:
            self.unread_news_by_symbol.clear()
            for ev in self.active_events:
                if ev.visual_only:
                    ev.acknowledged = True

    async def pause_all_alarms(self) -> int:
        """Stop playing alarm sound immediately and pause all active price alerts."""
        for task in list(self._auto_pause_tasks.values()):
            task.cancel()
        self._auto_pause_tasks.clear()
        await self.notifier.stop_sound()
        return self.acknowledge_all()

    def acknowledge_all(self) -> int:
        count = 0
        for ev in self.active_events:
            if not ev.acknowledged and not ev.visual_only:
                ev.acknowledged = True
                count += 1
        return count

    def acknowledge_one(self, event_id: str) -> bool:
        task = self._auto_pause_tasks.pop(event_id, None)
        if task is not None:
            task.cancel()
        for ev in self.active_events:
            if ev.id == event_id:
                ev.acknowledged = True
                return True
        return False
