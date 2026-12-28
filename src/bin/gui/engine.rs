//! Связь окна с туннелем: запуск/остановка воркера, состояние, журнал событий.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui;
use tunnelsplit::app::{self, AppPaths};
use tunnelsplit::rules::{RulesFile, Settings, SplitMode};
use tunnelsplit::tunnel::{Control, Level, LiveConfig, Logger, RunOptions, Stats, TunnelState};

/// Сколько строк журнала держим в памяти.
const MAX_LOG_LINES: usize = 1500;
/// Размер файла журнала, после которого он архивируется при старте.
const MAX_LOG_FILE: u64 = 512 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Conn {
    Disconnected = 0,
    Connecting = 1,
    Connected = 2,
    Disconnecting = 3,
}

impl Conn {
    fn from_u8(v: u8) -> Self {
        match v {
            1 => Conn::Connecting,
            2 => Conn::Connected,
            3 => Conn::Disconnecting,
            _ => Conn::Disconnected,
        }
    }
}

#[derive(Clone)]
pub struct LogLine {
    pub time: String,
    pub level: Level,
    pub text: String,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Приёмник строк журнала: память (для вкладки «Журнал») + файл.
#[derive(Clone)]
struct Sink {
    lines: Arc<Mutex<Vec<LogLine>>>,
    file: PathBuf,
    ctx: egui::Context,
}

impl Sink {
    fn push(&self, level: Level, text: String) {
        let now = chrono::Local::now();
        let short = now.format("%H:%M:%S").to_string();
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&self.file) {
            let _ = writeln!(f, "{} {}", now.format("%Y-%m-%d %H:%M:%S"), text);
        }
        {
            let mut lines = lock(&self.lines);
            lines.push(LogLine {
                time: short,
                level,
                text,
            });
            if lines.len() > MAX_LOG_LINES {
                let extra = lines.len() - MAX_LOG_LINES;
                lines.drain(..extra);
            }
        }
        self.ctx.request_repaint();
    }
}

pub struct Engine {
    paths: AppPaths,
    ctx: egui::Context,
    conn: Arc<AtomicU8>,
    stop: Arc<AtomicBool>,
    live: Mutex<Option<Arc<LiveConfig>>>,
    pub stats: Arc<Stats>,
    sink: Sink,
    connected_at: Arc<Mutex<Option<Instant>>>,
    last_error: Arc<Mutex<Option<String>>>,
    /// Когда начали подключаться (для подсказки «сервер долго не отвечает»).
    connecting_since: Arc<Mutex<Option<Instant>>>,
}

impl Engine {
    pub fn new(paths: AppPaths, ctx: egui::Context) -> Self {
        let file = paths.log();
        if let Ok(meta) = fs::metadata(&file) {
            if meta.len() > MAX_LOG_FILE {
                let _ = fs::rename(&file, file.with_extension("old.log"));
            }
        }
        let sink = Sink {
            lines: Arc::new(Mutex::new(Vec::new())),
            file,
            ctx: ctx.clone(),
        };
        Self {
            paths,
            ctx,
            conn: Arc::new(AtomicU8::new(Conn::Disconnected as u8)),
            stop: Arc::new(AtomicBool::new(false)),
            live: Mutex::new(None),
            stats: Arc::new(Stats::default()),
            sink,
            connected_at: Arc::new(Mutex::new(None)),
            last_error: Arc::new(Mutex::new(None)),
            connecting_since: Arc::new(Mutex::new(None)),
        }
    }

    pub fn conn(&self) -> Conn {
        Conn::from_u8(self.conn.load(Ordering::SeqCst))
    }

    pub fn busy(&self) -> bool {
        self.conn() != Conn::Disconnected
    }

    pub fn log(&self, level: Level, text: impl Into<String>) {
        self.sink.push(level, text.into());
    }

    pub fn lines(&self) -> Vec<LogLine> {
        lock(&self.sink.lines).clone()
    }

    pub fn clear_lines(&self) {
        lock(&self.sink.lines).clear();
    }

    /// Строка журнала с заданным временем (демо-режим и скриншоты, без записи в файл).
    pub fn push_demo_line(&self, time: &str, level: Level, text: impl Into<String>) {
        let mut lines = lock(&self.sink.lines);
        lines.push(LogLine {
            time: time.to_string(),
            level,
            text: text.into(),
        });
        self.ctx.request_repaint();
    }

    pub fn log_file(&self) -> PathBuf {
        self.sink.file.clone()
    }

    pub fn uptime(&self) -> Option<Duration> {
        lock(&self.connected_at).map(|t| t.elapsed())
    }

    pub fn connecting_for(&self) -> Option<Duration> {
        lock(&self.connecting_since).map(|t| t.elapsed())
    }

    pub fn last_error(&self) -> Option<String> {
        lock(&self.last_error).clone()
    }

    pub fn clear_error(&self) {
        *lock(&self.last_error) = None;
    }

    /// Передаёт запущенному туннелю свежие правила (применяются на лету).
    pub fn update_live(&self, rules: RulesFile, mode: Option<SplitMode>) {
        if let Some(live) = lock(&self.live).as_ref() {
            live.update(rules, mode);
        }
    }

    pub fn start(&self, rules: RulesFile, settings: &Settings) {
        if self.busy() {
            return;
        }
        self.clear_error();
        self.stop.store(false, Ordering::SeqCst);
        self.conn.store(Conn::Connecting as u8, Ordering::SeqCst);
        *lock(&self.connecting_since) = Some(Instant::now());
        *lock(&self.connected_at) = None;

        let live = Arc::new(LiveConfig::new(rules, settings.mode));
        *lock(&self.live) = Some(live.clone());

        let conn = self.conn.clone();
        let stop = self.stop.clone();
        let connected_at = self.connected_at.clone();
        let connecting_since = self.connecting_since.clone();
        let last_error = self.last_error.clone();
        let sink = self.sink.clone();
        let ctx = self.ctx.clone();
        let paths = self.paths.clone();
        let restore = settings.restore_wireguard;
        let stats = self.stats.clone();

        let on_state = {
            let conn = conn.clone();
            let stop = stop.clone();
            let connected_at = connected_at.clone();
            let ctx = ctx.clone();
            Arc::new(move |state: TunnelState| {
                // После нажатия «Отключить» поздние «Подключено/Ожидание» не должны ничего менять.
                if stop.load(Ordering::SeqCst) && state != TunnelState::Stopping {
                    return;
                }
                match state {
                    TunnelState::Starting | TunnelState::Waiting => {
                        conn.store(Conn::Connecting as u8, Ordering::SeqCst)
                    }
                    TunnelState::Up => {
                        *lock(&connected_at) = Some(Instant::now());
                        conn.store(Conn::Connected as u8, Ordering::SeqCst);
                    }
                    TunnelState::Stopping => {
                        conn.store(Conn::Disconnecting as u8, Ordering::SeqCst)
                    }
                }
                ctx.request_repaint();
            })
        };

        thread::spawn(move || {
            let log_sink = sink.clone();
            let logger = Logger(Arc::new(move |level, text| log_sink.push(level, text)));
            // Сразу после входа в Windows сеть может быть ещё не готова — пробуем повторно.
            const ATTEMPTS: u32 = 12;
            for attempt in 1..=ATTEMPTS {
                let ctl = Control {
                    stop: stop.clone(),
                    live: live.clone(),
                    stats: stats.clone(),
                    log: logger.clone(),
                    on_state: on_state.clone(),
                };
                let opts = RunOptions {
                    restore_services: restore,
                    ..RunOptions::default()
                };
                let Err(e) = app::connect_from_paths(&paths, opts, ctl) else {
                    break;
                };
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                let msg = format!("{e:#}");
                sink.push(Level::Error, format!("Попытка {attempt} из {ATTEMPTS}: {msg}"));
                if attempt == ATTEMPTS {
                    *lock(&last_error) = Some(msg);
                    break;
                }
                for _ in 0..25 {
                    if stop.load(Ordering::SeqCst) {
                        break;
                    }
                    thread::sleep(Duration::from_millis(200));
                }
                if stop.load(Ordering::SeqCst) {
                    break;
                }
            }
            *lock(&connected_at) = None;
            *lock(&connecting_since) = None;
            conn.store(Conn::Disconnected as u8, Ordering::SeqCst);
            ctx.request_repaint();
        });
    }

    pub fn stop(&self) {
        if self.conn() == Conn::Disconnected {
            return;
        }
        self.stop.store(true, Ordering::SeqCst);
        self.conn.store(Conn::Disconnecting as u8, Ordering::SeqCst);
        self.ctx.request_repaint();
    }
}
