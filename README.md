# Plasma Stock Pulse

> Lightweight, free, zero-API-key **real-time stock ticker, intraday chart, target-price alarm console, and breaking news widget** for **Linux / KDE Plasma 6** (Wayland & X11).

[![License: MIT](https://img.shields.io/badge/License-MIT-green.svg)](LICENSE)
[![Platform: Linux](https://img.shields.io/badge/Platform-Linux-blue.svg)](#compatibility)
[![KDE Plasma 6](https://img.shields.io/badge/Desktop-KDE%20Plasma%206-1D99F3.svg)](#installation)

![Plasma Stock Pulse on KDE Plasma 6 Panel](docs/screenshots/panel-bar.png)

Keep one or multiple pinned stocks with live mini-sparklines directly on your KDE Plasma 6 panel bar without clicking, track **Pre-Market, Regular, and After-Hours** trading (`04:00–20:00 ET`), read direct-URL breaking news ranked by publisher authority and multi-source consensus, and trigger volume-controlled, auto-pausing price alarms — using ~30 MB of RAM and hibernating automatically when markets close.

---

## Features

- **Multi-Ticker Panel Bar**: pin 1, 2, or more tickers (`●`) side-by-side right in your KDE panel bar with live price, `%` change, live mini-sparkline, and extended-hours tag (`PRE` / `POST` / `OFF`).
- **Live Multi-Range Area Chart (`1D` / `1W` / `1M` / `1Y` / `5Y`)**: real-time intraday curve for `1D` + aggressive TTL-cached history (`15m` / `1h` / `6h` / `24h`) for weekly, monthly, and multi-year views without risking API rate limits.
- **Customizable View, Language & Themes (`Vista ▾` / `View ▾`)**:
  - **Layouts**: **Mosaico / Masonry** (true shortest-column 2–3 column card layout with thumbnails) or **Lista / List** (compact editorial list with left-aligned thumbnails).
  - **Themes**: **Negro / Black** (OLED), **Grafito / Graphite**, **Claro / Light**, or **Sistema / System** (follows your KDE Plasma theme).
  - **Sorting**: **Relevancia / Relevance**, **Recientes / Recent**, or **Medios / Sources**.
  - **Language**: instant **Español / English** toggle.
  - **Persistent custom size**: drag any edge of the popup to resize it — your dimensions are remembered automatically.
- **Target-Price Alarms & Audio Controls**:
  - Set `≤` / `≥` target price alarms with notes, one-shot trigger, **Rearmar**, and **Pausar**.
  - Collapsible **Volume Slider (`0%–100%`)** powered by PipeWire (`pw-play`) or PulseAudio (`paplay`).
  - Configurable **Auto-Pause (`3s`, `5s`, `10s`, or `Manual`)** plus optional sudden-move spike guard.
- **Unlimited Direct-URL Real-Time News (Zero Google CAPTCHAs)**:
  - Three scopes: **Destacadas**, **`{TICKER}`** (direct company stories), and **Mercado** (macro & indices).
  - Aggregates official public RSS feeds (**CNBC**, **MarketWatch / Dow Jones**, **Nasdaq**, **Seeking Alpha**, **Benzinga**, **Investing.com**) plus polite Yahoo Finance enrichment with thumbnails, summaries, and automatic multi-source clustering.
  - Visual-only unread news indicator (never plays sound).
- **Ticker Autocomplete**: live symbol & company search to add any stock or ETF in one click.
- **Low Resource Footprint**: `5 s` regular polling, `10 s` pre/after-hours polling, and automatic `5 min` hibernation when closed (`MemoryMax=128M`, `CPUQuota=15%`).

---

## Compatibility

- **Desktop Widget (Plasmoid)**: Linux with **KDE Plasma 6.0+** (Wayland & X11) — tested on CachyOS / Arch Linux, works on Fedora KDE, Kubuntu, KDE Neon, and openSUSE Tumbleweed.
- **Daemon, CLI & Local JSON API**: **Any Linux distribution** with `systemd --user` and Python 3.11+ (Waybar, Hyprland, Polybar, or custom scripts can read live data directly from `http://127.0.0.1:17429/state`).
- *Windows is not currently supported (this project targets Linux `systemd --user`, PipeWire/libnotify, and KDE Plasma 6 QML).*

---

## Quick Installation (1 Command)

```bash
git clone https://github.com/JheanLL/plasma-stock-pulse.git
cd plasma-stock-pulse
./install.sh
```

`install.sh` automatically checks Python 3.11+, uses system `python-aiohttp` (or creates a local `.venv` fallback if needed), installs the `systemd --user` daemon + `stock-pulse-ctl` CLI, and installs the KDE Plasma 6 widget.

> **Optional system package** (avoids creating a `.venv`):
> - Arch / CachyOS: `sudo pacman -S python-aiohttp`
> - Ubuntu / Debian / KDE Neon: `sudo apt install python3-aiohttp`
> - Fedora: `sudo dnf install python3-aiohttp`
> - openSUSE: `sudo zypper install python3-aiohttp`

### Add to your KDE Plasma 6 panel
1. Right-click your KDE panel → **Add or Manage Widgets...**
2. Search for **Plasma Stock Pulse** and drag it onto your bar.
3. Click the ticker on your bar to create target price alarms, add/pin stocks, or adjust **Vista ▾** (layout, theme, sort).

> **Non-KDE Linux users (Waybar / Hyprland / Sway / CLI only):** run `./install.sh --daemon-only` and add this 5-line custom module to your Waybar config:
> ```json
> "custom/stocks": {
>   "exec": "stock-pulse-ctl waybar",
>   "return-type": "json",
>   "interval": 5
> }
> ```

### Security & Auditability
- **100% readable source**: pure Python + QML, zero compiled opaque binaries, zero telemetry, zero required API keys.
- **Runs without `sudo`**: installs cleanly into user-space (`systemd --user`, `MemoryMax=128M`, `CPUQuota=15%`), loopback API bound strictly to `127.0.0.1:17429`.
- **AUR packaging**: an auditable Arch Linux `PKGBUILD` template is included at [`packaging/aur/PKGBUILD`](packaging/aur/PKGBUILD).

### Uninstall

```bash
./uninstall.sh
```

---

## CLI Usage (`stock-pulse-ctl`)

```bash
stock-pulse-ctl status
stock-pulse-ctl search nvidia
stock-pulse-ctl add AMD --pin
stock-pulse-ctl pin AMD
stock-pulse-ctl rm AMD

stock-pulse-ctl alert add NVDA below 145.00 --note "Buy zone"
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

---

## Optional: Sub-Second Finnhub WebSocket

Out of the box, Plasma Stock Pulse works **100% free with zero API keys**. If you want sub-second WebSocket ticks during regular market hours:

1. Copy `.env.example` to `~/.local/share/plasma-stock-pulse/.env`.
2. Add your free key from [finnhub.io](https://finnhub.io) to `FINNHUB_API_KEY=`.
3. Restart the service: `systemctl --user restart plasma-stock-pulse`.

---

## Architecture

```
Yahoo Finance v8 (+ Pre/Post) ────┐
CNBC / MarketWatch / Nasdaq / SA ─┼──▶ stock-pulse-daemon (asyncio + aiohttp, systemd --user)
Optional Finnhub WebSocket ───────┘       │
                                          ├──▶ notify-send -u critical + pw-play (--volume)
                                          └──▶ http://127.0.0.1:17429 (loopback JSON API)
                                                  ▲
                                                  ├──▶ KDE Plasma 6 Plasmoid (QML + Canvas)
                                                  └──▶ stock-pulse-ctl / Waybar / custom scripts
```

## Running Tests

```bash
PYTHONPATH=src python3 -m unittest discover -s tests -v
```

---

## Disclaimer & Third-Party Sources

- This is an independent community project and is **not affiliated with, endorsed by, or sponsored by** Yahoo Finance, Nasdaq, CNBC, MarketWatch, Dow Jones, Seeking Alpha, Benzinga, Investing.com, Finnhub, or KDE.
- Market quotes and news headlines are fetched directly from public third-party endpoints and official RSS feeds on the user's own machine for **personal, non-commercial informational use**. Articles are never redistributed or rehosted; clicking any headline opens the original publisher's website directly.
- Availability and rate limits depend on those third-party providers. Nothing in this software constitutes financial or investment advice.

## License

MIT License — Copyright (c) 2026 [JheanLL](https://github.com/JheanLL). See [LICENSE](LICENSE).
