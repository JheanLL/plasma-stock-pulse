//! CLI controller (`stock-pulse-ctl`) for Plasma Stock Pulse.

use std::collections::HashSet;
use std::process;
use std::time::Duration;

use clap::{Parser, Subcommand, ValueEnum};
use reqwest::Client;
use serde_json::{json, Value};

#[derive(Parser, Debug)]
#[command(name = "stock-pulse-ctl", about = "Controla Plasma Stock Pulse")]
struct Cli {
    #[arg(long, env = "PLASMA_STOCK_PULSE_PORT", default_value_t = 17429)]
    port: u16,

    #[command(subcommand)]
    cmd: Commands,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Muestra precios actuales, tickers fijados en barra y alarmas
    Status,
    /// Salida JSON lista para módulo custom de Waybar / Hyprland
    Waybar,
    /// Pausa inmediatamente cualquier alarma sonando
    Pause,
    /// Alias de pause
    Ack,
    /// Fuerza actualización inmediata de precios y noticias
    Refresh,
    /// Busca tickers con autocompletado
    Search { query: String },
    /// Añade un ticker a la lista
    Add {
        symbol: String,
        #[arg(long)]
        pin: bool,
    },
    /// Elimina un ticker de la lista
    Rm { symbol: String },
    /// Fija o quita un ticker de la barra superior
    Pin { symbol: String },
    /// Dispara una alarma de prueba
    TestAlert { symbol: Option<String> },
    /// Muestra noticias ordenadas por relevancia
    News {
        symbol: Option<String>,
        #[arg(long, value_enum, default_value_t = NewsScopeArg::Ticker)]
        scope: NewsScopeArg,
    },
    /// Cambia el ticker seleccionado
    Primary { symbol: String },
    /// Activa o desactiva el sonido de alarmas
    Sound {
        #[arg(value_enum)]
        state: ToggleState,
    },
    /// Ajusta volumen de alarma (0 a 100)
    Volume { percent: i32 },
    /// Segundos antes de pausar la alarma (0 = manual)
    AutoPause { seconds: i32 },
    /// Gestiona alarmas de precio objetivo
    Alert {
        #[command(subcommand)]
        cmd: AlertCommands,
    },
}

#[derive(Subcommand, Debug)]
enum AlertCommands {
    /// Lista alarmas objetivo
    List,
    /// Crea una alarma de precio objetivo
    Add {
        symbol: String,
        #[arg(value_enum)]
        direction: DirectionArg,
        price: f64,
        #[arg(long, default_value = "")]
        note: String,
        #[arg(long)]
        repeat: bool,
    },
    /// Elimina una alarma por ID
    Rm { id: String },
    /// Rearma una alarma ya disparada
    Rearm { id: String },
}

#[derive(ValueEnum, Clone, Copy, Debug)]
enum NewsScopeArg {
    Ticker,
    Important,
    General,
}

#[derive(ValueEnum, Clone, Copy, Debug)]
enum ToggleState {
    On,
    Off,
}

#[derive(ValueEnum, Clone, Copy, Debug)]
enum DirectionArg {
    Above,
    Below,
}

async fn request(client: &Client, method: reqwest::Method, url: &str, body: Option<Value>) -> Value {
    let mut req = client.request(method, url).timeout(Duration::from_secs(6));
    if let Some(b) = body {
        req = req.json(&b);
    }
    match req.send().await {
        Ok(resp) => {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            let parsed: Value = serde_json::from_str(&text).unwrap_or_else(|_| json!({ "error": text }));
            if !status.is_success() {
                let detail = parsed
                    .get("error")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| parsed.to_string());
                eprintln!("Error ({}): {detail}", status.as_u16());
                process::exit(1);
            }
            parsed
        }
        Err(_) => {
            eprintln!(
                "No se pudo conectar al daemon de Plasma Stock Pulse.\n\
                 Verifica el servicio con: systemctl --user status plasma-stock-pulse"
            );
            process::exit(1);
        }
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let cli = Cli::parse();
    let base = format!("http://127.0.0.1:{}", cli.port);
    let client = Client::new();

    match cli.cmd {
        Commands::Status => {
            let st = request(&client, reqwest::Method::GET, &format!("{base}/state"), None).await;
            let cfg = &st["config"];
            let pinned: HashSet<&str> = st["pinned_symbols"]
                .as_array()
                .map(|a| a.iter().filter_map(|v| v.as_str()).collect())
                .unwrap_or_default();
            let vol_pct = (cfg["alarm_volume"].as_f64().unwrap_or(0.7) * 100.0).round() as i32;
            let auto_pause = cfg["alarm_auto_pause_sec"].as_u64().unwrap_or(3);
            let pause_label = if auto_pause > 0 {
                format!("{auto_pause}s")
            } else {
                "manual".to_string()
            };
            println!(
                "Plasma Stock Pulse v{} | Sesión: {} | Modo: {} | Vol: {vol_pct}% | Auto-pausa: {pause_label}",
                st["version"].as_str().unwrap_or("?"),
                st["session"].as_str().unwrap_or("CLOSED"),
                st["provider_mode"].as_str().unwrap_or("yahoo-ws"),
            );
            let primary = st["primary_symbol"].as_str().unwrap_or("");
            if let Some(syms) = cfg["symbols"].as_array() {
                for s in syms {
                    let sym = s.as_str().unwrap_or("");
                    let pin_mark = if pinned.contains(sym) { "📌" } else { "  " };
                    let star = if sym == primary { "*" } else { " " };
                    let unread = st["unread_news"][sym].as_u64().unwrap_or(0);
                    let news_tag = if unread > 0 { format!(" [📰+{unread}]") } else { String::new() };
                    let q = &st["quotes"][sym];
                    if q.is_object() {
                        let price = q["price"].as_f64().unwrap_or(0.0);
                        let pct = q["change_pct"].as_f64().unwrap_or(0.0);
                        let sess = q["session"].as_str().unwrap_or("CLOSED");
                        let ext = q["extended_change_pct"]
                            .as_f64()
                            .map(|e| format!(" (EXT {e:+.2}%)"))
                            .unwrap_or_default();
                        println!("{pin_mark}{star} {sym:<6} ${price:>8.2}  {pct:>+6.2}%{ext}  [{sess}]{news_tag}");
                    } else {
                        println!("{pin_mark}{star} {sym:<6} (sin datos aún)");
                    }
                }
            }
            if let Some(active) = st["active_alerts"].as_array() {
                if !active.is_empty() {
                    println!("\nAlarmas sonando ({}):", active.len());
                    for ev in active {
                        println!(
                            "  - [{}] {} — {}",
                            ev["severity"].as_str().unwrap_or("INFO").to_ascii_uppercase(),
                            ev["title"].as_str().unwrap_or(""),
                            ev["message"].as_str().unwrap_or("")
                        );
                    }
                }
            }
        }
        Commands::Waybar => {
            let st = request(&client, reqwest::Method::GET, &format!("{base}/state"), None).await;
            let primary = st["primary_symbol"].as_str().unwrap_or("");
            let pinned: Vec<&str> = st["pinned_symbols"]
                .as_array()
                .map(|a| a.iter().filter_map(|v| v.as_str()).collect())
                .filter(|v: &Vec<&str>| !v.is_empty())
                .unwrap_or_else(|| if primary.is_empty() { vec![] } else { vec![primary] });

            let mut parts = Vec::new();
            let mut tooltip = vec![format!("Session: {}", st["session"].as_str().unwrap_or("CLOSED"))];
            let mut css_class = "neutral";

            for sym in pinned {
                let q = &st["quotes"][sym];
                if !q.is_object() {
                    parts.push(format!("{sym} ..."));
                    continue;
                }
                let price = q["price"].as_f64().unwrap_or(0.0);
                let pct = q["change_pct"].as_f64().unwrap_or(0.0);
                let sess = q["session"].as_str().unwrap_or("CLOSED");
                let sign = if pct >= 0.0 { "+" } else { "" };
                parts.push(format!("{sym} ${price:.2} {sign}{pct:.2}%"));
                tooltip.push(format!("{sym}: ${price:.2} ({sign}{pct:.2}%) [{sess}]"));
            }

            if let Some(active) = st["active_alerts"].as_array().filter(|a| !a.is_empty()) {
                css_class = "alert";
                tooltip.push(String::new());
                tooltip.push(active[0]["title"].as_str().unwrap_or("").to_string());
            } else if let Some(pq) = st["primary_quote"].as_object() {
                css_class = if pq.get("change_pct").and_then(|v| v.as_f64()).unwrap_or(0.0) >= 0.0 {
                    "up"
                } else {
                    "down"
                };
            }

            println!(
                "{}",
                json!({
                    "text": parts.join("  |  "),
                    "tooltip": tooltip.join("\n"),
                    "class": css_class,
                })
            );
        }
        Commands::Pause | Commands::Ack => {
            let res = request(&client, reqwest::Method::POST, &format!("{base}/ack"), Some(json!({}))).await;
            println!("Alarmas pausadas: {}", res["acknowledged"].as_u64().unwrap_or(0));
        }
        Commands::Refresh => {
            request(&client, reqwest::Method::POST, &format!("{base}/refresh"), Some(json!({}))).await;
            println!("Actualización solicitada.");
        }
        Commands::Search { query } => {
            let url = format!("{base}/search?q={}", urlencoding::encode(&query));
            let res = request(&client, reqwest::Method::GET, &url, None).await;
            if let Some(rows) = res["results"].as_array() {
                for r in rows {
                    println!(
                        "  {:<8} {} ({} · {})",
                        r["symbol"].as_str().unwrap_or(""),
                        r["name"].as_str().unwrap_or(""),
                        r["type"].as_str().unwrap_or(""),
                        r["exchange"].as_str().unwrap_or("")
                    );
                }
            }
        }
        Commands::Add { symbol, pin } => {
            let res = request(
                &client,
                reqwest::Method::POST,
                &format!("{base}/symbols"),
                Some(json!({ "symbol": symbol, "pin": pin })),
            )
            .await;
            let syms = join_json_strs(&res["symbols"]);
            let pins = join_json_strs(&res["pinned_symbols"]);
            println!("Tickers: {syms} | En barra: {pins}");
        }
        Commands::Rm { symbol } => {
            let sym = symbol.to_ascii_uppercase();
            let res = request(&client, reqwest::Method::DELETE, &format!("{base}/symbols/{sym}"), None).await;
            let syms = join_json_strs(&res["symbols"]);
            let pins = join_json_strs(&res["pinned_symbols"]);
            println!("Tickers: {syms} | En barra: {pins}");
        }
        Commands::Pin { symbol } => {
            let sym = symbol.to_ascii_uppercase();
            let res = request(&client, reqwest::Method::POST, &format!("{base}/symbols/{sym}/pin"), Some(json!({}))).await;
            println!("En barra: {}", join_json_strs(&res["pinned_symbols"]));
        }
        Commands::TestAlert { symbol } => {
            let body = match symbol {
                Some(s) => json!({ "symbol": s }),
                None => json!({}),
            };
            let res = request(&client, reqwest::Method::POST, &format!("{base}/test-alert"), Some(body)).await;
            println!("Alarma de prueba enviada: {}", res["event"]["title"].as_str().unwrap_or(""));
        }
        Commands::News { symbol, scope } => {
            let st = request(&client, reqwest::Method::GET, &format!("{base}/state"), None).await;
            let sym = symbol
                .unwrap_or_else(|| st["primary_symbol"].as_str().unwrap_or("").to_string())
                .to_ascii_uppercase();
            let items = match scope {
                NewsScopeArg::General => st["general_news"].as_array(),
                NewsScopeArg::Important => st["important_news"][&sym].as_array(),
                NewsScopeArg::Ticker => st["news"][&sym].as_array(),
            };
            let Some(items) = items.filter(|a| !a.is_empty()) else {
                println!("Sin noticias para {sym}.");
                return;
            };
            for it in items.iter().take(10) {
                let img = if !it["thumbnail_url"].as_str().unwrap_or("").is_empty() {
                    "IMG"
                } else {
                    "   "
                };
                println!(
                    "[{:<6} {:>3} T{} {img}] {}",
                    it["impact"].as_str().unwrap_or("INFO"),
                    it["score"].as_i64().unwrap_or(0),
                    it["source_tier"].as_u64().unwrap_or(2),
                    it["title"].as_str().unwrap_or("")
                );
                println!(
                    "   {} · {} · {}",
                    it["source"].as_str().unwrap_or(""),
                    it["published_iso"].as_str().unwrap_or(""),
                    it["url"].as_str().unwrap_or("")
                );
            }
        }
        Commands::Primary { symbol } => {
            let res = request(
                &client,
                reqwest::Method::POST,
                &format!("{base}/primary"),
                Some(json!({ "symbol": symbol })),
            )
            .await;
            println!("Ticker seleccionado: {}", res["primary_symbol"].as_str().unwrap_or(""));
        }
        Commands::Sound { state } => {
            let enabled = matches!(state, ToggleState::On);
            request(
                &client,
                reqwest::Method::POST,
                &format!("{base}/settings"),
                Some(json!({ "sound_enabled": enabled })),
            )
            .await;
            println!("Sonido: {}", if enabled { "activado" } else { "silenciado" });
        }
        Commands::Volume { percent } => {
            let vol = (percent.clamp(0, 100) as f64) / 100.0;
            request(
                &client,
                reqwest::Method::POST,
                &format!("{base}/settings"),
                Some(json!({ "alarm_volume": vol })),
            )
            .await;
            println!("Volumen de alarma: {}%", (vol * 100.0).round() as i32);
        }
        Commands::AutoPause { seconds } => {
            let sec = seconds.clamp(0, 120);
            request(
                &client,
                reqwest::Method::POST,
                &format!("{base}/settings"),
                Some(json!({ "alarm_auto_pause_sec": sec })),
            )
            .await;
            if sec > 0 {
                println!("Auto-pausa: {sec}s");
            } else {
                println!("Auto-pausa: manual");
            }
        }
        Commands::Alert { cmd } => match cmd {
            AlertCommands::List => {
                let st = request(&client, reqwest::Method::GET, &format!("{base}/state"), None).await;
                let Some(alerts) = st["config"]["target_alerts"].as_array().filter(|a| !a.is_empty()) else {
                    println!("No hay alarmas de precio configuradas. Crea una con:");
                    println!("  stock-pulse-ctl alert add NVDA below 145.00 --note 'Zona compra'");
                    return;
                };
                for a in alerts {
                    let op = if a["direction"].as_str() == Some("above") { ">=" } else { "<=" };
                    let status = if a["triggered"].as_bool().unwrap_or(false) {
                        "DISPARADA"
                    } else if a["enabled"].as_bool().unwrap_or(true) {
                        "ACTIVA"
                    } else {
                        "PAUSADA"
                    };
                    let note = a["note"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .map(|s| format!(" | {s}"))
                        .unwrap_or_default();
                    println!(
                        "  [{}] {:<5} {op} ${:<8.2} ({status}){note}",
                        a["id"].as_str().unwrap_or(""),
                        a["symbol"].as_str().unwrap_or(""),
                        a["target_price"].as_f64().unwrap_or(0.0)
                    );
                }
            }
            AlertCommands::Add {
                symbol,
                direction,
                price,
                note,
                repeat,
            } => {
                let dir_str = match direction {
                    DirectionArg::Above => "above",
                    DirectionArg::Below => "below",
                };
                let res = request(
                    &client,
                    reqwest::Method::POST,
                    &format!("{base}/alerts"),
                    Some(json!({
                        "symbol": symbol,
                        "direction": dir_str,
                        "target_price": price,
                        "note": note,
                        "one_shot": !repeat,
                    })),
                )
                .await;
                let a = &res["alert"];
                let op = if a["direction"].as_str() == Some("above") { ">=" } else { "<=" };
                println!(
                    "Alarma creada [{}]: {} {op} ${:.2}",
                    a["id"].as_str().unwrap_or(""),
                    a["symbol"].as_str().unwrap_or(""),
                    a["target_price"].as_f64().unwrap_or(0.0)
                );
            }
            AlertCommands::Rm { id } => {
                request(&client, reqwest::Method::DELETE, &format!("{base}/alerts/{id}"), None).await;
                println!("Alarma {id} eliminada.");
            }
            AlertCommands::Rearm { id } => {
                let res = request(&client, reqwest::Method::POST, &format!("{base}/alerts/{id}/rearm"), Some(json!({}))).await;
                println!("Alarma {} rearmada.", res["alert"]["id"].as_str().unwrap_or(&id));
            }
        },
    }
}

fn join_json_strs(val: &Value) -> String {
    val.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default()
}
