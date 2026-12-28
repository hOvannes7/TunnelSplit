use std::net::IpAddr;

use anyhow::Result;
use ipnet::{IpNet, Ipv4Net, Ipv6Net};
use serde::Serialize;

use crate::cidr;
use crate::profile::Profile;
use crate::resolver::Resolver;
use crate::rules::{parse_pattern, Pattern, Route, RulesFile, SplitMode};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Правил нет — маршруты как в AllowedIPs профиля.
    PlainConfig,
    /// Есть правила vpn — в туннель идёт только перечисленное.
    OnlyTunnel,
    /// Есть только правила direct — в туннель идёт всё, кроме них.
    FullExceptDirect,
}

impl Mode {
    pub fn describe(&self) -> &'static str {
        match self {
            Mode::PlainConfig => "правил нет — как в конфиге WireGuard (AllowedIPs профиля)",
            Mode::OnlyTunnel => "через туннель идут только сайты из списка «через туннель», остальное — через прямое подключение",
            Mode::FullExceptDirect => {
                "через туннель идёт весь трафик (IPv4 и IPv6), кроме сайтов из списка «Прямое подключение»"
            }
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct DomainResolution {
    pub pattern: String,
    pub route: Route,
    /// Все найденные адреса домена и его поддоменов (IPv4 и IPv6).
    pub ips: Vec<IpAddr>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Plan {
    pub mode: Mode,
    /// Итоговые IPv4-CIDR, которые пойдут в туннель.
    pub tunnel: Vec<Ipv4Net>,
    /// Все IPv4 direct-сети (CIDR + резолв доменов).
    pub direct_total: Vec<Ipv4Net>,
    /// IPv4-адрес WireGuard-сервера, исключённый из туннеля (защита от петли).
    pub endpoint_excluded: Vec<Ipv4Net>,
    /// Итоговые IPv6-CIDR, которые пойдут в туннель.
    pub tunnel_v6: Vec<Ipv6Net>,
    /// Все IPv6 direct-сети (CIDR + AAAA доменов).
    pub direct_total_v6: Vec<Ipv6Net>,
    /// IPv6-адрес сервера, исключённый из туннеля.
    pub endpoint_excluded_v6: Vec<Ipv6Net>,
    /// IPv6 заворачивается в туннель, но у адаптера нет IPv6-адреса: пакеты дальше не
    /// пойдут. Это защита от утечки (приложения откатятся на IPv4), а не рабочий IPv6.
    pub ipv6_blackhole: bool,
    pub resolved: Vec<DomainResolution>,
    pub warnings: Vec<String>,
}

impl Plan {
    /// Все маршруты в туннель (IPv4 и IPv6) одним списком.
    pub fn tunnel_routes(&self) -> Vec<IpNet> {
        self.tunnel
            .iter()
            .copied()
            .map(IpNet::V4)
            .chain(self.tunnel_v6.iter().copied().map(IpNet::V6))
            .collect()
    }

    /// Сколько маршрутов в туннель всего.
    pub fn route_count(&self) -> usize {
        self.tunnel.len() + self.tunnel_v6.len()
    }
}

/// Свежий план с параллельным опросом DNS (для подключения и фонового обновления).
pub fn build_plan_fresh(
    profile: &Profile,
    rules: &RulesFile,
    resolver: &mut Resolver,
    mode_override: Option<SplitMode>,
    stop: &std::sync::atomic::AtomicBool,
    log: &(dyn Fn(String) + Sync),
) -> Result<Plan> {
    resolver.with_prefetched(rule_domains(rules)?, stop, log, |resolver| {
        build_plan(profile, rules, resolver, true, mode_override)
    })
}

fn rule_domains(rules: &RulesFile) -> Result<Vec<String>> {
    let mut domains = Vec::new();
    for r in &rules.rule {
        if let Pattern::Domain(d) = parse_pattern(&r.pattern)? {
            domains.push(d);
        }
    }
    domains.sort();
    domains.dedup();
    Ok(domains)
}

/// Быстрый план по сохранённым адресам.
pub fn build_plan_cached(
    profile: &Profile,
    rules: &RulesFile,
    resolver: &mut Resolver,
    mode_override: Option<SplitMode>,
    stop: &std::sync::atomic::AtomicBool,
    log: &(dyn Fn(String) + Sync),
) -> Result<Plan> {
    resolver.with_cached(rule_domains(rules)?, stop, log, |resolver| {
        build_plan(profile, rules, resolver, false, mode_override)
    })
}

pub fn build_plan(
    profile: &Profile,
    rules: &RulesFile,
    resolver: &mut Resolver,
    force_refresh_dns: bool,
    mode_override: Option<SplitMode>,
) -> Result<Plan> {
    let mut vpn4: Vec<Ipv4Net> = Vec::new();
    let mut vpn6: Vec<Ipv6Net> = Vec::new();
    let mut direct4: Vec<Ipv4Net> = Vec::new();
    let mut direct6: Vec<Ipv6Net> = Vec::new();
    let mut vpn_domains: Vec<String> = Vec::new();
    let mut direct_domains: Vec<String> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();

    for r in &rules.rule {
        match (parse_pattern(&r.pattern)?, r.route) {
            (Pattern::Cidr(n), Route::Vpn) => vpn4.push(n),
            (Pattern::Cidr(n), Route::Direct) => direct4.push(n),
            (Pattern::CidrV6(n), Route::Vpn) => vpn6.push(n),
            (Pattern::CidrV6(n), Route::Direct) => direct6.push(n),
            (Pattern::Domain(d), Route::Vpn) => vpn_domains.push(d),
            (Pattern::Domain(d), Route::Direct) => direct_domains.push(d),
        }
    }
    vpn_domains.sort();
    vpn_domains.dedup();
    direct_domains.sort();
    direct_domains.dedup();

    let mut resolved = Vec::new();

    let domains = vpn_domains
        .iter()
        .map(|d| (d, Route::Vpn))
        .chain(direct_domains.iter().map(|d| (d, Route::Direct)));

    for (domain, route) in domains {
        match resolver.resolve(domain, force_refresh_dns) {
            Ok(ips) => {
                for ip in &ips {
                    match (ip, route) {
                        (IpAddr::V4(a), Route::Vpn) => vpn4.push(Ipv4Net::new(*a, 32)?),
                        (IpAddr::V4(a), Route::Direct) => direct4.push(Ipv4Net::new(*a, 32)?),
                        (IpAddr::V6(a), Route::Vpn) => vpn6.push(Ipv6Net::new(*a, 128)?),
                        (IpAddr::V6(a), Route::Direct) => direct6.push(Ipv6Net::new(*a, 128)?),
                    }
                }
                resolved.push(DomainResolution {
                    pattern: domain.clone(),
                    route,
                    ips,
                    error: None,
                });
            }
            Err(e) => {
                warnings.push(format!("домен {domain} не разрешён: {e}"));
                resolved.push(DomainResolution {
                    pattern: domain.clone(),
                    route,
                    ips: Vec::new(),
                    error: Some(e),
                });
            }
        }
    }

    let direct_nets4 = cidr::normalize(&direct4);
    let direct_nets6 = cidr::normalize_v6(&direct6);
    let vpn_nets4 = cidr::normalize(&vpn4);
    let vpn_nets6 = cidr::normalize_v6(&vpn6);
    let has_vpn_rule = rules.rule.iter().any(|r| r.route == Route::Vpn);

    let mode = match mode_override {
        Some(SplitMode::OnlyListed) => Mode::OnlyTunnel,
        Some(SplitMode::AllExcept) => Mode::FullExceptDirect,
        None => {
            if has_vpn_rule {
                Mode::OnlyTunnel
            } else if !rules.rule.is_empty() {
                Mode::FullExceptDirect
            } else {
                Mode::PlainConfig
            }
        }
    };

    // Сервер WireGuard не должен попасть в туннель (иначе петля).
    let mut endpoint_excluded = Vec::new();
    let mut endpoint_excluded_v6 = Vec::new();
    match profile.peer.endpoint.ip() {
        IpAddr::V4(ip) => endpoint_excluded.push(Ipv4Net::new(ip, 32)?),
        IpAddr::V6(ip) => endpoint_excluded_v6.push(Ipv6Net::new(ip, 128)?),
    }

    let (base4, base6): (Vec<Ipv4Net>, Vec<Ipv6Net>) = match mode {
        Mode::OnlyTunnel => (vpn_nets4, vpn_nets6),
        Mode::PlainConfig | Mode::FullExceptDirect => (
            profile.peer.allowed_ips.clone(),
            profile.peer.allowed_ips_v6.clone(),
        ),
    };

    let tunnel = cidr::split_default_v4(cidr::subtract(
        &cidr::subtract(&base4, &endpoint_excluded),
        &direct_nets4,
    ));
    let tunnel_v6 = cidr::split_default_v6(cidr::subtract_v6(
        &cidr::subtract_v6(&base6, &endpoint_excluded_v6),
        &direct_nets6,
    ));

    let has_v6_address = !profile.interface.addresses_v6.is_empty();
    let ipv6_blackhole = !tunnel_v6.is_empty() && !has_v6_address;

    if ipv6_blackhole {
        warnings.push(match mode {
            Mode::OnlyTunnel => "у сайтов из списка «через туннель» есть IPv6-адреса, но в профиле нет \
                 IPv6-адреса: их IPv6 заблокирован, трафик пойдёт по IPv4 через туннель"
                .to_string(),
            _ => "в профиле нет IPv6-адреса, поэтому IPv6 в туннеле не работает: он заблокирован \
                 (утечки мимо туннеля нет), сайты пользуются IPv4"
                .to_string(),
        });
    }
    if mode == Mode::FullExceptDirect && !profile.peer.allowed_ips_has_v6 {
        warnings.push(
            "в AllowedIPs профиля нет ::/0: IPv6-трафик (если он есть в вашей сети) пойдёт \
             через прямое подключение, мимо туннеля. Добавьте ::/0 в AllowedIPs, чтобы закрыть утечку"
                .to_string(),
        );
    }

    if tunnel.is_empty() && tunnel_v6.is_empty() {
        if mode == Mode::OnlyTunnel {
            warnings.push(
                "в туннель не попадёт ни один маршрут: проверьте правила «через туннель» (домены должны резолвиться)"
                    .to_string(),
            );
        } else {
            warnings.push("в туннель не попадёт ни один маршрут".to_string());
        }
    }

    Ok(Plan {
        mode,
        tunnel,
        direct_total: direct_nets4,
        endpoint_excluded,
        tunnel_v6,
        direct_total_v6: direct_nets6,
        endpoint_excluded_v6,
        ipv6_blackhole,
        resolved,
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::Profile;
    use base64::engine::general_purpose::STANDARD;
    use base64::Engine as _;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    const KEY_B: u8 = 3;

    fn profile_with(address: &str, allowed: &str, endpoint: &str) -> Profile {
        let key = STANDARD.encode([KEY_B; 32]);
        let text = format!(
            "[Interface]\nPrivateKey = {key}\nAddress = {address}\n\n[Peer]\nPublicKey = {key}\nAllowedIPs = {allowed}\nEndpoint = {endpoint}\n"
        );
        Profile::parse(&text).unwrap()
    }

    /// Профиль пользователя: IPv4-адрес, AllowedIPs с ::/0, IPv6-адреса на интерфейсе нет.
    fn profile() -> Profile {
        profile_with("10.77.0.2/24", "0.0.0.0/0, ::/0", "203.0.113.10:51820")
    }

    fn tmp_path(tag: &str) -> PathBuf {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        std::env::temp_dir().join(format!("ts_test_{tag}_{nanos}.json"))
    }

    fn temp_resolver(tag: &str) -> Resolver {
        Resolver::new(tmp_path(tag))
    }

    /// Резолвер с «DNS-ответами» из таблицы (без сети).
    fn fake_resolver(tag: &str, table: &[(&str, &[&str])]) -> Resolver {
        let table: Vec<(String, Vec<IpAddr>)> = table
            .iter()
            .map(|(d, ips)| (d.to_string(), ips.iter().map(|s| s.parse().unwrap()).collect()))
            .collect();
        Resolver::with_lookup(
            tmp_path(tag),
            Box::new(move |d| {
                table
                    .iter()
                    .find(|(name, _)| name == d)
                    .map(|(_, ips)| ips.clone())
                    .ok_or_else(|| "нет такого домена".to_string())
            }),
        )
    }

    fn rule(pattern: &str, route: Route) -> crate::rules::Rule {
        crate::rules::Rule { pattern: pattern.into(), route, note: None }
    }

    fn v4(s: &str) -> std::net::Ipv4Addr {
        s.parse().unwrap()
    }

    fn v6(s: &str) -> std::net::Ipv6Addr {
        s.parse().unwrap()
    }

    fn covers4(plan: &Plan, ip: &str) -> bool {
        plan.tunnel.iter().any(|n| n.contains(&v4(ip)))
    }

    fn covers6(plan: &Plan, ip: &str) -> bool {
        plan.tunnel_v6.iter().any(|n| n.contains(&v6(ip)))
    }

    fn size4(nets: &[Ipv4Net]) -> u64 {
        nets.iter().map(|n| 1u64 << (32 - n.prefix_len() as u32)).sum()
    }

    // ───── старое поведение (IPv4) ─────

    #[test]
    fn no_rules_equals_profile_allowed_ips_minus_endpoint() {
        let mut r = temp_resolver("plain");
        let plan = build_plan(&profile(), &RulesFile::default(), &mut r, false, None).unwrap();
        assert_eq!(plan.mode, Mode::PlainConfig);
        assert_eq!(size4(&plan.tunnel), (1u64 << 32) - 1);
        assert!(!covers4(&plan, "203.0.113.10"));
    }

    #[test]
    fn only_tunnel_mode() {
        let mut r = temp_resolver("only");
        let rules = RulesFile {
            rule: vec![rule("10.20.0.0/16", Route::Vpn), rule("10.20.5.0/24", Route::Direct)],
        };
        let plan = build_plan(&profile(), &rules, &mut r, false, None).unwrap();
        assert_eq!(plan.mode, Mode::OnlyTunnel);
        assert_eq!(size4(&plan.tunnel), (1u64 << 16) - (1u64 << 8));
        assert!(!covers4(&plan, "10.20.5.7"));
        assert!(plan.tunnel_v6.is_empty());
    }

    #[test]
    fn full_except_direct_mode() {
        let mut r = temp_resolver("full");
        let rules = RulesFile { rule: vec![rule("192.168.0.0/16", Route::Direct)] };
        let plan = build_plan(&profile(), &rules, &mut r, false, None).unwrap();
        assert_eq!(plan.mode, Mode::FullExceptDirect);
        assert!(!covers4(&plan, "192.168.1.1"));
        assert!(covers4(&plan, "8.8.8.8"));
        assert!(!covers4(&plan, "203.0.113.10"));
    }

    #[test]
    fn explicit_only_listed_with_empty_list_tunnels_nothing() {
        let mut r = temp_resolver("listed_empty");
        let plan = build_plan(&profile(), &RulesFile::default(), &mut r, false, Some(SplitMode::OnlyListed)).unwrap();
        assert_eq!(plan.mode, Mode::OnlyTunnel);
        assert!(plan.tunnel.is_empty());
        assert!(plan.tunnel_v6.is_empty());
        assert!(!plan.warnings.is_empty());
    }

    #[test]
    fn explicit_all_except_with_empty_list_is_full_tunnel() {
        let mut r = temp_resolver("all_except_empty");
        let plan = build_plan(&profile(), &RulesFile::default(), &mut r, false, Some(SplitMode::AllExcept)).unwrap();
        assert_eq!(plan.mode, Mode::FullExceptDirect);
        assert!(covers4(&plan, "8.8.8.8"));
        assert!(!covers4(&plan, "203.0.113.10"));
    }

    // ───── кейс x.com: несколько адресов одного домена ─────

    #[test]
    fn x_com_every_address_from_every_dns_goes_direct() {
        // 1.1.1.1 дал 172.66.0.227, DNS провайдера — 162.159.140.229, поддомен — третий адрес
        let mut r = fake_resolver(
            "xcom",
            &[("x.com", &["172.66.0.227", "162.159.140.229", "104.244.42.1"])],
        );
        let rules = RulesFile { rule: vec![rule("x.com", Route::Direct)] };
        let plan = build_plan(&profile(), &rules, &mut r, true, Some(SplitMode::AllExcept)).unwrap();
        assert_eq!(plan.mode, Mode::FullExceptDirect);
        for ip in ["172.66.0.227", "162.159.140.229", "104.244.42.1"] {
            assert!(!covers4(&plan, ip), "{ip} должен идти мимо туннеля");
        }
        // обычные сайты по-прежнему через туннель
        assert!(covers4(&plan, "1.1.1.1"));
        assert!(covers4(&plan, "77.88.55.60")); // ya.ru
        assert!(!covers4(&plan, "203.0.113.10")); // endpoint
        // исключены ровно три хоста: 2^32 − 1 (endpoint) − 3
        assert_eq!(size4(&plan.tunnel), (1u64 << 32) - 1 - 3);
        assert_eq!(plan.resolved[0].ips.len(), 3);
    }

    #[test]
    fn vpn_site_with_several_addresses_all_go_through_tunnel() {
        let mut r = fake_resolver("vpnsite", &[("blocked.example", &["203.0.113.20", "198.51.100.7"])]);
        let rules = RulesFile { rule: vec![rule("blocked.example", Route::Vpn)] };
        let plan = build_plan(&profile(), &rules, &mut r, true, Some(SplitMode::OnlyListed)).unwrap();
        assert_eq!(plan.mode, Mode::OnlyTunnel);
        assert!(covers4(&plan, "203.0.113.20"));
        assert!(covers4(&plan, "198.51.100.7"));
        assert!(!covers4(&plan, "8.8.8.8"));
        assert_eq!(size4(&plan.tunnel), 2);
    }

    #[test]
    fn direct_wins_when_address_is_in_both_lists() {
        // общий адрес CDN у двух сайтов: «напрямую» приоритетнее
        let mut r = fake_resolver(
            "overlap",
            &[("a.example", &["203.0.113.10"]), ("b.example", &["203.0.113.10", "203.0.113.11"])],
        );
        let rules = RulesFile {
            rule: vec![rule("a.example", Route::Direct), rule("b.example", Route::Vpn)],
        };
        let plan = build_plan(&profile(), &rules, &mut r, true, Some(SplitMode::OnlyListed)).unwrap();
        assert!(!covers4(&plan, "203.0.113.10"));
        assert!(covers4(&plan, "203.0.113.11"));
    }

    #[test]
    fn unresolved_domain_is_reported_not_fatal() {
        let mut r = fake_resolver("unres", &[]);
        let rules = RulesFile { rule: vec![rule("nope.example", Route::Direct)] };
        let plan = build_plan(&profile(), &rules, &mut r, true, Some(SplitMode::AllExcept)).unwrap();
        assert!(plan.resolved[0].error.is_some());
        assert!(plan.warnings.iter().any(|w| w.contains("nope.example")));
        assert!(covers4(&plan, "8.8.8.8"));
    }

    // ───── IPv6 ─────

    #[test]
    fn full_tunnel_without_v6_address_blocks_ipv6_instead_of_leaking() {
        // профиль пользователя: ::/0 в AllowedIPs, IPv6-адреса нет
        let mut r = temp_resolver("v6block");
        let rules = RulesFile { rule: vec![rule("192.168.0.0/16", Route::Direct)] };
        let plan = build_plan(&profile(), &rules, &mut r, false, Some(SplitMode::AllExcept)).unwrap();
        assert!(plan.ipv6_blackhole);
        // ::/0 разбит на половины, как у штатного WireGuard (::/1 и 8000::/1)
        assert_eq!(plan.tunnel_v6.len(), 2);
        assert!(covers6(&plan, "2a00:1450:4008:803::200e"));
        assert!(covers6(&plan, "2606:4700::1"));
        assert!(plan.warnings.iter().any(|w| w.contains("IPv6")));
    }

    #[test]
    fn direct_aaaa_is_excluded_from_v6_tunnel() {
        let mut r = fake_resolver(
            "v6direct",
            &[("rutracker.org", &["104.21.32.39", "2606:4700:3035::6815:2027", "2606:4700:3037::ac43:b6c4"])],
        );
        let rules = RulesFile { rule: vec![rule("rutracker.org", Route::Direct)] };
        let plan = build_plan(&profile(), &rules, &mut r, true, Some(SplitMode::AllExcept)).unwrap();
        assert!(!covers6(&plan, "2606:4700:3035::6815:2027"));
        assert!(!covers6(&plan, "2606:4700:3037::ac43:b6c4"));
        assert!(covers6(&plan, "2606:4700:3035::6815:2028"));
        assert!(covers6(&plan, "2a00:1450::1"));
        assert!(!covers4(&plan, "104.21.32.39"));
        assert_eq!(plan.direct_total_v6.len(), 2);
    }

    #[test]
    fn profile_with_v6_address_is_not_a_blackhole() {
        let p = profile_with("10.77.0.2/24, fd00::2/128", "0.0.0.0/0, ::/0", "203.0.113.10:51820");
        let mut r = temp_resolver("v6addr");
        let rules = RulesFile { rule: vec![rule("192.168.0.0/16", Route::Direct)] };
        let plan = build_plan(&p, &rules, &mut r, false, Some(SplitMode::AllExcept)).unwrap();
        assert!(!plan.ipv6_blackhole);
        assert!(!plan.tunnel_v6.is_empty());
        assert!(!plan.warnings.iter().any(|w| w.contains("заблокирован")));
    }

    #[test]
    fn v4_only_allowed_ips_warns_about_ipv6_leak_in_full_mode() {
        let p = profile_with("10.77.0.2/24", "0.0.0.0/0", "203.0.113.10:51820");
        let mut r = temp_resolver("v6leak");
        let rules = RulesFile { rule: vec![rule("192.168.0.0/16", Route::Direct)] };
        let plan = build_plan(&p, &rules, &mut r, false, Some(SplitMode::AllExcept)).unwrap();
        assert!(plan.tunnel_v6.is_empty());
        assert!(!plan.ipv6_blackhole);
        assert!(plan.warnings.iter().any(|w| w.contains("::/0")));
    }

    #[test]
    fn only_listed_routes_v6_rules_and_aaaa_into_tunnel() {
        let mut r = fake_resolver("v6only", &[("youtube.com", &["142.250.1.1", "2001:4860:4826:400::"])]);
        let rules = RulesFile {
            rule: vec![rule("youtube.com", Route::Vpn), rule("2a02:6b8::/32", Route::Vpn)],
        };
        let plan = build_plan(&profile(), &rules, &mut r, true, Some(SplitMode::OnlyListed)).unwrap();
        assert!(covers4(&plan, "142.250.1.1"));
        assert!(covers6(&plan, "2001:4860:4826:400::"));
        assert!(covers6(&plan, "2a02:6b8::2:242"));
        assert!(!covers6(&plan, "2606:4700::1"));
        // нет IPv6-адреса → объясняем, что v6 этих сайтов заблокирован, а IPv4 идёт через туннель
        assert!(plan.ipv6_blackhole);
        assert!(plan.warnings.iter().any(|w| w.contains("IPv4 через туннель")));
    }

    #[test]
    fn ipv6_endpoint_is_excluded_from_v6_tunnel() {
        let p = profile_with("10.77.0.2/24, fd00::2/128", "0.0.0.0/0, ::/0", "[2001:db8::5]:51820");
        let mut r = temp_resolver("v6ep");
        let plan = build_plan(&p, &RulesFile::default(), &mut r, false, None).unwrap();
        assert_eq!(plan.endpoint_excluded_v6.len(), 1);
        assert!(plan.endpoint_excluded.is_empty());
        assert!(!covers6(&plan, "2001:db8::5"));
        assert!(covers6(&plan, "2001:db8::6"));
        // IPv4 при IPv6-сервере остаётся целым /0, разбитым на половины
        assert_eq!(plan.tunnel.len(), 2);
        assert_eq!(size4(&plan.tunnel), 1u64 << 32);
    }

    #[test]
    fn plan_json_has_v4_and_v6_fields() {
        let mut r = fake_resolver("json", &[("x.com", &["172.66.0.227", "2606:4700::1"])]);
        let rules = RulesFile { rule: vec![rule("x.com", Route::Direct)] };
        let plan = build_plan(&profile(), &rules, &mut r, true, Some(SplitMode::AllExcept)).unwrap();
        let v = serde_json::to_value(&plan).unwrap();
        for key in [
            "tunnel", "direct_total", "endpoint_excluded", "tunnel_v6", "direct_total_v6",
            "endpoint_excluded_v6", "ipv6_blackhole", "resolved", "warnings", "mode",
        ] {
            assert!(v.get(key).is_some(), "в JSON нет поля {key}");
        }
        assert_eq!(v["direct_total"][0], "172.66.0.227/32");
        assert_eq!(v["direct_total_v6"][0], "2606:4700::1/128");
        assert_eq!(v["resolved"][0]["ips"][0], "172.66.0.227");
    }

    #[test]
    fn tunnel_routes_combines_both_families() {
        let mut r = temp_resolver("combo");
        let plan = build_plan(&profile(), &RulesFile::default(), &mut r, false, None).unwrap();
        assert_eq!(plan.route_count(), plan.tunnel.len() + plan.tunnel_v6.len());
        let all = plan.tunnel_routes();
        assert!(all.iter().any(|n| matches!(n, IpNet::V4(_))));
        assert!(all.iter().any(|n| matches!(n, IpNet::V6(_))));
    }
}
