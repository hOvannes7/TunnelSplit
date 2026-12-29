//! TunnelSplit — окно управления. Два экрана: «Подключение» и «Сайты»;
//! «Журнал» и «Настройки» — выдвижные панели справа.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[path = "gui/demo.rs"]
mod demo;
#[path = "gui/engine.rs"]
mod engine;
#[path = "gui/pages.rs"]
mod pages;
#[path = "gui/theme.rs"]
mod theme;
#[path = "gui/tray.rs"]
mod tray;
#[path = "gui/winshell.rs"]
mod winshell;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, pos2, vec2, Align2, Color32, CornerRadius, CursorIcon, Frame, Id, Layout, Order, Rect,
    Sense, Stroke, Ui, UiBuilder,
};
use tunnelsplit::app::{self, AppPaths};
use tunnelsplit::icon::{icon_rgba, ICON_SIZE};
use tunnelsplit::planner::{self, Plan};
use tunnelsplit::profile::Profile;
use tunnelsplit::profiles::ProfilesFile;
use tunnelsplit::resolver::Resolver;
use tunnelsplit::routes;
use tunnelsplit::rules::{RulesFile, Settings, SplitMode};
use tunnelsplit::tunnel::{self, Level};

use engine::{Conn, Engine};
use theme::Icon;
use tray::{Tray, TrayCmd};

/// Размер окна (логические пиксели, 16:9) и параметры каркаса.
const WIN_W: f32 = 1280.0;
const WIN_H: f32 = 720.0;
pub const SIDEBAR_W: f32 = 228.0;
pub const TOP_H: f32 = 52.0;
const SHEET_W: f32 = 420.0;
const LOG_SHEET_W: f32 = 540.0;
const SHEET_BG: Color32 = Color32::from_rgb(0x17, 0x1B, 0x1F);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Connect,
    Sites,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Sheet {
    None,
    Settings,
    Log,
}

/// Что показываем о профиле (ключи в памяти окна не держим).
#[derive(Clone)]
pub struct ProfileInfo {
    pub endpoint: String,
    pub address: String,
}

pub struct App {
    paths: AppPaths,
    pub engine: Engine,
    pub admin: bool,
    pub profile: Option<ProfileInfo>,
    pub rules: RulesFile,
    pub settings: Settings,
    pub page: Page,
    pub sheet: Sheet,
    sheet_serial: u64,
    pub settings_open_dns: bool,
    pub onboarding_path_open: bool,

    /// Последний посчитанный план (для подписей «N IP» у сайтов).
    pub plan: Option<Plan>,
    plan_rx: Option<Receiver<Result<Plan, String>>>,
    plan_dirty: bool,

    pub vpn_input: String,
    pub direct_input: String,
    pub vpn_err: Option<String>,
    pub direct_err: Option<String>,

    pub conf_path: String,
    pub import_err: Option<String>,
    pub conf_candidates: Vec<PathBuf>,

    /// История загруженных конфигов (в демо-режиме — только имена).
    pub profiles: ProfilesFile,
    /// Название выбранного конфига (для шапки «Профиль WireGuard»).
    pub profile_name: Option<String>,
    /// Раскрыт ли выпадающий список профилей в настройках.
    pub profile_menu_open: bool,

    pick_rx: Option<Receiver<Option<PathBuf>>>,

    /// Значок в трее (None — трея нет, тогда закрытие окна = выход).
    tray: Option<Tray>,
    tray_queue: tray::Queue,
    /// Идёт штатный выход (меню трея «Выход»).
    quitting: bool,
    /// Окно скрыто в трей.
    pub hidden: bool,
    /// Запущены с `--tray`: показать окно только по запросу.
    start_hidden: bool,
    /// Радиус скругления углов (0 — прозрачное окно отключено).
    corner: u8,
    sized: bool,

    closing: bool,
    auto_connect_pending: bool,
    pub toast: Option<(String, Instant)>,
    pub started: Instant,

    /// Демо-режим (`TUNNELSPLIT_DEMO=…`): интерфейс без реального туннеля.
    pub demo: Option<demo::DemoState>,
    /// Скрытая съёмка кадра (`TUNNELSPLIT_SHOT=<префикс>`): сохранить .rgba и выйти.
    shot: Option<String>,
    shot_frames: u32,
    shot_fired: bool,
}

impl App {
    fn new(
        paths: AppPaths,
        admin: bool,
        ctx: &egui::Context,
        start_hidden: bool,
        corner: u8,
    ) -> Self {
        theme::install(ctx);
        let engine = Engine::new(paths.clone(), ctx.clone());

        let rules = match RulesFile::load(&paths.rules()) {
            Ok(r) => r,
            Err(e) => {
                // Не затираем испорченный файл: откладываем его в сторону.
                let bad = paths.rules().with_extension("toml.bad");
                let _ = fs::rename(paths.rules(), &bad);
                engine.log(
                    Level::Error,
                    format!("rules.toml не читается ({e:#}); сохранён как {}", bad.display()),
                );
                RulesFile::default()
            }
        };
        let mut settings = Settings::load(&paths.settings()).unwrap_or_else(|e| {
            engine.log(Level::Warn, format!("settings.toml не читается: {e:#}"));
            Settings::default()
        });
        settings.mode.get_or_insert(SplitMode::AllExcept);

        let profiles = match ProfilesFile::load(&paths.profiles_index()) {
            Ok(p) => p,
            Err(e) => {
                engine.log(Level::Warn, format!("profiles.toml не читается: {e:#}"));
                ProfilesFile::default()
            }
        };

        let mut app = Self {
            paths,
            engine,
            admin,
            profile: None,
            rules,
            settings,
            page: Page::Connect,
            sheet: Sheet::None,
            sheet_serial: 0,
            settings_open_dns: false,
            onboarding_path_open: false,
            plan: None,
            plan_rx: None,
            plan_dirty: false,
            vpn_input: String::new(),
            direct_input: String::new(),
            vpn_err: None,
            direct_err: None,
            conf_path: String::new(),
            import_err: None,
            conf_candidates: Vec::new(),
            profiles,
            profile_name: None,
            profile_menu_open: false,
            pick_rx: None,
            tray: None,
            tray_queue: Arc::new(Mutex::new(Vec::new())),
            quitting: false,
            hidden: false,
            start_hidden,
            corner,
            sized: false,
            closing: false,
            auto_connect_pending: true,
            toast: None,
            started: Instant::now(),
            demo: None,
            shot: std::env::var("TUNNELSPLIT_SHOT").ok(),
            shot_frames: 0,
            shot_fired: false,
        };
        let demo_mode = demo::requested();
        if demo_mode.is_some() {
            app.tray = None;
        } else {
            app.setup_tray(ctx);
            app.sync_autostart();
        }
        app.reload_profile();
        if app.profile.is_none() {
            app.conf_candidates = find_conf_candidates();
        }
        if let Some(mode) = demo_mode {
            demo::init(&mut app, &mode);
            app.auto_connect_pending = false;
        } else {
            // Имя конфига для шапки «Профиль WireGuard»: запись из истории либо сам файл.
            if app.profile.is_some() {
                app.profile_name = match app.profiles.active_index() {
                    Some(i) => Some(app.profiles.profiles[i].name.clone()),
                    None => Some("profile.conf".into()),
                };
            }
            app.engine.log(Level::Info, "TunnelSplit запущен.");
            if !admin {
                app.engine.log(
                    Level::Warn,
                    "Нет прав администратора — подключиться нельзя, пока не перезапустить приложение от администратора.",
                );
            }
        }
        app
    }

    // ───────── состояние соединения (демо или настоящий движок) ─────────

    pub fn conn(&self) -> Conn {
        match &self.demo {
            Some(d) => d.conn,
            None => self.engine.conn(),
        }
    }

    pub fn busy(&self) -> bool {
        self.conn() != Conn::Disconnected
    }

    pub fn uptime(&self) -> Option<Duration> {
        match &self.demo {
            Some(d) => d.connected_at.map(|t| t.elapsed()),
            None => self.engine.uptime(),
        }
    }

    pub fn connecting_for(&self) -> Option<Duration> {
        match &self.demo {
            Some(d) => (d.conn == Conn::Connecting).then(|| d.phase_since.elapsed()),
            None => self.engine.connecting_for(),
        }
    }

    pub fn last_error(&self) -> Option<String> {
        match &self.demo {
            Some(d) => d.error.clone(),
            None => self.engine.last_error(),
        }
    }

    pub fn clear_error(&mut self) {
        match &mut self.demo {
            Some(d) => d.error = None,
            None => self.engine.clear_error(),
        }
    }

    // ───────── трей, окно, автозапуск ─────────

    fn setup_tray(&mut self, ctx: &egui::Context) {
        let on = icon_rgba(true);
        let off = icon_rgba(false);
        self.tray = Tray::new(ctx, self.tray_queue.clone(), &off, &on, ICON_SIZE as u32);
        if self.tray.is_none() && self.start_hidden {
            // без трея скрытое окно было бы не вернуть
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        }
        self.hidden = self.start_hidden && self.tray.is_some();
        // повторный запуск exe просит показать это окно
        let (q, c) = (self.tray_queue.clone(), ctx.clone());
        winshell::listen_for_show(move || {
            winshell::show_main_window();
            q.lock().unwrap_or_else(|e| e.into_inner()).push(TrayCmd::Show);
            c.request_repaint();
        });
    }

    /// Приводит автозапуск в системе к настройке (и чинит путь, если exe перенесли).
    fn sync_autostart(&mut self) {
        if !cfg!(windows) || self.demo.is_some() {
            return;
        }
        let Ok(exe) = std::env::current_exe() else { return };
        let want = self.settings.autostart;
        let result = if want && !tunnelsplit::autostart::is_current(&exe) {
            tunnelsplit::autostart::set_enabled(&exe, true)
        } else if !want && tunnelsplit::autostart::is_enabled() {
            tunnelsplit::autostart::set_enabled(&exe, false)
        } else {
            Ok(())
        };
        if let Err(e) = result {
            self.engine
                .log(Level::Warn, format!("автозапуск не синхронизирован: {e:#}"));
        }
    }

    /// Вызывается из переключателя «Запускать при входе в Windows».
    pub(crate) fn apply_autostart(&mut self, on: bool) {
        if self.demo.is_some() {
            self.settings.autostart = on;
            self.toast(if on { "Автозапуск включён" } else { "Автозапуск выключен" });
            return;
        }
        let result = std::env::current_exe()
            .map_err(anyhow::Error::from)
            .and_then(|exe| tunnelsplit::autostart::set_enabled(&exe, on));
        match result {
            Ok(()) => {
                self.settings.autostart = on;
                self.toast(if on { "Автозапуск включён" } else { "Автозапуск выключен" });
            }
            Err(e) => {
                self.settings.autostart = !on;
                self.engine
                    .log(Level::Error, format!("автозапуск: {e:#}"));
                self.toast("Не удалось изменить автозапуск");
            }
        }
    }

    fn show_window(&mut self, ctx: &egui::Context) {
        self.hidden = false;
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }

    fn hide_to_tray(&mut self, ctx: &egui::Context) {
        self.hidden = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
    }

    /// Крестик окна: со значком в трее — прячем окно (туннель живёт), без него — выходим.
    fn on_close_button(&mut self, ctx: &egui::Context) {
        if self.tray.is_some() {
            self.hide_to_tray(ctx);
        } else {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn handle_tray_commands(&mut self, ctx: &egui::Context) {
        let cmds: Vec<TrayCmd> =
            std::mem::take(&mut *self.tray_queue.lock().unwrap_or_else(|e| e.into_inner()));
        for cmd in cmds {
            match cmd {
                TrayCmd::Show => self.show_window(ctx),
                TrayCmd::Toggle => {
                    if self.busy() {
                        self.disconnect();
                    } else {
                        self.connect();
                    }
                }
                TrayCmd::Quit => {
                    self.quitting = true;
                    if self.busy() {
                        self.disconnect();
                    }
                }
            }
        }
    }

    pub fn open_sheet(&mut self, sheet: Sheet) {
        if self.sheet == sheet {
            return;
        }
        self.sheet = sheet;
        self.profile_menu_open = false;
        self.sheet_serial = self.sheet_serial.wrapping_add(1);
    }

    fn pick_conf(&mut self, ctx: &egui::Context) {
        if self.pick_rx.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.pick_rx = Some(rx);
        let ctx = ctx.clone();
        thread::spawn(move || {
            let _ = tx.send(pick_conf_file());
            ctx.request_repaint();
        });
    }

    fn poll_pick(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.pick_rx else { return };
        match rx.try_recv() {
            Ok(choice) => {
                self.pick_rx = None;
                if let Some(path) = choice {
                    self.import_profile(&path);
                }
            }
            Err(TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(200)),
            Err(TryRecvError::Disconnected) => self.pick_rx = None,
        }
    }

    // ───────── профиль ─────────

    fn reload_profile(&mut self) {
        self.profile = Profile::load(&self.paths.profile()).ok().map(|p| ProfileInfo {
            endpoint: p.peer.endpoint.to_string(),
            address: p
                .interface
                .addresses
                .iter()
                .map(|a| a.to_string())
                .chain(p.interface.addresses_v6.iter().map(|a| a.to_string()))
                .collect::<Vec<_>>()
                .join(", "),
        });
        if self.profile.is_some() {
            self.request_plan();
        } else {
            self.plan = None;
        }
    }

    pub fn import_profile(&mut self, path: &Path) {
        if self.demo.is_some() {
            demo::import_profile(self, path);
            return;
        }
        match app::install_profile_named(&self.paths, path) {
            Ok((_, name)) => {
                self.import_err = None;
                // Показываем в поле путь выбранного файла, а не очищаем его.
                self.conf_path = path.display().to_string();
                self.profile_name = Some(name);
                if let Ok(p) = ProfilesFile::load(&self.paths.profiles_index()) {
                    self.profiles = p;
                }
                self.engine
                    .log(Level::Info, format!("Профиль загружен: {}", path.display()));
                self.reload_profile();
                self.toast("Профиль загружен");
                if self.busy() {
                    self.engine.log(
                        Level::Warn,
                        "Новый профиль заработает после переподключения.",
                    );
                }
            }
            Err(e) => self.import_err = Some(format!("{e:#}")),
        }
    }

    /// Выбор сохранённого профиля из выпадающего списка в настройках.
    pub fn activate_profile(&mut self, index: usize) {
        self.profile_menu_open = false;
        let Some(entry) = self.profiles.profiles.get(index).cloned() else {
            return;
        };
        if self
            .profile_name
            .as_deref()
            .map(|n| n.eq_ignore_ascii_case(&entry.name))
            .unwrap_or(false)
        {
            return;
        }
        if self.demo.is_some() {
            demo::activate_profile(self, index);
            return;
        }
        let stored = self.paths.profiles_dir().join(&entry.file);
        if !stored.is_file() {
            self.import_err = Some(format!(
                "Файл профиля «{}» не найден — выберите .conf заново",
                entry.name
            ));
            return;
        }
        self.import_profile(&stored);
    }

    pub fn import_from_input(&mut self) {
        let raw = self.conf_path.trim().trim_matches('"').trim().to_string();
        if raw.is_empty() {
            self.import_err = Some("Укажите путь к файлу .conf".into());
            return;
        }
        self.import_profile(Path::new(&raw));
    }

    // ───────── списки и настройки ─────────

    pub fn save_rules(&mut self) {
        if self.demo.is_none() {
            if let Err(e) = self.rules.save(&self.paths.rules()) {
                self.engine
                    .log(Level::Error, format!("не удалось сохранить правила: {e:#}"));
                self.toast("Не удалось сохранить список");
            }
            self.engine
                .update_live(self.rules.clone(), self.settings.mode);
        }
        self.request_plan();
    }

    pub fn save_settings(&mut self) {
        if self.demo.is_none() {
            if let Err(e) = self.settings.save(&self.paths.settings()) {
                self.engine
                    .log(Level::Error, format!("не удалось сохранить настройки: {e:#}"));
            }
            self.engine
                .update_live(self.rules.clone(), self.settings.mode);
        }
        self.request_plan();
    }

    pub fn toast(&mut self, text: impl Into<String>) {
        self.toast = Some((text.into(), Instant::now()));
    }

    // ───────── план (в фоне, чтобы DNS не вешал окно) ─────────

    pub fn request_plan(&mut self) {
        if self.profile.is_none() && self.demo.is_none() {
            return;
        }
        if self.demo.is_some() {
            demo::sync_plan(self);
            return;
        }
        if self.plan_rx.is_some() {
            self.plan_dirty = true;
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.plan_rx = Some(rx);
        let paths = self.paths.clone();
        let rules = self.rules.clone();
        let mode = self.settings.mode;
        thread::spawn(move || {
            let result = (|| -> anyhow::Result<Plan> {
                let profile = Profile::load(&paths.profile())?;
                let mut resolver = Resolver::new(paths.cache());
                let stop = std::sync::atomic::AtomicBool::new(false);
                let plan = planner::build_plan_cached(&profile, &rules, &mut resolver, mode, &stop, &|_| {})?;
                let _ = resolver.save();
                Ok(plan)
            })();
            let _ = tx.send(result.map_err(|e| format!("{e:#}")));
        });
    }

    fn poll_plan(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.plan_rx else { return };
        match rx.try_recv() {
            Ok(res) => {
                self.plan_rx = None;
                match res {
                    Ok(plan) => self.plan = Some(plan),
                    Err(e) => self.engine.log(Level::Warn, format!("план маршрутов: {e}")),
                }
                if std::mem::take(&mut self.plan_dirty) {
                    self.request_plan();
                }
            }
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(150));
            }
            Err(TryRecvError::Disconnected) => self.plan_rx = None,
        }
    }

    // ───────── подключение ─────────

    pub fn connect(&mut self) {
        if self.profile.is_none() {
            self.page = Page::Connect;
            return;
        }
        if !self.admin {
            return;
        }
        if self.demo.is_some() {
            demo::connect(self);
            return;
        }
        self.engine.start(self.rules.clone(), &self.settings);
    }

    pub fn disconnect(&mut self) {
        if self.demo.is_some() {
            demo::disconnect(self);
            return;
        }
        self.engine.stop();
    }

    fn restart_elevated(&mut self, ctx: &egui::Context) {
        match relaunch_elevated() {
            Ok(true) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            _ => self.toast("Запуск от администратора отменён"),
        }
    }
}

impl eframe::App for App {
    /// Окно прозрачное: скруглённые углы рисуем сами.
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        if self.corner > 0 {
            [0.0, 0.0, 0.0, 0.0]
        } else {
            visuals.panel_fill.to_normalized_gamma_f32()
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        winshell::cut_top_strip();
        let window_rect = ui.max_rect();
        self.poll_plan(&ctx);
        self.poll_pick(&ctx);
        self.handle_tray_commands(&ctx);
        // eframe (glow) после первого отрисованного кадра принудительно показывает окно
        // (post_rendering → window.set_visible(true)) и игнорирует with_visible(false).
        // Если запуск был «в трей» (--tray) или окно спрятано, возвращаем его обратно:
        // команда Visible(false) применяется в этом же кадре уже после принудительного показа.
        if self.hidden {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }
        demo::tick(self, &ctx);

        // На маленьких экранах (или при большом масштабе) окно 1280×720 не влезет — уменьшаем, сохраняя 16:9.
        if !self.sized {
            if let Some(m) = ctx.input(|i| i.viewport().monitor_size) {
                self.sized = true;
                let h = (m.y - 56.0).clamp(560.0, WIN_H);
                if h < WIN_H {
                    let w = (h * 16.0 / 9.0).round();
                    ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(vec2(w, h)));
                }
            }
        }

        if self.auto_connect_pending {
            self.auto_connect_pending = false;
            // Смотрим на сам файл профиля: Profile::load резолвит домен endpoint'а через DNS
            // и может не сработать на старте, хотя профиль на месте. Движок сам повторит попытки.
            if self.demo.is_none()
                && self.settings.auto_connect
                && self.admin
                && self.paths.profile().is_file()
            {
                self.engine.start(self.rules.clone(), &self.settings);
            }
        }

        // Закрытие окна: со значком в трее — прячем окно, туннель живёт; без трея — выходим.
        if ctx.input(|i| i.viewport().close_requested()) && !self.quitting {
            if self.tray.is_some() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.hide_to_tray(&ctx);
            } else if self.busy() && !self.closing {
                self.closing = true;
                self.disconnect();
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            }
        }
        if (self.closing || self.quitting) && !self.busy() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }

        let tray_conn = self.conn();
        if let Some(tray) = &mut self.tray {
            tray.sync(
                tray_conn == Conn::Connected,
                tray_conn != Conn::Disconnected,
            );
        }

        // Перетащили .conf в окно
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        if let Some(path) = dropped.into_iter().next() {
            self.import_profile(&path);
        }

        // Esc: если раскрыт список профилей, его закроет сам список (ниже), шторку не трогаем.
        if ctx.input(|i| i.key_pressed(egui::Key::Escape))
            && self.sheet != Sheet::None
            && !self.profile_menu_open
        {
            self.sheet = Sheet::None;
        }

        let r = self.corner;

        egui::Panel::left("sidebar")
            .exact_size(SIDEBAR_W)
            .frame(
                Frame::new()
                    .fill(theme::SIDEBAR)
                    .corner_radius(CornerRadius { nw: r, sw: r, ne: 0, se: 0 }),
            )
            .show_separator_line(false)
            .show(ui, |ui| self.sidebar_ui(ui, &ctx));

        egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(theme::BG)
                    .corner_radius(CornerRadius { nw: 0, ne: r, sw: 0, se: r }),
            )
            .show(ui, |ui| self.main_ui(ui, &ctx));

        // Тонкие линии каркаса: граница сайдбара и обводка окна.
        let sep_x = window_rect.left() + SIDEBAR_W;
        ctx.layer_painter(egui::LayerId::new(Order::Foreground, Id::unique("frame_lines")))
            .line_segment(
                [
                    pos2(sep_x + 0.5, window_rect.top() + r as f32),
                    pos2(sep_x + 0.5, window_rect.bottom() - r as f32),
                ],
                Stroke::new(1.0, theme::alpha(theme::BORDER, 210)),
            );

        self.show_sheets(&ctx, window_rect);

        ctx.layer_painter(egui::LayerId::new(
            Order::Foreground,
            Id::unique("win_border"),
        ))
        .rect_stroke(
            window_rect,
            CornerRadius::same(r),
            Stroke::new(1.0, theme::BORDER_STRONG),
            egui::epaint::StrokeKind::Inside,
        );

        self.show_toast(&ctx);

        // Анимации
        if !self.hidden {
            let conn = self.conn();
            if self.page == Page::Connect && conn != Conn::Disconnected {
                ctx.request_repaint_after(Duration::from_millis(33));
            }
        }

        self.maybe_shoot(&ctx);
    }
}

impl App {
    fn main_ui(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let full = ui.max_rect();
        let top = Rect::from_min_size(full.min, vec2(full.width(), TOP_H));
        self.top_bar(ui, ctx, top);
        let content = Rect::from_min_max(
            pos2(full.left() + 28.0, top.bottom() + 6.0),
            pos2(full.right() - 28.0, full.bottom() - 22.0),
        );
        let mut c = ui.new_child(
            UiBuilder::new()
                .max_rect(content)
                .layout(Layout::top_down(egui::Align::Min)),
        );
        match self.page {
            Page::Connect => self.page_connect(&mut c),
            Page::Sites => self.page_sites(&mut c),
        }
    }

    fn top_bar(&mut self, ui: &mut Ui, ctx: &egui::Context, bar: Rect) {
        let title = match self.page {
            Page::Connect => "Подключение",
            Page::Sites => "Сайты",
        };
        ui.painter().text(
            pos2(bar.left() + 28.0, bar.center().y),
            Align2::LEFT_CENTER,
            title,
            theme::f_semi(17.0),
            theme::TEXT,
        );

        let bw = 34.0;
        let bh = 30.0;
        let gap = 6.0;
        let right = bar.right() - 14.0;
        let close = Rect::from_min_size(pos2(right - bw, bar.center().y - bh / 2.0), vec2(bw, bh));
        let min = Rect::from_min_size(pos2(close.left() - gap - bw, close.top()), vec2(bw, bh));

        let drag_rect = Rect::from_min_max(bar.min, pos2(min.left() - 8.0, bar.bottom()));
        let drag = ui.interact(drag_rect, ui.scope_id().with("title_drag"), Sense::click_and_drag());
        if drag.drag_started() {
            ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }
        let rmin = ui.interact(min, ui.scope_id().with("win_min"), Sense::click());
        let rclose = ui.interact(close, ui.scope_id().with("win_close"), Sense::click());
        let p = ui.painter();
        if rmin.hovered() {
            p.rect_filled(min, CornerRadius::same(8), theme::white(20));
        }
        if rclose.hovered() {
            p.rect_filled(close, CornerRadius::same(8), Color32::from_rgb(0xC4, 0x2B, 0x1C));
        }
        if rmin.hovered() || rclose.hovered() {
            ctx.set_cursor_icon(CursorIcon::PointingHand);
        }
        // «свернуть» — короткая черта
        let c = min.center();
        p.line_segment(
            [pos2(c.x - 6.0, c.y), pos2(c.x + 6.0, c.y)],
            Stroke::new(1.5, if rmin.hovered() { theme::TEXT } else { theme::TEXT_2 }),
        );
        theme::paint_icon_centered(
            p,
            Icon::X,
            close.center(),
            17.0,
            if rclose.hovered() { Color32::WHITE } else { theme::TEXT_2 },
        );
        if rmin.clicked() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
        }
        if rclose.clicked() {
            self.on_close_button(ctx);
        }
    }

    fn sidebar_ui(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let rect = ui.max_rect();
        let x0 = rect.left() + 14.0;
        let w = rect.width() - 28.0;

        // Шапка сайдбара (за неё тоже можно тянуть окно)
        let brand = Rect::from_min_size(rect.min, vec2(rect.width(), TOP_H));
        let drag = ui.interact(brand, ui.scope_id().with("side_drag"), Sense::click_and_drag());
        if drag.drag_started() {
            ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }
        let p = ui.painter();
        let mr = Rect::from_min_size(pos2(x0, brand.center().y - 14.0), vec2(28.0, 28.0));
        p.rect(
            mr,
            CornerRadius::same(8),
            theme::SURFACE_2,
            Stroke::new(1.0, theme::white(22)),
            egui::epaint::StrokeKind::Inside,
        );
        theme::paint_icon_centered(p, Icon::Power, mr.center(), 17.0, theme::ACCENT);
        p.text(
            pos2(mr.right() + 10.0, brand.center().y),
            Align2::LEFT_CENTER,
            "TunnelSplit",
            theme::f_semi(15.5),
            theme::TEXT,
        );

        let item_h = 38.0;
        let gap = 4.0;
        let mut y = TOP_H + 8.0;
        let connect_rect = Rect::from_min_size(pos2(x0, y), vec2(w, item_h));
        if nav_item(
            ui,
            connect_rect,
            Icon::Power,
            "Подключение",
            self.page == Page::Connect,
            None,
        )
        .clicked()
        {
            self.page = Page::Connect;
            self.sheet = Sheet::None;
            self.profile_menu_open = false;
        }
        y += item_h + gap;
        let sites_rect = Rect::from_min_size(pos2(x0, y), vec2(w, item_h));
        let (n_vpn, n_direct) = self.rules.counts();
        if nav_item(
            ui,
            sites_rect,
            Icon::Globe,
            "Сайты",
            self.page == Page::Sites,
            (n_vpn + n_direct > 0).then_some(n_vpn + n_direct),
        )
        .clicked()
        {
            self.page = Page::Sites;
            self.sheet = Sheet::None;
            self.profile_menu_open = false;
        }

        // Нижняя часть: «Журнал», «Настройки», карточка состояния.
        let footer_h = 62.0;
        let footer = Rect::from_min_size(pos2(x0, rect.bottom() - 14.0 - footer_h), vec2(w, footer_h));
        let set_rect = Rect::from_min_size(pos2(x0, footer.top() - 8.0 - 36.0), vec2(w, 36.0));
        let log_rect = Rect::from_min_size(pos2(x0, set_rect.top() - 4.0 - 36.0), vec2(w, 36.0));
        if nav_item(ui, log_rect, Icon::ListBullets, "Журнал", self.sheet == Sheet::Log, None)
            .clicked()
        {
            if self.sheet == Sheet::Log {
                self.sheet = Sheet::None;
                self.profile_menu_open = false;
            } else {
                self.open_sheet(Sheet::Log);
            }
        }
        if nav_item(
            ui,
            set_rect,
            Icon::GearSix,
            "Настройки",
            self.sheet == Sheet::Settings,
            None,
        )
        .clicked()
        {
            if self.sheet == Sheet::Settings {
                self.sheet = Sheet::None;
                self.profile_menu_open = false;
            } else {
                self.open_sheet(Sheet::Settings);
            }
        }

        let conn = self.conn();
        let sresp = ui.interact(footer, ui.scope_id().with("side_status"), Sense::click());
        let ht = ctx.animate_bool_with_time(sresp.id.with("h"), sresp.hovered(), 0.10);
        let sp = ui.painter();
        sp.rect(
            footer,
            CornerRadius::same(12),
            theme::mix(theme::SURFACE, theme::SURFACE_2, ht),
            Stroke::new(1.0, theme::BORDER),
            egui::epaint::StrokeKind::Inside,
        );
        let (st_col, st_text) = match conn {
            Conn::Connected => (theme::ACCENT, "Подключено"),
            Conn::Connecting => (theme::VPN, "Подключение…"),
            Conn::Disconnecting => (theme::VPN, "Отключение…"),
            Conn::Disconnected => (theme::MUTED, "Отключено"),
        };
        sp.circle_filled(pos2(footer.left() + 15.0, footer.top() + 20.0), 4.0, st_col);
        sp.text(
            pos2(footer.left() + 27.0, footer.top() + 20.0),
            Align2::LEFT_CENTER,
            st_text,
            theme::f_med(13.5),
            theme::TEXT,
        );
        let line2 = match &self.profile {
            Some(pf) => pf
                .endpoint
                .rsplit_once(':')
                .map(|(host, _)| host.to_string())
                .unwrap_or_else(|| pf.endpoint.clone()),
            None => "Профиль не добавлен".into(),
        };
        sp.text(
            pos2(footer.left() + 12.0, footer.top() + 43.0),
            Align2::LEFT_CENTER,
            truncate_chars(&line2, 26),
            theme::f_reg(12.0),
            theme::MUTED,
        );
        if sresp.hovered() {
            ctx.set_cursor_icon(CursorIcon::PointingHand);
        }
        if sresp.clicked() {
            self.page = Page::Connect;
            self.sheet = Sheet::None;
            self.profile_menu_open = false;
        }
    }

    fn show_sheets(&mut self, ctx: &egui::Context, window: Rect) {
        if self.sheet == Sheet::None {
            return;
        }
        let r = self.corner;
        let width = match self.sheet {
            Sheet::Log => LOG_SHEET_W,
            _ => SHEET_W,
        };
        let t = ctx.animate_bool_with_time(Id::unique(("sheet_anim", self.sheet_serial)), true, 0.16);
        let slide = (1.0 - t) * 18.0;

        let mut scrim_clicked = false;
        // Затемнение живёт в Order::Middle: выше основного окна (Order::Background), но НИЖЕ
        // шторки (Order::Foreground). Если держать оба слоя в Foreground, то после клика по
        // затемнению egui поднимает его над шторкой (move_to_top), и при следующем открытии
        // панель оказывается под затемнением и становится недоступной.
        egui::Area::new(Id::unique("sheet_scrim"))
            .order(Order::Middle)
            .fixed_pos(window.min)
            .show(ctx, |ui| {
                let (rect, resp) = ui.allocate_exact_size(window.size(), Sense::click());
                ui.painter().rect_filled(
                    rect,
                    CornerRadius::same(r),
                    Color32::from_black_alpha((150.0 * t) as u8),
                );
                if resp.clicked() {
                    scrim_clicked = true;
                }
            });

        let pos = pos2(window.right() - width + slide, window.top());
        let sheet = self.sheet;
        let mut close = false;
        let mut clear_log = false;
        egui::Area::new(Id::unique("sheet_panel"))
            .order(Order::Foreground)
            .fixed_pos(pos)
            .show(ctx, |ui| {
                let (rect, _bg) = ui.allocate_exact_size(vec2(width, window.height()), Sense::click());
                let p = ui.painter();
                let cr = CornerRadius { nw: 0, ne: r, sw: 0, se: r };
                p.rect_filled(rect, cr, SHEET_BG);
                p.vline(
                    rect.left() + 0.5,
                    rect.y_range(),
                    Stroke::new(1.0, theme::BORDER),
                );
                let mut su = ui.new_child(
                    UiBuilder::new()
                        .max_rect(rect)
                        .layout(Layout::top_down(egui::Align::Min)),
                );
                match sheet {
                    Sheet::Settings => {
                        close = self.settings_content(&mut su, width, window.height());
                    }
                    Sheet::Log => {
                        let (c, cl) = self.log_content(&mut su, width, window.height());
                        close = c;
                        clear_log = cl;
                    }
                    Sheet::None => {}
                }
            });
        if close || scrim_clicked {
            self.sheet = Sheet::None;
            self.profile_menu_open = false;
        }
        if clear_log {
            self.engine.clear_lines();
        }
    }

    fn show_toast(&mut self, ctx: &egui::Context) {
        let Some((text, at)) = &self.toast else { return };
        let el = at.elapsed();
        if el > Duration::from_millis(2600) {
            self.toast = None;
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(120));
        let text = text.clone();
        let a = if el < Duration::from_millis(160) {
            el.as_secs_f32() / 0.16
        } else if el > Duration::from_millis(2280) {
            ((2600.0 - el.as_millis() as f32) / 320.0).clamp(0.0, 1.0)
        } else {
            1.0
        };
        let au = |v: f32| (v * 255.0).round().clamp(0.0, 255.0) as u8;
        egui::Area::new(Id::unique("toast"))
            .order(Order::Foreground)
            .anchor(Align2::CENTER_BOTTOM, vec2(0.0, -26.0))
            .interactable(false)
            .show(ctx, |ui| {
                Frame::new()
                    .fill(theme::alpha(Color32::from_rgb(0x25, 0x2B, 0x31), au(a)))
                    .stroke(Stroke::new(1.0, theme::alpha(theme::BORDER_STRONG, au(a))))
                    .corner_radius(CornerRadius::same(19))
                    .inner_margin(egui::Margin::symmetric(14, 9))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            theme::icon(ui, Icon::CheckCircle, 16.0, theme::alpha(theme::ACCENT, au(a)));
                            ui.label(theme::t_med(text, 13.5, theme::alpha(theme::TEXT, au(a))));
                        });
                    });
            });
    }

    fn maybe_shoot(&mut self, ctx: &egui::Context) {
        let Some(path) = self.shot.clone() else { return };
        self.shot_frames += 1;
        ctx.request_repaint();
        if !self.shot_fired && self.shot_frames == 16 {
            self.shot_fired = true;
            let p = path.clone();
            ctx.request_screenshot(move |img| {
                let [w, h] = img.resolution();
                let raw = img.as_raw();
                let _ = fs::write(format!("{p}.rgba"), raw);
                let _ = fs::write(format!("{p}.size"), format!("{w} {h}"));
            });
        } else if self.shot_frames > 32 {
            self.quitting = true;
            self.shot = None;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

fn nav_item(
    ui: &mut Ui,
    rect: Rect,
    icon: Icon,
    label: &str,
    active: bool,
    count: Option<usize>,
) -> egui::Response {
    let resp = ui.interact(rect, ui.make_persistent_id(("nav", label)), Sense::click());
    let t = ui
        .ctx()
        .animate_bool_with_time(resp.id.with("h"), resp.hovered() && !active, 0.10);
    let p = ui.painter();
    let bg = if active {
        theme::SURFACE_2
    } else if t > 0.0 {
        theme::white((16.0 * t) as u8)
    } else {
        Color32::TRANSPARENT
    };
    let stroke = if active {
        Stroke::new(1.0, theme::white(16))
    } else {
        Stroke::NONE
    };
    p.rect(
        rect,
        CornerRadius::same(10),
        bg,
        stroke,
        egui::epaint::StrokeKind::Inside,
    );
    let fg = if active || resp.hovered() {
        theme::TEXT
    } else {
        theme::TEXT_2
    };
    let ir = Rect::from_center_size(pos2(rect.left() + 20.0, rect.center().y), vec2(18.0, 18.0));
    theme::paint_icon(p, icon, ir, fg);
    p.text(
        pos2(rect.left() + 39.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        theme::f_med(14.0),
        fg,
    );
    if let Some(n) = count {
        p.text(
            pos2(rect.right() - 12.0, rect.center().y),
            Align2::RIGHT_CENTER,
            n.to_string(),
            theme::f_reg(12.5),
            theme::MUTED,
        );
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp
}

fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

// ───────────── вспомогательные функции ─────────────

/// Ищет в «Загрузках», на рабочем столе и в документах файлы .conf, похожие на WireGuard.
fn find_conf_candidates() -> Vec<PathBuf> {
    let mut found = Vec::new();
    for dir in [dirs::download_dir(), dirs::desktop_dir(), dirs::document_dir()]
        .into_iter()
        .flatten()
    {
        let Ok(entries) = fs::read_dir(&dir) else { continue };
        for e in entries.flatten() {
            let p = e.path();
            if p.extension().map(|x| x.eq_ignore_ascii_case("conf")).unwrap_or(false) {
                if let Ok(text) = fs::read_to_string(&p) {
                    if text.contains("[Interface]") && text.contains("[Peer]") {
                        found.push(p);
                    }
                }
            }
        }
    }
    found.truncate(3);
    found
}

#[cfg(windows)]
fn relaunch_elevated() -> std::io::Result<bool> {
    use std::os::windows::process::CommandExt;
    let exe = std::env::current_exe()?;
    let exe_escaped = exe.to_string_lossy().replace('\'', "''");
    let script = format!(
        "try {{ Start-Process -FilePath '{exe_escaped}' -Verb RunAs -ErrorAction Stop; exit 0 }} catch {{ exit 2 }}"
    );
    let status = std::process::Command::new("powershell")
        .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &script])
        .creation_flags(0x0800_0000)
        .status()?;
    Ok(status.success())
}

#[cfg(not(windows))]
fn relaunch_elevated() -> std::io::Result<bool> {
    Ok(false)
}

/// Иконка окна.
fn make_icon() -> egui::IconData {
    egui::IconData {
        rgba: icon_rgba(true),
        width: ICON_SIZE as u32,
        height: ICON_SIZE as u32,
    }
}

/// Системный диалог выбора `.conf` (только Windows; в preview-сборке кнопки нет).
#[cfg(windows)]
fn pick_conf_file() -> Option<PathBuf> {
    rfd::FileDialog::new()
        .set_title("Выберите файл профиля WireGuard")
        .add_filter("Профиль WireGuard (*.conf)", &["conf"])
        .add_filter("Все файлы", &["*"])
        .pick_file()
}

#[cfg(not(windows))]
fn pick_conf_file() -> Option<PathBuf> {
    None
}

fn main() {
    let diag = std::env::var_os("TUNNELSPLIT_DIAG").is_some();
    let demo = std::env::var_os("TUNNELSPLIT_DEMO").is_some();
    // Один экземпляр: если программа уже работает (например, в трее), показываем её окно.
    let mut _instance = if diag || demo {
        None
    } else {
        match winshell::acquire() {
            winshell::Instance::Other => return,
            winshell::Instance::First(guard) => Some(guard),
        }
    };
    let start_hidden = std::env::args().any(|a| a == tunnelsplit::autostart::TRAY_ARG);
    let admin = if demo { true } else { routes::is_admin() };
    if !admin && !diag && !demo && std::env::var_os("TUNNELSPLIT_NO_ELEVATE").is_none() {
        // Мьютекс отпускаем до запуска повышенной копии: иначе она увидит «уже запущен»
        // и молча выйдет, а этот процесс завершится после возврата из relaunch_elevated.
        let _ = _instance.take();
        if let Ok(true) = relaunch_elevated() {
            return;
        }
        // UAC отменили — работаем без прав администратора, снова заняв мьютекс.
        _instance = match winshell::acquire() {
            winshell::Instance::Other => return,
            winshell::Instance::First(guard) => Some(guard),
        };
    }

    let home_override = std::env::var_os("TUNNELSPLIT_HOME").map(PathBuf::from).or_else(|| {
        if demo {
            Some(std::env::temp_dir().join("tunnelsplit-demo"))
        } else {
            None
        }
    });
    let paths = match AppPaths::resolve(home_override) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{e:#}");
            return;
        }
    };

    // Диагностика без окна: отчёт — в папке данных, diag.log
    if diag {
        let mut report = format!("is_admin={admin}\n");
        match tunnel::diag_wintun(&paths.home.join("diag.log")) {
            Ok(msg) => report.push_str(&msg),
            Err(e) => report.push_str(&format!("diag failed: {e:#}\n")),
        }
        let _ = fs::create_dir_all(&paths.home);
        let _ = fs::write(paths.home.join("diag.log"), report);
        return;
    }

    // TUNNELSPLIT_OPAQUE=1 — запасной вариант без прозрачности (если на видеокарте артефакты)
    let transparent = std::env::var_os("TUNNELSPLIT_OPAQUE").is_none();
    let corner: u8 = if transparent { theme::WIN_RADIUS } else { 0 };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(winshell::WINDOW_TITLE)
            .with_inner_size([WIN_W, WIN_H])
            .with_resizable(false)
            .with_maximize_button(false)
            .with_decorations(false)
            .with_transparent(transparent)
            .with_visible(!start_hidden)
            .with_icon(Arc::new(make_icon())),
        ..Default::default()
    };

    let result = eframe::run_native(
        "TunnelSplit",
        options,
        Box::new(move |cc| {
            Ok(Box::new(App::new(
                paths,
                admin,
                &cc.egui_ctx,
                start_hidden,
                corner,
            )))
        }),
    );
    if let Err(e) = result {
        let _ = fs::write(
            std::env::temp_dir().join("tunnelsplit-gui-error.txt"),
            format!("{e}"),
        );
    }
}

