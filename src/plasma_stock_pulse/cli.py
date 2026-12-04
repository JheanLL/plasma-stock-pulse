"""CLI controller (`stock-pulse-ctl`) for Plasma Stock Pulse."""

from __future__ import annotations

import argparse
import json
import os
import sys
import urllib.error
import urllib.parse
import urllib.request
from typing import Any, Optional


def _base_url(port: int) -> str:
    return f"http://127.0.0.1:{port}"


def _request(method: str, url: str, body: Optional[dict[str, Any]] = None) -> dict[str, Any]:
    data = json.dumps(body).encode("utf-8") if body is not None else None
    headers = {"Content-Type": "application/json"} if data is not None else {}
    req = urllib.request.Request(url, data=data, headers=headers, method=method)
    try:
        with urllib.request.urlopen(req, timeout=6) as resp:
            return json.loads(resp.read().decode("utf-8"))
    except urllib.error.HTTPError as exc:
        try:
            detail = json.loads(exc.read().decode("utf-8"))
        except Exception:
            detail = {"error": str(exc)}
        print(f"Error ({exc.code}): {detail.get('error', detail)}", file=sys.stderr)
        sys.exit(1)
    except urllib.error.URLError:
        print(
            "No se pudo conectar al daemon de Plasma Stock Pulse.\n"
            "Verifica el servicio con: systemctl --user status plasma-stock-pulse",
            file=sys.stderr,
        )
        sys.exit(1)


def cmd_status(port: int) -> None:
    st = _request("GET", f"{_base_url(port)}/state")
    cfg = st["config"]
    pinned = set(st.get("pinned_symbols") or [])
    vol_pct = int(round(float(cfg.get("alarm_volume", 0.7)) * 100))
    auto_pause = cfg.get("alarm_auto_pause_sec", 3)
    pause_label = f"{auto_pause}s" if auto_pause else "manual"
    print(
        f"Plasma Stock Pulse v{st['version']} | Sesión: {st['session']} "
        f"| Vol: {vol_pct}% | Auto-pausa: {pause_label}"
    )
    for sym in cfg["symbols"]:
        q = st["quotes"].get(sym)
        pin_mark = "📌" if sym in pinned else "  "
        star = "*" if sym == st["primary_symbol"] else " "
        unread = st.get("unread_news", {}).get(sym, 0)
        news_tag = f" [📰+{unread}]" if unread else ""
        if q:
            ext = f" (EXT {q['extended_change_pct']:+.2f}%)" if q.get("extended_change_pct") is not None else ""
            print(f"{pin_mark}{star} {sym:<6} ${q['price']:>8.2f}  {q['change_pct']:>+6.2f}%{ext}  [{q['session']}]{news_tag}")
        else:
            print(f"{pin_mark}{star} {sym:<6} (sin datos aún)")
    active = st.get("active_alerts") or []
    if active:
        print(f"\nAlarmas sonando ({len(active)}):")
        for ev in active:
            print(f"  - [{ev['severity'].upper()}] {ev['title']} — {ev['message']}")


def cmd_alerts_list(port: int) -> None:
    st = _request("GET", f"{_base_url(port)}/state")
    alerts = st["config"]["target_alerts"]
    if not alerts:
        print("No hay alarmas de precio configuradas. Crea una con:")
        print("  stock-pulse-ctl alert add NVDA below 145.00 --note 'Zona compra'")
        return
    for a in alerts:
        op = ">=" if a["direction"] == "above" else "<="
        status = "DISPARADA" if a["triggered"] else ("ACTIVA" if a["enabled"] else "PAUSADA")
        note = f" | {a['note']}" if a.get("note") else ""
        print(f"  [{a['id']}] {a['symbol']:<5} {op} ${a['target_price']:<8.2f} ({status}){note}")


def cmd_news(port: int, symbol: Optional[str], scope: str) -> None:
    st = _request("GET", f"{_base_url(port)}/state")
    sym = (symbol or st["primary_symbol"]).upper()
    if scope == "general":
        items = st.get("general_news", [])
    elif scope == "important":
        items = st.get("important_news", {}).get(sym, [])
    else:
        items = st.get("news", {}).get(sym, [])
    if not items:
        print(f"Sin noticias ({scope}) para {sym}.")
        return
    for it in items[:10]:
        img_mark = "IMG" if it.get("thumbnail_url") else "   "
        print(f"[{it['impact']:<6} {it['score']:>3} T{it.get('source_tier', 2)} {img_mark}] {it['title']}")
        print(f"   {it['source']} · {it['published_iso']} · {it['url']}")


def main() -> None:
    default_port = int(os.environ.get("PLASMA_STOCK_PULSE_PORT", "17429"))
    parser = argparse.ArgumentParser(prog="stock-pulse-ctl", description="Controla Plasma Stock Pulse")
    parser.add_argument("--port", type=int, default=default_port)
    sub = parser.add_subparsers(dest="cmd", required=True)

    sub.add_parser("status", help="Muestra precios actuales, tickers fijados en barra y alarmas")
    sub.add_parser("waybar", help="Salida JSON lista para módulo custom de Waybar / Hyprland")
    sub.add_parser("pause", help="Pausa inmediatamente cualquier alarma sonando")
    sub.add_parser("ack", help="Alias de pause")
    sub.add_parser("refresh", help="Fuerza actualización inmediata de precios y noticias")

    p_search = sub.add_parser("search", help="Busca tickers con autocompletado")
    p_search.add_argument("query")

    p_add_sym = sub.add_parser("add", help="Añade un ticker a la lista")
    p_add_sym.add_argument("symbol")
    p_add_sym.add_argument("--pin", action="store_true", help="Mostrar también en la barra")

    p_rm_sym = sub.add_parser("rm", help="Elimina un ticker de la lista")
    p_rm_sym.add_argument("symbol")

    p_pin = sub.add_parser("pin", help="Fija o quita un ticker de la barra superior")
    p_pin.add_argument("symbol")

    p_test = sub.add_parser("test-alert", help="Dispara una alarma de prueba")
    p_test.add_argument("symbol", nargs="?", default=None)

    p_news = sub.add_parser("news", help="Muestra noticias ordenadas por relevancia")
    p_news.add_argument("symbol", nargs="?", default=None)
    p_news.add_argument("--scope", choices=["ticker", "important", "general"], default="ticker")

    p_primary = sub.add_parser("primary", help="Cambia el ticker seleccionado")
    p_primary.add_argument("symbol")

    p_mute = sub.add_parser("sound", help="Activa o desactiva el sonido de alarmas")
    p_mute.add_argument("state", choices=["on", "off"])

    p_vol = sub.add_parser("volume", help="Ajusta volumen de alarma (0 a 100)")
    p_vol.add_argument("percent", type=int)

    p_ap = sub.add_parser("auto-pause", help="Segundos antes de pausar la alarma (0 = manual)")
    p_ap.add_argument("seconds", type=int)

    p_alert = sub.add_parser("alert", help="Gestiona alarmas de precio objetivo")
    alert_sub = p_alert.add_subparsers(dest="alert_cmd", required=True)
    alert_sub.add_parser("list", help="Lista alarmas objetivo")

    p_add = alert_sub.add_parser("add", help="Crea una alarma de precio objetivo")
    p_add.add_argument("symbol", help="Ticker (ej: NVDA)")
    p_add.add_argument("direction", choices=["above", "below"], help="'above' (>=) o 'below' (<=)")
    p_add.add_argument("price", type=float, help="Precio objetivo en USD")
    p_add.add_argument("--note", default="", help="Nota opcional")
    p_add.add_argument("--repeat", action="store_true", help="No desactivar tras dispararse una vez")

    p_rm = alert_sub.add_parser("rm", help="Elimina una alarma por ID")
    p_rm.add_argument("id")

    p_rearm = alert_sub.add_parser("rearm", help="Rearma una alarma ya disparada")
    p_rearm.add_argument("id")

    args = parser.parse_args()
    base = _base_url(args.port)

    if args.cmd == "status":
        cmd_status(args.port)
    elif args.cmd == "waybar":
        st = _request("GET", f"{base}/state")
        pinned = st.get("pinned_symbols") or [st["primary_symbol"]]
        parts = []
        tooltip_lines = [f"Session: {st['session']}"]
        css_class = "neutral"
        for sym in pinned:
            q = st["quotes"].get(sym)
            if not q:
                parts.append(f"{sym} ...")
                continue
            sign = "+" if q["change_pct"] >= 0 else ""
            parts.append(f"{sym} ${q['price']:.2f} {sign}{q['change_pct']:.2f}%")
            tooltip_lines.append(f"{sym}: ${q['price']:.2f} ({sign}{q['change_pct']:.2f}%) [{q['session']}]")
        if st.get("active_alerts"):
            css_class = "alert"
            tooltip_lines.append("")
            tooltip_lines.append(st["active_alerts"][0]["title"])
        elif st.get("primary_quote"):
            css_class = "up" if st["primary_quote"]["change_pct"] >= 0 else "down"
        print(json.dumps({"text": "  |  ".join(parts), "tooltip": "\n".join(tooltip_lines), "class": css_class}))
    elif args.cmd in ("ack", "pause"):
        res = _request("POST", f"{base}/ack", {})
        print(f"Alarmas pausadas: {res.get('acknowledged', 0)}")
    elif args.cmd == "refresh":
        _request("POST", f"{base}/refresh", {})
        print("Actualización solicitada.")
    elif args.cmd == "search":
        q = urllib.parse.quote_plus(args.query)
        res = _request("GET", f"{base}/search?q={q}")
        for row in res.get("results", []):
            print(f"  {row['symbol']:<8} {row['name']} ({row['type']} · {row['exchange']})")
    elif args.cmd == "add":
        res = _request("POST", f"{base}/symbols", {"symbol": args.symbol, "pin": args.pin})
        print(f"Tickers: {', '.join(res['symbols'])} | En barra: {', '.join(res['pinned_symbols'])}")
    elif args.cmd == "rm":
        res = _request("DELETE", f"{base}/symbols/{args.symbol.upper()}")
        print(f"Tickers: {', '.join(res['symbols'])} | En barra: {', '.join(res['pinned_symbols'])}")
    elif args.cmd == "pin":
        res = _request("POST", f"{base}/symbols/{args.symbol.upper()}/pin", {})
        print(f"En barra: {', '.join(res['pinned_symbols'])}")
    elif args.cmd == "test-alert":
        body = {"symbol": args.symbol} if args.symbol else {}
        res = _request("POST", f"{base}/test-alert", body)
        print(f"Alarma de prueba enviada: {res['event']['title']}")
    elif args.cmd == "news":
        cmd_news(args.port, args.symbol, args.scope)
    elif args.cmd == "primary":
        res = _request("POST", f"{base}/primary", {"symbol": args.symbol})
        print(f"Ticker seleccionado: {res['primary_symbol']}")
    elif args.cmd == "sound":
        enabled = args.state == "on"
        _request("POST", f"{base}/settings", {"sound_enabled": enabled})
        print(f"Sonido: {'activado' if enabled else 'silenciado'}")
    elif args.cmd == "volume":
        vol = max(0, min(100, args.percent)) / 100.0
        _request("POST", f"{base}/settings", {"alarm_volume": vol})
        print(f"Volumen de alarma: {int(round(vol * 100))}%")
    elif args.cmd == "auto-pause":
        sec = max(0, min(120, args.seconds))
        _request("POST", f"{base}/settings", {"alarm_auto_pause_sec": sec})
        print(f"Auto-pausa: {f'{sec}s' if sec > 0 else 'manual'}")
    elif args.cmd == "alert":
        if args.alert_cmd == "list":
            cmd_alerts_list(args.port)
        elif args.alert_cmd == "add":
            res = _request(
                "POST",
                f"{base}/alerts",
                {
                    "symbol": args.symbol,
                    "direction": args.direction,
                    "target_price": args.price,
                    "note": args.note,
                    "one_shot": not args.repeat,
                },
            )
            a = res["alert"]
            op = ">=" if a["direction"] == "above" else "<="
            print(f"Alarma creada [{a['id']}]: {a['symbol']} {op} ${a['target_price']:.2f}")
        elif args.alert_cmd == "rm":
            _request("DELETE", f"{base}/alerts/{args.id}")
            print(f"Alarma {args.id} eliminada.")
        elif args.alert_cmd == "rearm":
            res = _request("POST", f"{base}/alerts/{args.id}/rearm", {})
            print(f"Alarma {res['alert']['id']} rearmada.")


if __name__ == "__main__":
    main()
