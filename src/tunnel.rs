//! Ядро: WireGuard-туннель (Wintun + boringtun), маршруты и управление ими.
//!
//! Снаружи модуль выглядит одинаково на всех платформах; сам туннель реализован только
//! для Windows (`imp` ниже). На остальных системах вместо него работает «демо» —
//! оно нужно лишь для разработки интерфейса и тестов.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::Result;

use crate::planner::{self, Plan};
use crate::profile::Profile;
use crate::resolver::Resolver;
use crate::rules::{RulesFile, SplitMode};

pub const ADAPTER_NAME: &str = "TunnelSplit";

// ───────────────────────────── общие типы ─────────────────────────────

/// Важность строки лога.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Info,
    Warn,
    Error,
}

/// Колбэк для строк лога (CLI печатает в консоль, GUI — в журнал).
pub type LogFn = Arc<dyn Fn(Level, String) + Send + Sync>;

/// Удобная обёртка над [`LogFn`].
#[derive(Clone)]
pub struct Logger(pub LogFn);

impl Logger {
    pub fn info(&self, msg: impl Into<String>) {
        (self.0)(Level::Info, msg.into());
    }
    pub fn warn(&self, msg: impl Into<String>) {
        (self.0)(Level::Warn, msg.into());
    }
    pub fn error(&self, msg: impl Into<String>) {
        (self.0)(Level::Error, msg.into());
    }

    /// Логгер, печатающий в stdout (для CLI).
    pub fn stdout() -> Self {
        Logger(Arc::new(|level, line| match level {
            Level::Info => println!("{line}"),
            Level::Warn => println!("! {line}"),
            Level::Error => eprintln!("Ошибка: {line}"),
        }))
    }
}

/// Этапы жизни туннеля, о которых узнаёт интерфейс.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TunnelState {
    /// Создаём адаптер, настраиваем маршруты.
    Starting,
    /// Адаптер готов, ждём ответа сервера (рукопожатие WireGuard).
    Waiting,
    /// Рукопожатие выполнено — трафик идёт.
    Up,
    /// Отключаемся.
    Stopping,
}

pub type StateFn = Arc<dyn Fn(TunnelState) + Send + Sync>;

/// Счётчики трафика (байты внутри туннеля).
#[derive(Debug, Default)]
pub struct Stats {
    pub rx_bytes: AtomicU64,
    pub tx_bytes: AtomicU64,
}

impl Stats {
    pub fn reset(&self) {
        self.rx_bytes.store(0, Ordering::Relaxed);
        self.tx_bytes.store(0, Ordering::Relaxed);
    }
}

/// Правила и режим, которые можно менять, пока туннель работает.
/// Интерфейс вызывает [`LiveConfig::update`], воркер замечает это и пересчитывает маршруты.
pub struct LiveConfig {
    inner: Mutex<(RulesFile, Option<SplitMode>)>,
    dirty: AtomicBool,
}

impl LiveConfig {
    pub fn new(rules: RulesFile, mode: Option<SplitMode>) -> Self {
        Self {
            inner: Mutex::new((rules, mode)),
            dirty: AtomicBool::new(false),
        }
    }

    pub fn update(&self, rules: RulesFile, mode: Option<SplitMode>) {
        *self.inner.lock().unwrap_or_else(|e| e.into_inner()) = (rules, mode);
        self.dirty.store(true, Ordering::SeqCst);
    }

    pub fn snapshot(&self) -> (RulesFile, Option<SplitMode>) {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Было ли обновление с прошлого вызова (флаг сбрасывается).
    pub fn take_dirty(&self) -> bool {
        self.dirty.swap(false, Ordering::SeqCst)
    }
}

pub struct RunOptions {
    pub verbose: bool,
    /// Как часто пересчитывать IP доменов, секунды (минимум 30; 0 — не пересчитывать).
    /// Домены CDN меняют адреса часто, поэтому по умолчанию раз в две минуты.
    pub refresh_secs: u64,
    /// Остановить службы официального WireGuard перед стартом (иначе конфликт адресов).
    pub stop_existing: bool,
    /// Запустить остановленные нами службы после отключения.
    pub restore_services: bool,
    /// Для тестов: отключиться через N секунд.
    pub exit_after_secs: Option<u64>,
}

impl Default for RunOptions {
    fn default() -> Self {
        Self {
            verbose: false,
            refresh_secs: 900,
            stop_existing: true,
            restore_services: true,
            exit_after_secs: None,
        }
    }
}

/// Всё, чем вызывающий управляет воркером и что от него получает.
pub struct Control {
    pub stop: Arc<AtomicBool>,
    pub live: Arc<LiveConfig>,
    pub stats: Arc<Stats>,
    pub log: Logger,
    pub on_state: StateFn,
}

/// Пересчёт плана по текущему состоянию `live`.
fn replan(
    profile: &Profile,
    live: &LiveConfig,
    resolver: &mut Resolver,
    stop: &AtomicBool,
) -> Result<Plan> {
    let (rules, mode) = live.snapshot();
    planner::build_plan_cached(profile, &rules, resolver, mode, stop, &|_| {})
}

/// CLI-обёртка: Ctrl+C выставляет стоп-флаг, лог идёт в stdout.
pub fn run(
    profile: &Profile,
    rules: RulesFile,
    mode: Option<SplitMode>,
    initial_plan: Plan,
    opts: RunOptions,
    resolver: Resolver,
) -> Result<()> {
    let stop = Arc::new(AtomicBool::new(false));
    let stop_for_handler = stop.clone();
    let _ = ctrlc::set_handler(move || {
        stop_for_handler.store(true, Ordering::SeqCst);
    });
    let ctl = Control {
        stop,
        live: Arc::new(LiveConfig::new(rules, mode)),
        stats: Arc::new(Stats::default()),
        log: Logger::stdout(),
        on_state: Arc::new(|_| {}),
    };
    run_with(profile, initial_plan, opts, resolver, ctl)
}

/// Поднимает туннель и работает, пока `ctl.stop` не станет true.
pub fn run_with(
    profile: &Profile,
    initial_plan: Plan,
    opts: RunOptions,
    resolver: Resolver,
    ctl: Control,
) -> Result<()> {
    imp::run_with(profile, initial_plan, opts, resolver, ctl)
}

/// Диагностика шагов подключения без GUI (`TUNNELSPLIT_DIAG=1 TunnelSplit.exe`).
pub fn diag_wintun(log_path: &std::path::Path) -> Result<String> {
    imp::diag_wintun(log_path)
}

// ───────────────────────────── Windows ─────────────────────────────

#[cfg(windows)]
mod imp {
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex, MutexGuard};
    use std::thread;
    use std::time::{Duration, Instant};

    use anyhow::{anyhow, bail, Context, Result};
    use boringtun::noise::{Tunn, TunnResult};
    use boringtun::x25519::{PublicKey, StaticSecret};
    use ipnet::IpNet;
    use wintun_bindings as wintun;

    use super::*;
    use crate::routes;

    const POOL_NAME: &str = "TunnelSplit";
    const BUF_SIZE: usize = 65536;
    const RING_CAPACITY: u32 = 8 * 1024 * 1024;
    /// Через сколько секунд без ответа сервера предупредить пользователя.
    const HANDSHAKE_WARN_SECS: u64 = 15;

    #[cfg(embedded_wintun)]
    static EMBEDDED_WINTUN: &[u8] = include_bytes!(env!("TUNNELSPLIT_WINTUN_EMBED"));

    fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
        m.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Достаёт вшитую wintun.dll в `%LOCALAPPDATA%\TunnelSplit`.
    /// Содержимое сверяется целиком и при расхождении перезаписывается: так подложенная
    /// рядом «чужая» DLL не загрузится в процесс с правами администратора.
    #[cfg(embedded_wintun)]
    fn extract_embedded_wintun() -> Option<PathBuf> {
        let dir = dirs::data_local_dir()?.join("TunnelSplit");
        std::fs::create_dir_all(&dir).ok()?;
        let path = dir.join("wintun.dll");
        let same = std::fs::read(&path)
            .map(|b| b == EMBEDDED_WINTUN)
            .unwrap_or(false);
        if !same {
            std::fs::write(&path, EMBEDDED_WINTUN).ok()?;
        }
        Some(path)
    }

    #[cfg(not(embedded_wintun))]
    fn extract_embedded_wintun() -> Option<PathBuf> {
        None
    }

    fn find_wintun_dll() -> Result<PathBuf> {
        // Явное указание разработчика
        if let Some(p) = std::env::var_os("TUNNELSPLIT_WINTUN_DLL") {
            let p = PathBuf::from(p);
            if p.is_file() {
                return Ok(p);
            }
        }
        // Вшитая копия — основной путь
        if let Some(p) = extract_embedded_wintun() {
            return Ok(p);
        }
        // Сборка без вшитой DLL: ищем рядом
        let mut candidates = Vec::new();
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                candidates.push(dir.join("wintun.dll"));
            }
        }
        if let Some(data) = dirs::data_dir() {
            candidates.push(data.join("TunnelSplit").join("wintun.dll"));
        }
        for c in candidates {
            if c.is_file() {
                return Ok(c);
            }
        }
        bail!(
            "не найден wintun.dll. Положите vendor/amd64/wintun.dll в проект и пересоберите \
             (cargo build --release) либо задайте TUNNELSPLIT_WINTUN_DLL"
        )
    }

    fn mask_from_prefix(prefix: u8) -> Ipv4Addr {
        let bits: u32 = if prefix == 0 {
            0
        } else {
            u32::MAX << (32 - prefix as u32)
        };
        Ipv4Addr::from(bits)
    }

    fn retry_config<T>(
        attempts: u32,
        mut f: impl FnMut() -> std::result::Result<T, String>,
    ) -> std::result::Result<T, String> {
        let mut last = String::new();
        for attempt in 0..attempts {
            match f() {
                Ok(v) => return Ok(v),
                Err(e) => {
                    last = e;
                    if attempt + 1 < attempts {
                        thread::sleep(Duration::from_millis(400));
                    }
                }
            }
        }
        Err(last)
    }

    fn send_to_tun(session: &Arc<wintun::Session>, bytes: &[u8]) -> bool {
        if bytes.is_empty() || bytes.len() > u16::MAX as usize {
            return false;
        }
        match session.allocate_send_packet(bytes.len() as u16) {
            Ok(mut pkt) => {
                pkt.bytes_mut()[..bytes.len()].copy_from_slice(bytes);
                session.send_packet(pkt);
                true
            }
            Err(_) => false,
        }
    }

    /// Возвращает остановленные нами службы WireGuard при любом выходе из `run_with`
    /// (в том числе по ошибке). Объявляется раньше адаптера, поэтому срабатывает позже него:
    /// сначала адаптер освобождает адрес 10.77.0.x, потом служба стартует заново.
    struct ServiceGuard {
        names: Vec<String>,
        restore: bool,
        log: Logger,
    }

    impl Drop for ServiceGuard {
        fn drop(&mut self) {
            if self.restore && !self.names.is_empty() {
                routes::start_services(&self.names);
                self.log.info(format!(
                    "Служба WireGuard запущена снова: {}",
                    self.names.join(", ")
                ));
            }
        }
    }

    pub fn diag_wintun(log_path: &std::path::Path) -> Result<String> {
        use std::io::Write;
        let mut out = String::new();
        let mut log = |s: String| {
            out.push_str(&format!("{s}\n"));
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(log_path)
            {
                let _ = writeln!(f, "{s}");
            }
        };
        log(format!("admin={}", routes::is_admin()));
        let dll_path = find_wintun_dll()?;
        log(format!("wintun.dll: {}", dll_path.display()));
        let wintun_lib = unsafe { wintun::load_from_path(&dll_path) }
            .map_err(|e| anyhow!("не удалось загрузить {}: {e}", dll_path.display()))?;
        log("wintun.dll загружена".to_string());
        let adapter = match wintun::Adapter::open(&wintun_lib, ADAPTER_NAME) {
            Ok(a) => {
                log("адаптер уже открыт".to_string());
                a
            }
            Err(_) => {
                let a = wintun::Adapter::create(&wintun_lib, POOL_NAME, ADAPTER_NAME, None)
                    .map_err(|e| anyhow!("не удалось создать адаптер Wintun: {e}"))?;
                log("адаптер создан".to_string());
                a
            }
        };
        thread::sleep(Duration::from_millis(300));
        let name = adapter
            .get_name()
            .map_err(|e| anyhow!("имя адаптера: {e}"))?;
        log(format!("имя адаптера: {name}"));
        log(format!(
            "set_mtu: {:?}",
            adapter.set_mtu(1420).map_err(|e| e.to_string())
        ));
        log(format!(
            "set_address: {:?}",
            adapter
                .set_network_addresses_tuple(
                    IpAddr::V4(Ipv4Addr::new(10, 8, 0, 2)),
                    IpAddr::V4(Ipv4Addr::new(255, 255, 255, 0)),
                    None,
                )
                .map_err(|e| e.to_string())
        ));
        log(format!(
            "set_dns: {:?}",
            adapter
                .set_dns_servers(&["1.1.1.1".parse().unwrap()])
                .map_err(|e| e.to_string())
        ));
        log(format!(
            "start_session: {:?}",
            adapter
                .start_session(RING_CAPACITY)
                .map(|s| {
                    let _ = s.shutdown();
                    "ok"
                })
                .map_err(|e| e.to_string())
        ));
        let net = IpNet::V4(ipnet::Ipv4Net::new(Ipv4Addr::new(203, 0, 113, 99), 32)?);
        log(format!(
            "add_route: {:?}",
            routes::add_route(&name, &net).map_err(|e| format!("{e:#}"))
        ));
        log(format!(
            "delete_route: {:?}",
            routes::delete_route(&name, &net).map_err(|e| format!("{e:#}"))
        ));
        if let Ok(a) = Arc::try_unwrap(adapter) {
            let _ = a.delete();
        }
        log("diag done".to_string());
        Ok(out)
    }

    pub fn run_with(
        profile: &Profile,
        initial_plan: Plan,
        opts: RunOptions,
        mut resolver: Resolver,
        ctl: Control,
    ) -> Result<()> {
        let Control {
            stop,
            live,
            stats,
            log,
            on_state,
        } = ctl;

        if !routes::is_admin() {
            bail!(
                "нужны права администратора: запустите TunnelSplit от имени администратора \
                 (или `tunnelsplit-cli connect` в терминале от администратора)"
            );
        }
        if stop.load(Ordering::SeqCst) {
            bail!("подключение отменено");
        }
        on_state(TunnelState::Starting);
        stats.reset();

        let dll_path = find_wintun_dll()?;
        let wintun_lib = unsafe { wintun::load_from_path(&dll_path) }
            .map_err(|e| anyhow!("не удалось загрузить {}: {e}", dll_path.display()))?;

        // ── службы официального WireGuard ──
        let mut guard = ServiceGuard {
            names: Vec::new(),
            restore: opts.restore_services,
            log: log.clone(),
        };
        if opts.stop_existing {
            match routes::stop_official_wireguard() {
                Ok(names) if !names.is_empty() => {
                    log.info(format!(
                        "Остановлена служба WireGuard (мешает адресу): {}",
                        names.join(", ")
                    ));
                    guard.names = names;
                }
                Ok(_) => {}
                Err(e) => log.warn(format!("не смог проверить службы WireGuard: {e:#}")),
            }
        }
        if stop.load(Ordering::SeqCst) {
            bail!("подключение отменено");
        }

        // ── адаптер ──
        let adapter = match wintun::Adapter::open(&wintun_lib, ADAPTER_NAME) {
            Ok(a) => a,
            Err(_) => wintun::Adapter::create(&wintun_lib, POOL_NAME, ADAPTER_NAME, None)
                .map_err(|e| anyhow!("не удалось создать адаптер Wintun: {e}"))?,
        };
        thread::sleep(Duration::from_millis(250));

        let addr4 = profile.interface.addresses.first().copied();
        let addr6 = profile.interface.addresses_v6.first().copied();
        if addr4.is_none() && addr6.is_none() {
            bail!("в профиле нет адреса (Address)");
        }
        let iface_name = adapter
            .get_name()
            .map_err(|e| anyhow!("имя адаптера: {e}"))?;
        retry_config(4, || {
            adapter
                .set_mtu(profile.interface.mtu.map(|m| m as usize).unwrap_or(1420))
                .map_err(|e| e.to_string())
        })
        .map_err(|e| anyhow!("не удалось задать MTU: {e}"))?;
        if let Some(addr) = addr4 {
            retry_config(4, || {
                adapter
                    .set_network_addresses_tuple(
                        IpAddr::V4(addr.addr()),
                        IpAddr::V4(mask_from_prefix(addr.prefix_len())),
                        None,
                    )
                    .map_err(|e| e.to_string())
            })
            .map_err(|e| anyhow!("не удалось назначить адрес {addr} адаптеру: {e}"))?;
        }
        if let Some(addr) = addr6 {
            // IPv6 — не критично: без него туннель работает по IPv4
            if let Err(e) = retry_config(4, || {
                routes::set_ipv6_address(&iface_name, &addr).map_err(|e| format!("{e:#}"))
            }) {
                log.warn(e);
            }
        }
        let addr_text = [
            addr4.map(|a| a.to_string()),
            addr6.map(|a| a.to_string()),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(", ");
        if !profile.interface.dns.is_empty() {
            if let Err(e) = adapter.set_dns_servers(&profile.interface.dns) {
                log.warn(format!("DNS не настроен: {e}"));
            }
        }

        let session = adapter
            .start_session(RING_CAPACITY)
            .map_err(|e| anyhow!("не удалось стартовать сессию Wintun: {e}"))?;

        // ── WireGuard ──
        let peer = &profile.peer;
        let private = StaticSecret::from(profile.interface.private_key);
        let public = PublicKey::from(peer.public_key);
        let keepalive = peer
            .persistent_keepalive
            .and_then(|k| if k == 0 { None } else { Some(k) });
        let tunn = Arc::new(Mutex::new(Tunn::new(
            private,
            public,
            peer.preshared_key,
            keepalive,
            1,
            None,
        )));

        // Сокет того же семейства, что и адрес сервера (IPv6-сервер через IPv4-сокет недостижим).
        let bind_ip = if peer.endpoint.is_ipv6() {
            IpAddr::V6(Ipv6Addr::UNSPECIFIED)
        } else {
            IpAddr::V4(Ipv4Addr::UNSPECIFIED)
        };
        let bind = SocketAddr::new(bind_ip, profile.interface.listen_port.unwrap_or(0));
        let socket =
            UdpSocket::bind(bind).with_context(|| format!("не удалось занять UDP-порт {bind}"))?;
        // Без connect(): Windows выбирает маршрут при каждой отправке (send_to), а не один раз
        // на старте — так смена маршрутов и интерфейсов подхватывается без перезапуска.
        socket.set_read_timeout(Some(Duration::from_millis(100)))?;
        let socket = Arc::new(socket);
        let endpoint = peer.endpoint;

        let mut buf = vec![0u8; BUF_SIZE];
        {
            let mut t = lock(&tunn);
            match t.format_handshake_initiation(&mut buf, true) {
                TunnResult::WriteToNetwork(bytes) => {
                    socket
                        .send_to(bytes, endpoint)
                        .context("не удалось отправить handshake")?;
                }
                TunnResult::Err(e) => bail!("ошибка старта handshake: {e:?}"),
                _ => {}
            }
        }

        // ── маршруты (параллельно) ──
        let mut current_routes: Vec<IpNet> = Vec::new();
        let initial_routes = initial_plan.tunnel_routes();
        if !initial_routes.is_empty() {
            let started = Instant::now();
            // Порциями: чтобы «Отменить» срабатывало и было видно продвижение.
            let mut res = routes::BatchResult::default();
            for chunk in initial_routes.chunks(64) {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                let part = routes::add_many(&iface_name, chunk);
                res.ok.extend(part.ok);
                res.failed.extend(part.failed);
                let n = res.ok.len() + res.failed.len();
                if n % 640 == 0 {
                    log.info(format!("Маршруты: {n} из {}", initial_routes.len()));
                }
            }
            current_routes = res.ok;
            if !res.failed.is_empty() {
                for (net, err) in res.failed.iter().take(3) {
                    log.warn(format!("маршрут {net}: {err}"));
                }
                log.warn(format!(
                    "{} из {} маршрутов не добавились",
                    res.failed.len(),
                    initial_routes.len()
                ));
                let failed_v6 = res
                    .failed
                    .iter()
                    .filter(|(n, _)| matches!(n, IpNet::V6(_)))
                    .count();
                if failed_v6 > 0 {
                    log.warn(format!(
                        "не добавлено IPv6-маршрутов: {failed_v6} — IPv6-трафик может идти мимо туннеля"
                    ));
                }
            }
            if current_routes.is_empty() && !stop.load(Ordering::SeqCst) {
                let _ = session.shutdown();
                bail!("ни один маршрут не добавился — туннель остановлен");
            }
            if opts.verbose {
                log.info(format!(
                    "маршруты добавлены за {:.1} с",
                    started.elapsed().as_secs_f32()
                ));
            }
        }

        log.info(format!(
            "Адаптер {iface_name} ({addr_text}) готов, маршрутов: {}. Жду ответа сервера {}…",
            current_routes.len(),
            peer.endpoint
        ));
        on_state(TunnelState::Waiting);

        // ── потоки ──
        let running = Arc::new(AtomicBool::new(true));

        let tun_thread = {
            let session = session.clone();
            let tunn = tunn.clone();
            let socket = socket.clone();
            let running = running.clone();
            let stats = stats.clone();
            let verbose = opts.verbose;
            thread::spawn(move || {
                let mut out = vec![0u8; BUF_SIZE];
                while running.load(Ordering::Relaxed) {
                    let packet = match session.receive_blocking() {
                        Ok(p) => p,
                        Err(_) => break,
                    };
                    let mut t = lock(&tunn);
                    match t.encapsulate(packet.bytes(), &mut out) {
                        TunnResult::WriteToNetwork(bytes) => {
                            if socket.send_to(bytes, endpoint).is_ok() {
                                stats
                                    .tx_bytes
                                    .fetch_add(packet.bytes().len() as u64, Ordering::Relaxed);
                            }
                        }
                        TunnResult::WriteToTunnelV4(bytes, _)
                        | TunnResult::WriteToTunnelV6(bytes, _) => {
                            let _ = send_to_tun(&session, bytes);
                        }
                        TunnResult::Done => {}
                        TunnResult::Err(e) => {
                            if verbose {
                                eprintln!("[wg] encapsulate: {e:?}");
                            }
                        }
                    }
                }
            })
        };

        let udp_thread = {
            let session = session.clone();
            let tunn = tunn.clone();
            let socket = socket.clone();
            let running = running.clone();
            let stats = stats.clone();
            let verbose = opts.verbose;
            thread::spawn(move || {
                let mut inbuf = vec![0u8; BUF_SIZE];
                let mut out = vec![0u8; BUF_SIZE];
                while running.load(Ordering::Relaxed) {
                    match socket.recv_from(&mut inbuf) {
                        Ok((n, from)) if n > 0 => {
                            // Чужие датаграммы на наш порт игнорируем: отвечать может только сервер.
                            if from == endpoint {
                                handle_datagram(
                                    &tunn,
                                    &session,
                                    &socket,
                                    endpoint,
                                    &inbuf[..n],
                                    &mut out,
                                    &stats,
                                    verbose,
                                );
                            }
                        }
                        Ok(_) => {}
                        Err(e)
                            if matches!(
                                e.kind(),
                                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                            ) =>
                        {
                            let mut t = lock(&tunn);
                            match t.update_timers(&mut out) {
                                TunnResult::WriteToNetwork(bytes) => {
                                    let _ = socket.send_to(bytes, endpoint);
                                }
                                TunnResult::WriteToTunnelV4(bytes, _)
                                | TunnResult::WriteToTunnelV6(bytes, _) => {
                                    if send_to_tun(&session, bytes) {
                                        stats
                                            .rx_bytes
                                            .fetch_add(bytes.len() as u64, Ordering::Relaxed);
                                    }
                                }
                                TunnResult::Done => {}
                                TunnResult::Err(e) => {
                                    if verbose {
                                        eprintln!("[wg] timers: {e:?}");
                                    }
                                }
                            }
                        }
                        Err(_) => {
                            thread::sleep(Duration::from_millis(20));
                        }
                    }
                }
            })
        };

        // ── главный цикл воркера ──
        let refresh_every = Duration::from_secs(opts.refresh_secs.max(30));
        // Первое обновление сразу: подключались по сохранённым адресам.
        let mut next_refresh = if opts.refresh_secs == 0 {
            None
        } else {
            Some(Instant::now() + Duration::from_secs(3))
        };
        let mut pending: Option<std::sync::mpsc::Receiver<(Result<Plan>, Resolver)>> = None;
        let started = Instant::now();
        let exit_after = opts.exit_after_secs.map(Duration::from_secs);
        let mut handshake_done = false;
        let mut warned_slow = false;
        let mut last_report = Instant::now();

        while running.load(Ordering::Relaxed) && !stop.load(Ordering::SeqCst) {
            thread::sleep(Duration::from_millis(200));
            if stop.load(Ordering::SeqCst) {
                break;
            }
            if let Some(limit) = exit_after {
                if started.elapsed() >= limit {
                    log.info(format!("Тестовый таймер {} с истёк — отключаюсь.", limit.as_secs()));
                    break;
                }
            }

            // Рукопожатие: только после него «подключено» — правда.
            if !handshake_done {
                if lock(&tunn).time_since_last_handshake().is_some() {
                    handshake_done = true;
                    log.info(format!(
                        "Сервер ответил за {:.1} с — туннель работает.",
                        started.elapsed().as_secs_f32()
                    ));
                    on_state(TunnelState::Up);
                } else if !warned_slow && started.elapsed().as_secs() >= HANDSHAKE_WARN_SECS {
                    warned_slow = true;
                    log.warn(format!(
                        "Сервер {} не отвечает уже {} с. Проверьте адрес и порт сервера, \
                         ключи в профиле и что UDP-порт не закрыт файрволом.",
                        peer.endpoint, HANDSHAKE_WARN_SECS
                    ));
                }
            }

            // Пользователь поменял список сайтов — применяем сразу.
            let user_changed = live.take_dirty();
            if user_changed {
                // Начатое обновление считалось по старому списку — запустим заново.
                if pending.take().is_some() {
                    next_refresh = Some(Instant::now());
                }
            } else if pending.is_none() && next_refresh.map_or(false, |at| Instant::now() >= at) {
                next_refresh = Some(Instant::now() + refresh_every);
                let (tx, rx) = std::sync::mpsc::channel();
                pending = Some(rx);
                let (profile, live, stop) = (profile.clone(), live.clone(), stop.clone());
                let mut fresh = resolver.reopen();
                thread::spawn(move || {
                    let (rules, mode) = live.snapshot();
                    let plan = planner::build_plan_fresh(
                        &profile, &rules, &mut fresh, mode, &stop, &|_| {},
                    );
                    if !stop.load(Ordering::SeqCst) {
                        let _ = fresh.save();
                        let _ = tx.send((plan, fresh));
                    }
                });
            }

            let ready = if user_changed {
                Some(replan(profile, &live, &mut resolver, &stop))
            } else if let Some((plan, fresh)) = pending.as_ref().and_then(|rx| rx.try_recv().ok()) {
                pending = None;
                resolver = fresh;
                Some(plan)
            } else {
                None
            };

            if let Some(result) = ready {
                match result {
                    // Отмена во время опроса DNS: неполный план не применяем.
                    _ if stop.load(Ordering::SeqCst) => break,
                    Ok(new_plan) => {
                        let rep = routes::sync_routes(
                            &iface_name,
                            &mut current_routes,
                            &new_plan.tunnel_routes(),
                        );
                        if rep.added > 0 || rep.removed > 0 {
                            let what = if user_changed {
                                "Список сайтов применён"
                            } else {
                                "IP-адреса сайтов обновились"
                            };
                            log.info(format!(
                                "{what}: маршрутов в туннеле {} (+{}/−{})",
                                current_routes.len(),
                                rep.added,
                                rep.removed
                            ));
                        } else if user_changed {
                            log.info("Список сайтов применён (маршруты не изменились).");
                        }
                        for f in rep.failed.iter().take(3) {
                            log.warn(format!("маршрут не добавлен — {f}"));
                        }
                        for w in &new_plan.warnings {
                            if user_changed {
                                log.warn(w.clone());
                            }
                        }
                    }
                    Err(e) => log.warn(format!("не удалось пересчитать маршруты: {e:#}")),
                }
                let _ = resolver.save();
            }

            if opts.verbose && last_report.elapsed() >= Duration::from_secs(10) {
                last_report = Instant::now();
                log.info(format!(
                    "[stats] из туннеля: {} Б, в туннель: {} Б",
                    stats.rx_bytes.load(Ordering::Relaxed),
                    stats.tx_bytes.load(Ordering::Relaxed)
                ));
            }
        }

        // ── отключение ──
        on_state(TunnelState::Stopping);
        log.info("Отключаюсь…");
        running.store(false, Ordering::SeqCst);
        let _ = session.shutdown();
        let _ = udp_thread.join();
        let _ = tun_thread.join();
        drop(session);

        // Маршруты привязаны к адаптеру и исчезают вместе с ним — удалять их по одному
        // не нужно (это занимало до 6 секунд). Удаляем вручную только если адаптер
        // почему-то не закрылся.
        let adapter_deleted = match Arc::try_unwrap(adapter) {
            Ok(a) => a.delete().is_ok(),
            Err(_) => false,
        };
        if !adapter_deleted && !current_routes.is_empty() {
            let _ = routes::delete_many(&iface_name, &current_routes);
        }
        log.info("Отключено.");
        // guard вернёт службу WireGuard при выходе из функции
        drop(guard);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_datagram(
        tunn: &Arc<Mutex<Tunn>>,
        session: &Arc<wintun::Session>,
        socket: &Arc<UdpSocket>,
        endpoint: SocketAddr,
        datagram: &[u8],
        out: &mut [u8],
        stats: &Arc<Stats>,
        verbose: bool,
    ) {
        let peer_ip = endpoint.ip();
        let mut t = lock(tunn);
        match t.decapsulate(Some(peer_ip), datagram, out) {
            TunnResult::WriteToNetwork(bytes) => {
                let _ = socket.send_to(bytes, endpoint);
            }
            TunnResult::WriteToTunnelV4(bytes, _) | TunnResult::WriteToTunnelV6(bytes, _) => {
                if send_to_tun(session, bytes) {
                    stats
                        .rx_bytes
                        .fetch_add(bytes.len() as u64, Ordering::Relaxed);
                }
            }
            TunnResult::Done => {}
            TunnResult::Err(e) => {
                if verbose {
                    eprintln!("[wg] decapsulate: {e:?}");
                }
            }
        }
        loop {
            match t.decapsulate(None, &[], out) {
                TunnResult::WriteToNetwork(bytes) => {
                    let _ = socket.send_to(bytes, endpoint);
                }
                TunnResult::WriteToTunnelV4(bytes, _) | TunnResult::WriteToTunnelV6(bytes, _) => {
                    if send_to_tun(session, bytes) {
                        stats
                            .rx_bytes
                            .fetch_add(bytes.len() as u64, Ordering::Relaxed);
                    }
                }
                TunnResult::Done | TunnResult::Err(_) => break,
            }
        }
    }
}

// ─────────────────────── не-Windows: демо для разработки ───────────────────────

#[cfg(not(windows))]
mod imp {
    use std::thread;
    use std::time::Duration;

    use anyhow::Result;

    use super::*;

    /// «Туннель» без сети: имитирует этапы подключения, чтобы можно было отлаживать окно.
    pub fn run_with(
        profile: &Profile,
        initial_plan: Plan,
        _opts: RunOptions,
        mut resolver: Resolver,
        ctl: Control,
    ) -> Result<()> {
        let Control {
            stop,
            live,
            stats,
            log,
            on_state,
        } = ctl;
        let sleep = |ms: u64| thread::sleep(Duration::from_millis(ms));

        on_state(TunnelState::Starting);
        stats.reset();
        log.info("[демо] Создаю адаптер TunnelSplit…");
        sleep(700);
        log.info(format!(
            "[демо] Адаптер готов, маршрутов: {}. Жду ответа сервера {}…",
            initial_plan.route_count(),
            profile.peer.endpoint
        ));
        on_state(TunnelState::Waiting);
        sleep(1200);
        log.info("[демо] Сервер ответил — туннель работает.");
        on_state(TunnelState::Up);

        let mut tick = 0u64;
        while !stop.load(Ordering::SeqCst) {
            sleep(200);
            tick += 1;
            stats.rx_bytes.fetch_add(3_100 + tick * 7, Ordering::Relaxed);
            stats.tx_bytes.fetch_add(480 + tick * 3, Ordering::Relaxed);
            if live.take_dirty() {
                match replan(profile, &live, &mut resolver, &stop) {
                    Ok(plan) => log.info(format!(
                        "[демо] Список сайтов применён: маршрутов {}",
                        plan.route_count()
                    )),
                    Err(e) => log.warn(format!("не удалось пересчитать маршруты: {e:#}")),
                }
            }
        }
        on_state(TunnelState::Stopping);
        log.info("Отключаюсь…");
        sleep(500);
        log.info("Отключено.");
        Ok(())
    }

    pub fn diag_wintun(_log_path: &std::path::Path) -> Result<String> {
        anyhow::bail!("диагностика Wintun доступна только в Windows")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::Route;

    #[test]
    fn live_config_reports_changes_once() {
        let live = LiveConfig::new(RulesFile::default(), None);
        assert!(!live.take_dirty());

        let mut rules = RulesFile::default();
        rules.add(Route::Direct, "example.com", None).unwrap();
        live.update(rules, Some(SplitMode::AllExcept));
        assert!(live.take_dirty());
        assert!(!live.take_dirty(), "флаг должен сбрасываться");

        let (rules, mode) = live.snapshot();
        assert_eq!(rules.rule.len(), 1);
        assert_eq!(mode, Some(SplitMode::AllExcept));
    }

    #[test]
    fn logger_levels_reach_callback() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen2 = seen.clone();
        let log = Logger(Arc::new(move |lvl, msg| seen2.lock().unwrap().push((lvl, msg))));
        log.info("a");
        log.warn("b");
        log.error("c");
        let v = seen.lock().unwrap();
        assert_eq!(v[0], (Level::Info, "a".to_string()));
        assert_eq!(v[1].0, Level::Warn);
        assert_eq!(v[2].0, Level::Error);
    }
}
