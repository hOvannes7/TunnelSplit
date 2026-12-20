use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use tunnelsplit::{app, planner, profile, resolver, rules, tunnel};

use tunnelsplit::app::AppPaths;
use tunnelsplit::rules::Route;

#[derive(Parser)]
#[command(
    name = "tunnelsplit-cli",
    version,
    about = "TunnelSplit — WireGuard-клиент с раздельным туннелированием по доменам и подсетям (Windows)"
)]
struct Cli {
    /// Папка с профилем, правилами и кэшем (по умолчанию %APPDATA%\TunnelSplit)
    #[arg(long, global = true, env = "TUNNELSPLIT_HOME")]
    home: Option<PathBuf>,

    /// Путь к .conf WireGuard (переопределяет сохранённый профиль)
    #[arg(long, global = true)]
    profile: Option<PathBuf>,

    #[command(subcommand)]
    cmd: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Сохранить WireGuard-профиль и создать файл правил
    Init {
        /// Путь к .conf из WireGuard
        #[arg(long)]
        config: PathBuf,
    },
    /// Показать, что пойдёт в туннель, а что мимо (без подключения)
    Plan {
        /// Показать все CIDR-маршруты целиком
        #[arg(short, long)]
        verbose: bool,
        /// Вывести план в JSON
        #[arg(long)]
        json: bool,
    },
    /// Поднять туннель (нужен запуск от администратора). Ctrl+C — отключить
    Connect {
        #[arg(short, long)]
        verbose: bool,
        /// Как часто (в секундах) перерезолвивать домены; 0 — не обновлять
        #[arg(long, default_value_t = 120)]
        refresh_secs: u64,
        /// Не останавливать работающие службы WireGuard
        #[arg(long)]
        no_stop_official: bool,
        /// Автоматически отключиться через N секунд (для тестов)
        #[arg(long)]
        exit_after: Option<u64>,
    },
    /// Правила раздельного туннелирования
    Rule {
        #[command(subcommand)]
        cmd: RuleCmd,
    },
    /// Состояние профиля, правил и адаптера
    Status,
}

#[derive(Subcommand)]
enum RuleCmd {
    /// Добавить или обновить правило
    Add {
        /// vpn — в туннель, direct — мимо туннеля
        #[arg(value_enum)]
        route: Route,
        /// Домен (ловит поддомены) или IP-адрес/CIDR (IPv4 или IPv6)
        pattern: String,
        /// Заметка
        #[arg(long)]
        note: Option<String>,
    },
    /// Удалить правило
    Remove { pattern: String },
    /// Показать правила
    List,
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Ошибка: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), anyhow::Error> {
    let Cli { home, profile, cmd } = Cli::parse();
    let paths = AppPaths::resolve(home)?;
    let profile_path = |p: &AppPaths| profile.clone().unwrap_or_else(|| p.profile());

    match cmd {
        Commands::Init { config } => app::init(&paths, &config),
        Commands::Rule { cmd } => match cmd {
            RuleCmd::Add {
                route,
                pattern,
                note,
            } => {
                let mut rules = rules::RulesFile::load(&paths.rules())?;
                let msg = rules.add(route, &pattern, note)?;
                rules.save(&paths.rules())?;
                // Режим «что делать с остальным» задаёт пользователь; если он ещё не выбран,
                // подбираем по первому правилу: есть vpn-правило — остальное напрямую.
                let mut settings = rules::Settings::load(&paths.settings()).unwrap_or_default();
                if settings.mode.is_none() {
                    settings.mode = Some(match route {
                        rules::Route::Vpn => rules::SplitMode::OnlyListed,
                        rules::Route::Direct => rules::SplitMode::AllExcept,
                    });
                    settings.save(&paths.settings())?;
                }
                println!("{msg}");
                Ok(())
            }
            RuleCmd::Remove { pattern } => {
                let mut rules = rules::RulesFile::load(&paths.rules())?;
                let msg = rules.remove(&pattern)?;
                rules.save(&paths.rules())?;
                println!("{msg}");
                Ok(())
            }
            RuleCmd::List => app::print_rules(&paths),
        },
        Commands::Plan { verbose, json } => {
            let profile = profile::Profile::load(&profile_path(&paths))?;
            let rules = rules::RulesFile::load(&paths.rules())?;
            let settings = rules::Settings::load(&paths.settings()).unwrap_or_default();
            let mut resolver = resolver::Resolver::new(paths.cache());
            let plan = planner::build_plan(&profile, &rules, &mut resolver, false, settings.mode)?;
            resolver.save()?;
            if json {
                println!("{}", serde_json::to_string_pretty(&plan)?);
            } else {
                app::print_plan(&profile, &plan, verbose);
            }
            Ok(())
        }
        Commands::Connect {
            verbose,
            refresh_secs,
            no_stop_official,
            exit_after,
        } => {
            let profile = profile::Profile::load(&profile_path(&paths))?;
            let rules = rules::RulesFile::load(&paths.rules())?;
            let settings = rules::Settings::load(&paths.settings()).unwrap_or_default();
            let mut resolver = resolver::Resolver::new(paths.cache());
            let plan = planner::build_plan(&profile, &rules, &mut resolver, true, settings.mode)?;
            let _ = resolver.save();
            app::print_plan(&profile, &plan, verbose);
            let opts = tunnel::RunOptions {
                verbose,
                refresh_secs,
                stop_existing: !no_stop_official,
                restore_services: settings.restore_wireguard,
                exit_after_secs: exit_after,
            };
            tunnel::run(&profile, rules, settings.mode, plan, opts, resolver)
        }
        Commands::Status => {
            let pp = profile_path(&paths);
            app::status(&paths, &pp)
        }
    }
}
