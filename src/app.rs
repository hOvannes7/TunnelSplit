use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::planner::{self, Plan};
use crate::profile::Profile;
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
    Ok(parsed)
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
    let plan = planner::build_plan(
        &profile,
        &rules,
        &mut resolver,
        force_refresh_dns,
        settings.mode,
    )?;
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
    let plan = planner::build_plan(&profile, &rules, &mut resolver, true, mode)?;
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
