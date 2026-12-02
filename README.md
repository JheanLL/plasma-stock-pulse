# Plasma Stock Pulse

Lightweight, zero-API-key **real-time multi-stock ticker, intraday chart, target-price alarm console, and ranked news monitor** built natively for **KDE Plasma 6** (Wayland & X11).

> Keeps one or multiple pinned stocks with live mini-sparklines directly in your KDE panel bar, covers **Pre-Market, Regular, and After-Hours** trading (`04:00–20:00 ET`), ranks real-time news universally by publisher authority and multi-source consensus, and triggers volume-controlled, auto-pausing price alarms.

## Features

- **Multi-Ticker KDE Plasma 6 Panel Bar**: pin 1, 2, or more tickers to display side-by-side with live price, `%` change, mini intraday sparkline, and extended-hours tag (`PRE` / `POST` / `OFF`).
- **Live Intraday Area Chart**: smooth real-time intraday curve below the price with previous-close baseline and dashed guides for active target alarms.
- **Customizable View & Themes (`Vista ▾`)**:
  - **Style**: **Mosaico** (2–3 column adaptive cards with full-width thumbnails) or **Lista** (compact list with left-aligned thumbnails).
  - **Themes**: **Negro** (OLED), **Grafito**, **Claro**, or **Sistema** (native KDE Plasma theme).
  - **Sort**: **Relevancia**, **Recientes**, or **Medios**.
  - Custom resized popup dimensions persist automatically across reopens.
- **Universal Ticker-Agnostic News Feed**:
  - Three scopes: **Destacadas**, **`{TICKER}`** (strictly relevant direct stories), and **Mercado** (macro & indices).
  - Aggregates unlimited direct-URL official feeds (CNBC, MarketWatch, Nasdaq, Seeking Alpha, Benzinga, Investing.com, and Yahoo Finance) with automatic deduplication, thumbnails, and summaries — zero Google redirects or CAPTCHAs.
  - Visual-only unread indicator (never plays audio).
- **Target-Price Alarms & Audio Controls**:
  - Create `≤` / `≥` target price alarms with notes, one-shot trigger, **Rearmar**, and **Pausar**.
  - Collapsible **Volume Slider (`0%–100%`)** via PipeWire (`pw-play`) / PulseAudio (`paplay`).
  - Configurable **Auto-Pause (`3s`, `5s`, `10s`, or `Manual`)** and optional sudden-move spike guard.
- **Ticker Autocomplete & Watchlist**: instant Yahoo Finance symbol/company autocomplete search, one-click pin to bar, and delete.
- **Full Market Hours + Smart Hibernation**: `5 s` polling during regular hours (`09:30–16:00 ET`), `10 s` during Pre/After-Hours (`04:00–20:00 ET`), and `5 min` hibernation when closed (`MemoryMax=128M`, `CPUQuota=15%`).

## Requirements

- Linux with **KDE Plasma 6.0+** (`kpackagetool6`)
- **Python 3.11+** and `aiohttp` (Arch/CachyOS: `sudo pacman -S python-aiohttp`)
- Optional (for notifications & sound): `libnotify` (`notify-send`) and PipeWire (`pw-play`) or PulseAudio (`paplay`)

## Installation

```bash
./install.sh
```

Then add **Plasma Stock Pulse** to your KDE Plasma 6 panel via right-click → **Add or Manage Widgets...**.

To uninstall cleanly:

```bash
./uninstall.sh
```

## CLI Usage (`stock-pulse-ctl`)

```bash
stock-pulse-ctl status
stock-pulse-ctl search nvidia
stock-pulse-ctl add AMD --pin
stock-pulse-ctl pin AMD
stock-pulse-ctl rm AMD

stock-pulse-ctl alert add NVDA below 145.00 --note "Zona compra"
stock-pulse-ctl alert list
stock-pulse-ctl alert rearm <ALERT_ID>
stock-pulse-ctl alert rm <ALERT_ID>

stock-pulse-ctl volume 50
stock-pulse-ctl auto-pause 3
stock-pulse-ctl pause
stock-pulse-ctl test-alert

stock-pulse-ctl news NVDA --scope important
stock-pulse-ctl news NVDA --scope ticker
stock-pulse-ctl news --scope general
```

## Optional: Finnhub WebSocket

Copy `.env.example` to `~/.local/share/plasma-stock-pulse/.env`, set `FINNHUB_API_KEY=`, and restart `systemctl --user restart plasma-stock-pulse`.

## Running Tests

```bash
PYTHONPATH=src python3 -m unittest discover -s tests -v
```
