use std::fs;
use std::net::Ipv4Addr;
use std::path::Path;

use anyhow::{bail, Context, Result};
use clap::ValueEnum;
use ipnet::{Ipv4Net, Ipv6Net};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Route {
    Vpn,
    Direct,
}

impl Route {
    pub fn as_str(&self) -> &'static str {
        match self {
            Route::Vpn => "vpn",
            Route::Direct => "direct",
        }
    }
}

/// Что делать со всем трафиком, который не попал ни в один список.
///
/// Сайты из списков «через туннель» и «через прямое подключение» всегда идут туда, куда указано;
/// режим определяет только судьбу «всего остального».
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SplitMode {
    /// Всё остальное — через туннель (сайты из списка «через прямое подключение» — мимо).
    AllExcept,
    /// Всё остальное — через прямое подключение (через туннель — только сайты из списка «через туннель»).
    OnlyListed,
}

impl SplitMode {
    /// Куда идёт трафик, не попавший ни в один список.
    pub fn rest_route(self) -> Route {
        match self {
            SplitMode::AllExcept => Route::Vpn,
            SplitMode::OnlyListed => Route::Direct,
        }
    }
}

fn yes() -> bool {
    true
}

/// Пользовательские настройки (`settings.toml`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settings {
    /// Что делать с остальным трафиком. `None` — вывести из правил (режим CLI).
    #[serde(default)]
    pub mode: Option<SplitMode>,
    /// Вернуть официальную службу WireGuard после отключения (если мы её остановили).
    #[serde(default = "yes")]
    pub restore_wireguard: bool,
    /// Подключаться сразу при запуске приложения.
    #[serde(default)]
    pub auto_connect: bool,
    /// Запускать приложение при входе в Windows (задание планировщика, без запроса UAC).
    #[serde(default)]
    pub autostart: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            mode: None,
            restore_wireguard: true,
            auto_connect: false,
            autostart: false,
        }
    }
}

impl Settings {
    pub fn load(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let text = fs::read_to_string(path)
            .with_context(|| format!("не могу прочитать {}", path.display()))?;
        if text.trim().is_empty() {
            return Ok(Self::default());
        }
        toml::from_str(&text).with_context(|| format!("не могу разобрать {}", path.display()))
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(dir) = path.parent() {
            if !dir.as_os_str().is_empty() {
                fs::create_dir_all(dir)?;
            }
        }
        fs::write(path, toml::to_string_pretty(self)?)
            .with_context(|| format!("не могу записать {}", path.display()))?;
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pattern {
    Domain(String),
    /// IPv4-адрес или сеть.
    Cidr(Ipv4Net),
    /// IPv6-адрес или сеть.
    CidrV6(Ipv6Net),
}

impl Pattern {
    pub fn canonical(&self) -> String {
        match self {
            Pattern::Domain(d) => d.clone(),
            Pattern::Cidr(n) => n.to_string(),
            Pattern::CidrV6(n) => n.to_string(),
        }
    }
}

/// Понимает домен (в т.ч. `*.example.com`, `https://example.com/path`),
/// IPv4/IPv6-адрес и CIDR. Домен приводится к нижнему регистру без `*.`.
pub fn parse_pattern(raw: &str) -> Result<Pattern> {
    // вставка из буфера: пробелы, кавычки и скобки по краям отбрасываем
    let s = raw
        .trim()
        .trim_matches(['"', '\'', '«', '»', '“', '”', '<', '>'])
        .trim();
    if s.is_empty() {
        bail!("пустой шаблон");
    }
    if s.contains('/') || s.parse::<Ipv4Addr>().is_ok() {
        // «10.0.0.0/8», «8.8.8.8»; у домена со слэшем (`site.ru/path`) разбор IPv4 не пройдёт
        if let Ok(net) = crate::cidr::parse_v4(s) {
            return Ok(Pattern::Cidr(net));
        }
    }
    // IPv6: «2001:db8::/32», «2a00:1450::1», «[2a00:1450::1]»; домен с портом
    // («site.ru:8080») сюда не попадает — он не разбирается как IPv6.
    if s.contains(':') {
        if let Ok(net) = crate::cidr::parse_v6(s) {
            return Ok(Pattern::CidrV6(net));
        }
    }
    let mut d = s.to_string();
    if let Some(rest) = d.strip_prefix("https://") {
        d = rest.to_string();
    }
    if let Some(rest) = d.strip_prefix("http://") {
        d = rest.to_string();
    }
    d = d.split('/').next().unwrap_or("").to_string();
    if let Some((host, port)) = d.rsplit_once(':') {
        if !host.is_empty()
            && !host.contains(':')
            && !port.is_empty()
            && port.chars().all(|c| c.is_ascii_digit())
        {
            d = host.to_string();
        }
    }
    let mut d = d.to_ascii_lowercase();
    if let Some(rest) = d.strip_prefix("*.") {
        d = rest.to_string();
    }
    if let Some(rest) = d.strip_prefix('.') {
        d = rest.to_string();
    }
    // «www.example.com» из адресной строки = сайт example.com (ловит и www, и поддомены)
    if let Some(rest) = d.strip_prefix("www.") {
        if rest.contains('.') {
            d = rest.to_string();
        }
    }
    let d = d.trim_end_matches('.').to_string();

    if d.is_empty()
        || !d.contains('.')
        || d.starts_with('.')
        || d.ends_with('.')
        || d.contains("..")
        || d.chars()
            .any(|c| !(c.is_ascii_alphanumeric() || c == '-' || c == '.' || c == '_'))
    {
        bail!("«{raw}» не похоже на домен, IP-адрес или CIDR");
    }
    Ok(Pattern::Domain(d))
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct RulesFile {
    #[serde(default)]
    pub rule: Vec<Rule>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Rule {
    #[serde(rename = "match")]
    pub pattern: String,
    pub route: Route,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl RulesFile {
    pub fn load(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let text = fs::read_to_string(path)
            .with_context(|| format!("не могу прочитать {}", path.display()))?;
        if text.trim().is_empty() {
            return Ok(Self::default());
        }
        let file: RulesFile = toml::from_str(&text)
            .with_context(|| format!("не могу разобрать {}", path.display()))?;
        for (i, r) in file.rule.iter().enumerate() {
            parse_pattern(&r.pattern)
                .with_context(|| format!("правило №{} в {}", i + 1, path.display()))?;
        }
        Ok(file)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(dir) = path.parent() {
            if !dir.as_os_str().is_empty() {
                fs::create_dir_all(dir)?;
            }
        }
        let text = toml::to_string_pretty(self)?;
        fs::write(path, text).with_context(|| format!("не могу записать {}", path.display()))?;
        Ok(())
    }

    pub fn add(&mut self, route: Route, raw_pattern: &str, note: Option<String>) -> Result<String> {
        let canonical = parse_pattern(raw_pattern)?.canonical();
        for r in self.rule.iter_mut() {
            if r.pattern.eq_ignore_ascii_case(&canonical) {
                r.route = route;
                if note.is_some() {
                    r.note = note;
                }
                return Ok(format!("обновлено правило: {canonical} -> {}", route.as_str()));
            }
        }
        self.rule.push(Rule {
            pattern: canonical.clone(),
            route,
            note,
        });
        Ok(format!("добавлено правило: {canonical} -> {}", route.as_str()))
    }

    pub fn remove(&mut self, raw_pattern: &str) -> Result<String> {
        let canonical = parse_pattern(raw_pattern)?.canonical();
        let before = self.rule.len();
        self.rule
            .retain(|r| !r.pattern.eq_ignore_ascii_case(&canonical));
        if self.rule.len() == before {
            bail!("правила для «{canonical}» нет");
        }
        Ok(format!("удалено правило: {canonical}"))
    }

    /// Правила с заданным маршрутом.
    pub fn with_route(&self, route: Route) -> impl Iterator<Item = &Rule> {
        self.rule.iter().filter(move |r| r.route == route)
    }

    pub fn counts(&self) -> (usize, usize) {
        let vpn = self.rule.iter().filter(|r| r.route == Route::Vpn).count();
        (vpn, self.rule.len() - vpn)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_domains_and_cidrs() {
        assert_eq!(
            parse_pattern("Example.COM.").unwrap(),
            Pattern::Domain("example.com".into())
        );
        assert_eq!(
            parse_pattern("*.Sub.Example.com").unwrap(),
            Pattern::Domain("sub.example.com".into())
        );
        assert_eq!(
            parse_pattern("https://site.ru/path?q=1").unwrap(),
            Pattern::Domain("site.ru".into())
        );
        assert_eq!(
            parse_pattern("https://www.Example.com/page").unwrap(),
            Pattern::Domain("example.com".into())
        );
        assert_eq!(
            parse_pattern("www.com").unwrap(),
            Pattern::Domain("www.com".into())
        );
        assert_eq!(
            parse_pattern("site.ru:8080").unwrap(),
            Pattern::Domain("site.ru".into())
        );
        assert_eq!(
            parse_pattern("192.168.0.0/16").unwrap(),
            Pattern::Cidr("192.168.0.0/16".parse().unwrap())
        );
        assert_eq!(
            parse_pattern("8.8.8.8").unwrap(),
            Pattern::Cidr("8.8.8.8/32".parse().unwrap())
        );
        assert!(parse_pattern("просто слово").is_err());
        assert_eq!(
            parse_pattern("2001:db8::/32").unwrap(),
            Pattern::CidrV6("2001:db8::/32".parse().unwrap())
        );
        assert_eq!(
            parse_pattern("2a00:1450:4008:803::200e").unwrap(),
            Pattern::CidrV6("2a00:1450:4008:803::200e/128".parse().unwrap())
        );
        assert_eq!(
            parse_pattern("[2a00:1450::1]").unwrap(),
            Pattern::CidrV6("2a00:1450::1/128".parse().unwrap())
        );
        assert!(parse_pattern("2001:zz::/32").is_err());
    }

    #[test]
    fn ipv6_rule_roundtrips_through_add_remove() {
        let mut rules = RulesFile::default();
        rules.add(Route::Direct, "2001:DB8::/32", None).unwrap();
        assert_eq!(rules.rule[0].pattern, "2001:db8::/32");
        rules.remove("2001:db8::/32").unwrap();
        assert!(rules.rule.is_empty());
    }

    #[test]
    fn pasted_url_with_quotes_and_spaces_is_cleaned() {
        assert_eq!(
            parse_pattern(" \"https://x.com/home\" ").unwrap(),
            Pattern::Domain("x.com".into())
        );
        // вставка из адресной строки: пробелы по краям, https://, путь, параметры
        assert_eq!(
            parse_pattern("  https://x.com/home?lang=ru  ").unwrap(),
            Pattern::Domain("x.com".into())
        );
    }

    #[test]
    fn add_update_remove() {
        let mut rules = RulesFile::default();
        rules.add(Route::Vpn, "example.com", None).unwrap();
        rules.add(Route::Direct, "https://example.com/x", None).unwrap();
        assert_eq!(rules.rule.len(), 1);
        assert_eq!(rules.rule[0].route, Route::Direct);
        rules.remove("EXAMPLE.com").unwrap();
        assert!(rules.rule.is_empty());
        assert!(rules.remove("example.com").is_err());
    }

    #[test]
    fn old_settings_file_gets_new_defaults() {
        // settings.toml старой версии содержал только режим
        let s: Settings = toml::from_str("mode = \"only_listed\"\n").unwrap();
        assert_eq!(s.mode, Some(SplitMode::OnlyListed));
        assert!(s.restore_wireguard);
        assert!(!s.auto_connect);
        assert!(!s.autostart);
        let empty: Settings = toml::from_str("").unwrap();
        assert_eq!(empty.mode, None);
        assert!(empty.restore_wireguard);
    }

    #[test]
    fn settings_roundtrip() {
        let s = Settings {
            mode: Some(SplitMode::AllExcept),
            restore_wireguard: false,
            auto_connect: true,
            autostart: true,
        };
        let text = toml::to_string_pretty(&s).unwrap();
        let back: Settings = toml::from_str(&text).unwrap();
        assert_eq!(back.mode, Some(SplitMode::AllExcept));
        assert!(!back.restore_wireguard);
        assert!(back.auto_connect);
        assert!(back.autostart);
    }

    #[test]
    fn rest_route_matches_mode() {
        assert_eq!(SplitMode::AllExcept.rest_route(), Route::Vpn);
        assert_eq!(SplitMode::OnlyListed.rest_route(), Route::Direct);
    }

    #[test]
    fn with_route_filters() {
        let mut r = RulesFile::default();
        r.add(Route::Vpn, "a.com", None).unwrap();
        r.add(Route::Direct, "b.com", None).unwrap();
        r.add(Route::Direct, "c.com", None).unwrap();
        assert_eq!(r.with_route(Route::Vpn).count(), 1);
        assert_eq!(r.with_route(Route::Direct).count(), 2);
    }
}
