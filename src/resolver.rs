//! Определение IP-адресов доменов из правил.
//!
//! Один домен может отдавать разные адреса разным DNS-серверам (CDN/GeoDNS, подмена у
//! провайдера), а браузер резолвит не обязательно так же, как программа. Поэтому адреса
//! собираются из нескольких источников и объединяются:
//!
//! 1. системный резолвер;
//! 2. DNS-серверы, настроенные на всех сетевых адаптерах (в том числе провайдера), и
//!    публичные 1.1.1.1 / 8.8.8.8 — и A, и AAAA;
//! 3. типовые поддомены (`www`, `api`, `cdn`, …) у тех серверов, что ответили;
//! 4. имена, которые система уже разрешала (кэш DNS Windows, `ipconfig /displaydns`).
//!
//! Все увиденные адреса копятся в кэше на сутки: если GeoDNS «качнул» ответ, старый адрес
//! не пропадёт из списка сразу, и сайт не «просочится» в неправильный маршрут.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::net::{IpAddr, ToSocketAddrs};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::dns;

const DEFAULT_TTL_SECS: u64 = 1800;
/// Сколько хранить адрес, который перестали видеть в ответах.
const IP_RETENTION_SECS: u64 = 12 * 3600;
const QUERY_TIMEOUT: Duration = Duration::from_millis(1200);
const QUERY_WORKERS: usize = 16;
const DOMAIN_WORKERS: usize = 24;
const SERVERS_TTL: Duration = Duration::from_secs(60);
const PUBLIC_DNS: [&str; 2] = ["1.1.1.1", "8.8.8.8"];
/// Типовые поддомены, которые проверяем у каждого домена из правил.
pub const PROBE_LABELS: &[&str] = &[
    "www", "api", "m", "mobile", "app", "cdn", "static", "assets", "img", "images", "media",
    "video", "login", "auth", "accounts", "mail",
];

#[derive(Debug, Default, Serialize, Deserialize)]
struct CacheFile {
    #[serde(default)]
    entries: BTreeMap<String, CacheEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CacheEntry {
    /// Текущий объединённый набор адресов (оба семейства).
    ips: Vec<IpAddr>,
    ts: u64,
    /// Когда каждый адрес видели в последний раз (старые файлы кэша этого поля не имеют).
    #[serde(default)]
    seen: BTreeMap<String, u64>,
}

/// Способ узнать адреса домена (в тестах подменяется заглушкой).
pub type LookupFn = Box<dyn FnMut(&str) -> std::result::Result<Vec<IpAddr>, String> + Send>;

pub struct Resolver {
    path: PathBuf,
    cache: CacheFile,
    ttl: Duration,
    dirty: bool,
    lookup: LookupFn,
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl Resolver {
    /// Резолвер с настоящим сетевым поиском (несколько DNS-серверов, поддомены).
    pub fn new(path: PathBuf) -> Self {
        let mut multi = MultiLookup::default();
        Self::with_lookup(path, Box::new(move |d| multi.lookup(d)))
    }

    /// Резолвер с подменяемым поиском — для тестов без сети.
    pub fn with_lookup(path: PathBuf, lookup: LookupFn) -> Self {
        let mut cache = fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str::<CacheFile>(&t).ok())
            .unwrap_or_default();
        for e in cache.entries.values_mut() {
            if e.seen.is_empty() {
                e.seen = e.ips.iter().map(|ip| (ip.to_string(), e.ts)).collect();
            }
        }
        Self {
            path,
            cache,
            ttl: Duration::from_secs(DEFAULT_TTL_SECS),
            dirty: false,
            lookup,
        }
    }

    /// Адреса домена (IPv4 и IPv6). При force_refresh=true идёт в DNS мимо кэша.
    /// Если DNS ничего не дал, а в кэше есть адреса, увиденные недавно, — использует их.
    pub fn resolve(
        &mut self,
        domain: &str,
        force_refresh: bool,
    ) -> std::result::Result<Vec<IpAddr>, String> {
        let now = now_secs();
        if !force_refresh {
            if let Some(entry) = self.cache.entries.get(domain) {
                if now.saturating_sub(entry.ts) < self.ttl.as_secs() && !entry.ips.is_empty() {
                    return Ok(entry.ips.clone());
                }
            }
        }

        let outcome = (self.lookup)(domain);
        match outcome {
            Ok(ips) if !ips.is_empty() => {
                let entry = self
                    .cache
                    .entries
                    .entry(domain.to_string())
                    .or_insert_with(|| CacheEntry {
                        ips: Vec::new(),
                        ts: now,
                        seen: BTreeMap::new(),
                    });
                for ip in &ips {
                    entry.seen.insert(ip.to_string(), now);
                }
                entry
                    .seen
                    .retain(|_, t| now.saturating_sub(*t) < IP_RETENTION_SECS);
                let mut union: Vec<IpAddr> = entry
                    .seen
                    .keys()
                    .filter_map(|k| k.parse::<IpAddr>().ok())
                    .collect();
                union.sort();
                entry.ips = union;
                entry.ts = now;
                self.dirty = true;
                Ok(entry.ips.clone())
            }
            other => {
                let err = match other {
                    Err(e) => e,
                    Ok(_) => "DNS не вернул IP-адресов".to_string(),
                };
                if let Some(old) = self.cache.entries.get(domain) {
                    let fresh: Vec<IpAddr> = old
                        .seen
                        .iter()
                        .filter(|(_, t)| now.saturating_sub(**t) < IP_RETENTION_SECS)
                        .filter_map(|(k, _)| k.parse::<IpAddr>().ok())
                        .collect();
                    if !fresh.is_empty() {
                        return Ok(fresh);
                    }
                }
                Err(err)
            }
        }
    }

    /// Опрашивает DNS для всех доменов параллельно, затем выполняет `f`: внутри неё
    /// `resolve(.., true)` берёт уже готовые ответы. После `stop` новые домены не берутся.
    pub fn with_prefetched<T>(
        &mut self,
        domains: Vec<String>,
        stop: &AtomicBool,
        log: &(dyn Fn(String) + Sync),
        f: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let total = domains.len();
        let done = AtomicUsize::new(0);
        let answers: BTreeMap<_, _> = parallel_map(domains, DOMAIN_WORKERS, |d| {
            if stop.load(Ordering::SeqCst) {
                return (d.clone(), Err("отменено".to_string()));
            }
            let answer = MultiLookup::default().lookup(d);
            let n = done.fetch_add(1, Ordering::SeqCst) + 1;
            if n % 10 == 0 || n == total {
                log(format!("DNS: проверено доменов {n} из {total}"));
            }
            (d.clone(), answer)
        })
        .into_iter()
        .collect();
        let original = std::mem::replace(
            &mut self.lookup,
            Box::new(move |d| {
                answers
                    .get(d)
                    .cloned()
                    .unwrap_or_else(|| Err("нет ответа DNS".to_string()))
            }),
        );
        let out = f(self);
        self.lookup = original;
        out
    }

    /// Новый резолвер с тем же файлом кэша (для фонового обновления).
    pub fn reopen(&self) -> Self {
        Self::new(self.path.clone())
    }

    /// Выполняет `f`, считая любые сохранённые адреса годными; DNS опрашивается
    /// (параллельно) только для доменов, которых в кэше ещё нет.
    pub fn with_cached<T>(
        &mut self,
        domains: Vec<String>,
        stop: &AtomicBool,
        log: &(dyn Fn(String) + Sync),
        f: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let missing: Vec<String> = domains
            .into_iter()
            .filter(|d| self.cache.entries.get(d).map_or(true, |e| e.ips.is_empty()))
            .collect();
        let ttl = std::mem::replace(&mut self.ttl, Duration::from_secs(u64::MAX));
        let out = self.with_prefetched(missing, stop, log, f);
        self.ttl = ttl;
        out
    }

    pub fn save(&mut self) -> Result<()> {
        if !self.dirty {
            return Ok(());
        }
        let now = now_secs();
        self.cache
            .entries
            .retain(|_, e| now.saturating_sub(e.ts) < 7 * 24 * 3600);
        if let Some(dir) = self.path.parent() {
            if !dir.as_os_str().is_empty() {
                fs::create_dir_all(dir)?;
            }
        }
        fs::write(&self.path, serde_json::to_string_pretty(&self.cache)?)?;
        self.dirty = false;
        Ok(())
    }
}

// ───────────────────────── сетевой поиск ─────────────────────────

/// Поиск адресов по нескольким DNS-серверам и поддоменам.
#[derive(Default)]
pub struct MultiLookup {
    servers: Vec<IpAddr>,
    servers_at: Option<Instant>,
}

impl MultiLookup {
    fn servers(&mut self) -> Vec<IpAddr> {
        let stale = self
            .servers_at
            .map(|t| t.elapsed() > SERVERS_TTL)
            .unwrap_or(true);
        if stale {
            self.servers = discover_servers();
            self.servers_at = Some(Instant::now());
        }
        self.servers.clone()
    }

    pub fn lookup(&mut self, domain: &str) -> std::result::Result<Vec<IpAddr>, String> {
        let servers = self.servers();
        let mut found: BTreeSet<IpAddr> = BTreeSet::new();
        let mut first_error: Option<String> = None;

        // 1. системный резолвер
        match system_resolve(domain) {
            Ok(ips) => found.extend(ips),
            Err(e) => first_error = Some(e),
        }

        // 2. сам домен у каждого сервера (A и AAAA)
        let apex_tasks: Vec<(IpAddr, u16)> = servers
            .iter()
            .flat_map(|s| [(*s, dns::TYPE_A), (*s, dns::TYPE_AAAA)])
            .collect();
        let apex = parallel_map(apex_tasks, QUERY_WORKERS, |&(server, qtype)| {
            (server, dns::query_udp(server, domain, qtype, QUERY_TIMEOUT))
        });
        let mut live: BTreeSet<IpAddr> = BTreeSet::new();
        for (server, res) in apex {
            match res {
                Ok(ips) => {
                    live.insert(server);
                    found.extend(ips);
                }
                Err(e) => {
                    first_error.get_or_insert(e);
                }
            }
        }

        // 3. типовые поддомены — только у серверов, которые вообще отвечают
        if !live.is_empty() {
            let mut sub_tasks: Vec<(String, IpAddr, u16)> = Vec::new();
            for label in PROBE_LABELS {
                let name = format!("{label}.{domain}");
                for s in &live {
                    sub_tasks.push((name.clone(), *s, dns::TYPE_A));
                    sub_tasks.push((name.clone(), *s, dns::TYPE_AAAA));
                }
            }
            let subs = parallel_map(sub_tasks, QUERY_WORKERS, |(name, server, qtype)| {
                dns::query_udp(*server, name, *qtype, QUERY_TIMEOUT)
            });
            for ips in subs.into_iter().flatten() {
                found.extend(ips);
            }
        }

        // 4. имена, которые система уже разрешала (в том числе неизвестные поддомены)
        for ips in observed_names(domain).into_values() {
            found.extend(ips);
        }

        let routable: Vec<IpAddr> = found
            .into_iter()
            .filter(|ip| dns::is_routable_answer(*ip))
            .collect();
        if routable.is_empty() {
            Err(first_error.unwrap_or_else(|| "DNS не вернул IP-адресов".to_string()))
        } else {
            Ok(routable)
        }
    }
}

/// DNS-серверы адаптеров системы + публичные, без повторов.
fn discover_servers() -> Vec<IpAddr> {
    let mut out = system_dns_servers();
    for p in PUBLIC_DNS {
        if let Ok(ip) = p.parse::<IpAddr>() {
            if !out.contains(&ip) {
                out.push(ip);
            }
        }
    }
    out
}

fn run_text(program: &str, args: &[&str]) -> Option<String> {
    let out = crate::routes::quiet(program).args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// DNS-серверы всех адаптеров (через `ipconfig /all`; вне Windows — пусто).
pub fn system_dns_servers() -> Vec<IpAddr> {
    run_text("ipconfig", &["/all"])
        .map(|t| dns::parse_ipconfig_dns(&t))
        .unwrap_or_default()
}

/// Имена `domain` и его поддоменов из кэша DNS Windows (вне Windows — пусто).
pub fn observed_names(domain: &str) -> BTreeMap<String, Vec<IpAddr>> {
    run_text("ipconfig", &["/displaydns"])
        .map(|t| dns::parse_displaydns(&t, domain))
        .unwrap_or_default()
}

fn system_resolve(domain: &str) -> std::result::Result<Vec<IpAddr>, String> {
    let addrs = (domain, 0u16)
        .to_socket_addrs()
        .map_err(|e| format!("{e}"))?;
    let set: BTreeSet<IpAddr> = addrs.map(|a| a.ip()).collect();
    Ok(set.into_iter().collect())
}

/// Выполняет `f` для каждой задачи в несколько потоков; порядок результатов не определён.
fn parallel_map<T, R, F>(tasks: Vec<T>, workers: usize, f: F) -> Vec<R>
where
    T: Sync,
    R: Send,
    F: Fn(&T) -> R + Sync,
{
    if tasks.is_empty() {
        return Vec::new();
    }
    let next = AtomicUsize::new(0);
    let results = Mutex::new(Vec::with_capacity(tasks.len()));
    thread::scope(|scope| {
        for _ in 0..workers.min(tasks.len()) {
            scope.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::SeqCst);
                let Some(task) = tasks.get(i) else { break };
                let r = f(task);
                results.lock().unwrap_or_else(|e| e.into_inner()).push(r);
            });
        }
    });
    results.into_inner().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex as StdMutex};

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    fn tmp(tag: &str) -> PathBuf {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        std::env::temp_dir().join(format!("ts_resolver_{tag}_{nanos}.json"))
    }

    #[test]
    fn parallel_map_runs_every_task_once() {
        let tasks: Vec<u32> = (0..50).collect();
        let mut got = parallel_map(tasks, 8, |n| n * 2);
        got.sort();
        assert_eq!(got, (0..50).map(|n| n * 2).collect::<Vec<_>>());
        assert!(parallel_map(Vec::<u32>::new(), 4, |n| *n).is_empty());
    }

    #[test]
    fn resolve_returns_both_families_and_caches() {
        let calls = Arc::new(StdMutex::new(0));
        let c = calls.clone();
        let mut r = Resolver::with_lookup(
            tmp("both"),
            Box::new(move |_| {
                *c.lock().unwrap() += 1;
                Ok(vec![ip("172.66.0.227"), ip("2606:4700::1")])
            }),
        );
        let first = r.resolve("x.com", false).unwrap();
        assert_eq!(first, vec![ip("172.66.0.227"), ip("2606:4700::1")]);
        // второй вызов без force — из кэша, без обращения к DNS
        let second = r.resolve("x.com", false).unwrap();
        assert_eq!(first, second);
        assert_eq!(*calls.lock().unwrap(), 1);
        // с force — снова в DNS
        r.resolve("x.com", true).unwrap();
        assert_eq!(*calls.lock().unwrap(), 2);
    }

    #[test]
    fn addresses_seen_earlier_are_kept_when_dns_rotates() {
        // GeoDNS: сначала один адрес, потом другой — оба должны остаться в наборе
        let answers = Arc::new(StdMutex::new(vec![
            vec![ip("162.159.140.229")],
            vec![ip("172.66.0.227")],
        ]));
        let a = answers.clone();
        let mut r = Resolver::with_lookup(
            tmp("rotate"),
            Box::new(move |_| Ok(a.lock().unwrap().remove(0))),
        );
        r.resolve("x.com", true).unwrap();
        let got = r.resolve("x.com", true).unwrap();
        assert_eq!(got, vec![ip("162.159.140.229"), ip("172.66.0.227")]);
    }

    #[test]
    fn dns_failure_falls_back_to_recent_cache_else_errors() {
        let mut ok = true;
        let mut r = Resolver::with_lookup(
            tmp("fallback"),
            Box::new(move |_| {
                if ok {
                    ok = false;
                    Ok(vec![ip("1.2.3.4")])
                } else {
                    Err("сеть недоступна".into())
                }
            }),
        );
        r.resolve("a.com", true).unwrap();
        assert_eq!(r.resolve("a.com", true).unwrap(), vec![ip("1.2.3.4")]);
        // для домена без кэша ошибка пробрасывается
        assert_eq!(r.resolve("b.com", true).unwrap_err(), "сеть недоступна");
    }

    #[test]
    fn empty_answer_without_cache_is_an_error() {
        let mut r = Resolver::with_lookup(tmp("empty"), Box::new(|_| Ok(vec![])));
        assert!(r.resolve("nothing.example", true).is_err());
    }

    #[test]
    fn cache_survives_restart_and_reads_old_ipv4_only_format() {
        let path = tmp("persist");
        // файл старого формата: только ips (IPv4) и ts, без поля seen
        let old = format!(
            "{{\"entries\":{{\"x.com\":{{\"ips\":[\"172.66.0.227\"],\"ts\":{}}}}}}}",
            now_secs()
        );
        fs::write(&path, old).unwrap();
        let mut r = Resolver::with_lookup(path.clone(), Box::new(|_| Err("нет сети".into())));
        // кэш старого формата читается, а при сбое DNS адрес остаётся доступен
        assert_eq!(r.resolve("x.com", true).unwrap(), vec![ip("172.66.0.227")]);

        let mut w = Resolver::with_lookup(
            path.clone(),
            Box::new(|_| Ok(vec![ip("162.159.140.229"), ip("2606:4700::1")])),
        );
        w.resolve("x.com", true).unwrap();
        w.save().unwrap();
        let mut again = Resolver::with_lookup(path.clone(), Box::new(|_| Err("нет сети".into())));
        assert_eq!(
            again.resolve("x.com", false).unwrap(),
            vec![ip("162.159.140.229"), ip("172.66.0.227"), ip("2606:4700::1")]
        );
        let _ = fs::remove_file(path);
    }
}
