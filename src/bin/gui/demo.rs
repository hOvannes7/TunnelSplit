//! Демо-режим (`TUNNELSPLIT_DEMO=…`): интерфейс без реального туннеля — для разработки и скриншотов.
//!
//! Режимы: `disconnected` (по умолчанию), `connected`, `connecting`, `error`, `empty` (онбординг),
//! `sites`, `settings`, `log`, `noadmin`. Дополнительно: `TUNNELSPLIT_DEMO_PAGE=sites`,
//! `TUNNELSPLIT_DEMO_SHEET=settings|log`.

use std::path::Path;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

use eframe::egui;
use tunnelsplit::planner::{DomainResolution, Mode, Plan};
use tunnelsplit::profiles::{display_name, ProfilesFile, SavedProfile};
use tunnelsplit::rules::{parse_pattern, Pattern, Route, Rule, RulesFile, Settings, SplitMode};
use tunnelsplit::tunnel::Level;

use super::engine::Conn;
use super::{App, Page, ProfileInfo, Sheet};

pub struct DemoState {
    pub conn: Conn,
    pub phase_since: Instant,
    pub connected_at: Option<Instant>,
    pub error: Option<String>,
    last_tick: Instant,
}

impl DemoState {
    pub fn new(conn: Conn) -> Self {
        let now = Instant::now();
        Self {
            conn,
            phase_since: now,
            connected_at: if conn == Conn::Connected {
                Some(now - Duration::from_secs(5025))
            } else {
                None
            },
            error: None,
            last_tick: now,
        }
    }
}

pub fn requested() -> Option<String> {
    std::env::var("TUNNELSPLIT_DEMO").ok()
}

fn now_hms() -> String {
    chrono::Local::now().format("%H:%M:%S").to_string()
}

fn line(app: &mut App, time: &str, level: Level, text: &str) {
    app.engine.push_demo_line(time, level, text);
}

fn demo_rules() -> RulesFile {
    let r = |route: Route, pattern: &str| Rule {
        pattern: pattern.to_string(),
        route,
        note: None,
    };
    RulesFile {
        rule: vec![
            r(Route::Vpn, "github.com"),
            r(Route::Vpn, "figma.com"),
            r(Route::Vpn, "docker.com"),
            r(Route::Vpn, "cloudflare.com"),
            r(Route::Vpn, "gitlab.com"),
            r(Route::Vpn, "npmjs.com"),
            r(Route::Vpn, "10.20.0.0/16"),
            r(Route::Vpn, "2001:db8:4::/48"),
            r(Route::Direct, "192.168.0.0/16"),
            r(Route::Direct, "10.0.0.0/8"),
            r(Route::Direct, "router.home.arpa"),
            r(Route::Direct, "printer.home.arpa"),
        ],
    }
}

fn demo_settings() -> Settings {
    Settings {
        mode: Some(SplitMode::AllExcept),
        restore_wireguard: true,
        auto_connect: false,
        autostart: false,
    }
}

fn resolution(
    pattern: &str,
    route: Route,
    n4: usize,
    n6: usize,
    err: Option<&str>,
) -> DomainResolution {
    let mut ips: Vec<std::net::IpAddr> = Vec::new();
    for i in 0..n4 {
        ips.push(std::net::IpAddr::from([198, 51, 100, 10 + i as u8]));
    }
    for i in 0..n6 {
        let s = format!("2001:db8:4::{:x}", 0x100 + i);
        if let Ok(ip) = s.parse() {
            ips.push(ip);
        }
    }
    DomainResolution {
        pattern: pattern.to_string(),
        route,
        ips,
        error: err.map(|s| s.to_string()),
    }
}

fn demo_plan() -> Plan {
    let mut tunnel: Vec<ipnet::Ipv4Net> = Vec::new();
    for s in [
        "198.51.100.10/32",
        "198.51.100.11/32",
        "198.51.100.20/32",
        "203.0.113.7/32",
        "203.0.113.8/32",
        "192.0.2.5/32",
        "10.20.0.0/16",
        "198.51.100.0/24",
    ] {
        if let Ok(n) = s.parse() {
            tunnel.push(n);
        }
    }
    let mut tunnel_v6: Vec<ipnet::Ipv6Net> = Vec::new();
    for s in ["2001:db8:4::/48", "2001:db8:4:1::/64", "2001:db8:4:2::/64"] {
        if let Ok(n) = s.parse() {
            tunnel_v6.push(n);
        }
    }
    let mut direct_total = Vec::new();
    for s in ["192.168.0.0/16", "10.0.0.0/8"] {
        if let Ok(n) = s.parse() {
            direct_total.push(n);
        }
    }
    let mut endpoint_excluded = Vec::new();
    if let Ok(n) = "203.0.113.42/32".parse() {
        endpoint_excluded.push(n);
    }
    Plan {
        mode: Mode::FullExceptDirect,
        tunnel,
        direct_total,
        endpoint_excluded,
        tunnel_v6,
        direct_total_v6: Vec::new(),
        endpoint_excluded_v6: Vec::new(),
        ipv6_blackhole: false,
        warnings: Vec::new(),
        resolved: vec![
            resolution("github.com", Route::Vpn, 2, 0, None),
            resolution("figma.com", Route::Vpn, 3, 0, None),
            resolution("docker.com", Route::Vpn, 4, 2, None),
            resolution("cloudflare.com", Route::Vpn, 5, 2, None),
            resolution("gitlab.com", Route::Vpn, 2, 0, None),
            resolution("npmjs.com", Route::Vpn, 3, 0, None),
            resolution("router.home.arpa", Route::Direct, 1, 0, None),
            resolution("printer.home.arpa", Route::Direct, 0, 0, Some("не удалось получить IP")),
        ],
    }
}

pub fn init(app: &mut App, mode: &str) {
    app.engine.clear_lines();
    let empty = mode == "empty" || mode == "onboarding";
    let connecting = mode == "connecting";
    let connected = mode == "connected";
    let error = mode == "error";
    let noadmin = mode == "noadmin";
    app.admin = !noadmin;
    app.engine.stats.reset();
    app.conf_candidates.clear();
    app.sheet = Sheet::None;
    app.profiles = ProfilesFile::default();
    app.profile_name = None;
    app.profile_menu_open = false;

    if empty {
        app.profile = None;
        app.rules = RulesFile::default();
        app.settings = demo_settings();
        app.plan = None;
        app.conf_candidates = vec![
            std::path::PathBuf::from(r"C:\Users\demo\Downloads\work-vpn.conf"),
            std::path::PathBuf::from(r"C:\Users\demo\Desktop\home-lan.conf"),
        ];
        app.demo = Some(DemoState::new(Conn::Disconnected));
        line(app, "09:41:02", Level::Info, "TunnelSplit запущен.");
    } else {
        app.profile = Some(ProfileInfo {
            endpoint: "vpn.example.net:51820".into(),
            address: "10.8.0.2/32".into(),
        });
        app.rules = demo_rules();
        app.settings = demo_settings();
        app.plan = Some(demo_plan());
        let conn = if connected {
            Conn::Connected
        } else if connecting {
            Conn::Connecting
        } else {
            Conn::Disconnected
        };
        let mut d = DemoState::new(conn);
        if error {
            d.error = Some(
                "не удалось подключиться к vpn.example.net:51820: сервер не ответил за 15 с".into(),
            );
        }
        app.demo = Some(d);
        app.profiles.profiles.push(SavedProfile {
            name: "work-vpn".into(),
            file: String::new(),
        });
        app.profiles.active = Some("work-vpn".into());
        app.profile_name = Some("work-vpn".into());
        line(app, "09:41:02", Level::Info, "TunnelSplit запущен.");
        line(app, "09:41:03", Level::Info, "Профиль загружен: work-vpn.conf");
        line(app, "09:41:03", Level::Info, "Сервер: vpn.example.net:51820");
        line(
            app,
            "09:41:03",
            Level::Info,
            "Режим: через туннель идёт весь трафик, кроме списка «Прямое подключение»",
        );
        line(app, "09:41:04", Level::Info, "DNS: 6 доменов, 19 адресов");
        line(
            app,
            "09:41:04",
            Level::Warn,
            "printer.home.arpa не резолвится — правило пропущено",
        );
        line(
            app,
            "09:41:04",
            Level::Info,
            "Маршрутов в туннель: 11 (IPv4: 8, IPv6: 3)",
        );
        if connecting {
            line(app, "09:41:06", Level::Info, "Подключение к vpn.example.net:51820…");
        }
        if connected {
            line(
                app,
                "09:41:06",
                Level::Info,
                "Официальная служба WireGuard приостановлена",
            );
            line(app, "09:41:07", Level::Info, "Адаптер Wintun создан: TunnelSplit");
            line(app, "09:41:07", Level::Info, "Туннель поднят: 10.8.0.2");
            app.engine.stats.rx_bytes.store(13_671_000, Relaxed);
            app.engine.stats.tx_bytes.store(3_284_000, Relaxed);
        }
        if error {
            line(
                app,
                "09:41:21",
                Level::Error,
                "Не удалось подключиться: сервер не ответил за 15 с",
            );
        }
    }

    if let Ok(page) = std::env::var("TUNNELSPLIT_DEMO_PAGE") {
        match page.as_str() {
            "sites" => app.page = Page::Sites,
            _ => app.page = Page::Connect,
        }
    }
    match mode {
        "sites" => app.page = Page::Sites,
        "settings" => {
            app.page = Page::Sites;
            app.sheet = Sheet::Settings;
        }
        "log" => app.sheet = Sheet::Log,
        _ => {}
    }
    if let Ok(sheet) = std::env::var("TUNNELSPLIT_DEMO_SHEET") {
        match sheet.as_str() {
            "settings" => app.sheet = Sheet::Settings,
            "log" => app.sheet = Sheet::Log,
            "none" => app.sheet = Sheet::None,
            _ => {}
        }
    }
    if let Ok(open) = std::env::var("TUNNELSPLIT_DEMO_DNS") {
        app.settings_open_dns = open == "1";
    }
}

pub fn connect(app: &mut App) {
    let Some(d) = app.demo.as_mut() else { return };
    if d.conn != Conn::Disconnected {
        return;
    }
    d.conn = Conn::Connecting;
    d.phase_since = Instant::now();
    d.error = None;
    let t = now_hms();
    app.engine
        .push_demo_line(&t, Level::Info, "Подключение к vpn.example.net:51820…");
}

pub fn disconnect(app: &mut App) {
    let Some(d) = app.demo.as_mut() else { return };
    if d.conn == Conn::Connected || d.conn == Conn::Connecting {
        d.conn = Conn::Disconnecting;
        d.phase_since = Instant::now();
    }
}

pub fn import_profile(app: &mut App, path: &Path) {
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "profile.conf".into());
    app.import_err = None;
    let t = now_hms();
    let first = app.profile.is_none();
    let idx = match app.profiles.position(&display_name(path)) {
        Some(i) => i,
        None => {
            app.profiles.profiles.push(SavedProfile {
                name: display_name(path),
                file: String::new(),
            });
            app.profiles.profiles.len() - 1
        }
    };
    let name = app.profiles.profiles[idx].name.clone();
    app.profiles.active = Some(name.clone());
    app.profile_name = Some(name);
    app.profile = Some(demo_profile_info(idx));
    app.plan = Some(demo_plan());
    app.conf_candidates.clear();
    if first {
        app.engine
            .push_demo_line(&t, Level::Info, &format!("Профиль загружен: {file_name}"));
    } else {
        app.engine
            .push_demo_line(&t, Level::Info, &format!("Профиль заменён: {file_name}"));
    }
    app.conf_path = path.display().to_string();
    app.toast("Профиль загружен");
}

/// Переключение профиля из выпадающего списка (демо: без файлов — только имя и данные сервера).
pub fn activate_profile(app: &mut App, index: usize) {
    let Some(entry) = app.profiles.profiles.get(index).cloned() else {
        return;
    };
    if app
        .profile_name
        .as_deref()
        .map(|n| n.eq_ignore_ascii_case(&entry.name))
        .unwrap_or(false)
    {
        return;
    }
    app.import_err = None;
    app.profiles.active = Some(entry.name.clone());
    app.profile_name = Some(entry.name.clone());
    app.profile = Some(demo_profile_info(index));
    app.plan = Some(demo_plan());
    let t = now_hms();
    app.engine
        .push_demo_line(&t, Level::Info, &format!("Профиль заменён: {}.conf", entry.name));
    app.toast("Профиль загружен");
    if app.busy() {
        app.engine
            .push_demo_line(&t, Level::Warn, "Новый профиль заработает после переподключения.");
    }
}

/// Демо-данные профиля по его месту в списке: первый (work-vpn) — прежние значения.
fn demo_profile_info(index: usize) -> ProfileInfo {
    if index == 0 {
        ProfileInfo {
            endpoint: "vpn.example.net:51820".into(),
            address: "10.8.0.2/32".into(),
        }
    } else {
        ProfileInfo {
            endpoint: format!("vpn.example.net:{}", 51820 + index),
            address: format!("10.8.{}.2/32", index),
        }
    }
}

/// Поддерживает демо-план в согласии с текущими правилами: новые домены получают IP-адреса.
pub fn sync_plan(app: &mut App) {
    if app.plan.is_none() {
        return;
    }
    let rules = app.rules.rule.clone();
    if let Some(plan) = app.plan.as_mut() {
        for r in &rules {
            if plan
                .resolved
                .iter()
                .any(|d| d.route == r.route && d.pattern.eq_ignore_ascii_case(&r.pattern))
            {
                continue;
            }
            if let Ok(Pattern::Domain(_)) = parse_pattern(&r.pattern) {
                let n = 2 + (r.pattern.len() % 3);
                plan.resolved.push(resolution(&r.pattern, r.route, n, 0, None));
            }
        }
        plan.resolved.retain(|d| {
            rules
                .iter()
                .any(|r| r.route == d.route && r.pattern.eq_ignore_ascii_case(&d.pattern))
        });
    }
}

pub fn tick(app: &mut App, ctx: &egui::Context) {
    let Some(d) = app.demo.as_ref() else { return };
    let conn = d.conn;
    let phase_elapsed = d.phase_since.elapsed();
    let tick_elapsed = d.last_tick.elapsed().as_secs_f64();

    match conn {
        Conn::Connecting => {
            if phase_elapsed >= Duration::from_millis(1300) {
                if let Some(d) = app.demo.as_mut() {
                    d.conn = Conn::Connected;
                    d.phase_since = Instant::now();
                    d.connected_at = Some(Instant::now());
                    d.last_tick = Instant::now();
                }
                let t = now_hms();
                app.engine
                    .push_demo_line(&t, Level::Info, "Туннель поднят: 10.8.0.2");
            }
            ctx.request_repaint_after(Duration::from_millis(33));
        }
        Conn::Disconnecting => {
            if phase_elapsed >= Duration::from_millis(550) {
                if let Some(d) = app.demo.as_mut() {
                    d.conn = Conn::Disconnected;
                    d.phase_since = Instant::now();
                    d.connected_at = None;
                }
                let t = now_hms();
                app.engine.push_demo_line(&t, Level::Info, "Туннель остановлен");
            }
            ctx.request_repaint_after(Duration::from_millis(33));
        }
        Conn::Connected => {
            if tick_elapsed >= 0.25 {
                if let Some(d) = app.demo.as_mut() {
                    d.last_tick = Instant::now();
                }
                let rx = app.engine.stats.rx_bytes.load(Relaxed);
                let tx = app.engine.stats.tx_bytes.load(Relaxed);
                app.engine
                    .stats
                    .rx_bytes
                    .store(rx + (tick_elapsed * 150_000.0) as u64, Relaxed);
                app.engine
                    .stats
                    .tx_bytes
                    .store(tx + (tick_elapsed * 38_000.0) as u64, Relaxed);
            }
            ctx.request_repaint_after(Duration::from_millis(120));
        }
        Conn::Disconnected => {}
    }
}
