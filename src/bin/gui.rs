//! TunnelSplit — окно управления. Три вкладки: «Подключение», «Журнал», «Сайты».

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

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

use eframe::egui::{self, Margin};
use tunnelsplit::app::{self, AppPaths};
use tunnelsplit::icon::{icon_rgba, ICON_SIZE};
use tunnelsplit::planner::{self, Plan};
use tunnelsplit::profile::Profile;
use tunnelsplit::resolver::Resolver;
use tunnelsplit::routes;
use tunnelsplit::rules::{RulesFile, Settings, SplitMode};
use tunnelsplit::tunnel::{self, Level};

use engine::{Conn, Engine};
use tray::{Tray, TrayCmd};

/// Размер окна (логические пиксели) и радиус скругления углов.
const WIN_W: f32 = 440.0;
const WIN_H: f32 = 720.0;
const TITLE_H: f32 = 40.0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Connect,
    Log,
    Sites,
}

/// Что показываем о профиле (ключи в памяти окна не держим).
pub struct ProfileInfo {
    pub endpoint: String,
    pub address: String,
}

pub struct App {
    paths: AppPaths,
    engine: Engine,
    admin: bool,
    profile: Option<ProfileInfo>,
    rules: RulesFile,
    settings: Settings,
    page: Page,

    /// Последний посчитанный план (для подписей «N IP» у сайтов).
    plan: Option<Plan>,
    plan_rx: Option<Receiver<Result<Plan, String>>>,
    plan_dirty: bool,

    vpn_input: String,
    direct_input: String,
    vpn_err: Option<String>,
    direct_err: Option<String>,

    conf_path: String,
    import_err: Option<String>,
    conf_candidates: Vec<PathBuf>,

    pick_rx: Option<Receiver<Option<PathBuf>>>,

    /// Значок в трее (None — трея нет, тогда закрытие окна = выход).
    tray: Option<Tray>,
    tray_queue: tray::Queue,
    /// Идёт штатный выход (меню трея «Выход»).
    quitting: bool,
    /// Окно скрыто в трей.
    hidden: bool,
    /// Запущены с `--tray`: показать окно только по запросу.
    start_hidden: bool,
    /// Радиус скругления углов (0 — прозрачное окно отключено).
    corner: u8,
    sized: bool,

    closing: bool,
    auto_connect_pending: bool,
    toast: Option<(String, Instant)>,
    started: Instant,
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
        // Колёсико: в egui по умолчанию 40 pt на щелчок — слишком медленно.
        ctx.options_mut(|o| o.input_options.line_scroll_speed = 100.0);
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

        let mut app = Self {
            paths,
            engine,
            admin,
            profile: None,
            rules,
            settings,
            page: Page::Connect,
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
        };
        app.setup_tray(ctx);
        app.sync_autostart();
        app.reload_profile();
        if app.profile.is_none() {
            app.conf_candidates = find_conf_candidates();
        }
        app.engine.log(Level::Info, "TunnelSplit запущен.");
        if !admin {
            app.engine.log(
                Level::Warn,
                "Нет прав администратора — подключиться нельзя, пока не перезапустить приложение от администратора.",
            );
        }
        app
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
        if !cfg!(windows) {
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

    /// Вызывается из чекбокса «Запускать при входе в Windows».
    pub(crate) fn apply_autostart(&mut self, on: bool) {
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
                    if self.engine.busy() {
                        self.disconnect();
                    } else {
                        self.connect();
                    }
                }
                TrayCmd::Quit => {
                    self.quitting = true;
                    if self.engine.busy() {
                        self.engine.stop();
                    }
                }
            }
        }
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

    fn import_profile(&mut self, path: &Path) {
        match app::install_profile(&self.paths, path) {
            Ok(_) => {
                self.import_err = None;
                self.conf_path.clear();
                self.engine
                    .log(Level::Info, format!("Профиль загружен: {}", path.display()));
                self.reload_profile();
                self.toast("Профиль загружен");
                if self.engine.busy() {
                    self.engine.log(
                        Level::Warn,
                        "Новый профиль заработает после переподключения.",
                    );
                }
            }
            Err(e) => self.import_err = Some(format!("{e:#}")),
        }
    }

    fn import_from_input(&mut self) {
        let raw = self.conf_path.trim().trim_matches('"').trim().to_string();
        if raw.is_empty() {
            self.import_err = Some("Укажите путь к файлу .conf".into());
            return;
        }
        self.import_profile(Path::new(&raw));
    }

    // ───────── списки и настройки ─────────

    fn save_rules(&mut self) {
        if let Err(e) = self.rules.save(&self.paths.rules()) {
            self.engine
                .log(Level::Error, format!("не удалось сохранить правила: {e:#}"));
            self.toast("Не удалось сохранить список");
        }
        self.engine
            .update_live(self.rules.clone(), self.settings.mode);
        self.request_plan();
    }

    fn save_settings(&mut self) {
        if let Err(e) = self.settings.save(&self.paths.settings()) {
            self.engine
                .log(Level::Error, format!("не удалось сохранить настройки: {e:#}"));
        }
        self.engine
            .update_live(self.rules.clone(), self.settings.mode);
        self.request_plan();
    }

    fn toast(&mut self, text: impl Into<String>) {
        self.toast = Some((text.into(), Instant::now()));
    }

    // ───────── план (в фоне, чтобы DNS не вешал окно) ─────────

    fn request_plan(&mut self) {
        if self.profile.is_none() {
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
                let plan = planner::build_plan(&profile, &rules, &mut resolver, false, mode)?;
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

    fn connect(&mut self) {
        if self.profile.is_none() {
            self.page = Page::Connect;
            return;
        }
        if !self.admin {
            return;
        }
        self.engine.start(self.rules.clone(), &self.settings);
    }

    fn disconnect(&mut self) {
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
        // winit оставляет сверху 1px неклиентной полосы (под тень окна), и Windows 10 красит
        // её цветом акцента у активного окна; срезаем полосу регионом (повторно — при смене размера).
        winshell::cut_top_strip();
        let window_rect = ui.max_rect();
        self.poll_plan(&ctx);
        self.poll_pick(&ctx);
        self.handle_tray_commands(&ctx);

        // На маленьких экранах (или при большом масштабе) фиксированные 720 не влезут.
        if !self.sized {
            if let Some(m) = ctx.input(|i| i.viewport().monitor_size) {
                self.sized = true;
                let h = (m.y - 56.0).clamp(560.0, WIN_H);
                if h < WIN_H {
                    ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(WIN_W, h)));
                }
            }
        }

        if self.auto_connect_pending {
            self.auto_connect_pending = false;
            if self.settings.auto_connect && self.admin && self.profile.is_some() {
                self.connect();
            }
        }

        // Закрытие окна (Alt+F4, панель задач): со значком в трее — просто прячем окно,
        // туннель продолжает работать; штатный выход — только через «Выход» в меню трея.
        if ctx.input(|i| i.viewport().close_requested()) && !self.quitting {
            if self.tray.is_some() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.hide_to_tray(&ctx);
            } else if self.engine.busy() && !self.closing {
                // без трея: сначала корректно отключаемся (возвращаем службу WireGuard)
                self.closing = true;
                self.engine.stop();
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            }
        }
        if (self.closing || self.quitting) && !self.engine.busy() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }

        if let Some(tray) = &mut self.tray {
            let conn = self.engine.conn();
            tray.sync(conn == Conn::Connected, conn != Conn::Disconnected);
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

        let r = self.corner;

        // Своя шапка: заголовок, «свернуть», «закрыть»; тянется за любое место шапки
        egui::Panel::top("titlebar")
            .exact_size(TITLE_H)
            .frame(
                egui::Frame::new()
                    .fill(theme::SURFACE)
                    .corner_radius(egui::CornerRadius { nw: r, ne: r, sw: 0, se: 0 }),
            )
            .show_separator_line(false)
            .show(ui, |ui| self.title_bar(ui, &ctx));

        // Нижняя панель с вкладками
        egui::Panel::bottom("tabs")
            .exact_size(64.0)
            .frame(
                egui::Frame::new()
                    .fill(theme::SURFACE)
                    .corner_radius(egui::CornerRadius { nw: 0, ne: 0, sw: r, se: r }),
            )
            .show_separator_line(false)
            .show(ui, |ui| {
                let tabs = [
                    (theme::Icon::Power, "Подключение"),
                    (theme::Icon::Log, "Журнал"),
                    (theme::Icon::Globe, "Сайты"),
                ];
                let selected = match self.page {
                    Page::Connect => 0,
                    Page::Log => 1,
                    Page::Sites => 2,
                };
                if let Some(i) = theme::tab_bar(ui, &tabs, selected) {
                    self.page = [Page::Connect, Page::Log, Page::Sites][i];
                }
            });

        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(theme::BG)
                    .inner_margin(Margin::symmetric(20, 16)),
            )
            .show(ui, |ui| match self.page {
                Page::Connect => self.page_connect(ui),
                Page::Log => self.page_log(ui),
                Page::Sites => self.page_sites(ui),
            });

        // Тонкая обводка по скруглённому контуру окна
        ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, ui.scope_id().with("win_border")))
            .rect_stroke(
                window_rect,
                egui::CornerRadius::same(r),
                egui::Stroke::new(1.0, theme::BORDER),
                egui::StrokeKind::Inside,
            );

        self.show_toast(&ctx);

        // Анимации и таймер подключения (скрытому окну анимации не нужны)
        if !self.hidden {
            match (self.engine.conn(), self.page) {
                (Conn::Disconnected, _) => {}
                (_, Page::Connect) => ctx.request_repaint_after(Duration::from_millis(33)),
                _ => ctx.request_repaint_after(Duration::from_millis(500)),
            }
        }
    }
}

impl App {
    fn title_bar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let bar = ui.max_rect();

        // зона перетаскивания — вся шапка; кнопки добавляются позже и перехватывают клики
        let drag = ui.interact(bar, ui.scope_id().with("title_drag"), egui::Sense::click_and_drag());
        if drag.drag_started() {
            ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }

        let painter = ui.painter();
        painter.circle_filled(
            egui::pos2(bar.left() + 20.0, bar.center().y),
            4.0,
            if self.engine.conn() == Conn::Connected {
                theme::ACCENT
            } else {
                theme::MUTED
            },
        );
        painter.text(
            egui::pos2(bar.left() + 34.0, bar.center().y),
            egui::Align2::LEFT_CENTER,
            "TunnelSplit",
            egui::FontId::proportional(14.0),
            theme::TEXT,
        );

        let btn_w = 46.0;
        let close_rect = egui::Rect::from_min_max(
            egui::pos2(bar.right() - btn_w, bar.top()),
            bar.right_bottom(),
        );
        let min_rect = close_rect.translate(egui::vec2(-btn_w, 0.0));

        let min = ui.interact(min_rect, ui.scope_id().with("title_min"), egui::Sense::click());
        let close = ui.interact(close_rect, ui.scope_id().with("title_close"), egui::Sense::click());
        let r = self.corner;
        let painter = ui.painter();
        if min.hovered() {
            painter.rect_filled(min_rect, 0.0, theme::SURFACE_2);
        }
        if close.hovered() {
            painter.rect_filled(
                close_rect,
                egui::CornerRadius { nw: 0, ne: r, sw: 0, se: 0 },
                egui::Color32::from_rgb(0xC4, 0x2B, 0x1C),
            );
        }
        let c = min_rect.center();
        painter.line_segment(
            [c + egui::vec2(-5.0, 0.0), c + egui::vec2(5.0, 0.0)],
            egui::Stroke::new(1.4, theme::TEXT),
        );
        let c = close_rect.center();
        let x = egui::Stroke::new(1.4, theme::TEXT);
        painter.line_segment([c + egui::vec2(-5.0, -5.0), c + egui::vec2(5.0, 5.0)], x);
        painter.line_segment([c + egui::vec2(-5.0, 5.0), c + egui::vec2(5.0, -5.0)], x);

        if min.clicked() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
        }
        if close.clicked() {
            self.on_close_button(ctx);
        }
    }
}

impl App {
    fn show_toast(&mut self, ctx: &egui::Context) {
        let Some((text, at)) = &self.toast else { return };
        if at.elapsed() > Duration::from_millis(2600) {
            self.toast = None;
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(200));
        let text = text.clone();
        egui::Area::new(egui::Id::unique("toast"))
            .anchor(egui::Align2::CENTER_BOTTOM, egui::vec2(0.0, -78.0))
            .order(egui::Order::Foreground)
            .interactable(false)
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(theme::SURFACE_2)
                    .stroke(egui::Stroke::new(1.0, theme::BORDER))
                    .corner_radius(egui::CornerRadius::same(20))
                    .inner_margin(Margin::symmetric(16, 9))
                    .show(ui, |ui| {
                        ui.label(egui::RichText::new(text).size(14.0));
                    });
            });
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
    // Один экземпляр: если программа уже работает (например, в трее), показываем её окно.
    // Проверка идёт до запроса UAC — иначе повторный запуск зря спрашивал бы права.
    let mut _instance = if diag {
        None
    } else {
        match winshell::acquire() {
            winshell::Instance::Other => return,
            winshell::Instance::First(guard) => Some(guard),
        }
    };
    let start_hidden = std::env::args().any(|a| a == tunnelsplit::autostart::TRAY_ARG);
    let admin = routes::is_admin();
    if !admin && !diag && std::env::var_os("TUNNELSPLIT_NO_ELEVATE").is_none() {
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

    let paths = match AppPaths::resolve(std::env::var_os("TUNNELSPLIT_HOME").map(PathBuf::from)) {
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
    let corner: u8 = if transparent { 14 } else { 0 };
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
