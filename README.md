# Plasma Stock Pulse

> Lightweight, free, zero-API-key **real-time Rust stock ticker, intraday chart, target-price alarm console, and breaking news widget** for **Linux / KDE Plasma 6** (Wayland & X11).

[![License: MIT](https://img.shields.io/badge/License-MIT-green.svg)](LICENSE)
[![Built with Rust](https://img.shields.io/badge/Built%20with-Rust-orange.svg)](#architecture)
[![Platform: Linux](https://img.shields.io/badge/Platform-Linux-blue.svg)](#compatibility)
[![KDE Plasma 6](https://img.shields.io/badge/Desktop-KDE%20Plasma%206-1D99F3.svg)](#installation)

![Plasma Stock Pulse on KDE Plasma 6 Panel](docs/screenshots/panel-bar.png)

Keep one or multiple pinned stocks with live mini-sparklines directly on your KDE Plasma 6 panel bar with **sub-second real-time WebSocket updates** across **Pre-Market, Regular, and After-Hours** trading (`04:00–20:00 ET`), read direct-URL breaking news ranked by publisher authority and multi-source consensus, and trigger volume-controlled, auto-pausing price alarms — powered by a native Rust daemon using ~15 MB of RAM.

---

## Features

- **Sub-Second Real-Time Streaming (Zero API Key)**: streams live ticks directly from Yahoo Finance WebSocket (`wss://streamer.finance.yahoo.com/?version=2`, protobuf decoded natively in Rust) across Pre-Market, Regular, After-Hours, and 24/7 crypto, pushing instant updates to the KDE panel over local WebSocket (`ws://127.0.0.1:17429/ws`) with subtle green/red tick flash feedback.
- **Multi-Ticker Panel Bar**: pin 1, 2, or more tickers (`●`) side-by-side right in your KDE panel bar with live price, `%` change, real-time mini-sparkline, and extended-hours tag (`PRE` / `POST` / `OFF`).
- **Live Multi-Range Area Chart (`1D` / `1W` / `1M` / `1Y` / `5Y`)**: real-time intraday curve for `1D` + aggressive TTL-cached history (`15m` / `1h` / `6h` / `24h`) for weekly, monthly, and multi-year views without risking API rate limits.
- **Customizable View, Language & Themes (`Vista ▾` / `View ▾`)**:
  - **Layouts**: **Mosaico / Masonry** (true shortest-column 2–3 column card layout with thumbnails) or **Lista / List** (compact editorial list with left-aligned thumbnails).
  - **Themes**: **Negro / Black** (OLED), **Grafito / Graphite**, **Claro / Light**, or **Sistema / System** (follows your KDE Plasma theme).
  - **Sorting**: **Relevancia / Relevance**, **Recientes / Recent**, or **Medios / Sources**.
  - **Language**: instant **Español / English** toggle.
  - **Persistent custom size**: drag any edge of the popup to resize it — your dimensions are remembered automatically.
- **Target-Price Alarms & Audio Controls**:
  - Set `≤` / `≥` target price alarms with notes, one-shot trigger, **Rearmar**, and **Pausar** — evaluated on every live tick.
  - Collapsible **Volume Slider (`0%–100%`)** powered by PipeWire (`pw-play`) or PulseAudio (`paplay`).
  - Configurable **Auto-Pause (`3s`, `5s`, `10s`, or `Manual`)** plus optional sudden-move spike guard.
- **Unlimited Direct-URL Real-Time News (Zero Google CAPTCHAs)**:
  - Three scopes: **Destacadas**, **`{TICKER}`** (direct company stories), and **Mercado** (macro & indices).
  - Aggregates official public RSS feeds (**CNBC**, **MarketWatch / Dow Jones**, **Nasdaq**, **Seeking Alpha**, **Benzinga**, **Investing.com**) plus polite Yahoo Finance enrichment with thumbnails, summaries, and automatic multi-source clustering.
  - Visual-only unread news indicator (never plays sound).
- **Ticker Autocomplete**: live symbol & company search to add any stock or ETF in one click.
- **Tiny Native Footprint**: single Rust daemon (`tokio` + `axum` + `reqwest` + `tokio-tungstenite`) running at ~15 MB RSS (`MemoryMax=64M`, `CPUQuota=15%`).

---

## Compatibility

- **Desktop Widget (Plasmoid)**: Linux with **KDE Plasma 6.0+** (Wayland & X11) — tested on CachyOS / Arch Linux, works on Fedora KDE, Kubuntu, KDE Neon, and openSUSE Tumbleweed.
- **Daemon, CLI & Local HTTP/WebSocket API**: **Any Linux distribution** with `systemd --user` and Rust/Cargo to build from source (Waybar, Hyprland, Polybar, or custom scripts can read live data from `http://127.0.0.1:17429/state` or stream from `ws://127.0.0.1:17429/ws`).
- *Windows is not currently supported (this project targets Linux `systemd --user`, PipeWire/libnotify, and KDE Plasma 6 QML).*

---

## Quick Installation (1 Command)

```bash
git clone https://github.com/JheanLL/plasma-stock-pulse.git
cd plasma-stock-pulse
./install.sh
```

`install.sh` builds optimized Rust release binaries (`stock-pulse-daemon` and `stock-pulse-ctl`), installs them into `~/.local/bin/`, enables the `systemd --user` daemon, and installs the KDE Plasma 6 widget.

> **Build dependency**: Rust toolchain (`cargo` via your distro package manager or `rustup`).
> **Recommended for KDE Plasma 6**: `qt6-websockets` (enables instant WebSocket push in the panel; automatically falls back to 1s HTTP polling if absent).

### Add to your KDE Plasma 6 panel
1. Right-click your KDE panel → **Add or Manage Widgets...**
2. Search for **Plasma Stock Pulse** and drag it onto your bar.
3. Click the ticker on your bar to create target price alarms, add/pin stocks, or adjust **Vista ▾** (layout, theme, sort).

> **Non-KDE Linux users (Waybar / Hyprland / Sway / CLI only):** run `./install.sh --daemon-only` and add this 5-line custom module to your Waybar config:
> ```json
> "custom/stocks": {
>   "exec": "stock-pulse-ctl waybar",
>   "return-type": "json",
>   "interval": 2
> }
> ```

### Security & Auditability
- **100% open Rust + QML source**: builds locally from auditable source with zero telemetry and zero required API keys.
- **Runs without `sudo`**: installs cleanly into user-space (`systemd --user`, `MemoryMax=64M`, `CPUQuota=15%`), loopback API bound strictly to `127.0.0.1:17429`.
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

## Optional: Secondary Finnhub WebSocket

Out of the box, Plasma Stock Pulse streams **sub-second live quotes free via Yahoo Finance WebSocket with zero API keys**. If you also want Finnhub as a secondary trade feed & company news source:

1. Copy `.env.example` to `~/.local/share/plasma-stock-pulse/.env`.
2. Add your free key from [finnhub.io](https://finnhub.io) to `FINNHUB_API_KEY=`.
3. Restart the service: `systemctl --user restart plasma-stock-pulse`.

---

## Architecture

```
Yahoo Finance Live WS (Protobuf) ─┐
Yahoo v8 REST (1D sparkline/hist) ┼──▶ stock-pulse-daemon (Rust: Tokio + Axum, systemd --user)
CNBC / MarketWatch / Nasdaq / SA ─┤       │
Optional Finnhub WebSocket ───────┘       ├──▶ notify-send -u critical + pw-play (--volume)
                                          ├──▶ ws://127.0.0.1:17429/ws (sub-second live push)
                                          └──▶ http://127.0.0.1:17429  (loopback JSON API)
                                                  ▲
                                                  ├──▶ KDE Plasma 6 Plasmoid (QML + Canvas + WebSocket)
                                                  └──▶ stock-pulse-ctl (Rust CLI) / Waybar / scripts
```

## Running Tests

```bash
cargo test
```

---

## Disclaimer & Third-Party Sources

- This is an independent community project and is **not affiliated with, endorsed by, or sponsored by** Yahoo Finance, Nasdaq, CNBC, MarketWatch, Dow Jones, Seeking Alpha, Benzinga, Investing.com, Finnhub, or KDE.
- Market quotes and news headlines are fetched directly from public third-party endpoints and official RSS feeds on the user's own machine for **personal, non-commercial informational use**. Articles are never redistributed or rehosted; clicking any headline opens the original publisher's website directly.
- Availability and rate limits depend on those third-party providers. Nothing in this software constitutes financial or investment advice.

## License

MIT License — Copyright (c) 2026 [JheanLL](https://github.com/JheanLL). See [LICENSE](LICENSE).
