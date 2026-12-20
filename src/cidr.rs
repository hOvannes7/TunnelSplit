//! CIDR-алгебра для IPv4 и IPv6: разбор, нормализация, вычитание.
//!
//! Внутри всё считается на диапазонах `u128` (IPv4 просто занимает младшие 32 бита),
//! поэтому одна и та же реализация обслуживает оба семейства.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use anyhow::{anyhow, Result};
use ipnet::{IpNet, Ipv4Net, Ipv6Net};

/// Парсит IPv4-адрес (как /32) или CIDR. Ведущие единичные биты отбрасываются.
pub fn parse_v4(raw: &str) -> Result<Ipv4Net> {
    let s = raw.trim();
    if s.contains('/') {
        let net: Ipv4Net = s
            .parse()
            .map_err(|_| anyhow!("некорректный IPv4-CIDR «{s}»"))?;
        Ok(net.trunc())
    } else {
        let ip: Ipv4Addr = s
            .parse()
            .map_err(|_| anyhow!("некорректный IPv4-адрес «{s}»"))?;
        Ok(Ipv4Net::new(ip, 32)?)
    }
}

/// Парсит IPv6-адрес (как /128) или CIDR. Допускает запись в квадратных скобках.
pub fn parse_v6(raw: &str) -> Result<Ipv6Net> {
    let mut s = raw.trim();
    // «[2001:db8::1]» и «[2001:db8::]/32»
    let (host, suffix) = match s.split_once('/') {
        Some((h, p)) => (h, Some(p)),
        None => (s, None),
    };
    let host = host
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']');
    let host = host.split('%').next().unwrap_or(host); // зона «%12» нам не нужна
    let rebuilt;
    if host.len() != s.len() {
        rebuilt = match suffix {
            Some(p) => format!("{host}/{p}"),
            None => host.to_string(),
        };
        s = &rebuilt;
    }
    if s.contains('/') {
        let net: Ipv6Net = s
            .parse()
            .map_err(|_| anyhow!("некорректный IPv6-CIDR «{s}»"))?;
        Ok(net.trunc())
    } else {
        let ip: Ipv6Addr = s
            .parse()
            .map_err(|_| anyhow!("некорректный IPv6-адрес «{s}»"))?;
        Ok(Ipv6Net::new(ip, 128)?)
    }
}

/// IPv4 или IPv6: адрес становится хостовой сетью (/32 или /128).
pub fn parse_net(raw: &str) -> Result<IpNet> {
    let s = raw.trim();
    if s.contains(':') || s.starts_with('[') {
        parse_v6(s).map(IpNet::V6)
    } else {
        parse_v4(s).map(IpNet::V4)
    }
}

/// Хостовая сеть для адреса: /32 или /128.
pub fn host_net(ip: IpAddr) -> IpNet {
    match ip {
        IpAddr::V4(a) => IpNet::V4(Ipv4Net::new(a, 32).expect("/32 корректен")),
        IpAddr::V6(a) => IpNet::V6(Ipv6Net::new(a, 128).expect("/128 корректен")),
    }
}

// ───────────────────────── ядро на диапазонах u128 ─────────────────────────

type Range = (u128, u128);

/// Маска из `width` значащих бит (для /0 — всё семейство).
fn span_mask(host_bits: u32) -> u128 {
    if host_bits >= 128 {
        u128::MAX
    } else {
        (1u128 << host_bits) - 1
    }
}

fn range_v4(net: &Ipv4Net) -> Range {
    let start = u32::from(net.network()) as u128;
    (start, start + span_mask(32 - net.prefix_len() as u32))
}

fn range_v6(net: &Ipv6Net) -> Range {
    let start = u128::from(net.network());
    (start, start + span_mask(128 - net.prefix_len() as u32))
}

/// Разбивает диапазон на минимальный набор выровненных блоков: `(начало, host_bits)`.
fn range_to_blocks(mut start: u128, end: u128, width: u32) -> Vec<(u128, u32)> {
    let mut out = Vec::new();
    while start <= end {
        let align = if start == 0 {
            width
        } else {
            start.trailing_zeros().min(width)
        };
        // сколько адресов осталось: end - start + 1 (может не поместиться в u128)
        let fit = match (end - start).checked_add(1) {
            Some(remaining) => 127 - remaining.leading_zeros(),
            None => 128,
        };
        let k = align.min(fit).min(width);
        out.push((start, k));
        let block_end = start + span_mask(k);
        if block_end >= end {
            break;
        }
        start = block_end + 1;
    }
    out
}

/// Вычитает `excludes` из `ranges` и сливает результат.
fn subtract_ranges(mut ranges: Vec<Range>, excludes: &[Range]) -> Vec<Range> {
    for &(es, ee) in excludes {
        if ranges.is_empty() {
            break;
        }
        let mut next = Vec::with_capacity(ranges.len() + 1);
        for (s, e) in ranges {
            if ee < s || es > e {
                next.push((s, e));
                continue;
            }
            if es > s {
                next.push((s, es - 1));
            }
            if ee < e {
                next.push((ee + 1, e));
            }
        }
        ranges = next;
    }

    ranges.sort_unstable();
    let mut merged: Vec<Range> = Vec::new();
    for (s, e) in ranges {
        if let Some(last) = merged.last_mut() {
            if s <= last.1.saturating_add(1) {
                if e > last.1 {
                    last.1 = e;
                }
                continue;
            }
        }
        merged.push((s, e));
    }
    merged
}

// ───────────────────────────── IPv4 ─────────────────────────────

/// Объединяет/схлопывает набор сетей в минимальный отсортированный список.
pub fn normalize(nets: &[Ipv4Net]) -> Vec<Ipv4Net> {
    subtract(nets, &[])
}

/// Возвращает минимальный набор CIDR, покрывающий base \ excludes.
pub fn subtract(base: &[Ipv4Net], excludes: &[Ipv4Net]) -> Vec<Ipv4Net> {
    let ranges: Vec<Range> = base.iter().map(range_v4).collect();
    let ex: Vec<Range> = excludes.iter().map(range_v4).collect();
    let mut out = Vec::new();
    for (s, e) in subtract_ranges(ranges, &ex) {
        for (start, k) in range_to_blocks(s, e, 32) {
            out.push(
                Ipv4Net::new(Ipv4Addr::from(start as u32), (32 - k) as u8)
                    .expect("корректный CIDR"),
            );
        }
    }
    out
}

// ───────────────────────────── IPv6 ─────────────────────────────

/// IPv6-аналог [`normalize`].
pub fn normalize_v6(nets: &[Ipv6Net]) -> Vec<Ipv6Net> {
    subtract_v6(nets, &[])
}

/// IPv6-аналог [`subtract`].
pub fn subtract_v6(base: &[Ipv6Net], excludes: &[Ipv6Net]) -> Vec<Ipv6Net> {
    let ranges: Vec<Range> = base.iter().map(range_v6).collect();
    let ex: Vec<Range> = excludes.iter().map(range_v6).collect();
    let mut out = Vec::new();
    for (s, e) in subtract_ranges(ranges, &ex) {
        for (start, k) in range_to_blocks(s, e, 128) {
            out.push(
                Ipv6Net::new(Ipv6Addr::from(start), (128 - k) as u8).expect("корректный CIDR"),
            );
        }
    }
    out
}

/// Разделяет смешанный список на IPv4 и IPv6.
pub fn split_families(nets: &[IpNet]) -> (Vec<Ipv4Net>, Vec<Ipv6Net>) {
    let mut v4 = Vec::new();
    let mut v6 = Vec::new();
    for n in nets {
        match n {
            IpNet::V4(n) => v4.push(*n),
            IpNet::V6(n) => v6.push(*n),
        }
    }
    (v4, v6)
}

/// Дефолтный маршрут (`/0`) Windows с низкой метрикой предпочесть не всегда может, поэтому,
/// как это делает WireGuard, заменяем его двумя половинами: `0.0.0.0/1` + `128.0.0.0/1`.
pub fn split_default_v4(nets: Vec<Ipv4Net>) -> Vec<Ipv4Net> {
    let mut out = Vec::with_capacity(nets.len() + 1);
    for n in nets {
        if n.prefix_len() == 0 {
            out.push("0.0.0.0/1".parse().expect("литерал"));
            out.push("128.0.0.0/1".parse().expect("литерал"));
        } else {
            out.push(n);
        }
    }
    out
}

/// То же для IPv6: `::/0` → `::/1` + `8000::/1`.
pub fn split_default_v6(nets: Vec<Ipv6Net>) -> Vec<Ipv6Net> {
    let mut out = Vec::with_capacity(nets.len() + 1);
    for n in nets {
        if n.prefix_len() == 0 {
            out.push("::/1".parse().expect("литерал"));
            out.push("8000::/1".parse().expect("литерал"));
        } else {
            out.push(n);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;

    fn n(s: &str) -> Ipv4Net {
        Ipv4Net::from_str(s).unwrap().trunc()
    }

    fn n6(s: &str) -> Ipv6Net {
        Ipv6Net::from_str(s).unwrap().trunc()
    }

    fn size(nets: &[Ipv4Net]) -> u64 {
        nets.iter()
            .map(|x| 1u64 << (32 - x.prefix_len() as u32))
            .sum()
    }

    /// Число адресов в наборе IPv6-сетей, выраженное в блоках /64 (чтобы не упереться в u128).
    fn blocks64(nets: &[Ipv6Net]) -> u128 {
        nets.iter()
            .map(|x| {
                if x.prefix_len() <= 64 {
                    1u128 << (64 - x.prefix_len() as u32)
                } else {
                    0
                }
            })
            .sum()
    }

    #[test]
    fn subtract_host_from_default() {
        let out = subtract(&[n("0.0.0.0/0")], &[n("1.2.3.4/32")]);
        assert_eq!(out.len(), 32);
        assert!(!out.contains(&n("1.2.3.4/32")));
        assert_eq!(size(&out), (1u64 << 32) - 1);
        assert!(out.iter().any(|x| x.contains(&"8.8.8.8".parse::<Ipv4Addr>().unwrap())));
    }

    #[test]
    fn subtract_subnet() {
        let out = subtract(&[n("10.0.0.0/8")], &[n("10.1.0.0/16")]);
        assert!(!out.iter().any(|x| x.contains(&"10.1.2.3".parse::<Ipv4Addr>().unwrap())));
        assert!(out.iter().any(|x| x.contains(&"10.2.0.1".parse::<Ipv4Addr>().unwrap())));
        assert_eq!(size(&out), (1u64 << 24) - (1u64 << 16));
    }

    #[test]
    fn subtract_outside_is_noop() {
        let out = subtract(&[n("192.168.0.0/24")], &[n("10.0.0.0/8")]);
        assert_eq!(out, vec![n("192.168.0.0/24")]);
    }

    #[test]
    fn normalize_merges_adjacent() {
        let out = normalize(&[n("192.168.0.0/25"), n("192.168.0.128/25"), n("192.168.1.0/24")]);
        assert_eq!(out, vec![n("192.168.0.0/23")]);
    }

    #[test]
    fn parse_bare_ip() {
        assert_eq!(parse_v4("8.8.8.8").unwrap(), n("8.8.8.8/32"));
        assert_eq!(parse_v4("10.0.0.5/8").unwrap(), n("10.0.0.0/8"));
        assert!(parse_v4("не-айпи").is_err());
    }

    // ───── IPv6 ─────

    #[test]
    fn v6_parse_forms() {
        assert_eq!(parse_v6("2001:db8::1").unwrap(), n6("2001:db8::1/128"));
        assert_eq!(parse_v6("2001:db8::/32").unwrap(), n6("2001:db8::/32"));
        assert_eq!(parse_v6("[2001:db8::1]").unwrap(), n6("2001:db8::1/128"));
        assert_eq!(parse_v6("2001:db8:5::7/32").unwrap(), n6("2001:db8::/32"));
        assert_eq!(parse_v6("fe80::1%12").unwrap(), n6("fe80::1/128"));
        assert!(parse_v6("2001:zz::").is_err());
        assert!(parse_v6("8.8.8.8").is_err());
    }

    #[test]
    fn parse_net_picks_family() {
        assert_eq!(parse_net("8.8.8.8").unwrap(), IpNet::V4(n("8.8.8.8/32")));
        assert_eq!(parse_net("2a00:1450::/32").unwrap(), IpNet::V6(n6("2a00:1450::/32")));
        assert!(parse_net("мусор").is_err());
    }

    #[test]
    fn v6_subtract_host_from_default() {
        let out = subtract_v6(&[n6("::/0")], &[n6("2606:4700::6810:84e5/128")]);
        // один /128 из всего пространства разбивает его ровно на 128 блоков
        assert_eq!(out.len(), 128);
        assert!(!out.iter().any(|x| x.contains(&"2606:4700::6810:84e5".parse::<Ipv6Addr>().unwrap())));
        assert!(out.iter().any(|x| x.contains(&"2606:4700::6810:84e6".parse::<Ipv6Addr>().unwrap())));
        assert!(out.iter().any(|x| x.contains(&"2a00:1450::1".parse::<Ipv6Addr>().unwrap())));
        assert!(out.iter().any(|x| x.contains(&"::1".parse::<Ipv6Addr>().unwrap())));
        assert!(out.iter().any(|x| x.contains(&"ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff".parse::<Ipv6Addr>().unwrap())));
    }

    #[test]
    fn v6_subtract_subnet_and_noop() {
        let out = subtract_v6(&[n6("2001:db8::/32")], &[n6("2001:db8:1::/48")]);
        assert!(!out.iter().any(|x| x.contains(&"2001:db8:1::5".parse::<Ipv6Addr>().unwrap())));
        assert!(out.iter().any(|x| x.contains(&"2001:db8:2::5".parse::<Ipv6Addr>().unwrap())));
        assert_eq!(blocks64(&out), (1u128 << 32) - (1u128 << 16));

        let same = subtract_v6(&[n6("2001:db8::/32")], &[n6("2a00::/16")]);
        assert_eq!(same, vec![n6("2001:db8::/32")]);
        // вычитание всего пространства
        assert!(subtract_v6(&[n6("2001:db8::/32")], &[n6("::/0")]).is_empty());
    }

    #[test]
    fn v6_normalize_merges_and_handles_full_space() {
        let out = normalize_v6(&[n6("2001:db8::/33"), n6("2001:db8:8000::/33")]);
        assert_eq!(out, vec![n6("2001:db8::/32")]);
        assert_eq!(normalize_v6(&[n6("::/0")]), vec![n6("::/0")]);
        // две половины склеиваются обратно в ::/0
        assert_eq!(normalize_v6(&[n6("::/1"), n6("8000::/1")]), vec![n6("::/0")]);
    }

    #[test]
    fn v4_full_space_roundtrip() {
        assert_eq!(normalize(&[n("0.0.0.0/0")]), vec![n("0.0.0.0/0")]);
        assert_eq!(normalize(&[n("0.0.0.0/1"), n("128.0.0.0/1")]), vec![n("0.0.0.0/0")]);
    }

    #[test]
    fn default_route_is_split_in_halves() {
        assert_eq!(
            split_default_v4(vec![n("0.0.0.0/0"), n("10.0.0.0/8")]),
            vec![n("0.0.0.0/1"), n("128.0.0.0/1"), n("10.0.0.0/8")]
        );
        assert_eq!(
            split_default_v6(vec![n6("::/0")]),
            vec![n6("::/1"), n6("8000::/1")]
        );
        assert_eq!(split_default_v6(vec![n6("2000::/3")]), vec![n6("2000::/3")]);
    }

    #[test]
    fn split_families_separates() {
        let (v4, v6) = split_families(&[
            IpNet::V4(n("1.2.3.4/32")),
            IpNet::V6(n6("::1/128")),
            IpNet::V4(n("10.0.0.0/8")),
        ]);
        assert_eq!(v4.len(), 2);
        assert_eq!(v6.len(), 1);
    }
}
