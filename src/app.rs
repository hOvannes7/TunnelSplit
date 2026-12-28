use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::planner::{self, Plan};
use crate::profile::Profile;
use crate::profiles::{self, ProfilesFile, SavedProfile};
use crate::resolver::Resolver;
use crate::routes;
use crate::rules::{RulesFile, Settings};
use crate::tunnel;

const RULES_TEMPLATE: &str = "\
# Правила раздельного туннелирования TunnelSplit.
#
# match = домен (ловит и все поддомены: example.com ловит sub.example.com)
#         или IP-адрес/CIDR, IPv4 или IPv6 (например 10.0.0.0/8, 1.2.3.4, 2001:db8::/32)
# route = \"vpn\"    — этот адрес идёт через туннель
#         \"direct\" — этот адрес идёт через прямое подключение
#
# Всё, что не попало ни в одно правило, идёт так, как задано в settings.toml (mode):
#   all_except  — остальное через туннель
#   only_listed — остальное через прямое подключение
#
# Редактировать удобнее в окне программы (вкладка «Сайты»).
#
# Пример:
# [[rule]]
# match = \"example.com\"
# route = \"direct\"
";

#[derive(Clone)]
pub struct AppPaths {
    pub home: PathBuf,
}

impl AppPaths {
    pub fn resolve(override_home: Option<PathBuf>) -> Result<Self> {
        let home = match override_home {
            Some(h) => h,
            None => dirs::config_dir()
                .context("не удалось определить папку AppData")?
                .join("TunnelSplit"),
        };
        Ok(Self { home })
    }

    pub fn profile(&self) -> PathBuf {
        self.home.join("profile.conf")
    }

    /// Папка с копиями всех загруженных пользователем конфигов.
    pub fn profiles_dir(&self) -> PathBuf {
        self.home.join("profiles")
    }

    /// Список сохранённых профилей (история для выпадающего списка).
    pub fn profiles_index(&self) -> PathBuf {
        self.home.join("profiles.toml")
    }

    pub fn rules(&self) -> PathBuf {
        self.home.join("rules.toml")
    }

    pub fn cache(&self) -> PathBuf {
        self.home.join("cache.json")
    }

    pub fn settings(&self) -> PathBuf {
        self.home.join("settings.toml")
    }

    pub fn log(&self) -> PathBuf {
        self.home.join("tunnelsplit.log")
    }
}

/// Копирует .conf в папку данных и при необходимости создаёт пустой файл правил.
/// Возвращает разобранный профиль (без печати в консоль — удобно и для GUI).
pub fn install_profile(paths: &AppPaths, config: &Path) -> Result<Profile> {
    Ok(install_profile_named(paths, config)?.0)
}

/// То же, что [`install_profile`], но дополнительно запоминает конфиг в истории
/// (`profiles/` + `profiles.toml`) и возвращает отображаемое имя конфига.
pub fn install_profile_named(paths: &AppPaths, config: &Path) -> Result<(Profile, String)> {
    let text = fs::read_to_string(config)
        .with_context(|| format!("не могу прочитать {}", config.display()))?;
    let parsed = Profile::parse(&text)
        .with_context(|| format!("{} не похож на корректный WireGuard-конфиг", config.display()))?;
    fs::create_dir_all(&paths.home)
        .with_context(|| format!("не могу создать {}", paths.home.display()))?;
    fs::write(paths.profile(), text.as_bytes())?;
    if !paths.rules().exists() {
        fs::write(paths.rules(), RULES_TEMPLATE)?;
    }
    let name = remember_profile(paths, config, &text)?;
    Ok((parsed, name))
}

/// Кладёт копию конфига в `profiles/` и отмечает его выбранным в `profiles.toml`.
/// Повторный импорт конфига с тем же именем (или переключение на копию из `profiles/`)
/// обновляет существующую запись, а не плодит дубликаты.
fn remember_profile(paths: &AppPaths, source: &Path, text: &str) -> Result<String> {
    let dir = paths.profiles_dir();
    fs::create_dir_all(&dir).with_context(|| format!("не могу создать {}", dir.display()))?;
    let mut index = ProfilesFile::load(&paths.profiles_index()).unwrap_or_default();

    let source_file = source
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let exists = if source_file.is_empty() {
        None
    } else {
        index.position_by_file(&source_file)
    };
    let existing = exists.or_else(|| index.position(&profiles::display_name(source)));

    let (name, file) = match existing {
        Some(i) => {
            let entry = &index.profiles[i];
            (entry.name.clone(), entry.file.clone())
        }
        None => {
            let name = profiles::display_name(source);
            let file = unique_file_name(&dir, &index, &profiles::file_name_for(&name));
            (name, file)
        }
    };

    let dest = dir.join(&file);
    let same_file = !source_file.is_empty()
        && source_file.eq_ignore_ascii_case(&file)
        && same_dir(source.parent(), &dir);
    if !same_file {
        fs::write(&dest, text.as_bytes())
            .with_context(|| format!("не могу сохранить {}", dest.display()))?;
    }

    let entry = SavedProfile {
        name: name.clone(),
        file,
    };
    match existing {
        Some(i) => index.profiles[i] = entry,
        None => index.profiles.push(entry),
    }
    index.active = Some(name.clone());
    index.save(&paths.profiles_index())?;
    Ok(name)
}

/// Имя файла для копии профиля, не занятое другими записями и файлами в `profiles/`.
fn unique_file_name(dir: &Path, index: &ProfilesFile, base: &str) -> String {
    let taken = |candidate: &str| -> bool {
        index
            .profiles
            .iter()
            .any(|p| p.file.eq_ignore_ascii_case(candidate))
            || dir.join(candidate).exists()
    };
    if !taken(base) {
        return base.to_string();
    }
    let stem = base.strip_suffix(".conf").unwrap_or(base);
    for n in 2.. {
        let candidate = format!("{stem}-{n}.conf");
        if !taken(&candidate) {
            return candidate;
        }
    }
    unreachable!("счётчик не переполнится")
}

fn same_dir(a: Option<&Path>, b: &Path) -> bool {
    let Some(a) = a else { return false };
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => a
            .to_string_lossy()
            .eq_ignore_ascii_case(&b.to_string_lossy()),
    }
}

pub fn init(paths: &AppPaths, config: &Path) -> Result<()> {
    let parsed = install_profile(paths, config)?;
    let addrs: Vec<String> = parsed
        .interface
        .addresses
        .iter()
        .map(|a| a.to_string())
        .chain(parsed.interface.addresses_v6.iter().map(|a| a.to_string()))
        .collect();
    println!("Профиль сохранён: {}", paths.profile().display());
    println!(
        "  пир: {} | адрес интерфейса: {}",
        parsed.peer.endpoint,
        addrs.join(", ")
    );
    if paths.rules().exists() {
        println!("Файл правил: {}", paths.rules().display());
    }
    println!();
    println!("Дальше:");
    println!("  tunnelsplit-cli rule add vpn example.com");
    println!("  tunnelsplit-cli plan");
    println!("  tunnelsplit-cli connect   (в терминале от имени администратора)");
    Ok(())
}

/// Считает план по сохранённому профилю и правилам (для показа в GUI/CLI).
pub fn build_plan_for_display(
    paths: &AppPaths,
    force_refresh_dns: bool,
) -> Result<(Profile, Plan)> {
    let profile = Profile::load(&paths.profile())?;
    let rules = RulesFile::load(&paths.rules())?;
    let settings = Settings::load(&paths.settings()).unwrap_or_default();
    let mut resolver = Resolver::new(paths.cache());
    let plan = if force_refresh_dns {
        planner::build_plan(&profile, &rules, &mut resolver, true, settings.mode)?
    } else {
        let stop = std::sync::atomic::AtomicBool::new(false);
        planner::build_plan_cached(&profile, &rules, &mut resolver, settings.mode, &stop, &|_| {})?
    };
    let _ = resolver.save();
    Ok((profile, plan))
}

/// Полный цикл подключения по путям в папке данных: загрузка, свежий план, туннель.
/// Правила и режим берутся из `ctl.live` (их можно менять во время работы).
pub fn connect_from_paths(
    paths: &AppPaths,
    opts: tunnel::RunOptions,
    ctl: tunnel::Control,
) -> Result<()> {
    let profile = Profile::load(&paths.profile())?;
    let (rules, mode) = ctl.live.snapshot();
    let mut resolver = Resolver::new(paths.cache());
    ctl.log.info("Определяю адреса сайтов…");
    let log = ctl.log.clone();
    let plan = planner::build_plan_cached(
        &profile,
        &rules,
        &mut resolver,
        mode,
        &ctl.stop,
        &move |m| log.info(m),
    )?;
    if ctl.stop.load(std::sync::atomic::Ordering::SeqCst) {
        anyhow::bail!("подключение отменено");
    }
    let _ = resolver.save();

    ctl.log.info(format!("Сервер: {}", profile.peer.endpoint));
    ctl.log.info(format!("Режим: {}", plan.mode.describe()));
    ctl.log.info(format!(
        "Маршрутов в туннель: {} (IPv4: {}, IPv6: {})",
        plan.route_count(),
        plan.tunnel.len(),
        plan.tunnel_v6.len()
    ));
    for w in &plan.warnings {
        ctl.log.warn(w.clone());
    }
    tunnel::run_with(&profile, plan, opts, resolver, ctl)
}

pub fn print_rules(paths: &AppPaths) -> Result<()> {
    let path = paths.rules();
    let rules = RulesFile::load(&path)?;
    if rules.rule.is_empty() {
        println!(
            "Правил нет ({}). Добавь: tunnelsplit-cli rule add vpn <домен|CIDR>",
            path.display()
        );
        return Ok(());
    }
    println!("Правила ({}):", path.display());
    for r in &rules.rule {
        match &r.note {
            Some(n) => println!("  {:<6} {:<40} # {}", r.route.as_str(), r.pattern, n),
            None => println!("  {:<6} {}", r.route.as_str(), r.pattern),
        }
    }
    Ok(())
}

fn print_nets<N: std::fmt::Display>(arrow: &str, nets: &[N], verbose: bool) {
    if verbose || nets.len() <= 16 {
        for n in nets {
            println!("  {arrow} {n}");
        }
    } else {
        for n in nets.iter().take(8) {
            println!("  {arrow} {n}");
        }
        println!("  ... и ещё {}", nets.len() - 8);
    }
}

pub fn print_plan(profile: &Profile, plan: &Plan, verbose: bool) {
    println!("Пир: {}", profile.peer.endpoint);
    println!("Режим: {}", plan.mode.describe());

    if !plan.resolved.is_empty() {
        println!("Домены из правил:");
        for d in &plan.resolved {
            let route = d.route.as_str();
            match &d.error {
                Some(err) => println!("  {route:<6} {:<32} -> ошибка: {err}", d.pattern),
                None => {
                    let ips: Vec<String> = d.ips.iter().map(|ip| ip.to_string()).collect();
                    println!("  {route:<6} {:<32} -> {}", d.pattern, ips.join(", "));
                }
            }
        }
    }

    println!("В туннель: {} маршрут(ов) IPv4", plan.tunnel.len());
    print_nets("->", &plan.tunnel, verbose);
    if !plan.tunnel_v6.is_empty() {
        println!(
            "В туннель: {} маршрут(ов) IPv6{}",
            plan.tunnel_v6.len(),
            if plan.ipv6_blackhole {
                " (адреса на адаптере нет — это защита от утечки, IPv6 не работает)"
            } else {
                ""
            }
        );
        print_nets("->", &plan.tunnel_v6, verbose);
    }
    if !plan.direct_total.is_empty() || !plan.direct_total_v6.is_empty() {
        println!(
            "Исключено (direct): IPv4 {}, IPv6 {}",
            plan.direct_total.len(),
            plan.direct_total_v6.len()
        );
        if verbose {
            print_nets("<-", &plan.direct_total, true);
            print_nets("<-", &plan.direct_total_v6, true);
        }
    }
    let eps: Vec<String> = plan
        .endpoint_excluded
        .iter()
        .map(|n| n.to_string())
        .chain(plan.endpoint_excluded_v6.iter().map(|n| n.to_string()))
        .collect();
    if !eps.is_empty() {
        println!(
            "Endpoint исключён из туннеля (защита от петли): {}",
            eps.join(", ")
        );
    }
    for w in &plan.warnings {
        println!("! {w}");
    }
}

pub fn status(paths: &AppPaths, profile_path: &Path) -> Result<()> {
    println!("Папка данных: {}", paths.home.display());
    println!(
        "Профиль: {} — {}",
        profile_path.display(),
        if profile_path.is_file() {
            "найден"
        } else {
            "НЕ найден (сделай tunnelsplit-cli init --config <файл>)"
        }
    );
    let rules = RulesFile::load(&paths.rules())?;
    let (vpn, direct): (usize, usize) = rules.counts();
    println!(
        "Правила: {} — через туннель: {vpn}, прямое подключение: {direct}",
        paths.rules().display()
    );
    println!(
        "Адаптер {}: {}",
        tunnel::ADAPTER_NAME,
        if routes::adapter_exists(tunnel::ADAPTER_NAME) {
            "есть"
        } else {
            "нет"
        }
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::engine::general_purpose::STANDARD;
    use base64::Engine as _;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static NEXT: AtomicUsize = AtomicUsize::new(0);

    fn temp_paths(tag: &str) -> AppPaths {
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        AppPaths {
            home: std::env::temp_dir().join(format!(
                "tunnelsplit-test-{tag}-{}-{n}-{nanos}",
                std::process::id()
            )),
        }
    }

    fn sample_conf(port: u16) -> String {
        let key = STANDARD.encode([9u8; 32]);
        format!(
            "[Interface]\nPrivateKey = {key}\nAddress = 10.9.0.2/24\n\n[Peer]\nPublicKey = {key}\nAllowedIPs = 0.0.0.0/0\nEndpoint = 203.0.113.5:{port}\n"
        )
    }

    fn write_conf(dir: &Path, name: &str, port: u16) -> PathBuf {
        let p = dir.join(name);
        fs::write(&p, sample_conf(port)).unwrap();
        p
    }

    #[test]
    fn install_remembers_profiles_and_switches_without_duplicates() {
        let paths = temp_paths("profiles");
        let incoming = paths.home.join("incoming");
        fs::create_dir_all(&incoming).unwrap();
        let german = write_conf(&incoming, "German-My-PC.conf", 1111);
        let home = write_conf(&incoming, "home-lan.conf", 2222);

        let (_, name) = install_profile_named(&paths, &german).unwrap();
        assert_eq!(name, "German-My-PC");
        let index = ProfilesFile::load(&paths.profiles_index()).unwrap();
        assert_eq!(index.names(), vec!["German-My-PC".to_string()]);
        assert_eq!(index.active.as_deref(), Some("German-My-PC"));
        assert!(paths.profiles_dir().join("German-My-PC.conf").is_file());
        assert_eq!(
            fs::read_to_string(paths.profile()).unwrap(),
            sample_conf(1111)
        );

        let (_, name) = install_profile_named(&paths, &home).unwrap();
        assert_eq!(name, "home-lan");
        let index = ProfilesFile::load(&paths.profiles_index()).unwrap();
        assert_eq!(
            index.names(),
            vec!["German-My-PC".to_string(), "home-lan".to_string()]
        );
        assert_eq!(index.active.as_deref(), Some("home-lan"));
        assert_eq!(
            fs::read_to_string(paths.profile()).unwrap(),
            sample_conf(2222)
        );

        // Переключение на сохранённую копию: запись та же, дубликата нет.
        let stored = paths.profiles_dir().join("German-My-PC.conf");
        let (parsed, name) = install_profile_named(&paths, &stored).unwrap();
        assert_eq!(name, "German-My-PC");
        assert_eq!(parsed.peer.endpoint.port(), 1111);
        let index = ProfilesFile::load(&paths.profiles_index()).unwrap();
        assert_eq!(index.profiles.len(), 2);
        assert_eq!(index.active.as_deref(), Some("German-My-PC"));
        assert_eq!(
            fs::read_to_string(paths.profile()).unwrap(),
            sample_conf(1111)
        );
        assert!(paths.profiles_dir().join("German-My-PC.conf").is_file());

        // Повторный импорт изменённого исходника обновляет копию, а не добавляет третью запись.
        fs::write(&german, sample_conf(3333)).unwrap();
        let (parsed, name) = install_profile_named(&paths, &german).unwrap();
        assert_eq!(name, "German-My-PC");
        assert_eq!(parsed.peer.endpoint.port(), 3333);
        let index = ProfilesFile::load(&paths.profiles_index()).unwrap();
        assert_eq!(index.profiles.len(), 2);
        assert_eq!(
            fs::read_to_string(paths.profiles_dir().join("German-My-PC.conf")).unwrap(),
            sample_conf(3333)
        );
        assert_eq!(index.position("HOME-LAN"), Some(1));
        assert_eq!(index.active_index(), Some(0));

        let _ = fs::remove_dir_all(&paths.home);
    }

    #[test]
    fn unique_file_name_avoids_existing_files() {
        let paths = temp_paths("unique");
        fs::create_dir_all(paths.profiles_dir()).unwrap();
        fs::write(paths.profiles_dir().join("x.conf"), b"old").unwrap();
        let index = ProfilesFile::default();
        assert_eq!(
            unique_file_name(&paths.profiles_dir(), &index, "x.conf"),
            "x-2.conf"
        );
        assert_eq!(
            unique_file_name(&paths.profiles_dir(), &index, "y.conf"),
            "y.conf"
        );
        let _ = fs::remove_dir_all(&paths.home);
    }

    #[test]
    fn install_profile_keeps_old_api_and_records_history() {
        let paths = temp_paths("legacy");
        let incoming = paths.home.join("incoming");
        fs::create_dir_all(&incoming).unwrap();
        let conf = write_conf(&incoming, "work-vpn.conf", 4444);
        let parsed = install_profile(&paths, &conf).unwrap();
        assert_eq!(parsed.peer.endpoint.port(), 4444);
        let index = ProfilesFile::load(&paths.profiles_index()).unwrap();
        assert_eq!(index.names(), vec!["work-vpn".to_string()]);
        assert_eq!(index.active.as_deref(), Some("work-vpn"));
        let _ = fs::remove_dir_all(&paths.home);
    }
}
